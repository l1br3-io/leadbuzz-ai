//! The lead card and the inbox: one intake contract for every source, the
//! card's status timeline, and its notes.

use axum::Router;
use axum::routing::get;

use crate::AppState;

pub mod intake;
pub mod lead;
pub mod phone;
pub mod timeline;

pub use lead::{LeadCounts, LeadItem, LeadPage, Status};

/// The module's routes, as the `/api` router mounts them: `/leads`, the
/// signed-in seller's inbox.
pub fn routes() -> Router<AppState> {
    Router::new().route("/leads", get(lead::list))
}

#[cfg(test)]
mod tests;
