//! The public lead form: the one page a seller's leads fill in, the link to
//! it, and the submissions that become cards.

use axum::Router;
use axum::routing::get;

use crate::AppState;

mod form;

/// The module's routes, as the `/api` router mounts them: `/form`, the
/// signed-in seller's form, read and switched on or off.
pub fn routes() -> Router<AppState> {
    Router::new().route("/form", get(form::settings).patch(form::switch))
}

#[cfg(test)]
mod tests;
