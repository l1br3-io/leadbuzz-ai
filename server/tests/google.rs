//! API tests of Google sign-in: the credential Google's button POSTs back,
//! and every way it is refused.

use std::net::SocketAddr;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use aws_lc_rs::encoding::AsDer;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::connect_info::ConnectInfo;
use axum::http::{HeaderName, Request, StatusCode, header};
use axum::response::Response;
use chrono::Utc;
use jsonwebtoken::jwk::{Jwk, JwkSet};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use leadbuzz::AppState;
use leadbuzz::config::Config;
use leadbuzz::identity;
use leadbuzz::identity::google::{KeyError, KeySource, Keys};
use leadbuzz::identity::rate_limit::{FakeClock, RateLimiter};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

const OWN_ORIGIN: &str = "http://127.0.0.1:5173";

/// The OAuth client the credentials are issued to, as `LEADBUZZ_GOOGLE_CLIENT_ID` names it.
const CLIENT_ID: &str = "123456789012-abc.apps.googleusercontent.com";

/// The CSRF token of a POST, in its body and in its cookie.
const CSRF: &str = "4f1c9a7d2e";

/// The address every request comes from, as the proxy on loopback reports it.
const CLIENT: &str = "203.0.113.7";

const MINUTE: Duration = Duration::from_secs(60);

/// A key pair as Google's test set has it: the private key the tests sign
/// with, and the id its public key is published under.
struct Key {
    kid: &'static str,
    encoding: EncodingKey,
}

/// The key in the test's key set, and one Google never published. Each is
/// generated the first time a test uses it, so no key is kept in the tree.
static PUBLISHED: LazyLock<Key> = LazyLock::new(|| Key::generate("key-2026-01"));
static UNPUBLISHED: LazyLock<Key> = LazyLock::new(|| Key::generate("key-retired"));

impl Key {
    fn generate(kid: &'static str) -> Self {
        let pair = aws_lc_rs::rsa::KeyPair::generate(aws_lc_rs::rsa::KeySize::Rsa2048)
            .expect("an RSA key pair is generated");
        let pkcs8 = pair.as_der().expect("the key pair is written as PKCS#8");
        Self {
            kid,
            encoding: EncodingKey::from_rsa_der(pkcs1(pkcs8.as_ref())),
        }
    }
}

/// The `RSAPrivateKey` inside the PKCS#8 that wraps it. aws-lc-rs writes an
/// RSA private key only as PKCS#8, and the JWT library, on its aws-lc
/// backend, reads one only as PKCS#1: the wrapper comes off here.
fn pkcs1(pkcs8: &[u8]) -> &[u8] {
    /// The element that starts `bytes` when it has `tag`: its contents, and
    /// what comes after it.
    fn element(bytes: &[u8], tag: u8) -> (&[u8], &[u8]) {
        assert_eq!(bytes[0], tag, "the element's tag");
        let (length, rest) = match bytes[1] {
            // A length that fits after the tag, and one that needs two bytes more.
            short if short < 0x80 => (usize::from(short), &bytes[2..]),
            0x82 => (
                usize::from(u16::from_be_bytes([bytes[2], bytes[3]])),
                &bytes[4..],
            ),
            other => panic!("a length the test does not read: {other:#04x}"),
        };
        let (contents, rest) = rest.split_at(length);
        (contents, rest)
    }

    // A `PrivateKeyInfo` is a SEQUENCE of the version, an INTEGER, the
    // algorithm, a SEQUENCE, and the key in an OCTET STRING.
    const SEQUENCE: u8 = 0x30;
    const INTEGER: u8 = 0x02;
    const OCTET_STRING: u8 = 0x04;

    let (info, _) = element(pkcs8, SEQUENCE);
    let (_, after_version) = element(info, INTEGER);
    let (_, after_algorithm) = element(after_version, SEQUENCE);
    let (key, _) = element(after_algorithm, OCTET_STRING);
    key
}

/// Google's published keys, as the JWK set the test's key source hands out.
fn published_set() -> JwkSet {
    let mut jwk = Jwk::from_encoding_key(&PUBLISHED.encoding, Algorithm::RS256)
        .expect("the public key is written as a JWK");
    jwk.common.key_id = Some(PUBLISHED.kid.to_owned());
    JwkSet { keys: vec![jwk] }
}

/// What a Google ID token says about the account `sub` at `email`. A test
/// changes what it needs to before the token is signed.
fn claims(sub: &str, email: &str) -> Value {
    let now = Utc::now().timestamp();
    json!({
        "iss": "https://accounts.google.com",
        "aud": CLIENT_ID,
        "sub": sub,
        "email": email,
        "email_verified": true,
        "name": "Ada Lovelace",
        "iat": now,
        "exp": now + 3600,
    })
}

/// `claims` signed with `key`, which the credential names.
fn signed(key: &Key, claims: &Value) -> String {
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some(key.kid.to_owned());
    jsonwebtoken::encode(&header, claims, &key.encoding).expect("a credential is signed")
}

/// Google's keys as a test sets them: handed out from memory, never fetched.
#[derive(Debug)]
struct FixedKeys(Arc<JwkSet>);

impl KeySource for FixedKeys {
    fn keys<'a>(&'a self, _kid: Option<&'a str>) -> Keys<'a> {
        Box::pin(async move { Ok(self.0.clone()) })
    }
}

/// A key source that cannot be reached.
#[derive(Debug)]
struct NoKeys;

impl KeySource for NoKeys {
    fn keys<'a>(&'a self, _kid: Option<&'a str>) -> Keys<'a> {
        Box::pin(async { Err(KeyError("the test cannot reach Google".to_owned())) })
    }
}

fn app(pool: &PgPool, env: &str, client_id: Option<&str>, keys: Arc<dyn KeySource>) -> Router {
    app_with_clock(pool, env, client_id, keys).0
}

/// The `/api` router, on a limiter clock the test moves.
fn app_with_clock(
    pool: &PgPool,
    env: &str,
    client_id: Option<&str>,
    keys: Arc<dyn KeySource>,
) -> (Router, Arc<FakeClock>) {
    // Production does not start without the mail keys. They go in only there:
    // a key is a mailer that sends to Resend, and no test reaches Resend.
    let production = env == "production";
    let state = AppState {
        config: Config::from_lookup(|key| match key {
            "LEADBUZZ_DATABASE_URL" => Some("postgres:///leadbuzz_test".to_owned()),
            "LEADBUZZ_PUBLIC_ORIGIN" => Some(OWN_ORIGIN.to_owned()),
            "LEADBUZZ_ENV" => Some(env.to_owned()),
            "LEADBUZZ_GOOGLE_CLIENT_ID" => client_id.map(str::to_owned),
            "LEADBUZZ_RESEND_API_KEY" => production.then(|| "re_test_key".to_owned()),
            "LEADBUZZ_EMAIL_FROM" => {
                production.then(|| "leadbuzz <noreply@example.com>".to_owned())
            }
            _ => None,
        })
        .expect("test config loads"),
        db: pool.clone(),
    };
    let clock = Arc::new(FakeClock::default());
    let services = identity::Services {
        keys,
        limiter: Arc::new(RateLimiter::with_clock(clock.clone())),
        ..identity::Services::new(&state.config)
    };
    let api = leadbuzz::api_router(&state, Router::new().merge(identity::routes(services)));

    (Router::new().nest("/api", api).with_state(state), clock)
}

/// The `/api` router with Google on, verifying against the test's key set.
fn with_google(pool: &PgPool) -> Router {
    app(
        pool,
        "development",
        Some(CLIENT_ID),
        Arc::new(FixedKeys(Arc::new(published_set()))),
    )
}

/// The POST Google's button sends: `form` as its body, and `cookie_csrf` as
/// the CSRF token in its cookie when it has one.
fn google_post(form: &str, cookie_csrf: Option<&str>) -> Request<Body> {
    google_post_from(CLIENT, form, cookie_csrf)
}

/// The same POST, as the client address `client` sends it.
fn google_post_from(client: &str, form: &str, cookie_csrf: Option<&str>) -> Request<Body> {
    let mut request = Request::builder()
        .method("POST")
        .uri("/api/auth/google")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("x-forwarded-for", client)
        .extension(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    if let Some(token) = cookie_csrf {
        // Another cookie comes first, as it does once the browser has a session.
        request = request.header(header::COOKIE, format!("other=1; g_csrf_token={token}"));
    }
    request
        .body(Body::from(form.to_owned()))
        .expect("build request")
}

/// The POST as Google's script sends it: a credential, and the same CSRF
/// token in the body and in the cookie.
fn sign_in_with(credential: &str) -> Request<Body> {
    google_post(
        &format!("credential={credential}&g_csrf_token={CSRF}"),
        Some(CSRF),
    )
}

fn get(uri: &str, cookie: Option<&str>) -> Request<Body> {
    let mut request = Request::builder().uri(uri);
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    request.body(Body::empty()).expect("build request")
}

/// What a request answered, with what a sign-in hands back.
struct Answer {
    status: StatusCode,
    location: Option<String>,
    set_cookie: Option<String>,
    content_type: Option<String>,
    retry_after: Option<u64>,
    body: String,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).expect("a json body")
    }

    /// The session cookie as a browser stores it: the pair, without its
    /// attributes.
    fn session(&self) -> String {
        self.set_cookie
            .as_deref()
            .expect("a session cookie")
            .split(';')
            .next()
            .expect("a cookie pair")
            .to_owned()
    }
}

fn header_of(response: &Response, name: HeaderName) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

async fn send(router: &Router, request: Request<Body>) -> Answer {
    let response = router
        .clone()
        .oneshot(request)
        .await
        .expect("the app responds");
    let status = response.status();
    let location = header_of(&response, header::LOCATION);
    let set_cookie = header_of(&response, header::SET_COOKIE);
    let content_type = header_of(&response, header::CONTENT_TYPE);
    let retry_after = response
        .headers()
        .get(header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");

    Answer {
        status,
        location,
        set_cookie,
        content_type,
        retry_after,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

/// A credential refused: 401, and nothing that starts a session.
async fn expect_unauthorized(answer: Answer, why: &str) {
    assert_eq!(
        answer.status,
        StatusCode::UNAUTHORIZED,
        "{why}: {}",
        answer.body
    );
    assert_eq!(answer.json()["error"]["code"], "unauthorized", "{why}");
    assert!(answer.set_cookie.is_none(), "{why}: a session cookie");
}

/// The page that sends a seller to the email link instead.
fn expect_link_page(answer: Answer, why: &str) {
    assert_eq!(
        answer.status,
        StatusCode::FORBIDDEN,
        "{why}: {}",
        answer.body
    );
    let content_type = answer.content_type.as_deref().expect("a content type");
    assert!(
        content_type.starts_with("text/html"),
        "{why}: {content_type}"
    );
    assert!(
        answer.body.contains("sign-in link"),
        "{why}: {}",
        answer.body
    );
    assert!(
        answer.body.contains("href=\"/sign-in\""),
        "{why}: {}",
        answer.body
    );
    assert!(answer.set_cookie.is_none(), "{why}: a session cookie");
}

/// A seller's id, name, and Google id, by email.
async fn seller_row(pool: &PgPool, email: &str) -> Option<(Uuid, String, Option<String>)> {
    sqlx::query_as("SELECT id, name, google_sub FROM sellers WHERE email = $1")
        .bind(email)
        .fetch_optional(pool)
        .await
        .expect("the seller is read")
}

async fn count(pool: &PgPool, sql: &'static str) -> i64 {
    sqlx::query_scalar::<_, i64>(sql)
        .fetch_one(pool)
        .await
        .expect("rows are counted")
}

/// A seller who signed up with a link: an account no Google account is
/// linked to.
async fn link_created(pool: &PgPool, email: &str) -> Uuid {
    let mut conn = pool.acquire().await.expect("a connection");
    identity::seller::create(&mut conn, email, "Ada Lovelace", None)
        .await
        .expect("a seller is created")
        .id
}

#[sqlx::test]
async fn a_signed_credential_signs_in_and_the_seller_holds_the_sub(pool: PgPool) {
    let router = with_google(&pool);
    let credential = signed(&PUBLISHED, &claims("google-sub-1", "ada@gmail.com"));

    let answer = send(&router, sign_in_with(&credential)).await;

    assert_eq!(answer.status, StatusCode::SEE_OTHER, "{}", answer.body);
    assert_eq!(answer.location.as_deref(), Some("/"));
    let cookie = answer.set_cookie.as_deref().expect("a session cookie");
    assert!(cookie.starts_with("leadbuzz_session="), "{cookie}");
    for attribute in ["Path=/", "HttpOnly", "SameSite=Lax", "Max-Age=2592000"] {
        assert!(cookie.contains(attribute), "{cookie} lacks {attribute}");
    }
    assert!(!cookie.contains("Secure"), "{cookie}");

    let row = seller_row(&pool, "ada@gmail.com")
        .await
        .expect("the seller");
    assert_eq!(row.1, "Ada Lovelace");
    assert_eq!(row.2.as_deref(), Some("google-sub-1"));

    // The cookie is a session: it says who is calling.
    let me = get("/api/me", Some(&answer.session()));
    let me = send(&router, me).await;
    assert_eq!(me.status, StatusCode::OK, "{}", me.body);
    assert_eq!(me.json()["id"], row.0.to_string());
}

#[sqlx::test]
async fn a_credential_without_a_name_gets_the_local_part(pool: PgPool) {
    let router = with_google(&pool);
    let mut nameless = claims("google-sub-1", "grace@gmail.com");
    nameless.as_object_mut().expect("an object").remove("name");

    let answer = send(&router, sign_in_with(&signed(&PUBLISHED, &nameless))).await;

    assert_eq!(answer.status, StatusCode::SEE_OTHER, "{}", answer.body);
    let row = seller_row(&pool, "grace@gmail.com")
        .await
        .expect("the seller");
    assert_eq!(row.1, "grace");
}

#[sqlx::test]
async fn the_session_cookie_is_secure_in_production_only(pool: PgPool) {
    for env in ["development", "production"] {
        let router = app(
            &pool,
            env,
            Some(CLIENT_ID),
            Arc::new(FixedKeys(Arc::new(published_set()))),
        );
        let credential = signed(
            &PUBLISHED,
            &claims("google-sub-1", &format!("ada.{env}@gmail.com")),
        );

        let answer = send(&router, sign_in_with(&credential)).await;

        assert_eq!(
            answer.status,
            StatusCode::SEE_OTHER,
            "{env}: {}",
            answer.body
        );
        let secure = answer
            .set_cookie
            .as_deref()
            .is_some_and(|cookie| cookie.ends_with("; Secure"));
        assert_eq!(secure, env == "production", "{env}");
    }
}

#[sqlx::test]
async fn a_known_sub_signs_in_again_whatever_its_email_says_now(pool: PgPool) {
    let router = with_google(&pool);
    send(
        &router,
        sign_in_with(&signed(
            &PUBLISHED,
            &claims("google-sub-1", "ada@gmail.com"),
        )),
    )
    .await;

    // Google keeps the id when the address changes. The token is a new one,
    // so this is a second sign-in, not a replay.
    let mut moved = claims("google-sub-1", "renamed@gmail.com");
    moved["iat"] = json!(Utc::now().timestamp() + 1);
    let answer = send(&router, sign_in_with(&signed(&PUBLISHED, &moved))).await;

    assert_eq!(answer.status, StatusCode::SEE_OTHER, "{}", answer.body);
    assert_eq!(
        count(&pool, "SELECT count(*) FROM sellers").await,
        1,
        "no second seller"
    );
    assert_eq!(
        count(&pool, "SELECT count(*) FROM sessions").await,
        2,
        "a session each"
    );
}

#[sqlx::test]
async fn a_credential_google_did_not_sign_answers_401(pool: PgPool) {
    let router = with_google(&pool);
    let good = claims("google-sub-1", "ada@example.com");
    let mut cut_short = signed(&PUBLISHED, &good);
    cut_short.pop();

    for (why, credential) in [
        (
            "signed by a key Google never published",
            signed(&UNPUBLISHED, &good),
        ),
        ("a signature cut short", cut_short),
        ("not a token", "not-a-token".to_owned()),
        ("nothing", String::new()),
    ] {
        expect_unauthorized(send(&router, sign_in_with(&credential)).await, why).await;
    }
    assert_eq!(
        count(&pool, "SELECT count(*) FROM sellers").await,
        0,
        "no seller"
    );
}

#[sqlx::test]
async fn a_credential_without_a_credential_field_answers_401(pool: PgPool) {
    let router = with_google(&pool);
    let form = format!("g_csrf_token={CSRF}");

    let answer = send(&router, google_post(&form, Some(CSRF))).await;

    expect_unauthorized(answer, "no credential").await;
}

#[sqlx::test]
async fn a_credential_for_another_audience_issuer_or_hour_answers_401(pool: PgPool) {
    let router = with_google(&pool);
    let good = claims("google-sub-1", "ada@example.com");

    let mut other_app = good.clone();
    other_app["aud"] = json!("another-app.apps.googleusercontent.com");
    let mut other_issuer = good.clone();
    other_issuer["iss"] = json!("https://accounts.google.example");
    let mut expired = good.clone();
    expired["exp"] = json!(Utc::now().timestamp() - 3600);
    // A token that leaves the claim out altogether, where a check that only
    // runs on a present claim would let it through.
    let mut no_audience = good.clone();
    no_audience
        .as_object_mut()
        .expect("an object")
        .remove("aud");
    let mut no_expiry = good.clone();
    no_expiry.as_object_mut().expect("an object").remove("exp");

    for (why, refused) in [
        ("issued to another app", other_app),
        ("issued by someone else", other_issuer),
        ("expired an hour ago", expired),
        ("with no audience", no_audience),
        ("with no expiry", no_expiry),
    ] {
        let credential = signed(&PUBLISHED, &refused);
        expect_unauthorized(send(&router, sign_in_with(&credential)).await, why).await;
    }
    assert_eq!(
        count(&pool, "SELECT count(*) FROM sellers").await,
        0,
        "no seller"
    );
}

#[sqlx::test]
async fn the_issuer_without_the_scheme_signs_in_too(pool: PgPool) {
    let router = with_google(&pool);
    let mut bare = claims("google-sub-1", "ada@gmail.com");
    bare["iss"] = json!("accounts.google.com");

    let answer = send(&router, sign_in_with(&signed(&PUBLISHED, &bare))).await;

    assert_eq!(answer.status, StatusCode::SEE_OTHER, "{}", answer.body);
}

#[sqlx::test]
async fn a_credential_whose_email_is_not_verified_answers_401(pool: PgPool) {
    let router = with_google(&pool);

    // Google writes the claim as a boolean and shows it as a string, so both
    // are read, and neither form of "no" is accepted.
    for (why, claim) in [
        ("false", Some(json!(false))),
        ("the string \"false\"", Some(json!("false"))),
        ("absent", None),
    ] {
        let mut unverified = claims("google-sub-1", "ada@example.com");
        match claim {
            Some(claim) => unverified["email_verified"] = claim,
            None => {
                unverified
                    .as_object_mut()
                    .expect("an object")
                    .remove("email_verified");
            }
        }
        let credential = signed(&PUBLISHED, &unverified);
        expect_unauthorized(send(&router, sign_in_with(&credential)).await, why).await;
    }
    assert_eq!(
        count(&pool, "SELECT count(*) FROM sellers").await,
        0,
        "no seller"
    );
}

#[sqlx::test]
async fn email_verified_as_the_string_true_signs_in(pool: PgPool) {
    let router = with_google(&pool);
    let mut as_text = claims("google-sub-1", "ada@gmail.com");
    as_text["email_verified"] = json!("true");

    let answer = send(&router, sign_in_with(&signed(&PUBLISHED, &as_text))).await;

    assert_eq!(answer.status, StatusCode::SEE_OTHER, "{}", answer.body);
}

#[sqlx::test]
async fn a_replayed_credential_answers_401(pool: PgPool) {
    let router = with_google(&pool);
    let credential = signed(&PUBLISHED, &claims("google-sub-1", "ada@gmail.com"));
    let first = send(&router, sign_in_with(&credential)).await;
    assert_eq!(first.status, StatusCode::SEE_OTHER, "{}", first.body);

    let second = send(&router, sign_in_with(&credential)).await;

    expect_unauthorized(second, "the same credential again").await;
    assert_eq!(
        count(&pool, "SELECT count(*) FROM sessions").await,
        1,
        "one session"
    );
    // The row holds the credential's hash, never the credential.
    let (hash, stored): (Vec<u8>, String) =
        sqlx::query_as("SELECT token_hash, encode(token_hash, 'hex') FROM used_google_tokens")
            .fetch_one(&pool)
            .await
            .expect("the row is read");
    assert_eq!(hash, Sha256::digest(credential.as_bytes()).as_slice());
    assert!(!stored.is_empty() && !credential.contains(&stored));
}

#[sqlx::test]
async fn an_expired_row_leaves_used_google_tokens_when_the_table_is_written(pool: PgPool) {
    let gone: [u8; 32] = [7; 32];
    sqlx::query(
        "INSERT INTO used_google_tokens (token_hash, expires_at)
         VALUES ($1, now() - interval '1 second')",
    )
    .bind(gone.to_vec())
    .execute(&pool)
    .await
    .expect("an expired row is inserted");
    let router = with_google(&pool);

    let answer = send(
        &router,
        sign_in_with(&signed(
            &PUBLISHED,
            &claims("google-sub-1", "ada@gmail.com"),
        )),
    )
    .await;

    assert_eq!(answer.status, StatusCode::SEE_OTHER, "{}", answer.body);
    let left = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM used_google_tokens WHERE token_hash = $1",
    )
    .bind(gone.to_vec())
    .fetch_one(&pool)
    .await
    .expect("the rows are counted");
    assert_eq!(left, 0, "the expired row is gone");
    assert_eq!(
        count(&pool, "SELECT count(*) FROM used_google_tokens").await,
        1,
        "this sign-in's row stays"
    );
}

#[sqlx::test]
async fn without_the_same_csrf_token_twice_the_request_answers_422(pool: PgPool) {
    // With a key source that cannot be reached: the check comes before any
    // key is read, or every answer here would be 503.
    let router = app(&pool, "development", Some(CLIENT_ID), Arc::new(NoKeys));
    let credential = signed(&PUBLISHED, &claims("google-sub-1", "ada@example.com"));

    for (why, form, cookie) in [
        (
            "no token in the body",
            format!("credential={credential}"),
            Some(CSRF),
        ),
        (
            "no token in the cookie",
            format!("credential={credential}&g_csrf_token={CSRF}"),
            None,
        ),
        (
            "two different tokens",
            format!("credential={credential}&g_csrf_token=another"),
            Some(CSRF),
        ),
        (
            "an empty token on both sides",
            format!("credential={credential}&g_csrf_token="),
            Some(""),
        ),
    ] {
        let answer = send(&router, google_post(&form, cookie)).await;
        assert_eq!(
            answer.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{why}: {}",
            answer.body
        );
        assert_eq!(answer.json()["error"]["code"], "validation_error", "{why}");
    }
    assert_eq!(
        count(&pool, "SELECT count(*) FROM sellers").await,
        0,
        "no seller"
    );
}

#[sqlx::test]
async fn a_gmail_credential_links_to_a_link_created_account(pool: PgPool) {
    let id = link_created(&pool, "ada@gmail.com").await;
    let router = with_google(&pool);

    let answer = send(
        &router,
        sign_in_with(&signed(
            &PUBLISHED,
            &claims("google-sub-1", "ada@gmail.com"),
        )),
    )
    .await;

    assert_eq!(answer.status, StatusCode::SEE_OTHER, "{}", answer.body);
    let row = seller_row(&pool, "ada@gmail.com")
        .await
        .expect("the seller");
    assert_eq!(
        row,
        (
            id,
            "Ada Lovelace".to_owned(),
            Some("google-sub-1".to_owned())
        )
    );
    assert_eq!(
        count(&pool, "SELECT count(*) FROM sellers").await,
        1,
        "the same account"
    );
}

#[sqlx::test]
async fn a_hosted_domain_credential_links_to_a_link_created_account(pool: PgPool) {
    let id = link_created(&pool, "ada@example.com").await;
    let router = with_google(&pool);
    let mut hosted = claims("google-sub-1", "ada@example.com");
    hosted["hd"] = json!("example.com");

    let answer = send(&router, sign_in_with(&signed(&PUBLISHED, &hosted))).await;

    assert_eq!(answer.status, StatusCode::SEE_OTHER, "{}", answer.body);
    let row = seller_row(&pool, "ada@example.com")
        .await
        .expect("the seller");
    assert_eq!(row.0, id);
    assert_eq!(row.2.as_deref(), Some("google-sub-1"));
}

#[sqlx::test]
async fn any_other_unlinked_address_is_refused_with_the_email_link_page(pool: PgPool) {
    let id = link_created(&pool, "ada@example.com").await;
    let router = with_google(&pool);

    let answer = send(
        &router,
        sign_in_with(&signed(
            &PUBLISHED,
            &claims("google-sub-1", "ada@example.com"),
        )),
    )
    .await;

    expect_link_page(answer, "an address Google is not authoritative for");
    let row = seller_row(&pool, "ada@example.com")
        .await
        .expect("the seller");
    assert_eq!(row, (id, "Ada Lovelace".to_owned(), None));
    assert_eq!(
        count(&pool, "SELECT count(*) FROM sessions").await,
        0,
        "no session"
    );
}

#[sqlx::test]
async fn a_new_address_google_is_not_authoritative_for_is_refused_too(pool: PgPool) {
    // Nothing is made for such an address. An account made here would be the
    // signer's, and whoever owns the address would land in it with the email
    // link.
    let router = with_google(&pool);

    let answer = send(
        &router,
        sign_in_with(&signed(
            &PUBLISHED,
            &claims("google-sub-1", "victim@corp.example"),
        )),
    )
    .await;

    expect_link_page(answer, "a new address Google is not authoritative for");
    assert_eq!(
        count(&pool, "SELECT count(*) FROM sellers").await,
        0,
        "no account is made for it"
    );
}

#[sqlx::test]
async fn an_empty_hosted_domain_links_nothing(pool: PgPool) {
    link_created(&pool, "ada@example.com").await;
    let router = with_google(&pool);
    let mut hosted = claims("google-sub-1", "ada@example.com");
    hosted["hd"] = json!("");

    let answer = send(&router, sign_in_with(&signed(&PUBLISHED, &hosted))).await;

    expect_link_page(answer, "an empty hosted domain");
}

#[sqlx::test]
async fn an_address_linked_to_another_google_account_is_refused_too(pool: PgPool) {
    // Even a Gmail address, where Google is authoritative: the account is taken.
    let mut conn = pool.acquire().await.expect("a connection");
    let taken = identity::seller::create(
        &mut conn,
        "ada@gmail.com",
        "Ada Lovelace",
        Some("someone-elses-sub"),
    )
    .await
    .expect("a seller is created")
    .id;
    let router = with_google(&pool);

    let answer = send(
        &router,
        sign_in_with(&signed(
            &PUBLISHED,
            &claims("google-sub-1", "ada@gmail.com"),
        )),
    )
    .await;

    expect_link_page(answer, "an address another Google account holds");
    let row = seller_row(&pool, "ada@gmail.com")
        .await
        .expect("the seller");
    assert_eq!(
        row,
        (
            taken,
            "Ada Lovelace".to_owned(),
            Some("someone-elses-sub".to_owned())
        )
    );
}

#[sqlx::test]
async fn the_config_says_whether_google_is_on(pool: PgPool) {
    let off = app(&pool, "development", None, Arc::new(NoKeys));
    let answer = send(&off, get("/api/auth/config", None)).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.json(), json!({ "google": null }));

    let on = app(&pool, "development", Some(CLIENT_ID), Arc::new(NoKeys));
    let answer = send(&on, get("/api/auth/config", None)).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.json(), json!({ "google": CLIENT_ID }));
}

#[sqlx::test]
async fn without_a_client_id_the_google_endpoint_answers_404(pool: PgPool) {
    // With a key source that cannot be reached: Google is off, so no key is
    // read, or this would answer 503.
    let router = app(&pool, "development", None, Arc::new(NoKeys));
    let credential = signed(&PUBLISHED, &claims("google-sub-1", "ada@example.com"));

    let answer = send(&router, sign_in_with(&credential)).await;

    assert_eq!(answer.status, StatusCode::NOT_FOUND, "{}", answer.body);
    assert_eq!(answer.json()["error"]["code"], "not_found");
}

#[sqlx::test]
async fn when_the_keys_cannot_be_read_the_endpoint_answers_503(pool: PgPool) {
    let router = app(&pool, "development", Some(CLIENT_ID), Arc::new(NoKeys));
    let credential = signed(&PUBLISHED, &claims("google-sub-1", "ada@example.com"));

    let answer = send(&router, sign_in_with(&credential)).await;

    assert_eq!(
        answer.status,
        StatusCode::SERVICE_UNAVAILABLE,
        "{}",
        answer.body
    );
    assert_eq!(answer.json()["error"]["code"], "unavailable");
    assert_eq!(
        count(&pool, "SELECT count(*) FROM sellers").await,
        0,
        "no seller"
    );
    assert_eq!(
        count(&pool, "SELECT count(*) FROM used_google_tokens").await,
        0,
        "the credential is not spent on a failure"
    );
}

#[sqlx::test]
async fn the_eleventh_sign_in_from_one_address_in_a_minute_answers_429(pool: PgPool) {
    // With a key source that cannot be reached: the limit comes before any
    // key is read, so a request under it answers 503 and one over it 429.
    let (router, clock) = app_with_clock(&pool, "development", Some(CLIENT_ID), Arc::new(NoKeys));
    let credential = signed(&PUBLISHED, &claims("google-sub-1", "ada@gmail.com"));

    for attempt in 1..=10 {
        let answer = send(&router, sign_in_with(&credential)).await;
        assert_eq!(
            answer.status,
            StatusCode::SERVICE_UNAVAILABLE,
            "attempt {attempt} is under the limit: {}",
            answer.body
        );
    }
    let limited = send(&router, sign_in_with(&credential)).await;

    assert_eq!(
        limited.status,
        StatusCode::TOO_MANY_REQUESTS,
        "{}",
        limited.body
    );
    assert_eq!(limited.json()["error"]["code"], "rate_limited");
    let retry_after = limited.retry_after.expect("Retry-After names the wait");
    assert!(
        (1..=60).contains(&retry_after),
        "the wait is up to a minute: {retry_after}"
    );
    assert!(limited.set_cookie.is_none(), "no session");

    // The limit is the address's: the same POST from elsewhere reads the keys.
    let form = format!("credential={credential}&g_csrf_token={CSRF}");
    let other = send(&router, google_post_from("198.51.100.7", &form, Some(CSRF))).await;

    assert_eq!(other.status, StatusCode::SERVICE_UNAVAILABLE);

    // Once the window has passed, the address may try again.
    clock.advance(2 * MINUTE);
    let later = send(&router, sign_in_with(&credential)).await;

    assert_eq!(later.status, StatusCode::SERVICE_UNAVAILABLE);
}
