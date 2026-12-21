//! API tests of the session and the account: who is calling, signing out,
//! changing the name, and deleting the account.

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
    signed_in_as(pool, "ada@example.com", TOKEN, expired).await
}

/// The seller at `email`, with a session row that carries `token`.
async fn signed_in_as(
    pool: &PgPool,
    email: &str,
    token: [u8; 32],
    expired: bool,
) -> (String, Seller) {
    let mut conn = pool.acquire().await.expect("a connection");
    let seller = identity::seller::create(&mut conn, email, "Ada Lovelace", None)
        .await
        .expect("a seller is created");
    let hash = Sha256::digest(token);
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
            token = URL_SAFE_NO_PAD.encode(token)
        ),
        seller,
    )
}

/// How many rows a statement finds. Its one parameter is a seller's id.
async fn rows(pool: &PgPool, sql: &'static str, seller: Uuid) -> i64 {
    sqlx::query_scalar(sql)
        .bind(seller)
        .fetch_one(pool)
        .await
        .expect("rows are counted")
}

/// How many rows a statement finds, when it takes no parameter.
async fn every_row(pool: &PgPool, sql: &'static str) -> i64 {
    sqlx::query_scalar::<_, i64>(sql)
        .fetch_one(pool)
        .await
        .expect("rows are counted")
}

/// The name and the `updated_at` of the one seller in the table.
async fn the_seller(pool: &PgPool) -> (String, DateTime<Utc>) {
    sqlx::query_as("SELECT name, updated_at FROM sellers")
        .fetch_one(pool)
        .await
        .expect("the seller is read")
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

/// `PATCH /api/me` with `body`, as the browser sends it: with the origin the
/// config names.
fn rename(cookie: Option<&str>, body: &str) -> Request<Body> {
    let mut request = Request::builder()
        .method("PATCH")
        .uri("/api/me")
        .header(header::ORIGIN, OWN_ORIGIN)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    request
        .body(Body::from(body.to_owned()))
        .expect("build request")
}

/// `DELETE /api/me`, as the browser sends it.
fn delete_account(cookie: Option<&str>) -> Request<Body> {
    let mut request = Request::builder()
        .method("DELETE")
        .uri("/api/me")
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

#[sqlx::test]
async fn a_name_of_one_to_80_characters_answers_200_with_the_seller(pool: PgPool) {
    let (cookie, seller) = signed_in(&pool, false).await;
    let app = router(state(&pool, "development"));

    // The ends come off first, and what is left is counted in characters.
    let eighty = "x".repeat(80);
    for (sent, kept) in [
        ("A".to_owned(), "A".to_owned()),
        (eighty.clone(), eighty),
        ("  Grace   Hopper  ".to_owned(), "Grace   Hopper".to_owned()),
        ("é".repeat(80), "é".repeat(80)),
    ] {
        // An hour back, so the answer shows whether `updated_at` moved.
        sqlx::query("UPDATE sellers SET updated_at = updated_at - interval '1 hour'")
            .execute(&pool)
            .await
            .expect("updated_at is moved back");

        let response = app
            .clone()
            .oneshot(rename(Some(&cookie), &json!({ "name": sent }).to_string()))
            .await
            .expect("the app responds");

        assert_eq!(response.status(), StatusCode::OK, "{kept}");
        let body = read_json(response).await;
        let (name, updated_at) = the_seller(&pool).await;
        assert_eq!(
            body,
            json!({
                "id": seller.id.to_string(),
                "email": "ada@example.com",
                "name": kept,
                "google_sub": null,
                "created_at": body["created_at"],
                "updated_at": updated_at,
            }),
            "{kept}"
        );
        assert!(body["created_at"].is_string(), "{body}");
        assert_eq!(name, kept, "the name is kept");
    }
}

#[sqlx::test]
async fn a_name_that_is_empty_or_81_characters_answers_422(pool: PgPool) {
    let (cookie, _) = signed_in(&pool, false).await;
    let app = router(state(&pool, "development"));

    for (why, name) in [
        ("empty", "".to_owned()),
        ("blank", "   ".to_owned()),
        ("81 characters", "x".repeat(81)),
        (
            "81 characters within spaces",
            format!("  {}  ", "x".repeat(81)),
        ),
        ("81 two-byte characters", "é".repeat(81)),
    ] {
        let response = app
            .clone()
            .oneshot(rename(Some(&cookie), &json!({ "name": name }).to_string()))
            .await
            .expect("the app responds");

        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY, "{why}");
        let body = read_json(response).await;
        assert_eq!(body["error"]["code"], "validation_error", "{why}");
        assert_eq!(
            body["error"]["message"], "a name has 1 to 80 characters",
            "{why}"
        );
    }
    assert_eq!(
        the_seller(&pool).await.0,
        "Ada Lovelace",
        "the name is not changed"
    );
}

#[sqlx::test]
async fn a_patch_without_a_name_answers_422(pool: PgPool) {
    let (cookie, _) = signed_in(&pool, false).await;
    let app = router(state(&pool, "development"));

    for body in ["{}", r#"{ "name": 5 }"#, "not json"] {
        let response = app
            .clone()
            .oneshot(rename(Some(&cookie), body))
            .await
            .expect("the app responds");

        assert_eq!(
            response.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "{body}"
        );
        let answer = read_json(response).await;
        assert_eq!(answer["error"]["code"], "validation_error", "{body}");
        assert_eq!(
            answer["error"]["message"], "send a JSON body with a name",
            "{body}"
        );
    }
    assert_eq!(the_seller(&pool).await.0, "Ada Lovelace");
}

#[sqlx::test]
async fn patch_and_delete_answer_401_without_a_session(pool: PgPool) {
    let (_, seller) = signed_in(&pool, false).await;
    let app = router(state(&pool, "development"));

    for request in [rename(None, r#"{"name":"nobody"}"#), delete_account(None)] {
        let response = app
            .clone()
            .oneshot(request)
            .await
            .expect("the app responds");

        expect_unauthorized(response, "without a cookie").await;
    }
    assert_eq!(
        rows(
            &pool,
            "SELECT count(*) FROM sellers WHERE id = $1",
            seller.id
        )
        .await,
        1,
        "the account is not deleted"
    );
}

#[sqlx::test]
async fn patch_and_delete_answer_403_from_another_origin(pool: PgPool) {
    // The server lets a deletion through on the session and the origin alone.
    let (cookie, seller) = signed_in(&pool, false).await;
    let app = router(state(&pool, "development"));

    for mut request in [
        rename(Some(&cookie), r#"{"name":"anyone"}"#),
        delete_account(Some(&cookie)),
    ] {
        request.headers_mut().insert(
            header::ORIGIN,
            "https://another.example".parse().expect("an origin"),
        );
        let response = app
            .clone()
            .oneshot(request)
            .await
            .expect("the app responds");

        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    assert_eq!(the_seller(&pool).await.0, "Ada Lovelace");
    assert_eq!(
        rows(
            &pool,
            "SELECT count(*) FROM sellers WHERE id = $1",
            seller.id
        )
        .await,
        1
    );
}

#[sqlx::test]
async fn deleting_the_account_answers_204_clears_the_cookie_and_ends_the_session(pool: PgPool) {
    let (cookie, seller) = signed_in(&pool, false).await;
    let app = router(state(&pool, "development"));

    let response = app
        .clone()
        .oneshot(delete_account(Some(&cookie)))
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
    assert_eq!(
        rows(
            &pool,
            "SELECT count(*) FROM sellers WHERE id = $1",
            seller.id
        )
        .await,
        0,
        "the seller is gone"
    );
    assert_eq!(
        rows(
            &pool,
            "SELECT count(*) FROM sessions WHERE seller_id = $1",
            seller.id
        )
        .await,
        0,
        "the session is gone"
    );

    let response = app
        .oneshot(get_me(Some(&cookie)))
        .await
        .expect("the app responds");
    expect_unauthorized(response, "after deleting the account").await;
}

#[sqlx::test]
async fn the_cookie_that_deletes_the_account_is_secure_in_production_only(pool: PgPool) {
    let (cookie, _) = signed_in(&pool, false).await;

    let response = router(state(&pool, "production"))
        .oneshot(delete_account(Some(&cookie)))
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
async fn deleting_an_account_removes_its_sessions_and_every_row_that_references_it(pool: PgPool) {
    // A table of a later module, hanging from the seller directly.
    sqlx::query(
        "CREATE TABLE scratch_children (
             id UUID PRIMARY KEY,
             seller_id UUID NOT NULL REFERENCES sellers(id) ON DELETE CASCADE,
             note TEXT NOT NULL
         )",
    )
    .execute(&pool)
    .await
    .expect("the scratch table is made");

    let (cookie, gone) = signed_in(&pool, false).await;
    let (other_cookie, kept) = signed_in_as(&pool, "grace@example.com", [9; 32], false).await;
    for seller in [gone.id, kept.id] {
        sqlx::query(
            "INSERT INTO scratch_children (id, seller_id, note)
             VALUES ($1, $2, 'first'), ($3, $2, 'second')",
        )
        .bind(Uuid::now_v7())
        .bind(seller)
        .bind(Uuid::now_v7())
        .execute(&pool)
        .await
        .expect("child rows are inserted");
    }
    // Neither token table is anyone's: a link is keyed by the address it was
    // asked for, and a used Google credential by its hash.
    sqlx::query(
        "INSERT INTO sign_in_tokens (id, email, token_hash, expires_at)
         VALUES ($1, 'someone-else@example.com', $2, now() + interval '10 minutes')",
    )
    .bind(Uuid::now_v7())
    .bind([3u8; 32].to_vec())
    .execute(&pool)
    .await
    .expect("a link is inserted");
    sqlx::query(
        "INSERT INTO used_google_tokens (token_hash, expires_at)
         VALUES ($1, now() + interval '1 hour')",
    )
    .bind([4u8; 32].to_vec())
    .execute(&pool)
    .await
    .expect("a used credential is inserted");
    let app = router(state(&pool, "development"));

    let response = app
        .clone()
        .oneshot(delete_account(Some(&cookie)))
        .await
        .expect("the app responds");

    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    for sql in [
        "SELECT count(*) FROM sellers WHERE id = $1",
        "SELECT count(*) FROM sessions WHERE seller_id = $1",
        "SELECT count(*) FROM scratch_children WHERE seller_id = $1",
    ] {
        assert_eq!(rows(&pool, sql, gone.id).await, 0, "{sql}");
    }
    for (sql, left) in [
        ("SELECT count(*) FROM sellers WHERE id = $1", 1),
        ("SELECT count(*) FROM sessions WHERE seller_id = $1", 1),
        (
            "SELECT count(*) FROM scratch_children WHERE seller_id = $1",
            2,
        ),
    ] {
        assert_eq!(
            rows(&pool, sql, kept.id).await,
            left,
            "{sql}: the other seller's"
        );
    }
    // The token tables are left alone. The used credential must stay: without
    // its row it could be spent a second time.
    for sql in [
        "SELECT count(*) FROM sign_in_tokens",
        "SELECT count(*) FROM used_google_tokens",
    ] {
        assert_eq!(every_row(&pool, sql).await, 1, "{sql}");
    }

    // The other seller is signed in still.
    let response = app
        .oneshot(get_me(Some(&other_cookie)))
        .await
        .expect("the app responds");
    assert_eq!(response.status(), StatusCode::OK);
}
