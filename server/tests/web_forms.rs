//! API tests of the web form: the seller's settings for it, what the public
//! page reads, the submit, and the limit.

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::connect_info::ConnectInfo;
use axum::http::{HeaderMap, Request, StatusCode, header};
use axum::response::Response;
use common::{OWN_ORIGIN, signed_in, state};
use leadbuzz::error::REQUEST_ID_HEADER;
use leadbuzz::identity::rate_limit::{FakeClock, RateLimiter};
use leadbuzz::identity::session;
use leadbuzz::router;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

const BAD_SWITCH: &str = "send a JSON body with enabled, true or false";
/// An address a submission comes from, when the test does not vary it.
const A_CLIENT: &str = "203.0.113.7";
const MINUTE: Duration = Duration::from_secs(60);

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

/// What a request to `/api/form`, or any other route of the binary's router,
/// answers. The router is built per request, so its limiter is fresh each
/// time: these answers are never the limit's.
async fn answered(pool: &PgPool, request: Request<Body>) -> Response {
    router(state(pool, "development"))
        .oneshot(request)
        .await
        .expect("the app responds")
}

/// The `/api` router with this module's routes, under one limiter whose clock
/// the test moves. A seller signs in by a session row here, so none of
/// identity's routes is needed.
fn limited_app(pool: &PgPool) -> (Router, Arc<FakeClock>) {
    let clock = Arc::new(FakeClock::default());
    let state = state(pool, "development");
    let routes = leadbuzz::web_forms::routes(Arc::new(RateLimiter::with_clock(clock.clone())));
    let api = leadbuzz::api_router(&state, Router::new().merge(routes));

    (Router::new().nest("/api", api).with_state(state), clock)
}

/// What `app`, one router for a whole test, answers.
async fn answered_by(app: &Router, request: Request<Body>) -> Response {
    app.clone()
        .oneshot(request)
        .await
        .expect("the app responds")
}

/// The wait an answer names, in the seconds of its `Retry-After`.
fn retry_after(response: &Response) -> Option<u64> {
    response
        .headers()
        .get(header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse().ok())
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

// The submit.

const BAD_SUBMISSION: &str =
    "send a JSON body with name, phone, message, submission_id, and company";
const BAD_PHONE: &str = "Include the country code, for example +65 9123 4567";
const BAD_NAME: &str = "a name has 1 to 100 characters";
const BAD_MESSAGE: &str = "a message has at most 2000 characters";

/// `POST /api/public/forms/<slug>/leads` with `body`, as the page sends one:
/// from our own origin and signed out, under a request id the test chose, so
/// that the answers to several submissions compare whole. It comes from
/// [`A_CLIENT`]; [`submitted_from`] names another address.
fn submit(slug: &str, body: &str) -> Request<Body> {
    submitted_from(A_CLIENT, slug, body)
}

/// A submission of `body` to the form at `slug`, as the client address
/// `client` sends it. The peer is loopback, as it is behind the proxy, so the
/// last `X-Forwarded-For` value names the client.
fn submitted_from(client: &str, slug: &str, body: &str) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(format!("/api/public/forms/{slug}/leads"))
        .header(header::ORIGIN, OWN_ORIGIN)
        .header(header::CONTENT_TYPE, "application/json")
        .header(REQUEST_ID_HEADER, "the-submit")
        .header("x-forwarded-for", client)
        .extension(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))))
        .body(Body::from(body.to_owned()))
        .expect("build request")
}

/// A submission as a person makes one on the page, under the page view's id.
fn a_submission(submission_id: Uuid) -> Value {
    json!({
        "name": "Grace Hopper",
        "phone": "+65 9123 4567",
        "message": "Is the two-room unit still available?",
        "submission_id": submission_id,
        "company": "",
    })
}

async fn submit_as(pool: &PgPool, slug: &str, submission: &Value) -> Response {
    answered(pool, submit(slug, &submission.to_string())).await
}

/// An open form, and its slug.
async fn an_open_form(pool: &PgPool) -> String {
    let (cookie, _) = signed_in(&pool, "ada@example.com").await;
    the_slug(pool, &cookie).await
}

async fn how_many_leads(pool: &PgPool) -> i64 {
    count(pool, "SELECT count(*) FROM leads").await
}

async fn how_many_arrivals(pool: &PgPool) -> i64 {
    count(
        pool,
        "SELECT count(*) FROM jobs WHERE kind = 'leads.arrived'",
    )
    .await
}

/// An answer as a test can hold and compare: its status, its headers, and
/// its body. Sent under one request id, two answers then differ in nothing.
async fn held(response: Response) -> (StatusCode, HeaderMap, Vec<u8>) {
    let status = response.status();
    let headers = response.headers().clone();
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    (status, headers, body.to_vec())
}

#[sqlx::test]
async fn a_valid_submission_answers_202_and_leaves_one_lead_and_one_arrival(pool: PgPool) {
    let (cookie, ada) = signed_in(&pool, "ada@example.com").await;
    let slug = the_slug(&pool, &cookie).await;
    let mut submission = a_submission(Uuid::now_v7());
    submission["name"] = json!("  Grace Hopper  ");

    let response = submit_as(&pool, &slug, &submission).await;

    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert_eq!(
        to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("read body")
            .len(),
        0,
        "202 carries nothing: which of the intake's results it was"
    );
    let (lead_id, seller_id, name, phone, message, source, campaign, external_id): (
        Uuid,
        Uuid,
        String,
        String,
        String,
        String,
        Option<String>,
        String,
    ) = sqlx::query_as(
        "SELECT id, seller_id, name, phone, message, source, campaign, external_id FROM leads",
    )
    .fetch_one(&pool)
    .await
    .expect("the one lead is read");
    assert_eq!(seller_id, ada.id);
    assert_eq!(name, "Grace Hopper", "a name is stored trimmed");
    assert_eq!(
        phone, "+6591234567",
        "as the person typed it, with the spaces out"
    );
    assert_eq!(message, "Is the two-room unit still available?");
    assert_eq!(source, "web_form");
    assert_eq!(campaign, None, "the form carries no campaign");
    assert_eq!(
        external_id,
        submission["submission_id"].as_str().expect("an id"),
        "the page view's id is the lead's external id"
    );

    let (kind, payload): (String, Value) = sqlx::query_as("SELECT kind, payload FROM jobs")
        .fetch_one(&pool)
        .await
        .expect("the one job is read");
    assert_eq!(kind, "leads.arrived");
    assert_eq!(payload, json!({ "lead_id": lead_id, "seller_id": ada.id }));
    assert_eq!(how_many_leads(&pool).await, 1);
    assert_eq!(how_many_arrivals(&pool).await, 1);
}

#[sqlx::test]
async fn the_same_submission_sent_twice_answers_202_twice_and_leaves_one_lead_and_one_arrival(
    pool: PgPool,
) {
    let slug = an_open_form(&pool).await;
    let submission = a_submission(Uuid::now_v7());

    let first = held(submit_as(&pool, &slug, &submission).await).await;
    let second = held(submit_as(&pool, &slug, &submission).await).await;

    assert_eq!(first.0, StatusCode::ACCEPTED);
    assert_eq!(
        second, first,
        "a double tap cannot be told from the first tap"
    );
    assert_eq!(how_many_leads(&pool).await, 1);
    assert_eq!(how_many_arrivals(&pool).await, 1, "one event");
}

#[sqlx::test]
async fn the_intakes_three_results_answer_the_same_202(pool: PgPool) {
    let slug = an_open_form(&pool).await;
    let first = a_submission(Uuid::now_v7());
    let mut again = a_submission(Uuid::now_v7());
    again["message"] = json!("Still interested. Please call me.");

    let created = held(submit_as(&pool, &slug, &first).await).await;
    let delivered_twice = held(submit_as(&pool, &slug, &first).await).await;
    let still_open = held(submit_as(&pool, &slug, &again).await).await;

    assert_eq!(created.0, StatusCode::ACCEPTED);
    assert_eq!(
        delivered_twice, created,
        "a repeat of a submission answers like the first"
    );
    assert_eq!(
        still_open, created,
        "a person whose card is open answers like a new one"
    );
    assert_eq!(how_many_leads(&pool).await, 1, "one card");
    assert_eq!(how_many_arrivals(&pool).await, 1, "and one event");

    let notes: Vec<(String, String)> =
        sqlx::query_as("SELECT author, body FROM lead_notes ORDER BY created_at")
            .fetch_all(&pool)
            .await
            .expect("the notes are read");
    assert_eq!(
        notes,
        [(
            "system".to_owned(),
            "Still interested. Please call me.".to_owned()
        )],
        "what the person sent this time is on the card's timeline"
    );
}

#[sqlx::test]
async fn a_filled_honeypot_answers_202_like_a_success_and_leaves_nothing(pool: PgPool) {
    let slug = an_open_form(&pool).await;
    let mut filled = a_submission(Uuid::now_v7());
    filled["company"] = json!("Acme Pty Ltd");

    let dropped = held(submit_as(&pool, &slug, &filled).await).await;
    let success = held(submit_as(&pool, &slug, &a_submission(Uuid::now_v7())).await).await;

    assert_eq!(success.0, StatusCode::ACCEPTED);
    assert_eq!(dropped, success, "a bot cannot tell its fill was noticed");
    let (leads, arrivals) = (how_many_leads(&pool).await, how_many_arrivals(&pool).await);
    assert_eq!(
        (leads, arrivals),
        (1, 1),
        "the one lead and the one arrival are the success's, none the honeypot's"
    );
}

#[sqlx::test]
async fn a_bad_field_answers_422_naming_it_and_nothing_is_written(pool: PgPool) {
    let slug = an_open_form(&pool).await;

    for phone in [
        "9123 4567",
        "(65) 9123 4567",
        "+65 9123 ABCD",
        "+1234567890123456",
    ] {
        let mut submission = a_submission(Uuid::now_v7());
        submission["phone"] = json!(phone);
        let response = submit_as(&pool, &slug, &submission).await;

        expect_422(response, BAD_PHONE, phone).await;
    }
    for name in ["", "   ", "G".repeat(101).as_str()] {
        let mut submission = a_submission(Uuid::now_v7());
        submission["name"] = json!(name);
        let response = submit_as(&pool, &slug, &submission).await;

        expect_422(response, BAD_NAME, name).await;
    }
    let mut long = a_submission(Uuid::now_v7());
    long["message"] = json!("m".repeat(2001));
    let response = submit_as(&pool, &slug, &long).await;

    expect_422(response, BAD_MESSAGE, "a message of 2001 characters").await;
    let mut longest = a_submission(Uuid::now_v7());
    longest["message"] = json!("m".repeat(2000));
    assert_eq!(
        submit_as(&pool, &slug, &longest).await.status(),
        StatusCode::ACCEPTED,
        "2000 is still within it"
    );
    assert_eq!(
        (how_many_leads(&pool).await, how_many_arrivals(&pool).await),
        (1, 1),
        "nothing was written for a refused submission"
    );
}

#[sqlx::test]
async fn a_submit_without_our_origin_answers_403_and_one_with_it_passes(pool: PgPool) {
    let slug = an_open_form(&pool).await;
    let body = a_submission(Uuid::now_v7()).to_string();

    for origin in [None, Some("https://another.example")] {
        let mut request = Request::builder()
            .method("POST")
            .uri(format!("/api/public/forms/{slug}/leads"))
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(origin) = origin {
            request = request.header(header::ORIGIN, origin);
        }
        let response = answered(
            &pool,
            request
                .body(Body::from(body.clone()))
                .expect("build request"),
        )
        .await;

        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{origin:?}");
        assert_eq!(read_json(response).await["error"]["code"], "forbidden");
    }
    assert_eq!(
        (how_many_leads(&pool).await, how_many_arrivals(&pool).await),
        (0, 0),
        "a refused request reaches nothing"
    );

    assert_eq!(
        answered(&pool, submit(&slug, &body)).await.status(),
        StatusCode::ACCEPTED,
        "the page's own origin passes, with no exemption"
    );
    assert_eq!(how_many_leads(&pool).await, 1);
}

#[sqlx::test]
async fn a_submit_to_an_unknown_slug_or_an_off_form_answers_the_same_404_and_writes_nothing(
    pool: PgPool,
) {
    let (cookie, _) = signed_in(&pool, "ada@example.com").await;
    let slug = the_slug(&pool, &cookie).await;
    let submission = a_submission(Uuid::now_v7());

    let unknown = submit_as(&pool, "no-such-form", &submission).await;
    assert_eq!(
        answered(&pool, switch(Some(&cookie), r#"{"enabled":false}"#))
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    let off = submit_as(&pool, &slug, &submission).await;

    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    assert_eq!(off.status(), StatusCode::NOT_FOUND);
    assert_eq!(unknown.headers(), off.headers());
    let unknown = read_json(unknown).await;
    assert_eq!(
        unknown,
        json!({
            "error": {
                "code": "not_found",
                "message": "not found",
                "request_id": "the-submit",
            }
        })
    );
    assert_eq!(
        unknown,
        read_json(off).await,
        "an off form cannot be told from one that is not"
    );
    assert_eq!(
        (how_many_leads(&pool).await, how_many_arrivals(&pool).await),
        (0, 0)
    );

    // Switched on again, the submit is back, as the page's read is.
    assert_eq!(
        answered(&pool, switch(Some(&cookie), r#"{"enabled":true}"#))
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        answered(&pool, submit(&slug, &submission.to_string()))
            .await
            .status(),
        StatusCode::ACCEPTED
    );
}

#[sqlx::test]
async fn a_body_that_is_not_a_submission_answers_422_and_nothing_is_written(pool: PgPool) {
    let slug = an_open_form(&pool).await;

    for body in [
        "not json",
        "{}",
        r#"{"name":"Grace Hopper","phone":"+6591234567","message":"","submission_id":"not a uuid","company":""}"#,
    ] {
        let response = answered(&pool, submit(&slug, body)).await;

        expect_422(response, BAD_SUBMISSION, body).await;
    }
    assert_eq!(
        (how_many_leads(&pool).await, how_many_arrivals(&pool).await),
        (0, 0)
    );
}

// The limit.

/// `count` submissions, each from another person, as the page sends them.
fn people(count: usize) -> Vec<Value> {
    (0..count)
        .map(|n| {
            let mut submission = a_submission(Uuid::now_v7());
            submission["phone"] = json!(format!("+65 9123 {n:04}"));
            submission
        })
        .collect()
}

#[sqlx::test]
async fn the_eleventh_submission_from_one_address_to_one_form_in_a_minute_answers_429(
    pool: PgPool,
) {
    let slug = an_open_form(&pool).await;
    let (app, _clock) = limited_app(&pool);

    for (n, submission) in people(10).into_iter().enumerate() {
        let accepted = answered_by(&app, submit(&slug, &submission.to_string())).await;

        assert_eq!(accepted.status(), StatusCode::ACCEPTED, "submission {n}");
    }
    let limited = answered_by(
        &app,
        submit(&slug, &a_submission(Uuid::now_v7()).to_string()),
    )
    .await;

    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(read_json(limited).await["error"]["code"], "rate_limited");
    assert_eq!(
        (how_many_leads(&pool).await, how_many_arrivals(&pool).await),
        (10, 10),
        "a refused request writes nothing"
    );
}

#[sqlx::test]
async fn an_over_the_limit_answer_names_the_wait_in_retry_after(pool: PgPool) {
    let slug = an_open_form(&pool).await;
    let (app, _clock) = limited_app(&pool);

    for submission in people(10) {
        answered_by(&app, submit(&slug, &submission.to_string())).await;
    }
    let limited = answered_by(
        &app,
        submit(&slug, &a_submission(Uuid::now_v7()).to_string()),
    )
    .await;

    let wait = retry_after(&limited).expect("Retry-After names the wait");
    assert!(
        (1..=60).contains(&wait),
        "the wait is up to a minute: {wait}"
    );
}

#[sqlx::test]
async fn the_limit_is_the_address_s_and_the_form_s(pool: PgPool) {
    let (ada_cookie, _) = signed_in(&pool, "ada@example.com").await;
    let (bob_cookie, _) = signed_in(&pool, "bob@example.com").await;
    let adas = the_slug(&pool, &ada_cookie).await;
    let bobs = the_slug(&pool, &bob_cookie).await;
    let (app, _clock) = limited_app(&pool);

    for submission in people(10) {
        assert_eq!(
            answered_by(&app, submit(&adas, &submission.to_string()))
                .await
                .status(),
            StatusCode::ACCEPTED
        );
    }
    let one_more = people(1)[0].to_string();
    assert_eq!(
        answered_by(&app, submit(&adas, &one_more)).await.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "the address is over the limit for this form"
    );

    // Another address is served, for the same form.
    assert_eq!(
        answered_by(&app, submitted_from("198.51.100.7", &adas, &one_more))
            .await
            .status(),
        StatusCode::ACCEPTED
    );

    // So is the limited address, for another form.
    assert_eq!(
        answered_by(&app, submit(&bobs, &one_more)).await.status(),
        StatusCode::ACCEPTED
    );
}

#[sqlx::test]
async fn once_the_window_has_passed_the_address_is_allowed_again(pool: PgPool) {
    let slug = an_open_form(&pool).await;
    let (app, clock) = limited_app(&pool);

    for submission in people(10) {
        answered_by(&app, submit(&slug, &submission.to_string())).await;
    }
    let one_more = people(1)[0].to_string();
    assert_eq!(
        answered_by(&app, submit(&slug, &one_more)).await.status(),
        StatusCode::TOO_MANY_REQUESTS
    );

    clock.advance(2 * MINUTE);

    assert_eq!(
        answered_by(&app, submit(&slug, &one_more)).await.status(),
        StatusCode::ACCEPTED
    );
}

#[sqlx::test]
async fn a_refused_submission_reaches_neither_the_intake_nor_the_honeypot(pool: PgPool) {
    let slug = an_open_form(&pool).await;
    let (app, _clock) = limited_app(&pool);

    for submission in people(10) {
        answered_by(&app, submit(&slug, &submission.to_string())).await;
    }

    let mut filled = a_submission(Uuid::now_v7());
    filled["company"] = json!("Acme Pty Ltd");
    let refused = answered_by(&app, submit(&slug, &filled.to_string())).await;

    assert_eq!(
        refused.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "the limit comes first: the honeypot alone would answer 202"
    );
    assert_eq!(
        (how_many_leads(&pool).await, how_many_arrivals(&pool).await),
        (10, 10)
    );
}

#[sqlx::test]
async fn the_binary_s_router_submits_with_its_own_limiter(pool: PgPool) {
    // The router the binary serves, with the limiter it wires in.
    let slug = an_open_form(&pool).await;

    let response = answered(
        &pool,
        submit(&slug, &a_submission(Uuid::now_v7()).to_string()),
    )
    .await;

    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert_eq!(how_many_leads(&pool).await, 1);
}
