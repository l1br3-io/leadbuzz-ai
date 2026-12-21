//! A lead as the API shows it: the pages of the inbox, a lead's card, the
//! change of its status, and its notes.

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool, Postgres};
use ts_rs::TS;
use uuid::Uuid;

use super::intake::Source;
use super::timeline::{self, Author, Note, Setting, TimelineItem};
use crate::AppError;
use crate::AppState;
use crate::identity::auth::CurrentSeller;

/// Leads to a page unless the caller asks for another number.
const DEFAULT_LIMIT: u16 = 50;
/// The most leads to a page.
const MAX_LIMIT: u16 = 100;

const BAD_STATUS: &str = "status is one of new, contacted, qualified, won, lost";
const BAD_LIMIT: &str = "limit is a whole number from 1 to 100";
const BAD_CURSOR: &str = "the cursor is not one the app issued";

/// Where a lead is in the seller's follow-up. Five, and a change from any one
/// to any other is the seller's to make.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export_to = "Status.ts")]
pub enum Status {
    New,
    Contacted,
    Qualified,
    Won,
    Lost,
}

impl Status {
    /// The name the database and the API use.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Contacted => "contacted",
            Self::Qualified => "qualified",
            Self::Won => "won",
            Self::Lost => "lost",
        }
    }

    /// The status of `name`, if it is one.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "new" => Some(Self::New),
            "contacted" => Some(Self::Contacted),
            "qualified" => Some(Self::Qualified),
            "won" => Some(Self::Won),
            "lost" => Some(Self::Lost),
            _ => None,
        }
    }
}

// A status is stored as its name.
impl sqlx::Type<Postgres> for Status {
    fn type_info() -> sqlx::postgres::PgTypeInfo {
        <&str as sqlx::Type<Postgres>>::type_info()
    }
}

impl<'r> sqlx::Decode<'r, Postgres> for Status {
    fn decode(value: sqlx::postgres::PgValueRef<'r>) -> Result<Self, sqlx::error::BoxDynError> {
        let name = <&str as sqlx::Decode<'r, Postgres>>::decode(value)?;
        Self::from_name(name)
            .ok_or_else(|| format!("a status the app does not know: {name}").into())
    }
}

/// A lead as a list shows it: who, how to reach them, where they came from,
/// and where they are.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export_to = "LeadItem.ts")]
pub struct LeadItem {
    pub id: Uuid,
    pub name: String,
    pub phone: String,
    pub source: Source,
    pub campaign: Option<String>,
    pub status: Status,
    pub created_at: DateTime<Utc>,
}

/// How many of the seller's leads are in each status, whatever the list is
/// filtered to. The client sees each as a plain number, which is what JSON
/// carries a count as.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export_to = "LeadCounts.ts")]
pub struct LeadCounts {
    #[ts(type = "number")]
    pub new: i64,
    #[ts(type = "number")]
    pub contacted: i64,
    #[ts(type = "number")]
    pub qualified: i64,
    #[ts(type = "number")]
    pub won: i64,
    #[ts(type = "number")]
    pub lost: i64,
}

/// One page of the inbox.
#[derive(Debug, Serialize, TS)]
#[ts(export_to = "LeadPage.ts")]
pub struct LeadPage {
    pub leads: Vec<LeadItem>,
    /// What asks for the rest of the list, and `None` on the page that holds
    /// its last lead.
    pub next_cursor: Option<String>,
    pub counts: LeadCounts,
}

/// A lead in full: the list's lead, with what the person wrote and when the
/// card last changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export_to = "Lead.ts")]
pub struct Lead {
    pub id: Uuid,
    pub name: String,
    pub phone: String,
    pub source: Source,
    pub campaign: Option<String>,
    pub status: Status,
    pub created_at: DateTime<Utc>,
    pub message: String,
    /// When the lead was made, or its status last changed.
    pub updated_at: DateTime<Utc>,
}

/// A lead's card: the lead, and what happened to it.
#[derive(Debug, Serialize, TS)]
#[ts(export_to = "LeadCard.ts")]
pub struct LeadCard {
    #[serde(flatten)]
    pub lead: Lead,
    /// In time order, the arrival first.
    pub timeline: Vec<TimelineItem>,
}

/// What `q` of a search becomes: a pattern for the name, and its digits for
/// the phone.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Search {
    /// `q` between two percents, with a percent or an underscore in it taken
    /// as itself.
    pub(super) pattern: String,
    /// The digits of `q`, between two percents. `None` when `q` has none,
    /// since every phone would match an empty pattern.
    pub(super) digits: Option<String>,
}

impl Search {
    pub(super) fn new(q: &str) -> Self {
        let pattern = q
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let digits: String = q.chars().filter(char::is_ascii_digit).collect();
        Self {
            pattern: format!("%{pattern}%"),
            digits: (!digits.is_empty()).then(|| format!("%{digits}%")),
        }
    }
}

/// Where a row sits in the list, so the page after it can start there: its
/// time and id in base64url, which says nothing to a client that reads it.
pub(super) fn encode_cursor(at: DateTime<Utc>, id: Uuid) -> String {
    let at = at.to_rfc3339_opts(SecondsFormat::Micros, true);
    URL_SAFE_NO_PAD.encode(format!("{at}|{id}"))
}

/// The position a cursor carries, if the app issued it.
pub(super) fn decode_cursor(cursor: &str) -> Option<(DateTime<Utc>, Uuid)> {
    let decoded = URL_SAFE_NO_PAD.decode(cursor).ok()?;
    let text = std::str::from_utf8(&decoded).ok()?;
    let (at, id) = text.split_once('|')?;
    let at = DateTime::parse_from_rfc3339(at).ok()?.to_utc();
    Some((at, id.parse().ok()?))
}

/// What one page of a seller's inbox asks for.
struct PageQuery<'a> {
    status: Option<Status>,
    search: Option<&'a Search>,
    /// The last lead of the page before, which this page's leads come after.
    after: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
}

/// One page of the seller's leads, newest first, and a count per status that
/// no filter changes.
async fn page(db: &PgPool, seller_id: Uuid, query: PageQuery<'_>) -> Result<LeadPage, sqlx::Error> {
    // One lead more than asked for tells whether a page follows.
    let mut leads = sqlx::query_as!(
        LeadItem,
        r#"SELECT id, name, phone, campaign, created_at,
                  source as "source: Source", status as "status: Status"
           FROM leads
           WHERE seller_id = $1
             AND ($2::text IS NULL OR status = $2)
             AND ($3::text IS NULL
                  OR name ILIKE $3
                  OR ($4::text IS NOT NULL
                      AND regexp_replace(phone, '[^0-9]', '', 'g') ILIKE $4))
             AND ($5::timestamptz IS NULL
                  OR created_at < $5
                  OR (created_at = $5 AND id < $6))
           ORDER BY created_at DESC, id DESC
           LIMIT $7"#,
        seller_id,
        query.status.map(Status::as_str),
        query.search.map(|search| search.pattern.as_str()),
        query.search.and_then(|search| search.digits.as_deref()),
        query.after.map(|(at, _)| at),
        query.after.map(|(_, id)| id),
        query.limit + 1,
    )
    .fetch_all(db)
    .await?;

    let more = leads.len() as i64 > query.limit;
    leads.truncate(query.limit as usize);
    let next_cursor = if more {
        leads
            .last()
            .map(|lead| encode_cursor(lead.created_at, lead.id))
    } else {
        None
    };

    let counts = sqlx::query_as!(
        LeadCounts,
        r#"SELECT count(*) FILTER (WHERE status = $2) AS "new!",
                  count(*) FILTER (WHERE status = $3) AS "contacted!",
                  count(*) FILTER (WHERE status = $4) AS "qualified!",
                  count(*) FILTER (WHERE status = $5) AS "won!",
                  count(*) FILTER (WHERE status = $6) AS "lost!"
           FROM leads WHERE seller_id = $1"#,
        seller_id,
        Status::New.as_str(),
        Status::Contacted.as_str(),
        Status::Qualified.as_str(),
        Status::Won.as_str(),
        Status::Lost.as_str(),
    )
    .fetch_one(db)
    .await?;

    Ok(LeadPage {
        leads,
        next_cursor,
        counts,
    })
}

/// What `GET /api/leads` may be asked: one status, a search, where to start,
/// and how many leads to a page.
#[derive(Deserialize)]
pub(super) struct ListQuery {
    status: Option<String>,
    q: Option<String>,
    cursor: Option<String>,
    limit: Option<u16>,
}

/// Handles `GET /api/leads`: one page of the signed-in seller's leads.
pub(super) async fn list(
    State(state): State<AppState>,
    CurrentSeller(seller): CurrentSeller,
    query: Result<Query<ListQuery>, QueryRejection>,
) -> Result<Json<LeadPage>, AppError> {
    // Only `limit` can fail to parse: the rest are text.
    let Query(query) = query.map_err(|_| AppError::Validation(BAD_LIMIT.to_owned()))?;
    let limit = match query.limit {
        Some(limit) if (1..=MAX_LIMIT).contains(&limit) => limit,
        Some(_) => return Err(AppError::Validation(BAD_LIMIT.to_owned())),
        None => DEFAULT_LIMIT,
    };
    let status = match query.status {
        None => None,
        Some(status) => Some(
            Status::from_name(&status)
                .ok_or_else(|| AppError::Validation(BAD_STATUS.to_owned()))?,
        ),
    };
    let after = match query.cursor {
        None => None,
        Some(cursor) => Some(
            decode_cursor(&cursor).ok_or_else(|| AppError::Validation(BAD_CURSOR.to_owned()))?,
        ),
    };
    let search = query.q.as_deref().map(Search::new);

    Ok(Json(
        page(
            &state.db,
            seller.id,
            PageQuery {
                status,
                search: search.as_ref(),
                after,
                limit: i64::from(limit),
            },
        )
        .await?,
    ))
}

/// The lead `lead_id` of the seller `seller_id`, read on `tx`. `None` when the
/// seller has no such lead, whoever else does: that is the one answer another
/// seller's lead gets.
pub async fn get_lead(
    tx: &mut PgConnection,
    seller_id: Uuid,
    lead_id: Uuid,
) -> Result<Option<Lead>, sqlx::Error> {
    sqlx::query_as!(
        Lead,
        r#"SELECT id, name, phone, campaign, created_at, message, updated_at,
                  source as "source: Source", status as "status: Status"
           FROM leads
           WHERE seller_id = $1 AND id = $2"#,
        seller_id,
        lead_id,
    )
    .fetch_optional(&mut *tx)
    .await
}

/// Handles `GET /api/leads/{id}`: the signed-in seller's lead and its
/// timeline. An id that is not one of the seller's leads answers 404, whether
/// it is another seller's, nobody's, or not an id at all.
pub(super) async fn card(
    State(state): State<AppState>,
    CurrentSeller(seller): CurrentSeller,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<LeadCard>, AppError> {
    let Path(lead_id) = id.map_err(|_| AppError::NotFound)?;
    let mut conn = state.db.acquire().await?;
    let lead = get_lead(&mut conn, seller.id, lead_id)
        .await?
        .ok_or(AppError::NotFound)?;
    let timeline = timeline::of(&mut conn, &lead).await?;

    Ok(Json(LeadCard { lead, timeline }))
}

/// What `PATCH /api/leads/{id}` is sent: the status to change to.
#[derive(Debug, Deserialize, TS)]
#[ts(export_to = "StatusChange.ts")]
pub struct StatusChange {
    pub status: Status,
}

/// Handles `PATCH /api/leads/{id}`: the signed-in seller's lead takes a new
/// status. It answers 204 whether the status was new to the lead or the one it
/// had, since either way the lead has it now. An id that is not one of the
/// seller's leads answers 404, as on the card.
pub(super) async fn change_status(
    State(state): State<AppState>,
    CurrentSeller(seller): CurrentSeller,
    id: Result<Path<Uuid>, PathRejection>,
    payload: Result<Json<StatusChange>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    // The body is one field, and it fails to parse when it is not one of the five.
    let Json(change) = payload.map_err(|_| AppError::Validation(BAD_STATUS.to_owned()))?;
    let Path(lead_id) = id.map_err(|_| AppError::NotFound)?;
    let mut tx = state.db.begin().await?;
    match timeline::set_status(&mut tx, seller.id, lead_id, change.status).await? {
        Some(Setting::Changed) => tx.commit().await?,
        Some(Setting::Unchanged) => {}
        None => return Err(AppError::NotFound),
    }
    Ok(StatusCode::NO_CONTENT)
}

/// What `POST /api/leads/{id}/notes` and a note's `PATCH` are sent: the
/// note's body.
#[derive(Debug, Deserialize, TS)]
#[ts(export_to = "NoteBody.ts")]
pub struct NoteBody {
    pub body: String,
}

/// The ids in the path of a note: its lead's, and its own.
#[derive(Debug, Deserialize)]
pub(super) struct NotePath {
    id: Uuid,
    note_id: Uuid,
}

/// The body that was sent, trimmed and checked, or 422 for whatever was wrong
/// with it.
fn a_body(payload: Result<Json<NoteBody>, JsonRejection>) -> Result<String, AppError> {
    let Json(sent) = payload.map_err(|_| AppError::Validation(timeline::BAD_BODY.to_owned()))?;
    Ok(timeline::normalize_body(&sent.body)?)
}

/// Handles `POST /api/leads/{id}/notes`: a note of the signed-in seller's is
/// added to the lead, and comes back as the card shows it.
pub(super) async fn add_note(
    State(state): State<AppState>,
    CurrentSeller(seller): CurrentSeller,
    id: Result<Path<Uuid>, PathRejection>,
    payload: Result<Json<NoteBody>, JsonRejection>,
) -> Result<(StatusCode, Json<Note>), AppError> {
    let body = a_body(payload)?;
    let Path(lead_id) = id.map_err(|_| AppError::NotFound)?;
    let mut tx = state.db.begin().await?;
    if !timeline::the_sellers_lead(&mut tx, seller.id, lead_id).await? {
        return Err(AppError::NotFound);
    }
    let note = timeline::add_note(&mut tx, lead_id, Author::Seller, &body).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(note)))
}

/// Handles `PATCH /api/leads/{id}/notes/{note_id}`: the signed-in seller's
/// own note says something else, and comes back as it is now.
pub(super) async fn edit_note(
    State(state): State<AppState>,
    CurrentSeller(seller): CurrentSeller,
    path: Result<Path<NotePath>, PathRejection>,
    payload: Result<Json<NoteBody>, JsonRejection>,
) -> Result<Json<Note>, AppError> {
    let body = a_body(payload)?;
    let Path(path) = path.map_err(|_| AppError::NotFound)?;
    let mut tx = state.db.begin().await?;
    let note = timeline::edit_note(&mut tx, seller.id, path.id, path.note_id, &body).await?;
    tx.commit().await?;
    Ok(Json(note))
}

/// Handles `DELETE /api/leads/{id}/notes/{note_id}`: the signed-in seller's
/// own note goes.
pub(super) async fn delete_note(
    State(state): State<AppState>,
    CurrentSeller(seller): CurrentSeller,
    path: Result<Path<NotePath>, PathRejection>,
) -> Result<StatusCode, AppError> {
    let Path(path) = path.map_err(|_| AppError::NotFound)?;
    let mut tx = state.db.begin().await?;
    timeline::delete_note(&mut tx, seller.id, path.id, path.note_id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
