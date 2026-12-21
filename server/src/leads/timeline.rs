//! The card's timeline: its status events and its notes, and the one way each
//! is written.

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{PgConnection, Postgres};
use ts_rs::TS;
use uuid::Uuid;

use super::intake::Source;
use super::lead::{Lead, Status};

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
    Note {
        id: Uuid,
        at: DateTime<Utc>,
        author: Author,
        body: String,
        updated_at: DateTime<Utc>,
    },
}

impl TimelineItem {
    /// When the entry happened.
    fn at(&self) -> DateTime<Utc> {
        match self {
            Self::Arrived { at, .. } | Self::Status { at, .. } | Self::Note { at, .. } => *at,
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
    let notes = sqlx::query!(
        r#"SELECT id, author as "author: Author", body, created_at, updated_at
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
        .chain(notes.into_iter().map(|note| TimelineItem::Note {
            id: note.id,
            at: note.created_at,
            author: note.author,
            body: note.body,
            updated_at: note.updated_at,
        }))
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
