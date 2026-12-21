//! The Origin check: a request under `/api` that changes state must come from
//! the app's own origin.

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use axum::response::Response;
use axum::routing::any;
use leadbuzz::AppState;
use leadbuzz::api_router;
use leadbuzz::config::Config;
use leadbuzz::error::REQUEST_ID_HEADER;
use serde_json::Value;
use tower::ServiceExt;

/// The origin the test configuration is served from.
const OWN_ORIGIN: &str = "http://127.0.0.1:5173";

fn test_state() -> AppState {
    AppState {
        config: Config::from_lookup(|key| match key {
            "LEADBUZZ_DATABASE_URL" => Some("postgres:///leadbuzz_test".to_owned()),
            "LEADBUZZ_PUBLIC_ORIGIN" => Some(OWN_ORIGIN.to_owned()),
            _ => None,
        })
        .expect("test config loads"),
        db: sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://127.0.0.1:1/unused")
            .expect("build lazy pool"),
    }
}

/// Mounts the probe the way `router` mounts a module's routes: under `/api`,
/// over the API 404 fallback, inside the Origin check.
fn app_with_probe() -> Router {
    let state = test_state();
    let probe = Router::new()
        .route("/probe", any(|| async { StatusCode::NO_CONTENT }))
        .route("/auth/google", any(|| async { StatusCode::NO_CONTENT }))
        .route("/meta/webhook", any(|| async { StatusCode::NO_CONTENT }));
    Router::new()
        .nest("/api", api_router(&state, probe))
        .with_state(state)
}

async fn send(app: &Router, method: &str, path: &str, origin: Option<&str>) -> Response {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(origin) = origin {
        request = request.header(header::ORIGIN, origin);
    }
    app.clone()
        .oneshot(request.body(Body::empty()).expect("build request"))
        .await
        .expect("router responds")
}

async fn expect_forbidden(response: Response, context: &str) {
    assert_eq!(response.status(), StatusCode::FORBIDDEN, "{context}");
    let header_id = response
        .headers()
        .get(REQUEST_ID_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let body: Value = serde_json::from_slice(
        &to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("read body"),
    )
    .expect("json body");
    assert_eq!(body["error"]["code"], "forbidden", "{context}");
    assert_eq!(body["error"]["message"], "request not allowed", "{context}");
    let request_id = body["error"]["request_id"]
        .as_str()
        .expect("request_id is a string");
    assert!(!request_id.is_empty(), "{context}");
    if let Some(header_id) = &header_id {
        assert_eq!(request_id, header_id, "{context}");
    }
}

#[tokio::test]
async fn a_state_changing_request_without_an_origin_is_refused() {
    let app = app_with_probe();

    for method in ["POST", "PUT", "PATCH", "DELETE"] {
        expect_forbidden(send(&app, method, "/api/probe", None).await, method).await;
    }
}

#[tokio::test]
async fn a_state_changing_request_from_another_origin_is_refused() {
    let app = app_with_probe();
    let others = [
        "https://evil.example",
        "http://127.0.0.1:5173.evil.example",
        "http://127.0.0.1:5174",
        "https://127.0.0.1:5173",
        "http://localhost:5173",
        "http://127.0.0.1:5173/",
        "HTTP://127.0.0.1:5173",
        "null",
    ];

    for origin in others {
        expect_forbidden(send(&app, "POST", "/api/probe", Some(origin)).await, origin).await;
    }
}

#[tokio::test]
async fn a_request_with_two_origin_headers_is_refused() {
    let app = app_with_probe();

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/probe")
                .header(header::ORIGIN, OWN_ORIGIN)
                .header(header::ORIGIN, OWN_ORIGIN)
                .body(Body::empty())
                .expect("build request"),
        )
        .await
        .expect("router responds");

    expect_forbidden(response, "two Origin headers").await;
}

#[tokio::test]
async fn a_state_changing_request_from_the_configured_origin_passes() {
    let app = app_with_probe();

    let response = send(&app, "POST", "/api/probe", Some(OWN_ORIGIN)).await;

    assert_eq!(response.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn get_head_and_options_pass_without_an_origin() {
    let app = app_with_probe();

    for method in ["GET", "HEAD", "OPTIONS"] {
        let response = send(&app, method, "/api/probe", None).await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT, "{method}");
    }
}

#[tokio::test]
async fn the_two_exempt_paths_pass_without_an_origin() {
    let app = app_with_probe();

    for path in ["/api/auth/google", "/api/meta/webhook"] {
        let response = send(&app, "POST", path, None).await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT, "{path}");
    }
}

#[tokio::test]
async fn the_exempt_paths_are_exempt_for_post_only() {
    let app = app_with_probe();
    let cases = [
        ("DELETE", "/api/auth/google"),
        ("PUT", "/api/meta/webhook"),
        ("POST", "/api/auth/google/"),
        ("POST", "/api/auth/google/extra"),
        ("POST", "/api/auth"),
    ];

    for (method, path) in cases {
        let context = format!("{method} {path}");
        expect_forbidden(send(&app, method, path, None).await, &context).await;
    }
}

#[tokio::test]
async fn the_origin_check_covers_unknown_api_paths() {
    // The binary's own router: its API 404 fallback sits under the check too.
    let app = leadbuzz::router(test_state());

    expect_forbidden(
        send(&app, "POST", "/api/does-not-exist", None).await,
        "unknown path",
    )
    .await;

    let response = send(&app, "POST", "/api/does-not-exist", Some(OWN_ORIGIN)).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}
