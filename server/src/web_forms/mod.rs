//! The public lead form: the one page a seller's leads fill in, the link to
//! it, and the submissions that become cards.

use std::sync::Arc;

use axum::routing::{get, post};
use axum::{Extension, Router};

use crate::AppState;
use crate::identity::rate_limit::RateLimiter;

mod form;
mod submit;

/// The module's routes, as the `/api` router mounts them: `/form`, the
/// signed-in seller's form, read and switched on or off; and the public form
/// page's read and submit, which anyone may ask.
///
/// The limiter rides as an `Extension`, as `identity`'s services do, so
/// `AppState` stays what `foundation` defined and a test builds the router
/// with its own.
pub fn routes(limiter: Arc<RateLimiter>) -> Router<AppState> {
    Router::new()
        .route("/form", get(form::settings).patch(form::switch))
        .route("/public/forms/{slug}", get(submit::page))
        .route("/public/forms/{slug}/leads", post(submit::submit))
        .layer(Extension(limiter))
}

#[cfg(test)]
mod tests;
