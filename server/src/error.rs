//! Application error responses and request-id correlation middleware.

use std::future::Future;
use std::time::Duration;

use axum::Json;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::http::header::{HeaderMap, HeaderName, HeaderValue, RETRY_AFTER};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use tracing::Instrument;
use uuid::Uuid;

/// HTTP header used to accept and echo a per-request correlation identifier.
pub const REQUEST_ID_HEADER: &str = "x-request-id";

const MAX_REQUEST_ID_LEN: usize = 128;

tokio::task_local! {
    static REQUEST_ID: String;
}

/// Request-id extension attached to every incoming HTTP request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestId(pub String);

/// Application-level error type rendered as structured JSON by the API.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("not found")]
    NotFound,
    #[error("{0}")]
    Validation(String),
    #[error("database error: {0}")]
    Database(String),
    #[error("internal error: {0}")]
    Internal(String),
    /// No valid session: 401 `unauthorized`.
    #[error("sign in required")]
    Unauthorized,
    /// The request is not allowed from where it came: 403 `forbidden`.
    #[error("request not allowed")]
    Forbidden,
    /// A limit was hit: 429 `rate_limited`, with `Retry-After` in seconds.
    #[error("too many requests, retry after {retry_after:?}")]
    TooManyRequests { retry_after: Duration },
    /// A service the app depends on failed: 503 `unavailable`.
    #[error("service unavailable")]
    Unavailable,
}

#[derive(Debug, Serialize)]
struct ErrorEnvelope {
    error: ErrorBody,
}

#[derive(Debug, Serialize)]
struct ErrorBody {
    code: &'static str,
    message: String,
    request_id: String,
}

impl AppError {
    fn code_and_message(self, request_id: &str) -> (StatusCode, &'static str, String) {
        match self {
            Self::NotFound => (StatusCode::NOT_FOUND, "not_found", "not found".to_owned()),
            Self::Validation(message) => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "validation_error",
                message,
            ),
            Self::Database(cause) => {
                tracing::error!(
                    request_id = %request_id,
                    error = %cause,
                    "database error"
                );
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "database_error",
                    "internal server error".to_owned(),
                )
            }
            Self::Internal(cause) => {
                tracing::error!(
                    request_id = %request_id,
                    error = %cause,
                    "internal server error"
                );
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal_error",
                    "internal server error".to_owned(),
                )
            }
            // The four below are the client's doing, so they are not logged.
            Self::Unauthorized => (
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "sign in required".to_owned(),
            ),
            Self::Forbidden => (
                StatusCode::FORBIDDEN,
                "forbidden",
                "request not allowed".to_owned(),
            ),
            Self::TooManyRequests { .. } => (
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "too many requests".to_owned(),
            ),
            Self::Unavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "unavailable",
                "service unavailable".to_owned(),
            ),
        }
    }
}

impl From<sqlx::Error> for AppError {
    fn from(err: sqlx::Error) -> Self {
        match err {
            sqlx::Error::RowNotFound => Self::NotFound,
            other => Self::Database(other.to_string()),
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let request_id = current_request_id();
        let retry_after = match &self {
            Self::TooManyRequests { retry_after } => Some(*retry_after),
            _ => None,
        };
        let (status, code, message) = self.code_and_message(&request_id);
        let body = ErrorEnvelope {
            error: ErrorBody {
                code,
                message,
                request_id,
            },
        };
        let mut response = (status, Json(body)).into_response();
        if let Some(retry_after) = retry_after {
            let seconds = retry_after_seconds(retry_after);
            response.headers_mut().insert(
                RETRY_AFTER,
                HeaderValue::from_str(&seconds.to_string())
                    .expect("a decimal integer is a valid header value"),
            );
        }
        response
    }
}

/// Rounds a wait up to whole seconds, never below one, as `Retry-After` takes them.
fn retry_after_seconds(wait: Duration) -> u64 {
    (wait.as_secs() + u64::from(wait.subsec_nanos() > 0)).max(1)
}

/// Returns whether a client-supplied `x-request-id` is safe to keep.
pub fn is_valid_request_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_REQUEST_ID_LEN
        && !value.trim().is_empty()
        && value.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
}

/// Resolves the request id from incoming headers, replacing invalid values with a UUIDv7.
pub fn resolve_request_id(headers: &HeaderMap) -> String {
    let mut values = headers.get_all(REQUEST_ID_HEADER).iter();
    if let (Some(first), None) = (values.next(), values.next())
        && let Ok(text) = first.to_str()
        && is_valid_request_id(text)
    {
        return text.to_owned();
    }
    Uuid::now_v7().to_string()
}

/// Returns the active task-local request id, or a fresh UUIDv7 outside a request scope.
pub fn current_request_id() -> String {
    REQUEST_ID
        .try_with(Clone::clone)
        .unwrap_or_else(|_| Uuid::now_v7().to_string())
}

/// Runs an async block with an explicit task-local request id.
pub async fn with_request_id<F: Future>(id: String, fut: F) -> F::Output {
    REQUEST_ID.scope(id, fut).await
}

/// Middleware that correlates each request with an `x-request-id` header and tracing span.
pub async fn request_id_middleware(mut request: Request, next: Next) -> Response {
    let request_id = resolve_request_id(request.headers());
    let method = request.method().clone();
    let path = request.uri().path().to_owned();

    request
        .extensions_mut()
        .insert(RequestId(request_id.clone()));

    let span = tracing::info_span!(
        "http_request",
        request_id = %request_id,
        method = %method,
        path = %path,
    );

    REQUEST_ID
        .scope(request_id.clone(), async move {
            let mut response = next.run(request).await;
            tracing::info!(status = response.status().as_u16(), "request completed");
            if let Ok(header_value) = HeaderValue::from_str(&request_id) {
                response
                    .headers_mut()
                    .insert(HeaderName::from_static(REQUEST_ID_HEADER), header_value);
            }
            response
        })
        .instrument(span)
        .await
}
