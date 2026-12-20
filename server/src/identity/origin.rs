//! The Origin check: a request under `/api` that changes state must come from
//! the app's own origin.

use axum::extract::{Request, State};
use axum::http::{Method, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::AppState;
use crate::error::AppError;

/// These methods do not change state, so they pass without an `Origin`.
const SAFE_METHODS: [Method; 3] = [Method::GET, Method::HEAD, Method::OPTIONS];

/// The state-changing paths that carry their own proof instead of an `Origin`:
/// Google's CSRF token, and a signature `meta-lead-ads` will add. Written as
/// the `/api` router sees them, since `nest` strips the prefix first.
const EXEMPT: [(&Method, &str); 2] = [
    (&Method::POST, "/auth/google"),
    (&Method::POST, "/meta/webhook"),
];

/// Answers 403 `forbidden` unless a state-changing request carries our own
/// `Origin`, compared as exact strings.
pub async fn origin_check(State(state): State<AppState>, request: Request, next: Next) -> Response {
    if passes(&state, &request) {
        next.run(request).await
    } else {
        tracing::debug!(
            method = %request.method(),
            path = %request.uri().path(),
            "refused a state-changing request without our origin"
        );
        AppError::Forbidden.into_response()
    }
}

fn passes(state: &AppState, request: &Request) -> bool {
    if SAFE_METHODS.contains(request.method()) {
        return true;
    }
    let path = request.uri().path();
    if EXEMPT
        .iter()
        .any(|(method, exempt)| request.method() == method && path == *exempt)
    {
        return true;
    }
    // Exactly one Origin, equal to ours.
    let mut origins = request.headers().get_all(header::ORIGIN).iter();
    matches!(
        (origins.next(), origins.next()),
        (Some(origin), None) if origin.as_bytes() == state.config.public_origin.as_str().as_bytes()
    )
}
