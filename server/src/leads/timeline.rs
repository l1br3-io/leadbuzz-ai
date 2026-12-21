//! The card's timeline: its status events and its notes, and the one way each
//! is written.

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{PgConnection, Postgres};
use thiserror::Error;
use ts_rs::TS;
use uuid::Uuid;

use super::intake::Source;
use super::lead::{Lead, Status};
use crate::AppError;

/// Who wrote a note: the seller, or the app, recording what a person sent
/// again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export_to = "Author.ts")]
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

    /// The author of `name`, if it is one.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "seller" => Some(Self::Seller),
            "system" => Some(Self::System),
            _ => None,
        }
    }
}

// An author is stored as its name.
impl sqlx::Type<Postgres> for Author {
    fn type_info() -> sqlx::postgres::PgTypeInfo {
        <&str as sqlx::Type<Postgres>>::type_info()
    }
}

impl<'r> sqlx::Decode<'r, Postgres> for Author {
    fn decode(value: sqlx::postgres::PgValueRef<'r>) -> Result<Self, sqlx::error::BoxDynError> {
        let name = <&str as sqlx::Decode<'r, Postgres>>::decode(value)?;
        Self::from_name(name)
            .ok_or_else(|| format!("an author the app does not know: {name}").into())
    }
}

/// A note, as the API sends it back and as a card's timeline shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export_to = "Note.ts")]
pub struct Note {
    pub id: Uuid,
    /// When the note was written.
    pub at: DateTime<Utc>,
    pub author: Author,
    pub body: String,
    /// When the note last changed, which an edit alone moves from `at`.
    pub updated_at: DateTime<Utc>,
}

/// One entry of a card's timeline: the lead's arrival, a change of its
/// status, or a note on it.
#[derive(Debug, Serialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export_to = "TimelineItem.ts")]
pub enum TimelineItem {
    /// The lead's arrival, which `created_at` of the lead records.
    Arrived {
        at: DateTime<Utc>,
        source: Source,
        campaign: Option<String>,
    },
    Status {
        at: DateTime<Utc>,
        from: Status,
        to: Status,
    },
    Note(Note),
}

impl TimelineItem {
    /// When the entry happened.
    fn at(&self) -> DateTime<Utc> {
        match self {
            Self::Arrived { at, .. } | Self::Status { at, .. } => *at,
            Self::Note(note) => note.at,
        }
    }
}

/// The lead's timeline: its arrival, then every status change and note by its
/// time, the earliest first. A status change that records where it came from
/// as nothing reads as a change from `new`.
pub(super) async fn of(
    tx: &mut PgConnection,
    lead: &Lead,
) -> Result<Vec<TimelineItem>, sqlx::Error> {
    let changes = sqlx::query!(
        r#"SELECT from_status as "from: Status", to_status as "to: Status", changed_at
           FROM lead_status_events
           WHERE lead_id = $1
           ORDER BY changed_at, id"#,
        lead.id,
    )
    .fetch_all(&mut *tx)
    .await?;
    let notes = sqlx::query_as!(
        Note,
        r#"SELECT id, created_at as "at", author as "author: Author", body, updated_at
           FROM lead_notes
           WHERE lead_id = $1
           ORDER BY created_at, id"#,
        lead.id,
    )
    .fetch_all(&mut *tx)
    .await?;

    let mut entries: Vec<TimelineItem> = changes
        .into_iter()
        .map(|change| TimelineItem::Status {
            at: change.changed_at,
            from: change.from.unwrap_or(Status::New),
            to: change.to,
        })
        .chain(notes.into_iter().map(TimelineItem::Note))
        .collect();
    // Stable, so a change and a note at one time stay in the order they were read.
    entries.sort_by_key(TimelineItem::at);

    let mut timeline = Vec::with_capacity(entries.len() + 1);
    timeline.push(TimelineItem::Arrived {
        at: lead.created_at,
        source: lead.source,
        campaign: lead.campaign.clone(),
    });
    timeline.extend(entries);
    Ok(timeline)
}

// The status.

/// The refusal of a change that would give one person two open cards.
pub const CARD_OPEN: &str = "this person already has an open card";

/// What setting a lead's status did.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Setting {
    /// The lead had another status: it has this one now, and one event
    /// records the change.
    Changed,
    /// The lead had the status already. Nothing was written.
    Unchanged,
}

/// Why a status could not be set.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum StatusError {
    /// The lead is closed, and its person has an open card: opening this one
    /// too is what the database's one-open-card index refuses.
    #[error("{CARD_OPEN}")]
    CardOpen,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

impl From<StatusError> for AppError {
    fn from(error: StatusError) -> Self {
        match error {
            StatusError::CardOpen => Self::Validation(CARD_OPEN.to_owned()),
            StatusError::Database(error) => Self::from(error),
        }
    }
}

/// Sets the status of the seller's lead, the one way a status changes. A
/// status the lead already has writes nothing. Any other is the lead's update
/// and one status event, on the caller's transaction, which the caller
/// commits. `None` when the seller has no such lead.
pub async fn set_status(
    tx: &mut PgConnection,
    seller_id: Uuid,
    lead_id: Uuid,
    to: Status,
) -> Result<Option<Setting>, StatusError> {
    // Locked, so two changes of one lead read each other's writes.
    let from = sqlx::query_scalar!(
        r#"SELECT status as "status: Status" FROM leads
           WHERE seller_id = $1 AND id = $2
           FOR UPDATE"#,
        seller_id,
        lead_id,
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(from) = from else {
        return Ok(None);
    };
    if from == to {
        return Ok(Some(Setting::Unchanged));
    }

    let written = sqlx::query!(
        "UPDATE leads SET status = $2, updated_at = now() WHERE id = $1",
        lead_id,
        to.as_str(),
    )
    .execute(&mut *tx)
    .await;
    // The one index this update can collide with is the one that keeps a
    // person to a single open card. After a failed statement the transaction
    // is over: the caller lets it roll back.
    if let Err(error) = written {
        return Err(
            match error
                .as_database_error()
                .is_some_and(|e| e.is_unique_violation())
            {
                true => StatusError::CardOpen,
                false => StatusError::Database(error),
            },
        );
    }
    sqlx::query!(
        "INSERT INTO lead_status_events (id, lead_id, from_status, to_status)
         VALUES ($1, $2, $3, $4)",
        Uuid::now_v7(),
        lead_id,
        from.as_str(),
        to.as_str(),
    )
    .execute(&mut *tx)
    .await?;
    Ok(Some(Setting::Changed))
}

// Notes.

/// The most characters a note has, once trimmed.
pub const NOTE_MAX_CHARS: usize = 2000;

/// The refusal of a body that is not a note.
pub const BAD_BODY: &str = "a note has 1 to 2000 characters";

/// Why a note could not be written as asked.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum NoteError {
    /// The body has no character once trimmed, or more than
    /// [`NOTE_MAX_CHARS`]. Nothing was written.
    #[error("{BAD_BODY}")]
    NotABody,
    /// The lead is not the seller's, or it has no such note. The two are one
    /// answer, so that another seller's notes stay uncounted.
    #[error("not found")]
    NoSuch,
    /// The note is the app's record of a repeat submission. It stays as it
    /// was written.
    #[error("a system note stays as it was written")]
    System,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

impl From<NoteError> for AppError {
    fn from(error: NoteError) -> Self {
        match error {
            NoteError::NotABody => Self::Validation(BAD_BODY.to_owned()),
            NoteError::NoSuch => Self::NotFound,
            NoteError::System => Self::Forbidden,
            NoteError::Database(error) => Self::from(error),
        }
    }
}

/// The body of a note: what was sent, trimmed. It is refused when what is
/// left is not one to [`NOTE_MAX_CHARS`] characters.
pub fn normalize_body(raw: &str) -> Result<String, NoteError> {
    let body = raw.trim();
    if body.is_empty() || body.chars().count() > NOTE_MAX_CHARS {
        return Err(NoteError::NotABody);
    }
    Ok(body.to_owned())
}

/// Whether `lead_id` is a lead of the seller's, with the lead's row locked for
/// the transaction: a write on a lead starts here.
pub(super) async fn the_sellers_lead(
    tx: &mut PgConnection,
    seller_id: Uuid,
    lead_id: Uuid,
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query_scalar!(
        "SELECT 1 FROM leads WHERE id = $1 AND seller_id = $2 FOR UPDATE",
        lead_id,
        seller_id,
    )
    .fetch_optional(&mut *tx)
    .await?
    .is_some())
}

/// The note `note_id` of the lead `lead_id`, locked for the transaction.
async fn the_note(tx: &mut PgConnection, lead_id: Uuid, note_id: Uuid) -> Result<Note, NoteError> {
    sqlx::query_as!(
        Note,
        r#"SELECT id, created_at as "at", author as "author: Author", body, updated_at
           FROM lead_notes
           WHERE id = $1 AND lead_id = $2
           FOR UPDATE"#,
        note_id,
        lead_id,
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(NoteError::NoSuch)
}

/// Adds a note to a lead on the caller's transaction, and returns the note.
/// The caller has already checked that the lead is the caller's to write on.
pub async fn add_note(
    tx: &mut PgConnection,
    lead_id: Uuid,
    author: Author,
    body: &str,
) -> Result<Note, sqlx::Error> {
    sqlx::query_as!(
        Note,
        r#"INSERT INTO lead_notes (id, lead_id, author, body)
           VALUES ($1, $2, $3, $4)
           RETURNING id, created_at as "at", author as "author: Author", body, updated_at"#,
        Uuid::now_v7(),
        lead_id,
        author.as_str(),
        body,
    )
    .fetch_one(&mut *tx)
    .await
}

/// Rewrites the seller's note on a lead, on the caller's transaction, and
/// returns it as it is now.
pub async fn edit_note(
    tx: &mut PgConnection,
    seller_id: Uuid,
    lead_id: Uuid,
    note_id: Uuid,
    body: &str,
) -> Result<Note, NoteError> {
    if !the_sellers_lead(tx, seller_id, lead_id).await? {
        return Err(NoteError::NoSuch);
    }
    let note = the_note(tx, lead_id, note_id).await?;
    if note.author == Author::System {
        return Err(NoteError::System);
    }
    sqlx::query_as!(
        Note,
        r#"UPDATE lead_notes SET body = $1, updated_at = now()
           WHERE id = $2
           RETURNING id, created_at as "at", author as "author: Author", body, updated_at"#,
        body,
        note_id,
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(NoteError::NoSuch)
}

/// Deletes the seller's note from a lead, on the caller's transaction.
pub async fn delete_note(
    tx: &mut PgConnection,
    seller_id: Uuid,
    lead_id: Uuid,
    note_id: Uuid,
) -> Result<(), NoteError> {
    if !the_sellers_lead(tx, seller_id, lead_id).await? {
        return Err(NoteError::NoSuch);
    }
    let note = the_note(tx, lead_id, note_id).await?;
    if note.author == Author::System {
        return Err(NoteError::System);
    }
    sqlx::query!("DELETE FROM lead_notes WHERE id = $1", note_id)
        .execute(&mut *tx)
        .await?;
    Ok(())
}
