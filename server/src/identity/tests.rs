//! The module's tests: its pure pieces (the client address, the limiter, the
//! cookie, the sign-in link, Google's keys), and its tables on a scratch
//! database (sellers, sessions, link tokens, and used credentials).

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Extension;
use axum::Json;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::Request as AxumRequest;
use axum::extract::State;
use axum::extract::connect_info::ConnectInfo;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, TimeDelta, Utc};
use jsonwebtoken::jwk::JwkSet;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::net::TcpListener;
use tower::ServiceExt;
use ts_rs::{Config, TS};
use uuid::Uuid;

use super::Services;
use super::client_ip::{ClientIp, client_ip};
use super::google::{
    AuthConfig, Cached, GoogleKeys, KeySource, MIN_REFETCH, authoritative, max_age, reusable,
};
use super::magic_link::{
    self, LinkRequested, LinkUsed, MagicLinkRequest, VerifyLink, link, link_mail, normalize_email,
    safe_next,
};
use super::mailer::{LogMailer, Mailer, ResendMailer};
use super::rate_limit::{FakeClock, RateLimiter};
use super::seller::{self, NameChange, Seller};
use super::session::{self, Session, cleared_cookie, cookie, token_from};
use crate::AppError;
use crate::config::Env;
use crate::health::types_export_dir;

const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const MINUTE: Duration = Duration::from_secs(60);
const MONTH: Duration = Duration::from_hours(720);
const FORWARDED_FOR: HeaderName = HeaderName::from_static("x-forwarded-for");

fn address(value: &str) -> IpAddr {
    value.parse().expect("a valid address")
}

fn forwarded_for(values: &[&str]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for value in values {
        headers.append(
            FORWARDED_FOR,
            HeaderValue::from_str(value).expect("a valid header value"),
        );
    }
    headers
}

#[test]
fn a_loopback_peer_takes_the_last_forwarded_address() {
    let headers = forwarded_for(&["203.0.113.5, 198.51.100.7"]);

    assert_eq!(client_ip(LOOPBACK, &headers), address("198.51.100.7"));
}

#[test]
fn a_loopback_peer_without_the_header_stays_loopback() {
    for peer in ["127.0.0.1", "127.8.9.10", "::1"] {
        let peer = address(peer);
        assert_eq!(client_ip(peer, &HeaderMap::new()), peer, "{peer}");
    }
}

#[test]
fn a_peer_that_is_not_loopback_keeps_its_own_address() {
    let peer = address("203.0.113.9");

    assert_eq!(client_ip(peer, &HeaderMap::new()), peer);
    assert_eq!(client_ip(peer, &forwarded_for(&["198.51.100.7"])), peer);
}

#[test]
fn a_last_forwarded_value_that_is_not_an_address_falls_back_to_the_peer() {
    let refused = ["unknown", "203.0.113.5, unknown", "", ", "];

    for value in refused {
        assert_eq!(
            client_ip(LOOPBACK, &forwarded_for(&[value])),
            LOOPBACK,
            "{value:?}"
        );
    }
}

#[test]
fn the_last_header_line_names_the_address() {
    let headers = forwarded_for(&["203.0.113.5", "198.51.100.7, 192.0.2.1"]);

    assert_eq!(client_ip(LOOPBACK, &headers), address("192.0.2.1"));
}

#[test]
fn a_forwarded_ipv6_address_is_kept() {
    assert_eq!(
        client_ip(LOOPBACK, &forwarded_for(&["2001:db8::1"])),
        address("2001:db8::1")
    );
}

fn route_answering_the_address() -> Router {
    Router::new().route(
        "/",
        get(|ClientIp(ip): ClientIp| async move { ip.to_string() }),
    )
}

async fn answer_of(app: Router, forwarded_for: Option<&str>) -> (StatusCode, String) {
    let mut request = Request::builder().uri("/");
    if let Some(value) = forwarded_for {
        request = request.header(FORWARDED_FOR, value);
    }
    let response = app
        .oneshot(request.body(Body::empty()).expect("build request"))
        .await
        .expect("router responds");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[tokio::test]
async fn the_extractor_reads_the_forwarded_address_behind_the_proxy() {
    let peer = SocketAddr::new(LOOPBACK, 40000);
    let app = route_answering_the_address().layer(Extension(ConnectInfo(peer)));

    let (status, body) = answer_of(app, Some("203.0.113.5, 198.51.100.7")).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "198.51.100.7");
}

#[tokio::test]
async fn without_the_peer_address_the_extractor_is_a_server_error() {
    let (status, _) = answer_of(route_answering_the_address(), None).await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
}

fn limiter_on(clock: &Arc<FakeClock>) -> RateLimiter {
    RateLimiter::with_clock(clock.clone())
}

#[test]
fn five_checks_of_one_key_pass_and_the_sixth_waits() {
    let clock = Arc::new(FakeClock::default());
    let limiter = limiter_on(&clock);

    for passed in 1..=5 {
        assert_eq!(
            limiter.check("198.51.100.7", 5, MINUTE),
            None,
            "check {passed}"
        );
    }
    // The bucket is empty, so one event's worth of the window must pass.
    assert_eq!(
        limiter.check("198.51.100.7", 5, MINUTE),
        Some(Duration::from_secs(12))
    );

    clock.advance(MINUTE);
    assert_eq!(limiter.check("198.51.100.7", 5, MINUTE), None);
}

#[test]
fn the_wait_is_counted_from_now() {
    let clock = Arc::new(FakeClock::default());
    let limiter = limiter_on(&clock);
    for _ in 0..5 {
        limiter.check("198.51.100.7", 5, MINUTE);
    }
    clock.advance(Duration::from_secs(5));

    assert_eq!(
        limiter.check("198.51.100.7", 5, MINUTE),
        Some(Duration::from_secs(7))
    );
}

#[test]
fn after_a_burst_one_event_is_allowed_each_interval() {
    let clock = Arc::new(FakeClock::default());
    let limiter = limiter_on(&clock);
    for _ in 0..5 {
        limiter.check("198.51.100.7", 5, MINUTE);
    }
    assert!(limiter.check("198.51.100.7", 5, MINUTE).is_some());

    clock.advance(Duration::from_secs(12));
    assert_eq!(limiter.check("198.51.100.7", 5, MINUTE), None);
    assert_eq!(
        limiter.check("198.51.100.7", 5, MINUTE),
        Some(Duration::from_secs(12))
    );
}

#[test]
fn one_key_never_blocks_another() {
    let clock = Arc::new(FakeClock::default());
    let limiter = limiter_on(&clock);
    for _ in 0..5 {
        limiter.check("198.51.100.7", 5, MINUTE);
    }

    assert_eq!(limiter.check("203.0.113.5", 5, MINUTE), None);
    assert!(limiter.check("198.51.100.7", 5, MINUTE).is_some());
}

#[test]
fn a_key_is_counted_separately_under_each_limit() {
    let clock = Arc::new(FakeClock::default());
    let limiter = limiter_on(&clock);
    for _ in 0..5 {
        limiter.check("198.51.100.7", 5, MINUTE);
    }

    assert_eq!(limiter.check("198.51.100.7", 2, MINUTE), None);
    assert_eq!(limiter.check("198.51.100.7", 2, MINUTE), None);
    assert_eq!(
        limiter.check("198.51.100.7", 2, MINUTE),
        Some(Duration::from_secs(30))
    );
}

#[test]
fn the_default_limiter_runs_on_the_real_clock() {
    let limiter = RateLimiter::new();
    let hour = Duration::from_secs(3600);

    assert_eq!(limiter.check("198.51.100.7", 1, hour), None);
    assert!(limiter.check("198.51.100.7", 1, hour).is_some());
}

#[test]
fn a_key_leaves_memory_once_its_allowance_is_back() {
    let clock = Arc::new(FakeClock::default());
    let limiter = limiter_on(&clock);
    limiter.check("198.51.100.7", 5, MINUTE);
    assert_eq!(limiter.tracked_keys(), 1);

    clock.advance(Duration::from_secs(70));
    limiter.check("203.0.113.5", 5, MINUTE);

    assert_eq!(limiter.tracked_keys(), 1, "only the new key is left");
}

#[test]
fn pruning_waits_for_its_interval() {
    let clock = Arc::new(FakeClock::default());
    let limiter = limiter_on(&clock);
    limiter.check("198.51.100.7", 5, MINUTE);

    clock.advance(Duration::from_secs(59));
    limiter.check("203.0.113.5", 5, MINUTE);
    assert_eq!(
        limiter.tracked_keys(),
        2,
        "nothing is pruned before a minute"
    );

    clock.advance(Duration::from_secs(2));
    limiter.check("192.0.2.1", 5, MINUTE);
    assert_eq!(limiter.tracked_keys(), 2, "the idle key is pruned after it");
}

#[test]
fn a_key_still_on_allowance_survives_a_prune() {
    let clock = Arc::new(FakeClock::default());
    let limiter = limiter_on(&clock);
    limiter.check("203.0.113.5", 5, MINUTE);

    clock.advance(Duration::from_secs(50));
    for _ in 0..5 {
        limiter.check("198.51.100.7", 5, MINUTE);
    }
    clock.advance(Duration::from_secs(20));
    limiter.check("192.0.2.1", 5, MINUTE);

    // One interval of the window has passed since the burst, so one is allowed.
    assert_eq!(limiter.check("198.51.100.7", 5, MINUTE), None);
    // The next opens with the following interval, 4 s away. Had the prune
    // dropped the key, its whole burst would be back and this would pass.
    assert_eq!(
        limiter.check("198.51.100.7", 5, MINUTE),
        Some(Duration::from_secs(4))
    );
}

// ---- The cookie ----

const TOKEN: [u8; 32] = [
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26,
    27, 28, 29, 30, 31, 32,
];

fn cookie_header(pairs: &[&str]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for value in pairs {
        headers.append(
            axum::http::header::COOKIE,
            HeaderValue::from_str(value).expect("a valid header value"),
        );
    }
    headers
}

#[test]
fn the_session_cookie_carries_its_attributes() {
    assert_eq!(
        cookie(&token_of(&TOKEN), MONTH, false),
        "leadbuzz_session=AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA; Path=/; HttpOnly; SameSite=Lax; Max-Age=2592000"
    );
    assert_eq!(
        cookie(&token_of(&TOKEN), MONTH, true),
        "leadbuzz_session=AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA; Path=/; HttpOnly; SameSite=Lax; Max-Age=2592000; Secure"
    );
}

#[test]
fn the_cookie_that_ends_a_session_is_already_expired() {
    let expected = "leadbuzz_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0";

    assert_eq!(cleared_cookie(false), expected);
    assert_eq!(cleared_cookie(true), format!("{expected}; Secure"));
}

#[test]
fn the_token_is_read_from_among_the_cookies() {
    let headers = cookie_header(&[
        "theme=dark",
        &format!(
            "leadbuzz_session={token}; theme=light",
            token = token_of(&TOKEN)
        ),
    ]);

    assert_eq!(token_from(&headers), Some(TOKEN.to_vec()));
}

#[test]
fn without_a_well_formed_session_cookie_there_is_no_token() {
    let without = [
        cookie_header(&[]),
        cookie_header(&["theme=dark"]),
        cookie_header(&["leadbuzz_session="]),
        cookie_header(&["leadbuzz_session=not base64!"]),
        cookie_header(&[&format!(
            "other=leadbuzz_session={token}",
            token = token_of(&TOKEN)
        )]),
    ];

    for headers in without {
        assert_eq!(token_from(&headers), None, "{headers:?}");
    }
}

fn token_of(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn token_bytes(token: &str) -> Vec<u8> {
    URL_SAFE_NO_PAD.decode(token).expect("a token is base64url")
}

// ---- Sellers and sessions, on a scratch database ----

async fn seller_in(pool: &PgPool, email: &str) -> Seller {
    let mut conn = pool.acquire().await.expect("a connection");
    seller::create(&mut conn, email, "Ada Lovelace", None)
        .await
        .expect("a seller is created")
}

/// Starts a session the way sign-in does, and returns its token and its row.
async fn started(pool: &PgPool, seller_id: Uuid) -> (String, Session) {
    let mut conn = pool.acquire().await.expect("a connection");
    let token = session::start(&mut conn, seller_id, Duration::from_hours(1))
        .await
        .expect("a session starts");
    let found = session::find(pool, &Sha256::digest(token_bytes(&token)))
        .await
        .expect("the row is read")
        .expect("the session was started");
    (token, found)
}

#[sqlx::test]
async fn a_seller_is_created_as_given_and_read_back_by_id(pool: PgPool) {
    let mut conn = pool.acquire().await.expect("a connection");
    let created = seller::create(&mut conn, "ada@example.com", "Ada Lovelace", None)
        .await
        .expect("a seller is created");

    assert_eq!(created.email, "ada@example.com");
    assert_eq!(created.name, "Ada Lovelace");
    assert_eq!(created.google_sub, None);
    assert_eq!(created.id.get_version_num(), 7, "ids are UUIDv7");
    assert!(created.updated_at >= created.created_at);
    assert_eq!(
        seller::get_seller(&pool, created.id)
            .await
            .expect("the seller is read"),
        created
    );
}

#[sqlx::test]
async fn a_seller_that_does_not_exist_is_not_found(pool: PgPool) {
    let read = seller::get_seller(&pool, Uuid::now_v7()).await;

    assert!(matches!(read, Err(AppError::NotFound)), "{read:?}");
}

#[sqlx::test]
async fn a_session_is_found_by_the_hash_of_its_token_and_lives_for_its_ttl(pool: PgPool) {
    let seller = seller_in(&pool, "ada@example.com").await;
    let mut conn = pool.acquire().await.expect("a connection");
    let before = Utc::now();
    let token = session::start(&mut conn, seller.id, Duration::from_hours(2))
        .await
        .expect("a session starts");

    let bytes = token_bytes(&token);
    assert_eq!(bytes.len(), 32, "the token is 32 random bytes");
    let found = session::find(&pool, &Sha256::digest(&bytes))
        .await
        .expect("the row is read")
        .expect("the session is found");
    assert_eq!(found.seller_id, seller.id);

    let (token_hash, expires_at): (Vec<u8>, DateTime<Utc>) =
        sqlx::query_as("SELECT token_hash, expires_at FROM sessions")
            .fetch_one(&pool)
            .await
            .expect("the row");
    assert_eq!(token_hash, Sha256::digest(&bytes).to_vec());
    let ttl = expires_at - before;
    assert!(ttl >= chrono::TimeDelta::hours(2));
    assert!(ttl < chrono::TimeDelta::seconds(2 * 3600 + 60));
}

#[sqlx::test]
async fn an_expired_session_is_not_found(pool: PgPool) {
    let seller = seller_in(&pool, "ada@example.com").await;
    let hash = Sha256::digest(b"an old token");
    sqlx::query(
        "INSERT INTO sessions (id, seller_id, token_hash, expires_at)
         VALUES ($1, $2, $3, now() - interval '1 second')",
    )
    .bind(Uuid::now_v7())
    .bind(seller.id)
    .bind(hash.as_slice())
    .execute(&pool)
    .await
    .expect("an expired session is inserted");

    assert_eq!(
        session::find(&pool, &hash).await.expect("the row is read"),
        None
    );
}

#[sqlx::test]
async fn a_token_nobody_was_given_is_not_found(pool: PgPool) {
    assert_eq!(
        session::find(&pool, &Sha256::digest(b"nobody"))
            .await
            .expect("the row is read"),
        None
    );
}

#[sqlx::test]
async fn ending_a_session_deletes_its_row(pool: PgPool) {
    let seller = seller_in(&pool, "ada@example.com").await;
    let (token, session) = started(&pool, seller.id).await;
    let hash = Sha256::digest(token_bytes(&token));

    session::end(&pool, session.id)
        .await
        .expect("the session ends");

    assert_eq!(
        session::find(&pool, &hash).await.expect("the row is read"),
        None
    );
}

#[sqlx::test]
async fn deleting_a_seller_removes_its_sessions(pool: PgPool) {
    let seller = seller_in(&pool, "ada@example.com").await;
    started(&pool, seller.id).await;

    sqlx::query("DELETE FROM sellers WHERE id = $1")
        .bind(seller.id)
        .execute(&pool)
        .await
        .expect("the seller is deleted");

    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions")
        .fetch_one(&pool)
        .await
        .expect("the sessions are counted");
    assert_eq!(left, 0);
}

#[sqlx::test]
async fn last_seen_at_moves_at_most_once_an_hour(pool: PgPool) {
    let seller = seller_in(&pool, "ada@example.com").await;
    let (_, session) = started(&pool, seller.id).await;
    let read_last_seen = || async {
        sqlx::query_scalar::<_, DateTime<Utc>>("SELECT last_seen_at FROM sessions")
            .fetch_one(&pool)
            .await
            .expect("last_seen_at")
    };

    session::touch(&pool, session.id).await.expect("a touch");
    let first = read_last_seen().await;

    // Half an hour later the row is still fresh, so the touch leaves it.
    sqlx::query("UPDATE sessions SET last_seen_at = last_seen_at - interval '30 minutes'")
        .execute(&pool)
        .await
        .expect("the clock moves on");
    session::touch(&pool, session.id).await.expect("a touch");
    assert_eq!(
        read_last_seen().await,
        first - chrono::Duration::minutes(30)
    );

    // Past the hour, the touch moves it to now.
    sqlx::query("UPDATE sessions SET last_seen_at = last_seen_at - interval '2 hours'")
        .execute(&pool)
        .await
        .expect("the clock moves on");
    let before = Utc::now();
    session::touch(&pool, session.id).await.expect("a touch");
    let moved = read_last_seen().await;
    assert!(moved >= before && moved <= Utc::now(), "{moved}");
}

// ---- The TypeScript binding ----

struct TempDir(std::path::PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A type the module exports for the client: its file, and how it is written.
type Exported = (&'static str, fn(&Config) -> Result<(), ts_rs::ExportError>);

fn exported_types() -> Vec<Exported> {
    vec![
        ("Seller", Seller::export),
        ("MagicLinkRequest", MagicLinkRequest::export),
        ("LinkRequested", LinkRequested::export),
        ("VerifyLink", VerifyLink::export),
        ("LinkUsed", LinkUsed::export),
        ("AuthConfig", AuthConfig::export),
        ("NameChange", NameChange::export),
    ]
}

#[test]
fn typescript_bindings_match_the_rust_types() -> Result<(), Box<dyn std::error::Error>> {
    let tmp =
        TempDir(std::env::temp_dir().join(format!("leadbuzz-ts-identity-{}", Uuid::now_v7())));
    std::fs::create_dir_all(&tmp.0)?;
    let config = Config::new().with_out_dir(&tmp.0);

    for (name, export) in exported_types() {
        export(&config)?;

        let committed_path = types_export_dir().join(format!("{name}.ts"));
        let committed = std::fs::read_to_string(&committed_path).unwrap_or_else(|err| {
            panic!(
                "missing generated binding {}; run `just types` ({err})",
                committed_path.display()
            )
        });
        let generated = std::fs::read_to_string(tmp.0.join(format!("{name}.ts")))?;

        assert_eq!(
            committed,
            generated,
            "{} is out of date with {name} under server/src/identity; run `just types`",
            committed_path.display()
        );
    }
    Ok(())
}

#[test]
#[ignore = "run via `just types`"]
fn export_typescript_bindings() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = types_export_dir();
    std::fs::create_dir_all(&out_dir)?;
    let config = Config::new().with_out_dir(&out_dir);

    for (_, export) in exported_types() {
        export(&config)?;
    }
    Ok(())
}

// ---- Sign-in links ----

const LINK: &str = "https://leadbuzz.example/sign-in?token=tok";

#[test]
fn an_email_is_trimmed_and_lowercased() {
    let email = normalize_email("  Ada@Example.COM\n").expect("a plausible address");

    assert_eq!(email, "ada@example.com");
}

#[test]
fn an_implausible_email_is_refused() {
    for value in [
        "",
        "   ",
        "ada",
        "ada@",
        "@example.com",
        "ada@@example.com",
        "ada @example.com",
        "ada@localhost",
        "ada@example..com",
    ] {
        let err = normalize_email(value).expect_err("must be refused");

        assert!(matches!(err, AppError::Validation(_)), "{value:?}: {err:?}");
    }
}

#[test]
fn only_a_safe_path_is_kept_as_next() {
    let longest = format!("/{}", "a".repeat(199));

    assert_eq!(
        safe_next(Some("/leads?status=new")),
        Some("/leads?status=new")
    );
    assert_eq!(safe_next(Some("/")), Some("/"));
    assert_eq!(safe_next(Some(&longest)), Some(longest.as_str()));

    // A second slash, in either direction a browser reads it, leaves the origin.
    let too_long = format!("/{}", "a".repeat(200));
    for value in [
        None,
        Some(""),
        Some("leads"),
        Some("https://evil.example/"),
        Some("//evil.example/"),
        Some("/\\evil.example/"),
        Some(too_long.as_str()),
    ] {
        assert_eq!(safe_next(value), None, "{value:?}");
    }
}

#[test]
fn the_link_carries_the_token_and_a_kept_next() {
    assert_eq!(
        link("https://leadbuzz.example", "tok", None),
        "https://leadbuzz.example/sign-in?token=tok"
    );
    // The next path is encoded, so its own `?` and `&` stay inside the value.
    assert_eq!(
        link("https://leadbuzz.example", "tok", Some("/leads?x=1&y=2")),
        "https://leadbuzz.example/sign-in?token=tok&next=%2Fleads%3Fx%3D1%26y%3D2"
    );
}

#[test]
fn the_mail_says_how_long_the_link_lives_and_that_it_works_once() {
    let mail = link_mail("ada@example.com", LINK, Duration::from_mins(10));

    assert_eq!(mail.to, "ada@example.com");
    assert!(mail.text.contains(LINK), "{}", mail.text);
    assert!(
        mail.text.contains("expires in 10 minutes and works once"),
        "{}",
        mail.text
    );

    let mail = link_mail("ada@example.com", LINK, Duration::from_mins(1));

    assert!(
        mail.text.contains("expires in 1 minute and works once"),
        "{}",
        mail.text
    );
}

#[test]
fn the_mail_is_html_too_with_the_link_escaped() {
    let next = link("https://leadbuzz.example", "tok", Some("/leads?x=1&y=2"));
    let mail = link_mail("ada@example.com", &next, Duration::from_mins(10));
    // The one `&` of the link is an entity in HTML; the rest is as it is.
    let shown = "https://leadbuzz.example/sign-in?token=tok&amp;next=%2Fleads%3Fx%3D1%26y%3D2";

    assert!(
        mail.html
            .contains(&format!("<a href=\"{shown}\">{shown}</a>")),
        "{}",
        mail.html
    );
    assert!(
        mail.html.contains("expires in 10 minutes and works once"),
        "{}",
        mail.html
    );
}

#[tokio::test]
async fn the_log_mailer_sends_in_development_only() {
    let mail = link_mail("ada@example.com", LINK, Duration::from_mins(10));

    LogMailer::new(Env::Development)
        .send(&mail)
        .await
        .expect("development writes the mail to the log");
    assert!(
        LogMailer::new(Env::Production).send(&mail).await.is_err(),
        "a link never reaches a production log"
    );
}

const KEY: &str = "re_test_key";
const FROM: &str = "leadbuzz <noreply@example.com>";

/// One request, as the mock Resend saw it.
#[derive(Debug, Clone)]
struct Seen {
    method: Method,
    path: String,
    authorization: Option<String>,
    content_type: Option<String>,
    body: Value,
}

/// What the mock Resend answers, and the request it has seen.
#[derive(Clone)]
struct Answer {
    status: StatusCode,
    body: &'static str,
    seen: Arc<Mutex<Option<Seen>>>,
}

async fn answer(State(state): State<Answer>, request: AxumRequest) -> Response {
    let (parts, body) = request.into_parts();
    let bytes = to_bytes(body, usize::MAX).await.expect("the request body");
    let header = |name: &str| {
        parts
            .headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };

    *state.seen.lock().expect("not poisoned") = Some(Seen {
        method: parts.method,
        path: parts.uri.path().to_owned(),
        authorization: header("authorization"),
        content_type: header("content-type"),
        body: serde_json::from_slice(&bytes).expect("a JSON body"),
    });

    (
        state.status,
        [(header::CONTENT_TYPE, "application/json")],
        state.body,
    )
        .into_response()
}

/// Resend standing on the loopback interface: it answers every request the
/// same way, and keeps the last one it was sent.
struct MockResend {
    endpoint: String,
    seen: Arc<Mutex<Option<Seen>>>,
}

impl MockResend {
    async fn start(status: StatusCode, body: &'static str) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("a port");
        let endpoint = format!("http://{}", listener.local_addr().expect("the address"));
        let seen = Arc::new(Mutex::new(None));
        let app = Router::new()
            .route("/emails", post(answer))
            .with_state(Answer {
                status,
                body,
                seen: Arc::clone(&seen),
            });
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        Self { endpoint, seen }
    }

    /// A mailer that sends to this mock, as the binary sends to Resend.
    fn mailer(&self) -> ResendMailer {
        ResendMailer::new(KEY.into(), FROM.to_owned(), self.endpoint.clone())
    }

    /// The request the mock was sent.
    fn seen(&self) -> Seen {
        self.seen
            .lock()
            .expect("not poisoned")
            .clone()
            .expect("a request was sent")
    }
}

fn a_mail() -> crate::identity::mailer::Mail {
    link_mail("ada@example.com", LINK, Duration::from_mins(10))
}

fn app_config(env: Env, key: Option<&str>, from: Option<&str>) -> crate::config::Config {
    crate::config::Config::from_lookup(|name| match name {
        "LEADBUZZ_DATABASE_URL" => Some("postgres:///leadbuzz_test".to_owned()),
        "LEADBUZZ_PUBLIC_ORIGIN" => Some("https://leadbuzz.example".to_owned()),
        "LEADBUZZ_ENV" => Some(env.as_str().to_owned()),
        "LEADBUZZ_RESEND_API_KEY" => key.map(str::to_owned),
        "LEADBUZZ_EMAIL_FROM" => from.map(str::to_owned),
        // Production does not start without it either. It is a public string,
        // and nothing is asked of Google here.
        "LEADBUZZ_GOOGLE_CLIENT_ID" => (env == Env::Production)
            .then(|| "123456789012-abc.apps.googleusercontent.com".to_owned()),
        _ => None,
    })
    .expect("a config that loads")
}

#[tokio::test]
async fn the_resend_mailer_posts_the_mail_with_the_key_as_a_bearer() {
    let mock = MockResend::start(StatusCode::OK, r#"{"id":"mail-42"}"#).await;
    let mail = a_mail();

    mock.mailer()
        .send(&mail)
        .await
        .expect("a 200 is a mail Resend took");

    let seen = mock.seen();
    assert_eq!(seen.method, Method::POST);
    assert_eq!(seen.path, "/emails");
    assert_eq!(seen.authorization.as_deref(), Some("Bearer re_test_key"));
    assert_eq!(seen.content_type.as_deref(), Some("application/json"));
    // Exactly these five fields, and nothing else.
    assert_eq!(
        seen.body,
        json!({
            "from": FROM,
            "to": "ada@example.com",
            "subject": mail.subject,
            "text": mail.text,
            "html": mail.html,
        })
    );
}

#[tokio::test]
async fn an_answer_that_is_not_2xx_fails_the_mail_and_names_the_status() {
    let mail = a_mail();

    for status in [
        StatusCode::MOVED_PERMANENTLY,
        StatusCode::UNAUTHORIZED,
        StatusCode::TOO_MANY_REQUESTS,
        StatusCode::INTERNAL_SERVER_ERROR,
        StatusCode::SERVICE_UNAVAILABLE,
    ] {
        let mock = MockResend::start(status, r#"{"message":"no"}"#).await;

        let refused = mock
            .mailer()
            .send(&mail)
            .await
            .expect_err("an answer that is not 2xx is no sent mail");

        assert!(
            refused.to_string().contains(&status.as_u16().to_string()),
            "{status}: {refused}"
        );
    }
}

#[tokio::test]
async fn the_key_appears_in_no_error_message() {
    let mail = a_mail();

    // The worst case: an answer that quotes the key back.
    let mock = MockResend::start(
        StatusCode::UNAUTHORIZED,
        r#"{"message":"the key re_test_key is not valid"}"#,
    )
    .await;
    let refused = mock
        .mailer()
        .send(&mail)
        .await
        .expect_err("a 401 is no sent mail");
    assert!(!refused.to_string().contains(KEY), "{refused}");

    // Nobody listening.
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("a port");
    let closed = format!("http://{}", listener.local_addr().expect("the address"));
    drop(listener);
    let refused = ResendMailer::new(KEY.into(), FROM.to_owned(), closed)
        .send(&mail)
        .await
        .expect_err("nobody is listening");
    assert!(!refused.to_string().contains(KEY), "{refused}");

    // Nor where a debugger or a failed assertion would print it.
    assert!(!format!("{:?}", mock.mailer()).contains(KEY));
}

#[test]
fn a_key_selects_resend_and_no_key_selects_the_log_mailer() {
    let chosen = |env, key, from| {
        let services = Services::new(&app_config(env, key, from));
        format!("{:?}", services.mailer)
    };

    let resend = chosen(Env::Production, Some(KEY), Some(FROM));
    assert!(resend.starts_with("ResendMailer"), "{resend}");
    assert!(!resend.contains(KEY), "{resend}");

    // Outside production the mail keys are optional, and Resend needs both:
    // with either one missing, the log mailer stands in.
    for (key, from) in [(None, None), (Some(KEY), None), (None, Some(FROM))] {
        let log = chosen(Env::Development, key, from);
        assert!(
            log.starts_with("LogMailer"),
            "with key {key:?} and from {from:?}: {log}"
        );
    }
}

#[sqlx::test]
async fn a_link_token_is_stored_as_its_hash(pool: PgPool) {
    let mut conn = pool.acquire().await.expect("a connection");
    let before = Utc::now();

    let token = magic_link::issue(&mut conn, "ada@example.com", Some("/leads"), MINUTE)
        .await
        .expect("a token");

    let row = sqlx::query_as::<_, (Vec<u8>, String, Option<String>, DateTime<Utc>)>(
        "SELECT token_hash, email, next, expires_at FROM sign_in_tokens",
    )
    .fetch_one(&pool)
    .await
    .expect("the row");
    let bytes = URL_SAFE_NO_PAD
        .decode(&token)
        .expect("the token is base64url");

    assert_eq!(bytes.len(), 32);
    assert_eq!(row.0, Sha256::digest(&bytes[..]).to_vec());
    assert_eq!(row.1, "ada@example.com");
    assert_eq!(row.2.as_deref(), Some("/leads"));
    let ttl = row.3 - before;
    assert!(
        TimeDelta::minutes(1) <= ttl && ttl <= TimeDelta::minutes(1) + TimeDelta::seconds(5),
        "{ttl}"
    );
}

#[sqlx::test]
async fn expired_link_tokens_go_when_the_table_is_written(pool: PgPool) {
    sqlx::query(
        "INSERT INTO sign_in_tokens (id, email, token_hash, expires_at)
         VALUES ($1, 'old@example.com', $2, now() - interval '1 second')",
    )
    .bind(Uuid::now_v7())
    .bind([0u8; 32].as_slice())
    .execute(&pool)
    .await
    .expect("an expired row");

    let mut conn = pool.acquire().await.expect("a connection");
    magic_link::issue(&mut conn, "ada@example.com", None, MINUTE)
        .await
        .expect("a token");

    let expired: i64 =
        sqlx::query_scalar("SELECT count(*) FROM sign_in_tokens WHERE expires_at < now()")
            .fetch_one(&pool)
            .await
            .expect("counted");
    assert_eq!(expired, 0, "the expired row is still there");
    let live: i64 = sqlx::query_scalar("SELECT count(*) FROM sign_in_tokens")
        .fetch_one(&pool)
        .await
        .expect("counted");
    assert_eq!(live, 1, "only the fresh token is left");
}

// ---- Google sign-in ----

#[test]
fn the_jwt_library_has_exactly_one_crypto_backend() {
    // The crate takes the backend from its compiled features and panics on
    // use unless there is exactly one. A build that breaks that fails here,
    // not on the first seller.
    assert!(jsonwebtoken::crypto::CryptoProvider::try_get_default().is_some());
}

#[test]
fn google_is_authoritative_for_gmail_and_hosted_domains_only() {
    assert!(authoritative("someone@gmail.com", None), "a Gmail address");
    assert!(authoritative("someone@gmail.com", Some("gmail.com")));
    assert!(
        authoritative("someone@example.com", Some("example.com")),
        "a Workspace account"
    );
    assert!(
        !authoritative("someone@example.com", None),
        "Google's own warning: a Google account can claim any other address"
    );
    assert!(
        !authoritative("someone@example.com", Some("")),
        "an empty hosted domain says nothing"
    );
    assert!(!authoritative("someone@googlemail.com", None));
    assert!(!authoritative("someone@gmail.com.evil.example", None));
}

#[test]
fn the_key_set_is_kept_for_as_long_as_cache_control_says() {
    assert_eq!(
        max_age(Some("public, max-age=20608, must-revalidate, no-transform")),
        Duration::from_secs(20608)
    );
    assert_eq!(max_age(Some("MAX-AGE=5")), Duration::from_secs(5));
    assert_eq!(max_age(Some("max-age=0")), Duration::ZERO);
    assert_eq!(max_age(Some("no-store")), Duration::ZERO);
    assert_eq!(max_age(Some("no-cache")), Duration::ZERO);
    // Nothing usable said: an hour, short enough for Google's rotations to
    // arrive, long enough to spare Google a fetch per sign-in.
    assert_eq!(max_age(None), HOUR);
    assert_eq!(max_age(Some("max-age=soon")), HOUR);
}

#[test]
fn a_cached_key_set_is_reused_while_fresh_and_it_holds_the_key() {
    let now = Instant::now();
    let two_hours_old = cached(key_set(&["key-1"]), 4 * HOUR, 2 * HOUR, now);

    assert!(
        reusable(&two_hours_old, Some("key-1"), now),
        "fresh, and the key is in it"
    );
    assert!(
        reusable(&two_hours_old, None, now),
        "a credential that names no key tries the set"
    );
    assert!(
        !reusable(&two_hours_old, Some("key-2"), now),
        "a key Google has not shown us yet: fetch again"
    );
    assert!(
        !reusable(
            &cached(key_set(&["key-1"]), Duration::ZERO, 2 * HOUR, now),
            Some("key-1"),
            now
        ),
        "no longer fresh"
    );
}

#[test]
fn a_key_set_fetched_a_moment_ago_is_not_fetched_again_at_once() {
    let now = Instant::now();

    // A request naming an unknown key must not make every request a fetch.
    assert!(
        reusable(
            &cached(key_set(&["key-1"]), HOUR, Duration::ZERO, now),
            Some("key-2"),
            now
        ),
        "within the floor, even for a key the set lacks"
    );
    assert!(
        reusable(
            &cached(key_set(&["key-1"]), Duration::ZERO, Duration::ZERO, now),
            None,
            now
        ),
        "within the floor, even for a set that is no longer fresh"
    );
    assert!(
        !reusable(
            &cached(key_set(&["key-1"]), Duration::ZERO, 2 * MIN_REFETCH, now),
            None,
            now
        ),
        "the floor has passed, and the set is not fresh"
    );
}

/// What the mock Google answers, and how many times it has answered.
#[derive(Clone)]
struct Certs {
    status: StatusCode,
    body: Value,
    cache_control: &'static str,
    fetches: Arc<Mutex<usize>>,
}

async fn certs(State(state): State<Certs>) -> Response {
    *state.fetches.lock().expect("not poisoned") += 1;
    (
        [(header::CACHE_CONTROL, state.cache_control)],
        (state.status, Json(state.body)),
    )
        .into_response()
}

/// Google's keys endpoint standing on the loopback interface: it answers
/// every request the same way, and counts them.
struct MockGoogle {
    endpoint: String,
    fetches: Arc<Mutex<usize>>,
}

impl MockGoogle {
    async fn start(status: StatusCode, body: &str, cache_control: &'static str) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("a port");
        let endpoint = format!(
            "http://{}/certs",
            listener.local_addr().expect("the address")
        );
        let fetches = Arc::new(Mutex::new(0));
        let app = Router::new().route("/certs", get(certs)).with_state(Certs {
            status,
            body: serde_json::from_str(body).expect("json"),
            cache_control,
            fetches: Arc::clone(&fetches),
        });
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        Self { endpoint, fetches }
    }

    fn fetches(&self) -> usize {
        *self.fetches.lock().expect("not poisoned")
    }
}

/// Google's published set as the mock serves it: two keys, by id as far as
/// the cache is concerned.
const GOOGLE_KEYS_JSON: &str = r#"{"keys":[
    {"kty":"RSA","alg":"RS256","kid":"key-1","n":"AAAA","e":"AQAB"},
    {"kty":"RSA","alg":"RS256","kid":"key-2","n":"AAAA","e":"AQAB"}
]}"#;

#[tokio::test]
async fn the_keys_are_fetched_once_and_kept_while_cache_control_says() {
    let mock = MockGoogle::start(StatusCode::OK, GOOGLE_KEYS_JSON, "public, max-age=20608").await;
    let keys = GoogleKeys::new(mock.endpoint.clone());

    let first = keys.keys(Some("key-1")).await.expect("google answers");
    let second = keys.keys(Some("key-1")).await.expect("google answers");

    assert_eq!(first.keys.len(), 2, "both published keys");
    assert!(Arc::ptr_eq(&first, &second), "the same set, not a copy");
    assert_eq!(mock.fetches(), 1);
}

#[tokio::test]
async fn a_request_naming_an_unknown_key_does_not_fetch_again_at_once() {
    // `max-age=0` leaves the set never fresh, so only the floor between two
    // fetches can keep the second request from fetching.
    let mock = MockGoogle::start(StatusCode::OK, GOOGLE_KEYS_JSON, "max-age=0").await;
    let keys = GoogleKeys::new(mock.endpoint.clone());

    keys.keys(Some("key-1")).await.expect("google answers");
    let again = keys
        .keys(Some("key-nobody-published"))
        .await
        .expect("google answers");

    assert_eq!(again.keys.len(), 2);
    assert_eq!(mock.fetches(), 1, "not one fetch per request");
}

#[tokio::test]
async fn requests_arriving_together_share_one_fetch() {
    let mock = MockGoogle::start(StatusCode::OK, GOOGLE_KEYS_JSON, "max-age=3600").await;
    let keys = Arc::new(GoogleKeys::new(mock.endpoint.clone()));
    let arrivals = (0..8).map(|_| {
        let keys = Arc::clone(&keys);
        tokio::spawn(async move { keys.keys(None).await.expect("google answers") })
    });

    for arrival in arrivals {
        arrival.await.expect("the request finishes");
    }
    assert_eq!(mock.fetches(), 1, "one fetch for the eight");
}

#[tokio::test]
async fn an_answer_that_is_no_key_set_is_an_error() {
    for (status, body) in [
        (StatusCode::INTERNAL_SERVER_ERROR, GOOGLE_KEYS_JSON),
        (StatusCode::OK, r#"{"message":"nothing here"}"#),
        (StatusCode::OK, r#"{"keys":[]}"#),
    ] {
        let mock = MockGoogle::start(status, body, "max-age=3600").await;
        let keys = GoogleKeys::new(mock.endpoint.clone());

        let err = keys
            .keys(None)
            .await
            .expect_err("no key set in that answer");

        assert!(!err.0.is_empty(), "the cause is kept for the log");
    }
}

#[tokio::test]
async fn a_key_source_nobody_answers_is_an_error() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("a port");
    let endpoint = format!(
        "http://{}/certs",
        listener.local_addr().expect("the address")
    );
    drop(listener);
    let keys = GoogleKeys::new(endpoint);

    let err = keys.keys(None).await.expect_err("nothing listens there");

    assert!(!err.0.is_empty(), "the cause is kept for the log");
}

/// A key set with the given key ids, as a cache holds it.
fn key_set(kids: &[&str]) -> Arc<JwkSet> {
    Arc::new(JwkSet {
        keys: kids
            .iter()
            .map(|kid| {
                serde_json::from_value(json!({
                    "kty": "RSA", "alg": "RS256", "kid": kid, "n": "", "e": "",
                }))
                .expect("a JWK")
            })
            .collect(),
    })
}

/// A cached set fetched `fetched_ago`, fresh for `fresh_for` from `now`.
fn cached(keys: Arc<JwkSet>, fresh_for: Duration, fetched_ago: Duration, now: Instant) -> Cached {
    Cached {
        keys,
        fresh_until: now + fresh_for,
        fetched_at: now - fetched_ago,
    }
}

const HOUR: Duration = Duration::from_secs(3600);
