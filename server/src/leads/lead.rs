//! A lead as the API lists it, and the pages of the inbox.

use axum::Json;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Postgres};
use ts_rs::TS;
use uuid::Uuid;

use super::intake::Source;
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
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
