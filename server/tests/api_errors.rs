use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use axum::response::IntoResponse;
use leadbuzz::AppState;
use leadbuzz::config::Config;
use leadbuzz::error::{AppError, REQUEST_ID_HEADER, with_request_id};
use leadbuzz::router;
use serde_json::{Value, json};
use tower::ServiceExt;

fn test_state() -> AppState {
    AppState {
        config: Config::from_lookup(|key| match key {
            "LEADBUZZ_DATABASE_URL" => Some("postgres:///leadbuzz_test".to_owned()),
            "LEADBUZZ_PUBLIC_ORIGIN" => Some("http://127.0.0.1:5173".to_owned()),
            _ => None,
        })
        .expect("test config loads"),
        db: sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://127.0.0.1:1/unused")
            .expect("build lazy pool"),
    }
}

async fn read_json(response: axum::response::Response) -> Value {
    assert_eq!(
        response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("application/json")
    );
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    serde_json::from_slice(&bytes).expect("valid json body")
}

#[tokio::test]
async fn unknown_api_path_returns_404_json_with_request_id() {
    for path in [
        "/api",
        "/api/",
        "/api/does-not-exist",
        "/api/v1/missing/nested",
    ] {
        let app = router(test_state());

        let response = app
            .oneshot(
                Request::builder()
                    .uri(path)
                    .body(Body::empty())
                    .expect("build request"),
            )
            .await
            .expect("router responds");

        assert_eq!(response.status(), StatusCode::NOT_FOUND, "path: {path}");
        let header_id = response
            .headers()
            .get(REQUEST_ID_HEADER)
            .expect("x-request-id header present")
            .to_str()
            .expect("ascii header")
            .to_owned();

        let body = read_json(response).await;
        assert_eq!(
            body,
            json!({
                "error": {
                    "code": "not_found",
                    "message": "not found",
                    "request_id": header_id,
                }
            }),
            "path: {path}"
        );
    }
}

#[tokio::test]
async fn unknown_api_path_echoes_valid_supplied_request_id_in_body_and_header() {
    let app = router(test_state());
    let supplied = "client-trace-abc-123";

    let response = app
        .oneshot(
            Request::builder()
                .uri("/api/does-not-exist")
                .header(REQUEST_ID_HEADER, supplied)
                .body(Body::empty())
                .expect("build request"),
        )
        .await
        .expect("router responds");

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        response
            .headers()
            .get(REQUEST_ID_HEADER)
            .and_then(|v| v.to_str().ok()),
        Some(supplied)
    );

    let body = read_json(response).await;
    assert_eq!(
        body,
        json!({
            "error": {
                "code": "not_found",
                "message": "not found",
                "request_id": supplied,
            }
        })
    );
}

#[tokio::test]
async fn app_error_variants_map_to_expected_status_code_and_safe_message() {
    let cases = [
        (AppError::NotFound, StatusCode::NOT_FOUND, "not_found"),
        (
            AppError::Validation("phone must be E.164".to_owned()),
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
        ),
        (
            AppError::Database("secret-sql-detail".to_owned()),
            StatusCode::INTERNAL_SERVER_ERROR,
            "database_error",
        ),
        (
            AppError::Internal("secret-panic-detail".to_owned()),
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
        ),
    ];

    for (error, expected_status, expected_code) in cases {
        let response = with_request_id("req-unit-test-1".to_owned(), async move {
            error.into_response()
        })
        .await;

        assert_eq!(response.status(), expected_status);
        let body = read_json(response).await;
        assert_eq!(body["error"]["code"], expected_code);
        assert_eq!(body["error"]["request_id"], "req-unit-test-1");

        let message = body["error"]["message"]
            .as_str()
            .expect("error message is a string");
        assert!(!message.contains("secret-sql-detail"));
        assert!(!message.contains("secret-panic-detail"));
        if expected_code == "validation_error" {
            assert_eq!(message, "phone must be E.164");
        }
    }
}

async fn respond_with(error: AppError, request_id: &str) -> axum::response::Response {
    let id = request_id.to_owned();
    with_request_id(id, async move { error.into_response() }).await
}

#[tokio::test]
async fn unauthorized_answers_401_in_the_envelope_with_the_request_id() {
    let response = respond_with(AppError::Unauthorized, "req-401").await;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let body = read_json(response).await;
    assert_eq!(
        body,
        json!({
            "error": {
                "code": "unauthorized",
                "message": "sign in required",
                "request_id": "req-401",
            }
        })
    );
}

#[tokio::test]
async fn forbidden_answers_403_in_the_envelope_with_the_request_id() {
    let response = respond_with(AppError::Forbidden, "req-403").await;

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body = read_json(response).await;
    assert_eq!(
        body,
        json!({
            "error": {
                "code": "forbidden",
                "message": "request not allowed",
                "request_id": "req-403",
            }
        })
    );
}

#[tokio::test]
async fn too_many_requests_answers_429_rate_limited_with_retry_after_in_seconds() {
    let response = respond_with(
        AppError::TooManyRequests {
            retry_after: Duration::from_secs(42),
        },
        "req-429",
    )
    .await;

    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        response
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok()),
        Some("42")
    );
    let body = read_json(response).await;
    assert_eq!(
        body,
        json!({
            "error": {
                "code": "rate_limited",
                "message": "too many requests",
                "request_id": "req-429",
            }
        })
    );
}

#[tokio::test]
async fn a_sub_second_retry_after_rounds_up_to_one_second() {
    let response = respond_with(
        AppError::TooManyRequests {
            retry_after: Duration::from_millis(400),
        },
        "req-429-short",
    )
    .await;

    assert_eq!(
        response
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok()),
        Some("1")
    );
}

#[tokio::test]
async fn unavailable_answers_503_in_the_envelope_with_the_request_id() {
    let response = respond_with(AppError::Unavailable, "req-503").await;

    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = read_json(response).await;
    assert_eq!(
        body,
        json!({
            "error": {
                "code": "unavailable",
                "message": "service unavailable",
                "request_id": "req-503",
            }
        })
    );
}
