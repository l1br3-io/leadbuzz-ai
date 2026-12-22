//! API tests of the web form: the seller's settings for it, what the public
//! page reads, the submit, and the limit.

mod common;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use axum::response::Response;
use common::{OWN_ORIGIN, signed_in, state};
use leadbuzz::error::REQUEST_ID_HEADER;
use leadbuzz::identity::session;
use leadbuzz::router;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

const BAD_SWITCH: &str = "send a JSON body with enabled, true or false";

/// `GET /api/form` with the session's cookie.
fn ask(cookie: Option<&str>) -> Request<Body> {
    Request::builder()
        .uri("/api/form")
        .header(header::COOKIE, cookie.unwrap_or(""))
        .body(Body::empty())
        .expect("build request")
}

/// `PATCH /api/form` with `body`, as the browser sends one: with the origin
/// the config names, and without a session unless `cookie` is given.
fn switch(cookie: Option<&str>, body: &str) -> Request<Body> {
    let mut request = Request::builder()
        .method("PATCH")
        .uri("/api/form")
        .header(header::ORIGIN, OWN_ORIGIN)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    request
        .body(Body::from(body.to_owned()))
        .expect("build request")
}

async fn read_json(response: Response) -> Value {
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    serde_json::from_slice(&bytes).expect("a json body")
}

/// What a request to `/api/form` answers.
async fn answered(pool: &PgPool, request: Request<Body>) -> Response {
    router(state(pool, "development"))
        .oneshot(request)
        .await
        .expect("the app responds")
}

/// How many rows a statement with no parameters finds.
async fn count(pool: &PgPool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(pool)
        .await
        .expect("rows are counted")
}

/// The settings as `cookie`'s seller asks for them: its status is 200.
async fn the_form(pool: &PgPool, cookie: &str) -> Value {
    let response = answered(pool, ask(Some(cookie))).await;

    assert_eq!(response.status(), StatusCode::OK);
    read_json(response).await
}

async fn expect_422(response: Response, message: &str, context: &str) {
    assert_eq!(
        response.status(),
        StatusCode::UNPROCESSABLE_ENTITY,
        "{context}"
    );
    let body = read_json(response).await;
    assert_eq!(body["error"]["code"], "validation_error", "{context}");
    assert_eq!(body["error"]["message"], message, "{context}");
}

// The settings.

#[sqlx::test]
async fn the_first_ask_creates_the_form_and_the_next_ones_answer_it(pool: PgPool) {
    let (cookie, ada) = signed_in(&pool, "ada@example.com").await;
    assert_eq!(
        count(&pool, "SELECT count(*) FROM lead_forms").await,
        0,
        "no form exists until the seller asks"
    );

    let first = the_form(&pool, &cookie).await;
    let slug = first["slug"].as_str().expect("a slug").to_owned();

    assert_eq!(slug.len(), 16, "{slug}");
    assert!(
        slug.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "{slug}"
    );
    assert_eq!(
        first,
        json!({ "slug": slug, "path": format!("/f/{slug}"), "enabled": true })
    );
    let stored: (Uuid, String, bool) =
        sqlx::query_as("SELECT seller_id, slug, enabled FROM lead_forms")
            .fetch_one(&pool)
            .await
            .expect("the one form is read");
    assert_eq!(stored, (ada.id, slug.clone(), true));

    assert_eq!(the_form(&pool, &cookie).await, first);
    assert_eq!(
        count(&pool, "SELECT count(*) FROM lead_forms").await,
        1,
        "the next asks make no form"
    );
}

#[sqlx::test]
async fn each_seller_asks_for_their_own_form(pool: PgPool) {
    let (ada_cookie, _) = signed_in(&pool, "ada@example.com").await;
    let (bob_cookie, _) = signed_in(&pool, "bob@example.com").await;

    let adas = the_form(&pool, &ada_cookie).await;
    let bobs = the_form(&pool, &bob_cookie).await;

    assert_ne!(adas["slug"], bobs["slug"], "two sellers, two links");
    assert_ne!(adas["path"], bobs["path"]);
    assert_eq!(
        the_form(&pool, &ada_cookie).await,
        adas,
        "Ada's form stays hers"
    );
}

#[sqlx::test]
async fn a_switch_off_answers_204_and_the_next_ask_finds_the_form_off(pool: PgPool) {
    let (cookie, _) = signed_in(&pool, "ada@example.com").await;
    let before = the_form(&pool, &cookie).await;

    let response = answered(&pool, switch(Some(&cookie), r#"{"enabled":false}"#)).await;

    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("read body")
            .len(),
        0,
        "204 carries nothing"
    );
    assert_eq!(
        the_form(&pool, &cookie).await,
        json!({ "slug": before["slug"], "path": before["path"], "enabled": false })
    );

    let response = answered(&pool, switch(Some(&cookie), r#"{"enabled":true}"#)).await;

    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        the_form(&pool, &cookie).await,
        before,
        "the form is on again"
    );
}

#[sqlx::test]
async fn a_switch_that_is_not_a_body_with_enabled_answers_422(pool: PgPool) {
    let (cookie, _) = signed_in(&pool, "ada@example.com").await;
    let before = the_form(&pool, &cookie).await;

    for body in ["not json", "{}", r#"{"enabled":"yes"}"#, r#"{"enabled":1}"#] {
        let response = answered(&pool, switch(Some(&cookie), body)).await;

        expect_422(response, BAD_SWITCH, body).await;
    }
    assert_eq!(
        the_form(&pool, &cookie).await,
        before,
        "nothing was switched"
    );
}

#[sqlx::test]
async fn the_settings_answer_401_without_a_session(pool: PgPool) {
    let no_session = format!("{}=not-a-session", session::COOKIE_NAME);
    for request in [
        ask(None),
        switch(None, r#"{"enabled":false}"#),
        ask(Some(&no_session)),
    ] {
        let response = answered(&pool, request).await;

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let body = read_json(response).await;
        assert_eq!(body["error"]["code"], "unauthorized");
    }
    assert_eq!(count(&pool, "SELECT count(*) FROM lead_forms").await, 0);
}

// What the public page reads.

/// `GET /api/public/forms/<slug>`, as the public page asks it: signed out.
fn page(slug: &str) -> Request<Body> {
    Request::builder()
        .uri(format!("/api/public/forms/{slug}"))
        .body(Body::empty())
        .expect("build request")
}

/// The page's read under a request id the test chose, so that the answers to
/// two requests carry the same one and compare whole.
fn the_page(slug: &str) -> Request<Body> {
    let mut request = page(slug);
    request.headers_mut().insert(
        REQUEST_ID_HEADER,
        axum::http::HeaderValue::from_static("the-page"),
    );
    request
}

/// The slug of the form `cookie`'s seller asks for.
async fn the_slug(pool: &PgPool, cookie: &str) -> String {
    the_form(pool, cookie).await["slug"]
        .as_str()
        .expect("a slug")
        .to_owned()
}

#[sqlx::test]
async fn the_page_reads_the_sellers_name_and_a_fresh_id_and_is_not_stored(pool: PgPool) {
    let (cookie, ada) = signed_in(&pool, "ada@example.com").await;
    let slug = the_slug(&pool, &cookie).await;

    let response = answered(&pool, page(&slug)).await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "no-store",
        "a page view's id is never stored"
    );
    let body = read_json(response).await;
    assert_eq!(body["seller_name"], "Ada Lovelace");
    Uuid::parse_str(body["submission_id"].as_str().expect("an id"))
        .expect("the id is a uuid, which is what the submit sends back");
    assert_eq!(
        body.as_object().map(|object| object.len()),
        Some(2),
        "the name and the id, and nothing else: {body}"
    );
    assert!(
        !body.to_string().contains(&ada.email),
        "the email is the seller's, not the public's: {body}"
    );
    assert_eq!(
        count(&pool, "SELECT count(*) FROM lead_forms").await,
        1,
        "a public read makes no form"
    );
    assert_eq!(count(&pool, "SELECT count(*) FROM leads").await, 0);
}

#[sqlx::test]
async fn two_reads_of_the_page_give_two_ids_and_one_name(pool: PgPool) {
    let (cookie, _) = signed_in(&pool, "ada@example.com").await;
    let slug = the_slug(&pool, &cookie).await;

    let first = read_json(answered(&pool, page(&slug)).await).await;
    let second = read_json(answered(&pool, page(&slug)).await).await;

    assert_ne!(
        first["submission_id"], second["submission_id"],
        "each page view carries its own id"
    );
    assert_eq!(first["seller_name"], second["seller_name"]);
}

#[sqlx::test]
async fn an_unknown_slug_and_an_off_form_answer_the_same_404_and_write_nothing(pool: PgPool) {
    let (cookie, _) = signed_in(&pool, "ada@example.com").await;
    let slug = the_slug(&pool, &cookie).await;

    let unknown = answered(&pool, the_page("no-such-form")).await;
    assert_eq!(answered(&pool, page(&slug)).await.status(), StatusCode::OK);

    assert_eq!(
        answered(&pool, switch(Some(&cookie), r#"{"enabled":false}"#))
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    let off = answered(&pool, the_page(&slug)).await;

    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    assert_eq!(off.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        unknown.headers(),
        off.headers(),
        "an off form cannot be told from one that is not: the same headers"
    );
    let unknown = read_json(unknown).await;
    assert_eq!(
        unknown,
        json!({
            "error": {
                "code": "not_found",
                "message": "not found",
                "request_id": "the-page",
            }
        })
    );
    assert_eq!(
        unknown,
        read_json(off).await,
        "an off form cannot be told from one that is not: the same body"
    );

    assert_eq!(
        answered(&pool, switch(Some(&cookie), r#"{"enabled":true}"#))
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        answered(&pool, page(&slug)).await.status(),
        StatusCode::OK,
        "switched on again, the page is back"
    );

    assert_eq!(
        count(&pool, "SELECT count(*) FROM lead_forms").await,
        1,
        "no form was made by a public read"
    );
    assert_eq!(count(&pool, "SELECT count(*) FROM leads").await, 0);
}
