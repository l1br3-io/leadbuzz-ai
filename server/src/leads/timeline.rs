//! The card's timeline: its status events and its notes, and the one way each
//! is written.

use sqlx::PgConnection;
use uuid::Uuid;

/// Who wrote a note: the seller, or the app, recording what a person sent
/// again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Author {
    Seller,
    System,
}

impl Author {
    /// The name the database and the API use.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Seller => "seller",
            Self::System => "system",
        }
    }
}

/// Adds a note to a lead on the caller's transaction, and returns its id. The
/// caller has already checked that the lead is the caller's to write on.
pub async fn add_note(
    tx: &mut PgConnection,
    lead_id: Uuid,
    author: Author,
    body: &str,
) -> Result<Uuid, sqlx::Error> {
    let id = Uuid::now_v7();
    sqlx::query!(
        "INSERT INTO lead_notes (id, lead_id, author, body) VALUES ($1, $2, $3, $4)",
        id,
        lead_id,
        author.as_str(),
        body,
    )
    .execute(&mut *tx)
    .await?;
    Ok(id)
}
