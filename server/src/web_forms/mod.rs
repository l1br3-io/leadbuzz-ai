//! The public lead form: the one page a seller's leads fill in, the link to
//! it, and the submissions that become cards.

use axum::Router;
use axum::routing::{get, post};

use crate::AppState;

mod form;
mod submit;

/// The module's routes, as the `/api` router mounts them: `/form`, the
/// signed-in seller's form, read and switched on or off; and the public form
/// page's read and submit, which anyone may ask.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/form", get(form::settings).patch(form::switch))
        .route("/public/forms/{slug}", get(submit::page))
        .route("/public/forms/{slug}/leads", post(submit::submit))
}

#[cfg(test)]
mod tests;
