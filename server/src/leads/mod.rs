//! The lead card and the inbox: one intake contract for every source, the
//! card's status timeline, and its notes.

use axum::Router;
use axum::routing::{get, patch, post};

use crate::AppState;

pub mod intake;
pub mod lead;
pub mod phone;
pub mod timeline;

pub use lead::{Lead, LeadCounts, LeadItem, LeadPage, Status, get_lead};

/// The module's routes, as the `/api` router mounts them: `/leads`, the
/// signed-in seller's inbox; `/leads/{id}`, one of its cards, where its
/// status changes too; and the notes under it.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/leads", get(lead::list))
        .route("/leads/{id}", get(lead::card).patch(lead::change_status))
        .route("/leads/{id}/notes", post(lead::add_note))
        .route(
            "/leads/{id}/notes/{note_id}",
            patch(lead::edit_note).delete(lead::delete_note),
        )
}

#[cfg(test)]
mod tests;
