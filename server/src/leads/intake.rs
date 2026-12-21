//! The intake contract: what every source submits, and the one way a lead is
//! made.

use chrono::Utc;
use serde_json::json;
use sqlx::PgConnection;
use thiserror::Error;
use uuid::Uuid;

use super::phone::is_e164;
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

/// Makes a new lead, on the caller's transaction: what cannot be a card is
/// refused before any write, then the row and one `leads.arrived` job. The
/// caller commits.
pub async fn ingest(tx: &mut PgConnection, inbound: InboundLead) -> Result<Ingested, LeadsError> {
    validate(&inbound)?;

    let lead_id = Uuid::now_v7();
    sqlx::query!(
        r#"INSERT INTO leads (id, seller_id, name, phone, message, source, campaign, external_id)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8)"#,
        lead_id,
        inbound.seller_id,
        inbound.name,
        inbound.phone,
        inbound.message,
        inbound.source.as_str(),
        inbound.campaign,
        inbound.external_id,
    )
    .execute(&mut *tx)
    .await?;

    jobs::enqueue(
        tx,
        ARRIVED,
        json!({ "lead_id": lead_id, "seller_id": inbound.seller_id }),
        Utc::now(),
    )
    .await?;

    Ok(Ingested::Created { lead_id })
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
