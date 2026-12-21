//! The intake contract: what every source submits, and the one way a lead is
//! made.

use chrono::Utc;
use serde::Serialize;
use serde_json::json;
use sqlx::{PgConnection, Postgres};
use thiserror::Error;
use ts_rs::TS;
use uuid::Uuid;

use super::{phone::is_e164, timeline};
use crate::jobs;

/// The job written when a lead arrives, which `push` handles. Its payload is
/// `{ "lead_id", "seller_id" }`.
pub const ARRIVED: &str = "leads.arrived";

/// The most characters a lead's name may have.
pub const NAME_MAX_CHARS: usize = 100;
/// The most characters a lead's message may have.
pub const MESSAGE_MAX_CHARS: usize = 2000;
/// The most characters a campaign tag may have.
pub const CAMPAIGN_MAX_CHARS: usize = 100;
/// The most characters an external id may have.
pub const EXTERNAL_ID_MAX_CHARS: usize = 200;

/// Where a lead came from. A closed set: a new source is a change to this
/// module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export_to = "Source.ts")]
pub enum Source {
    WebForm,
    MetaLeadAd,
}

impl Source {
    /// The name the database and the API use.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WebForm => "web_form",
            Self::MetaLeadAd => "meta_lead_ad",
        }
    }

    /// The source of `name`, if it is one.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "web_form" => Some(Self::WebForm),
            "meta_lead_ad" => Some(Self::MetaLeadAd),
            _ => None,
        }
    }
}

// A source is stored as its name.
impl sqlx::Type<Postgres> for Source {
    fn type_info() -> sqlx::postgres::PgTypeInfo {
        <&str as sqlx::Type<Postgres>>::type_info()
    }
}

impl<'r> sqlx::Decode<'r, Postgres> for Source {
    fn decode(value: sqlx::postgres::PgValueRef<'r>) -> Result<Self, sqlx::error::BoxDynError> {
        let name = <&str as sqlx::Decode<'r, Postgres>>::decode(value)?;
        Self::from_name(name)
            .ok_or_else(|| format!("a source the app does not know: {name}").into())
    }
}

/// What every source submits. One shape for all of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboundLead {
    pub seller_id: Uuid,
    pub name: String,
    /// E.164, which [`ingest`] checks.
    pub phone: String,
    pub message: String,
    pub source: Source,
    pub campaign: Option<String>,
    pub external_id: Option<String>,
}

/// What [`ingest`] did with a lead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ingested {
    /// A new card, and one `leads.arrived` job on the same transaction.
    Created { lead_id: Uuid },
    /// The same submission delivered twice. Nothing was written.
    DeliveredTwice { lead_id: Uuid },
    /// The same person, while their card is still open. No new card and no
    /// event; a system note records what they sent this time.
    StillOpen { lead_id: Uuid },
}

/// What is wrong with a submitted lead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum InvalidLead {
    #[error("a name has 1 to 100 characters")]
    Name,
    #[error("a phone number starts with + and its country code, like +6591234567")]
    Phone,
    #[error("a message has at most 2000 characters")]
    Message,
    #[error("a campaign tag has at most 100 characters")]
    Campaign,
    #[error("an external id has at most 200 characters")]
    ExternalId,
}

/// Why an intake did not go through.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum LeadsError {
    /// The lead is not one the app can make a card of. Nothing was written.
    #[error(transparent)]
    Invalid(#[from] InvalidLead),
    #[error(transparent)]
    Job(#[from] jobs::JobError),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Inserts the lead or applies the dedupe rules, on the caller's transaction.
/// The caller commits. A collision between two simultaneous inserts is caught
/// here, so the caller's transaction stays usable.
pub async fn ingest(tx: &mut PgConnection, inbound: InboundLead) -> Result<Ingested, LeadsError> {
    validate(&inbound)?;

    loop {
        // The insert goes first, and the two unique indexes are the referee:
        // whatever is already there, a repeat of one submission or a person's
        // open card, makes this write nothing rather than fail.
        let inserted = sqlx::query_scalar!(
            r#"INSERT INTO leads (id, seller_id, name, phone, message, source, campaign, external_id)
               VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
               ON CONFLICT DO NOTHING
               RETURNING id"#,
            Uuid::now_v7(),
            inbound.seller_id,
            inbound.name,
            inbound.phone,
            inbound.message,
            inbound.source.as_str(),
            inbound.campaign,
            inbound.external_id,
        )
        .fetch_optional(&mut *tx)
        .await?;

        if let Some(lead_id) = inserted {
            jobs::enqueue(
                tx,
                ARRIVED,
                json!({ "lead_id": lead_id, "seller_id": inbound.seller_id }),
                Utc::now(),
            )
            .await?;
            return Ok(Ingested::Created { lead_id });
        }

        // Nothing was written, so one of the rules applies. The rules apply in
        // order: a repeat of this submission, then a card that is still open.
        if let Some(lead_id) = delivered_before(tx, &inbound).await? {
            return Ok(Ingested::DeliveredTwice { lead_id });
        }
        if let Some(lead_id) = open_card(tx, &inbound).await? {
            timeline::add_note(tx, lead_id, timeline::Author::System, &inbound.message).await?;
            return Ok(Ingested::StillOpen { lead_id });
        }

        // The card that was in the way closed in the meantime: its person may
        // have a new card, so the insert is tried again.
    }
}

/// The lead this submission was first delivered as, if it was.
async fn delivered_before(
    tx: &mut PgConnection,
    inbound: &InboundLead,
) -> Result<Option<Uuid>, sqlx::Error> {
    let Some(external_id) = inbound.external_id.as_deref() else {
        return Ok(None);
    };
    sqlx::query_scalar!(
        "SELECT id FROM leads WHERE seller_id = $1 AND source = $2 AND external_id = $3",
        inbound.seller_id,
        inbound.source.as_str(),
        external_id,
    )
    .fetch_optional(tx)
    .await
}

/// The person's card that is still open, if they have one.
async fn open_card(
    tx: &mut PgConnection,
    inbound: &InboundLead,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT id FROM leads
         WHERE seller_id = $1 AND phone = $2
           AND status IN ('new', 'contacted', 'qualified')",
        inbound.seller_id,
        inbound.phone,
    )
    .fetch_optional(tx)
    .await
}

/// Refuses what cannot be a card, so nothing is written for it. An unknown
/// source needs no check here: [`Source`] is a closed set, so there is no such
/// value to submit.
fn validate(inbound: &InboundLead) -> Result<(), LeadsError> {
    let name_chars = inbound.name.trim().chars().count();
    if !(1..=NAME_MAX_CHARS).contains(&name_chars) {
        return Err(InvalidLead::Name.into());
    }
    if !is_e164(&inbound.phone) {
        return Err(InvalidLead::Phone.into());
    }
    if inbound.message.chars().count() > MESSAGE_MAX_CHARS {
        return Err(InvalidLead::Message.into());
    }
    if let Some(campaign) = inbound.campaign.as_ref()
        && campaign.chars().count() > CAMPAIGN_MAX_CHARS
    {
        return Err(InvalidLead::Campaign.into());
    }
    if let Some(external_id) = inbound.external_id.as_ref()
        && external_id.chars().count() > EXTERNAL_ID_MAX_CHARS
    {
        return Err(InvalidLead::ExternalId.into());
    }
    Ok(())
}
