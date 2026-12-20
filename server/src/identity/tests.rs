//! The module's tests: its pure pieces (the client address, the limiter, the
//! cookie), and its tables on a scratch database (sellers and sessions).

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use axum::Extension;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::connect_info::ConnectInfo;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Request, StatusCode};
use axum::routing::get;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tower::ServiceExt;
use ts_rs::{Config, TS};
use uuid::Uuid;

use super::client_ip::{ClientIp, client_ip};
use super::rate_limit::{FakeClock, RateLimiter};
use super::seller::{self, Seller};
use super::session::{self, Session, cleared_cookie, cookie, token_from};
use crate::AppError;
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

#[test]
fn seller_typescript_binding_matches_rust_type() -> Result<(), Box<dyn std::error::Error>> {
    let tmp =
        TempDir(std::env::temp_dir().join(format!("leadbuzz-ts-identity-{}", Uuid::now_v7())));
    std::fs::create_dir_all(&tmp.0)?;

    Seller::export(&Config::new().with_out_dir(&tmp.0))?;

    let committed_path = types_export_dir().join("Seller.ts");
    let committed = std::fs::read_to_string(&committed_path).unwrap_or_else(|err| {
        panic!(
            "missing generated binding {}; run `just types` ({err})",
            committed_path.display()
        )
    });
    let generated = std::fs::read_to_string(tmp.0.join("Seller.ts"))?;

    assert_eq!(
        committed,
        generated,
        "{} is out of date with Seller in server/src/identity/seller.rs; run `just types`",
        committed_path.display()
    );
    Ok(())
}

#[test]
#[ignore = "run via `just types`"]
fn export_typescript_bindings() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = types_export_dir();
    std::fs::create_dir_all(&out_dir)?;
    Seller::export(&Config::new().with_out_dir(&out_dir))?;
    Ok(())
}
