//! Sign-in and sessions, and the machinery every later module stands on.

pub mod auth;
pub mod client_ip;
pub mod origin;
pub mod rate_limit;
pub mod seller;
pub mod session;

pub use seller::{Seller, get_seller};

use axum::Router;
use axum::routing::{get, post};

use crate::AppState;

/// The module's routes, as the `/api` router mounts them: `/me`, the
/// signed-in seller, and `/auth/logout`.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/me", get(seller::me))
        .route("/auth/logout", post(session::logout))
}

#[cfg(test)]
mod tests;
