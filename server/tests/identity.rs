//! API tests of the session: who is calling, and signing out.

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use leadbuzz::AppState;
use leadbuzz::config::Config;
use leadbuzz::identity::{self, Seller};
use leadbuzz::router;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

const OWN_ORIGIN: &str = "http://127.0.0.1:5173";

/// The token of every session a test inserts. Each test has its own database.
const TOKEN: [u8; 32] = [7; 32];

fn state(pool: &PgPool, env: &str) -> AppState {
    // Production does not start without the mail keys, nor without the Google
    // client ID. They go in only there: a mail key is a mailer that sends to
    // Resend, and no test reaches Resend. The client ID is a public string.
    let mail_keys = env == "production";
    AppState {
        config: Config::from_lookup(|key| match key {
            "LEADBUZZ_DATABASE_URL" => Some("postgres:///leadbuzz_test".to_owned()),
            "LEADBUZZ_PUBLIC_ORIGIN" => Some(OWN_ORIGIN.to_owned()),
            "LEADBUZZ_ENV" => Some(env.to_owned()),
            "LEADBUZZ_RESEND_API_KEY" => mail_keys.then(|| "re_test_key".to_owned()),
            "LEADBUZZ_EMAIL_FROM" => mail_keys.then(|| "leadbuzz <noreply@example.com>".to_owned()),
            "LEADBUZZ_GOOGLE_CLIENT_ID" => {
                mail_keys.then(|| "123456789012-abc.apps.googleusercontent.com".to_owned())
            }
            _ => None,
        })
        .expect("test config loads"),
        db: pool.clone(),
    }
}

/// A seller whose session row the test inserts itself, for a day unless it
/// has already expired. Returns the cookie that carries the session.
async fn signed_in(pool: &PgPool, expired: bool) -> (String, Seller) {
    let mut conn = pool.acquire().await.expect("a connection");
    let seller = identity::seller::create(&mut conn, "ada@example.com", "Ada Lovelace", None)
        .await
        .expect("a seller is created");
    let hash = Sha256::digest(TOKEN);
    let sql = if expired {
        "INSERT INTO sessions (id, seller_id, token_hash, expires_at)
         VALUES ($1, $2, $3, now() - interval '1 second')"
    } else {
        "INSERT INTO sessions (id, seller_id, token_hash, expires_at)
         VALUES ($1, $2, $3, now() + interval '1 day')"
    };
    sqlx::query(sql)
        .bind(Uuid::now_v7())
        .bind(seller.id)
        .bind(hash.as_slice())
        .execute(pool)
        .await
        .expect("a session row is inserted");

    (
        format!(
            "leadbuzz_session={token}",
            token = URL_SAFE_NO_PAD.encode(TOKEN)
        ),
        seller,
    )
}

fn get_me(cookie: Option<&str>) -> Request<Body> {
    let mut request = Request::builder().uri("/api/me");
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    request.body(Body::empty()).expect("build request")
}

fn logout(cookie: Option<&str>) -> Request<Body> {
    let mut request = Request::builder()
        .method("POST")
        .uri("/api/auth/logout")
        .header(header::ORIGIN, OWN_ORIGIN);
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    request.body(Body::empty()).expect("build request")
}

async fn read_json(response: Response) -> Value {
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    serde_json::from_slice(&bytes).expect("a json body")
}

async fn expect_unauthorized(response: Response, context: &str) {
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{context}");
    let body = read_json(response).await;
    assert_eq!(body["error"]["code"], "unauthorized", "{context}");
    assert_eq!(body["error"]["message"], "sign in required", "{context}");
}

#[sqlx::test]
async fn me_answers_the_seller_on_a_valid_session(pool: PgPool) {
    let (cookie, seller) = signed_in(&pool, false).await;

    let response = router(state(&pool, "development"))
        .oneshot(get_me(Some(&cookie)))
        .await
        .expect("the app responds");

    assert_eq!(response.status(), StatusCode::OK);
    let body = read_json(response).await;
    assert_eq!(
        body,
        json!({
            "id": seller.id.to_string(),
            "email": "ada@example.com",
            "name": "Ada Lovelace",
            "google_sub": null,
            "created_at": body["created_at"],
            "updated_at": body["updated_at"],
        })
    );
    assert!(body["created_at"].is_string(), "{body}");
    assert!(body["updated_at"].is_string(), "{body}");
}

#[sqlx::test]
async fn me_answers_401_without_a_cookie(pool: PgPool) {
    let response = router(state(&pool, "development"))
        .oneshot(get_me(None))
        .await
        .expect("the app responds");

    expect_unauthorized(response, "without a cookie").await;
}

#[sqlx::test]
async fn me_answers_401_on_a_cookie_nobody_was_given(pool: PgPool) {
    let cookie = format!(
        "leadbuzz_session={token}",
        token = URL_SAFE_NO_PAD.encode([9; 32])
    );

    let response = router(state(&pool, "development"))
        .oneshot(get_me(Some(&cookie)))
        .await
        .expect("the app responds");

    expect_unauthorized(response, "on an unknown cookie").await;
}

#[sqlx::test]
async fn me_answers_401_on_an_expired_session(pool: PgPool) {
    let (cookie, _) = signed_in(&pool, true).await;

    let response = router(state(&pool, "development"))
        .oneshot(get_me(Some(&cookie)))
        .await
        .expect("the app responds");

    expect_unauthorized(response, "on an expired session").await;
}

#[sqlx::test]
async fn logout_answers_204_clears_the_cookie_and_ends_the_session(pool: PgPool) {
    let (cookie, seller) = signed_in(&pool, false).await;
    let app = router(state(&pool, "development"));

    let response = app
        .clone()
        .oneshot(logout(Some(&cookie)))
        .await
        .expect("the app responds");

    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        response
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|value| value.to_str().ok()),
        Some("leadbuzz_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0")
    );
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions WHERE seller_id = $1")
        .bind(seller.id)
        .fetch_one(&pool)
        .await
        .expect("the sessions are counted");
    assert_eq!(left, 0, "the session row is gone");

    let response = app
        .oneshot(get_me(Some(&cookie)))
        .await
        .expect("the app responds");
    expect_unauthorized(response, "after signing out").await;
}

#[sqlx::test]
async fn the_cookie_that_signs_out_is_secure_in_production_only(pool: PgPool) {
    let (cookie, _) = signed_in(&pool, false).await;

    let response = router(state(&pool, "production"))
        .oneshot(logout(Some(&cookie)))
        .await
        .expect("the app responds");

    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        response
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|value| value.to_str().ok()),
        Some("leadbuzz_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0; Secure")
    );
}

#[sqlx::test]
async fn logout_without_a_session_answers_401(pool: PgPool) {
    let response = router(state(&pool, "development"))
        .oneshot(logout(None))
        .await
        .expect("the app responds");

    expect_unauthorized(response, "without a cookie").await;
}

#[sqlx::test]
async fn me_moves_last_seen_at_at_most_once_an_hour(pool: PgPool) {
    let (cookie, _) = signed_in(&pool, false).await;
    sqlx::query("UPDATE sessions SET last_seen_at = last_seen_at - interval '2 hours'")
        .execute(&pool)
        .await
        .expect("the session was last seen two hours ago");
    let read_last_seen = || async {
        sqlx::query_scalar::<_, DateTime<Utc>>("SELECT last_seen_at FROM sessions")
            .fetch_one(&pool)
            .await
            .expect("last_seen_at")
    };
    let app = router(state(&pool, "development"));

    let before = Utc::now();
    let first = app
        .clone()
        .oneshot(get_me(Some(&cookie)))
        .await
        .expect("the app responds");
    assert_eq!(first.status(), StatusCode::OK);
    let moved = read_last_seen().await;
    assert!(moved >= before && moved <= Utc::now(), "{moved}");

    let second = app
        .oneshot(get_me(Some(&cookie)))
        .await
        .expect("the app responds");
    assert_eq!(second.status(), StatusCode::OK);
    assert_eq!(
        read_last_seen().await,
        moved,
        "not moved again within the hour"
    );
}
