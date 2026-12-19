use std::io;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderValue, Request, StatusCode};
use axum::routing::get;
use leadbuzz::error::{AppError, REQUEST_ID_HEADER, request_id_middleware};
use tower::ServiceExt;
use tracing_subscriber::fmt::MakeWriter;

#[derive(Clone, Default)]
struct CaptureWriter {
    buffer: Arc<Mutex<Vec<u8>>>,
}

impl CaptureWriter {
    fn contents(&self) -> String {
        let guard = self.buffer.lock().expect("lock capture buffer");
        String::from_utf8_lossy(&guard).into_owned()
    }
}

struct BufferGuard(Arc<Mutex<Vec<u8>>>);

impl io::Write for BufferGuard {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut guard = self
            .0
            .lock()
            .map_err(|_| io::Error::other("poisoned lock"))?;
        guard.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for CaptureWriter {
    type Writer = BufferGuard;

    fn make_writer(&'a self) -> Self::Writer {
        BufferGuard(Arc::clone(&self.buffer))
    }
}

#[tokio::test]
async fn valid_request_id_up_to_128_printable_ascii_is_kept() {
    let exact_128 = "a".repeat(128);
    let app = Router::new()
        .route("/ping", get(|| async { "pong" }))
        .layer(axum::middleware::from_fn(request_id_middleware));

    for candidate in ["req-1", "with space_09!@#", exact_128.as_str()] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/ping")
                    .header(REQUEST_ID_HEADER, candidate)
                    .body(Body::empty())
                    .expect("build request"),
            )
            .await
            .expect("router responds");

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get(REQUEST_ID_HEADER)
                .and_then(|v| v.to_str().ok()),
            Some(candidate)
        );
    }
}

#[tokio::test]
async fn invalid_or_long_request_id_is_replaced_with_uuidv7() {
    let app = Router::new()
        .route("/ping", get(|| async { "pong" }))
        .layer(axum::middleware::from_fn(request_id_middleware));

    let too_long = "b".repeat(129);
    let invalid_cases: Vec<(&str, HeaderValue)> = vec![
        ("empty", HeaderValue::from_static("")),
        ("spaces-only", HeaderValue::from_static("   ")),
        (
            "over-128",
            HeaderValue::from_str(&too_long).expect("header"),
        ),
        ("tab-control", HeaderValue::from_static("abc\tdef")),
        (
            "non-ascii",
            HeaderValue::from_bytes("req-é".as_bytes()).expect("header"),
        ),
        (
            "non-utf8",
            HeaderValue::from_bytes(b"req-\xff").expect("header"),
        ),
    ];

    let mut generated = Vec::new();
    for (label, value) in invalid_cases {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/ping")
                    .header(REQUEST_ID_HEADER, value)
                    .body(Body::empty())
                    .expect("build request"),
            )
            .await
            .expect("router responds");

        assert_eq!(response.status(), StatusCode::OK, "case: {label}");
        let echoed = response
            .headers()
            .get(REQUEST_ID_HEADER)
            .and_then(|v| v.to_str().ok())
            .expect("valid ascii x-request-id");
        assert!(
            uuid::Uuid::parse_str(echoed)
                .ok()
                .is_some_and(|u| u.get_version_num() == 7),
            "case {label}: expected UUIDv7, got '{echoed}'"
        );
        generated.push(echoed.to_owned());
    }

    // Missing header also generates a fresh UUIDv7.
    let response = app
        .oneshot(
            Request::builder()
                .uri("/ping")
                .body(Body::empty())
                .expect("build request"),
        )
        .await
        .expect("router responds");
    let echoed = response
        .headers()
        .get(REQUEST_ID_HEADER)
        .and_then(|v| v.to_str().ok())
        .expect("valid ascii x-request-id");
    assert!(
        uuid::Uuid::parse_str(echoed)
            .ok()
            .is_some_and(|u| u.get_version_num() == 7),
        "missing header: expected UUIDv7, got '{echoed}'"
    );
}

#[tokio::test]
async fn request_log_line_and_internal_error_log_carry_request_id_while_response_hides_cause() {
    let writer = CaptureWriter::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_ansi(false)
        .with_writer(writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let secret_cause = "upstream_secret_token_xyz_987";
    let supplied_id = "trace-req-77";

    let app = Router::new()
        .route(
            "/ok",
            get(|| async {
                tracing::info!("handled ok request");
                "ok"
            }),
        )
        .route(
            "/boom",
            get(|| async { Err::<&str, AppError>(AppError::Internal(secret_cause.to_owned())) }),
        )
        .layer(axum::middleware::from_fn(request_id_middleware));

    let ok_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/ok")
                .header(REQUEST_ID_HEADER, supplied_id)
                .body(Body::empty())
                .expect("build request"),
        )
        .await
        .expect("router responds");
    assert_eq!(ok_resp.status(), StatusCode::OK);

    let err_resp = app
        .oneshot(
            Request::builder()
                .uri("/boom")
                .header(REQUEST_ID_HEADER, supplied_id)
                .body(Body::empty())
                .expect("build request"),
        )
        .await
        .expect("router responds");
    assert_eq!(err_resp.status(), StatusCode::INTERNAL_SERVER_ERROR);

    let body_bytes = axum::body::to_bytes(err_resp.into_body(), usize::MAX)
        .await
        .expect("read error body");
    let body_text = String::from_utf8(body_bytes.to_vec()).expect("utf8 body");
    assert!(
        !body_text.contains(secret_cause),
        "internal cause must not leak in response body: {body_text}"
    );
    assert!(
        body_text.contains(supplied_id),
        "error response must include request_id: {body_text}"
    );

    let logs = writer.contents();
    assert!(
        logs.contains("handled ok request") && logs.contains(supplied_id),
        "request log line must carry request_id; logs:\n{logs}"
    );
    assert!(
        logs.contains(secret_cause) && logs.contains(supplied_id),
        "internal error log must carry both cause and request_id; logs:\n{logs}"
    );
}
