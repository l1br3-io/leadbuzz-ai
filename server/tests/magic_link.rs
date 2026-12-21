//! API tests of the sign-in link: asking for one, and using it.

use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::connect_info::ConnectInfo;
use axum::http::{Request, StatusCode, header};
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use leadbuzz::AppState;
use leadbuzz::config::Config;
use leadbuzz::identity;
use leadbuzz::identity::mailer::{Mail, MailError, Mailer};
use leadbuzz::identity::rate_limit::{FakeClock, RateLimiter};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

const OWN_ORIGIN: &str = "http://127.0.0.1:5173";

/// The address every request comes from, as the proxy on loopback reports it.
const CLIENT: &str = "203.0.113.7";

const MINUTE: Duration = Duration::from_secs(60);

/// A mailer that keeps every mail it is given, or refuses them all.
#[derive(Clone, Debug, Default)]
struct FakeMailer {
    sent: Arc<Mutex<Vec<Mail>>>,
    refuses: bool,
}

impl FakeMailer {
    fn new(refuses: bool) -> Self {
        Self {
            sent: Arc::default(),
            refuses,
        }
    }

    fn mails(&self) -> Vec<Mail> {
        self.sent.lock().expect("not poisoned").clone()
    }
}

impl Mailer for FakeMailer {
    fn send<'a>(
        &'a self,
        mail: &'a Mail,
    ) -> Pin<Box<dyn Future<Output = Result<(), MailError>> + Send + 'a>> {
        Box::pin(async move {
            if self.refuses {
                return Err(MailError("the fake refuses every mail".to_owned()));
            }
            self.sent.lock().expect("not poisoned").push(mail.clone());
            Ok(())
        })
    }
}

fn state(pool: &PgPool, env: &str) -> AppState {
    AppState {
        config: Config::from_lookup(|key| match key {
            "LEADBUZZ_DATABASE_URL" => Some("postgres:///leadbuzz_test".to_owned()),
            "LEADBUZZ_PUBLIC_ORIGIN" => Some(OWN_ORIGIN.to_owned()),
            "LEADBUZZ_ENV" => Some(env.to_owned()),
            _ => None,
        })
        .expect("test config loads"),
        db: pool.clone(),
    }
}

/// The real `/api` router, with a fake mailer and a clock the test moves.
fn app(pool: &PgPool, mailer: Arc<FakeMailer>) -> (Router, Arc<FakeClock>) {
    let clock = Arc::new(FakeClock::default());
    let state = state(pool, "development");
    let services = identity::Services {
        limiter: Arc::new(RateLimiter::with_clock(clock.clone())),
        mailer,
        ..identity::Services::new(&state.config)
    };
    let api = leadbuzz::api_router(&state, Router::new().merge(identity::routes(services)));

    (Router::new().nest("/api", api).with_state(state), clock)
}

/// A link request for `email`, as the client address `client` sends it.
fn ask_from(client: &str, email: &str, next: Option<&str>) -> Request<Body> {
    let body = match next {
        Some(next) => json!({ "email": email, "next": next }),
        None => json!({ "email": email }),
    };
    Request::builder()
        .method("POST")
        .uri("/api/auth/magic-link")
        .header(header::ORIGIN, OWN_ORIGIN)
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-forwarded-for", client)
        .extension(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))))
        .body(Body::from(body.to_string()))
        .expect("build request")
}

fn ask(email: &str, next: Option<&str>) -> Request<Body> {
    ask_from(CLIENT, email, next)
}

async fn answer(app: &Router, request: Request<Body>) -> Answer {
    let response = app
        .clone()
        .oneshot(request)
        .await
        .expect("the app responds");
    let status = response.status();
    let retry_after = response
        .headers()
        .get(header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    Answer {
        status,
        retry_after,
        body: serde_json::from_slice(&body).expect("a json body"),
    }
}

#[derive(Debug)]
struct Answer {
    status: StatusCode,
    retry_after: Option<u64>,
    body: Value,
}

impl Answer {
    fn code(&self) -> &str {
        self.body["error"]["code"].as_str().expect("an error code")
    }
}

/// The link in a mail: the one line that starts with the origin.
fn link_of(mail: &Mail) -> &str {
    mail.text
        .lines()
        .find(|line| line.starts_with(OWN_ORIGIN))
        .expect("the mail carries the link")
}

/// The token of a link, as the URL carries it.
fn token_of(link: &str) -> &str {
    link.split_once("token=")
        .expect("the link carries a token")
        .1
        .split('&')
        .next()
        .expect("a token")
}

/// The token hashes stored for `email`.
async fn stored_hashes(pool: &PgPool, email: &str) -> Vec<Vec<u8>> {
    sqlx::query_scalar::<_, Vec<u8>>("SELECT token_hash FROM sign_in_tokens WHERE email = $1")
        .bind(email)
        .fetch_all(pool)
        .await
        .expect("the token rows")
}

/// A use of the link `token`, as the client address `client` sends it.
fn use_link_from(client: &str, token: &str) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri("/api/auth/magic-link/verify")
        .header(header::ORIGIN, OWN_ORIGIN)
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-forwarded-for", client)
        .extension(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))))
        .body(Body::from(json!({ "token": token }).to_string()))
        .expect("build request")
}

/// A use of the link `token`.
fn use_link(token: &str) -> Request<Body> {
    use_link_from(CLIENT, token)
}

/// Asks for a link for `email` and returns its token.
async fn link_token(app: &Router, fake: &FakeMailer, email: &str, next: Option<&str>) -> String {
    let asked = answer(app, ask(email, next)).await;

    assert_eq!(asked.status, StatusCode::ACCEPTED, "{}", asked.body);
    token_of(link_of(fake.mails().last().expect("a mail was sent"))).to_owned()
}

/// `GET /api/me` with `cookie`.
fn me(cookie: &str) -> Request<Body> {
    Request::builder()
        .uri("/api/me")
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .expect("build request")
}

/// How many rows a count answers.
async fn count(pool: &PgPool, sql: &'static str) -> i64 {
    sqlx::query_scalar::<_, i64>(sql)
        .fetch_one(pool)
        .await
        .expect("counted")
}

#[sqlx::test]
async fn an_address_gets_the_same_answer_before_and_after_it_has_an_account(pool: PgPool) {
    let fake = Arc::new(FakeMailer::new(false));
    let (app, _clock) = app(&pool, fake.clone());

    let before = answer(&app, ask(" Grace@Example.com ", None)).await;
    let mut conn = pool.acquire().await.expect("a connection");
    identity::seller::create(&mut conn, "grace@example.com", "Grace Hopper", None)
        .await
        .expect("a seller");
    let after = answer(&app, ask("grace@example.com", None)).await;

    assert_eq!(before.status, StatusCode::ACCEPTED);
    assert_eq!(after.status, StatusCode::ACCEPTED);
    assert_eq!(before.body, json!({ "email": "grace@example.com" }));
    assert_eq!(before.body, after.body);

    // One mail per request, each with a link and the expiry sentence.
    let mails = fake.mails();
    assert_eq!(mails.len(), 2);
    for mail in &mails {
        assert_eq!(mail.to, "grace@example.com");
        let link = link_of(mail);
        assert!(
            link.starts_with(&format!("{OWN_ORIGIN}/sign-in?token=")),
            "{link}"
        );
        assert_eq!(
            URL_SAFE_NO_PAD
                .decode(token_of(link))
                .expect("base64url")
                .len(),
            32
        );
        assert!(
            mail.text.contains("expires in 10 minutes and works once"),
            "{}",
            mail.text
        );
    }

    // Each row holds the hash of the token in one mail, and so no token.
    let stored = stored_hashes(&pool, "grace@example.com").await;
    assert_eq!(stored.len(), 2);
    for mail in &mails {
        let token = URL_SAFE_NO_PAD
            .decode(token_of(link_of(mail)))
            .expect("base64url");
        assert_eq!(token.len(), 32);
        assert!(
            stored.contains(&Sha256::digest(token).to_vec()),
            "no row holds this mail's token hash"
        );
    }
}

#[sqlx::test]
async fn a_safe_next_rides_in_the_link_and_the_row_and_unsafe_ones_are_dropped(pool: PgPool) {
    let fake = Arc::new(FakeMailer::new(false));
    let (app, _clock) = app(&pool, fake.clone());
    let too_long = format!("/{}", "a".repeat(200));

    let kept = answer(&app, ask("ada@example.com", Some("/leads?status=new"))).await;
    assert_eq!(kept.status, StatusCode::ACCEPTED);
    let mails = fake.mails();
    let link = link_of(&mails[0]);
    assert!(
        link.ends_with("&next=%2Fleads%3Fstatus%3Dnew"),
        "the path is encoded into the link: {link}"
    );
    let stored: Option<String> =
        sqlx::query_scalar("SELECT next FROM sign_in_tokens WHERE email = 'ada@example.com'")
            .fetch_one(&pool)
            .await
            .expect("the row");
    assert_eq!(stored.as_deref(), Some("/leads?status=new"));

    for (index, next) in [
        "https://evil.example/",
        "//evil.example/",
        too_long.as_str(),
    ]
    .into_iter()
    .enumerate()
    {
        let email = format!("drop{index}@example.com");
        let dropped = answer(&app, ask(&email, Some(next))).await;

        assert_eq!(dropped.status, StatusCode::ACCEPTED, "{next:?}");
        let mails = fake.mails();
        let link = link_of(mails.last().expect("a mail was sent"));
        assert!(!link.contains("next="), "{next:?} reached the link: {link}");
        let stored: Option<String> =
            sqlx::query_scalar("SELECT next FROM sign_in_tokens WHERE email = $1")
                .bind(&email)
                .fetch_one(&pool)
                .await
                .expect("the row");
        assert_eq!(stored, None, "{next:?} was stored");
    }
}

#[sqlx::test]
async fn an_implausible_email_answers_422_and_sends_nothing(pool: PgPool) {
    let fake = Arc::new(FakeMailer::new(false));
    let (app, _clock) = app(&pool, fake.clone());

    let refused = answer(&app, ask("not-an-address", None)).await;

    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(refused.code(), "validation_error");
    assert!(fake.mails().is_empty());
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM sign_in_tokens")
        .fetch_one(&pool)
        .await
        .expect("counted");
    assert_eq!(rows, 0);
}

#[sqlx::test]
async fn a_body_without_an_email_answers_422(pool: PgPool) {
    let (app, _clock) = app(&pool, Arc::new(FakeMailer::new(false)));

    for body in ["not json", "{}", r#"{ "email": 5 }"#] {
        let request = Request::builder()
            .method("POST")
            .uri("/api/auth/magic-link")
            .header(header::ORIGIN, OWN_ORIGIN)
            .header(header::CONTENT_TYPE, "application/json")
            .extension(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))))
            .body(Body::from(body))
            .expect("build request");

        let refused = answer(&app, request).await;

        assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(refused.code(), "validation_error", "{body}");
    }
}

#[sqlx::test]
async fn the_sixth_request_from_one_address_in_a_minute_answers_429(pool: PgPool) {
    let fake = Arc::new(FakeMailer::new(false));
    let (app, clock) = app(&pool, fake.clone());

    for request in 0..5 {
        let email = format!("link{request}@example.com");
        let accepted = answer(&app, ask(&email, None)).await;

        assert_eq!(accepted.status, StatusCode::ACCEPTED, "{email}");
    }
    let limited = answer(&app, ask("link5@example.com", None)).await;

    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.code(), "rate_limited");
    let retry_after = limited.retry_after.expect("Retry-After names the wait");
    assert!(
        (1..=60).contains(&retry_after),
        "the wait is up to a minute: {retry_after}"
    );
    assert_eq!(fake.mails().len(), 5, "a refused request sends no mail");

    // The limit is the address's: the same email from elsewhere is served.
    let other = answer(&app, ask_from("198.51.100.7", "link5@example.com", None)).await;

    assert_eq!(other.status, StatusCode::ACCEPTED);

    // Once the window has passed, the address may ask again.
    clock.advance(2 * MINUTE);
    let later = answer(&app, ask("link6@example.com", None)).await;

    assert_eq!(later.status, StatusCode::ACCEPTED);
}

#[sqlx::test]
async fn the_fourth_link_for_one_email_within_ten_minutes_answers_429(pool: PgPool) {
    let fake = Arc::new(FakeMailer::new(false));
    let (app, clock) = app(&pool, fake.clone());

    for _ in 0..3 {
        let accepted = answer(&app, ask("ada@example.com", None)).await;

        assert_eq!(accepted.status, StatusCode::ACCEPTED);
    }
    // The address's minute has passed; the email's ten have not.
    clock.advance(2 * MINUTE);
    let limited = answer(&app, ask("ada@example.com", None)).await;

    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.code(), "rate_limited");
    let retry_after = limited.retry_after.expect("Retry-After names the wait");
    assert!(
        (1..=600).contains(&retry_after),
        "the wait is up to ten minutes: {retry_after}"
    );
    assert_eq!(fake.mails().len(), 3);

    // Another email from the same address is not that limit's business.
    let other = answer(&app, ask("grace@example.com", None)).await;

    assert_eq!(other.status, StatusCode::ACCEPTED);
}

#[sqlx::test]
async fn a_mail_that_is_not_sent_answers_503_alike(pool: PgPool) {
    let mut conn = pool.acquire().await.expect("a connection");
    identity::seller::create(&mut conn, "ada@example.com", "Ada Lovelace", None)
        .await
        .expect("a seller");
    let fake = Arc::new(FakeMailer::new(true));
    let (app, _clock) = app(&pool, fake.clone());

    let known = answer(&app, ask("ada@example.com", None)).await;
    let unknown = answer(&app, ask("grace@example.com", None)).await;

    for refused in [&known, &unknown] {
        assert_eq!(refused.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(refused.code(), "unavailable");
    }
    // Apart from the request id each answer carries, the bodies are the same.
    let mut known_body = known.body;
    let mut unknown_body = unknown.body;
    for body in [&mut known_body, &mut unknown_body] {
        body["error"]
            .as_object_mut()
            .expect("an error object")
            .remove("request_id");
    }
    assert_eq!(known_body, unknown_body);
    assert!(fake.mails().is_empty());
}

#[sqlx::test]
async fn a_link_request_without_the_origin_is_refused(pool: PgPool) {
    let fake = Arc::new(FakeMailer::new(false));
    let (app, _clock) = app(&pool, fake.clone());
    let request = Request::builder()
        .method("POST")
        .uri("/api/auth/magic-link")
        .header(header::CONTENT_TYPE, "application/json")
        .extension(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))))
        .body(Body::from(r#"{ "email": "ada@example.com" }"#))
        .expect("build request");

    let refused = answer(&app, request).await;

    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert_eq!(refused.code(), "forbidden");
    assert!(fake.mails().is_empty());
}

#[sqlx::test]
async fn the_binary_s_router_asks_for_a_link_in_development(pool: PgPool) {
    // The router the binary serves, with the module's own services.
    let response: Response = leadbuzz::router(state(&pool, "development"))
        .oneshot(ask("ada@example.com", None))
        .await
        .expect("the app responds");

    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM sign_in_tokens")
        .fetch_one(&pool)
        .await
        .expect("counted");
    assert_eq!(rows, 1);
}

#[sqlx::test]
async fn a_fresh_link_signs_in_and_answers_the_seller_and_the_next(pool: PgPool) {
    let mut conn = pool.acquire().await.expect("a connection");
    let seller = identity::seller::create(&mut conn, "ada@example.com", "Ada Lovelace", None)
        .await
        .expect("a seller");
    let fake = Arc::new(FakeMailer::new(false));
    let (app, _clock) = app(&pool, fake.clone());
    let token = link_token(&app, &fake, "ada@example.com", Some("/settings")).await;

    let response = app
        .clone()
        .oneshot(use_link(&token))
        .await
        .expect("the app responds");

    assert_eq!(response.status(), StatusCode::OK);
    let cookie = response
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|value| value.to_str().ok())
        .expect("the session cookie is set")
        .to_owned();
    assert!(cookie.starts_with("leadbuzz_session="), "{cookie}");
    assert!(
        cookie.ends_with("; Path=/; HttpOnly; SameSite=Lax; Max-Age=2592000"),
        "{cookie}"
    );
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    let body: Value = serde_json::from_slice(&body).expect("a json body");
    assert_eq!(
        body,
        json!({
            "seller": {
                "id": seller.id.to_string(),
                "email": "ada@example.com",
                "name": "Ada Lovelace",
                "google_sub": null,
                "created_at": body["seller"]["created_at"],
                "updated_at": body["seller"]["updated_at"],
            },
            "next": "/settings",
        })
    );

    // The cookie is a session: the seller is signed in.
    let signed_in = answer(&app, me(cookie.split(';').next().expect("the pair"))).await;

    assert_eq!(signed_in.status, StatusCode::OK);
    assert_eq!(signed_in.body["email"], "ada@example.com");

    // A link asked for without a `next` has none to go to.
    let token = link_token(&app, &fake, "ada@example.com", None).await;
    let used = answer(&app, use_link(&token)).await;

    assert_eq!(used.status, StatusCode::OK);
    assert_eq!(used.body["next"], Value::Null);
}

#[sqlx::test]
async fn a_new_address_gets_one_account_named_after_its_local_part(pool: PgPool) {
    let fake = Arc::new(FakeMailer::new(false));
    let (app, _clock) = app(&pool, fake.clone());
    let token = link_token(&app, &fake, "Grace@Example.com", None).await;

    let used = answer(&app, use_link(&token)).await;

    assert_eq!(used.status, StatusCode::OK);
    assert_eq!(used.body["seller"]["email"], "grace@example.com");
    assert_eq!(used.body["seller"]["name"], "grace");
    let account = used.body["seller"]["id"].clone();

    // The next link for the address signs into the same account.
    let token = link_token(&app, &fake, "grace@example.com", None).await;
    let again = answer(&app, use_link(&token)).await;

    assert_eq!(again.status, StatusCode::OK);
    assert_eq!(again.body["seller"]["id"], account);
    assert_eq!(count(&pool, "SELECT count(*) FROM sellers").await, 1);
}

#[sqlx::test]
async fn a_used_an_expired_and_an_unknown_link_answer_422_with_one_message(pool: PgPool) {
    let fake = Arc::new(FakeMailer::new(false));
    let (app, _clock) = app(&pool, fake.clone());
    let token = link_token(&app, &fake, "ada@example.com", None).await;
    assert_eq!(answer(&app, use_link(&token)).await.status, StatusCode::OK);
    let used = answer(&app, use_link(&token)).await;

    // A link that ran out before it was used: a row the test ages itself.
    let expired = [3u8; 32];
    sqlx::query(
        "INSERT INTO sign_in_tokens (id, email, token_hash, expires_at)
         VALUES ($1, 'old@example.com', $2, now() - interval '1 second')",
    )
    .bind(Uuid::now_v7())
    .bind(expired.as_slice())
    .execute(&pool)
    .await
    .expect("an expired row");

    let expired = answer(&app, use_link(&URL_SAFE_NO_PAD.encode(expired))).await;
    let unknown = answer(&app, use_link(&URL_SAFE_NO_PAD.encode([9u8; 32]))).await;
    let garbage = answer(&app, use_link("not a token!")).await;

    for refused in [&used, &expired, &unknown, &garbage] {
        assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(refused.code(), "validation_error");
        assert_eq!(
            refused.body["error"]["message"], used.body["error"]["message"],
            "the answers differ"
        );
    }
    let sessions = count(&pool, "SELECT count(*) FROM sessions").await;

    assert_eq!(sessions, 1, "only the one good use started a session");
}

#[sqlx::test]
async fn the_eleventh_use_from_one_address_in_a_minute_answers_429(pool: PgPool) {
    let fake = Arc::new(FakeMailer::new(false));
    let (app, clock) = app(&pool, fake.clone());
    let unknown = URL_SAFE_NO_PAD.encode([9u8; 32]);

    // Ten unknown tokens: each is looked up, and none is refused as over a limit.
    for _ in 0..10 {
        let refused = answer(&app, use_link(&unknown)).await;

        assert_eq!(
            refused.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{}",
            refused.body
        );
    }
    let limited = answer(&app, use_link(&unknown)).await;

    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.code(), "rate_limited");
    let retry_after = limited.retry_after.expect("Retry-After names the wait");
    assert!(
        (1..=60).contains(&retry_after),
        "the wait is up to a minute: {retry_after}"
    );

    // The limit is the address's: the same token from elsewhere is looked up.
    let other = answer(&app, use_link_from("198.51.100.7", &unknown)).await;

    assert_eq!(other.status, StatusCode::UNPROCESSABLE_ENTITY);

    // Once the window has passed, the address may try again.
    clock.advance(2 * MINUTE);
    let later = answer(&app, use_link(&unknown)).await;

    assert_eq!(later.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[sqlx::test]
async fn two_uses_of_one_link_at_once_admit_exactly_one(pool: PgPool) {
    let fake = Arc::new(FakeMailer::new(false));
    let (app, _clock) = app(&pool, fake.clone());
    let token = link_token(&app, &fake, "ada@example.com", None).await;

    let (first, second) = tokio::join!(
        app.clone().oneshot(use_link(&token)),
        app.clone().oneshot(use_link(&token)),
    );
    let statuses = [
        first.expect("the app responds").status(),
        second.expect("the app responds").status(),
    ];

    assert!(statuses.contains(&StatusCode::OK), "{statuses:?}");
    assert!(
        statuses.contains(&StatusCode::UNPROCESSABLE_ENTITY),
        "{statuses:?}"
    );
    let sessions = count(&pool, "SELECT count(*) FROM sessions").await;

    assert_eq!(sessions, 1);
}

#[sqlx::test]
async fn two_links_for_one_new_address_used_at_once_make_one_account(pool: PgPool) {
    let fake = Arc::new(FakeMailer::new(false));
    let (app, _clock) = app(&pool, fake.clone());
    let first = link_token(&app, &fake, "grace@example.com", None).await;
    let second = link_token(&app, &fake, "grace@example.com", None).await;

    let (a, b) = tokio::join!(
        app.clone().oneshot(use_link(&first)),
        app.clone().oneshot(use_link(&second)),
    );

    assert_eq!(a.expect("the app responds").status(), StatusCode::OK);
    assert_eq!(b.expect("the app responds").status(), StatusCode::OK);
    let sellers = count(&pool, "SELECT count(*) FROM sellers").await;

    assert_eq!(sellers, 1);
    assert_eq!(count(&pool, "SELECT count(*) FROM sessions").await, 2);
}
