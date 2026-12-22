//! The public endpoints of a seller's form: what the page reads, and what a
//! lead submits to it.

use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::rejection::PathRejection;
use axum::extract::{Extension, Path, State};
use axum::http::HeaderValue;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use ts_rs::TS;
use uuid::Uuid;

use crate::AppError;
use crate::AppState;
use crate::identity::client_ip::ClientIp;
use crate::identity::rate_limit::RateLimiter;
use crate::leads::intake::{InboundLead, InvalidLead, LeadsError, Source, ingest};
use crate::leads::phone::normalize_phone;

const BAD_SUBMISSION: &str =
    "send a JSON body with name, phone, message, submission_id, and company";
/// What a submitter whose phone has no country code is told.
const BAD_PHONE: &str = "Include the country code, for example +65 9123 4567";
/// How many submissions one address may make to one form in a minute.
const SUBMIT_LIMIT: u32 = 10;
const MINUTE: Duration = Duration::from_secs(60);

/// What `GET /api/public/forms/:slug` answers: whose form the page is, and
/// the id of this page view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export_to = "FormPage.ts")]
pub struct FormPage {
    pub seller_name: String,
    /// This page view's id. The submit sends it back as the lead's external
    /// id, so a double tap writes one card.
    pub submission_id: Uuid,
}

/// One public submission. `submission_id` is the page view's id and becomes
/// the lead's external id, so a double tap writes one card.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, TS)]
#[ts(export_to = "Submission.ts")]
pub struct Submission {
    pub name: String,
    pub phone: String,
    pub message: String,
    pub submission_id: Uuid,
    /// The honeypot, a field the page hides: a person never fills it, and a
    /// fill is dropped.
    pub company: String,
}

/// The seller whose form is at `slug`, their id and then their name, when
/// the form exists and is on. `None` for an unknown slug and for a form that
/// is off alike: the two are one answer. Of the seller, the email is never
/// read: it is not the public's.
pub(super) async fn the_seller_of(
    db: &mut PgConnection,
    slug: &str,
) -> Result<Option<(Uuid, String)>, AppError> {
    sqlx::query!(
        "SELECT sellers.id, sellers.name FROM lead_forms
         JOIN sellers ON sellers.id = lead_forms.seller_id
         WHERE lead_forms.slug = $1 AND lead_forms.enabled",
        slug,
    )
    .fetch_optional(db)
    .await
    .map(|seller| seller.map(|seller| (seller.id, seller.name)))
    .map_err(AppError::from)
}

/// Handles `GET /api/public/forms/:slug`: what the page needs. The id is
/// fresh on every call, so the answer is for the one page view that asked,
/// and nothing may store it.
pub(super) async fn page(
    State(state): State<AppState>,
    slug: Result<Path<String>, PathRejection>,
) -> Result<Response, AppError> {
    let Path(slug) = slug.map_err(|_| AppError::NotFound)?;
    let mut conn = state.db.acquire().await?;
    let (_, seller_name) = the_seller_of(&mut conn, &slug)
        .await?
        .ok_or(AppError::NotFound)?;
    let body = FormPage {
        seller_name,
        submission_id: Uuid::now_v7(),
    };

    Ok((
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Json(body),
    )
        .into_response())
}

/// Handles `POST /api/public/forms/:slug/leads`. All three results of the
/// intake are one answer, 202: a submitter never learns whether their number
/// is already in the inbox.
pub(super) async fn submit(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Extension(limiter): Extension<Arc<RateLimiter>>,
    slug: Result<Path<String>, PathRejection>,
    payload: Result<Json<Submission>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let Path(slug) = slug.map_err(|_| AppError::NotFound)?;

    // The limit is the first thing a submission meets, and every submission
    // counts, whatever it holds: one refused reaches neither the form, nor
    // the honeypot, nor the intake.
    if let Some(retry_after) = limiter.check(&format!("form/{slug}/{ip}"), SUBMIT_LIMIT, MINUTE) {
        return Err(AppError::TooManyRequests { retry_after });
    }

    let mut tx = state.db.begin().await?;

    // The form comes first, whatever the body holds: an unknown slug and a
    // form that is off answer 404 on this route as on the page's read.
    let Some((seller_id, _)) = the_seller_of(&mut tx, &slug).await? else {
        return Err(AppError::NotFound);
    };
    let Json(submission) = payload.map_err(|_| AppError::Validation(BAD_SUBMISSION.to_owned()))?;

    // A person never sees the honeypot's field, so a fill is a bot's. It is
    // answered like a success and dropped, before the rest is read.
    if !submission.company.is_empty() {
        return Ok(StatusCode::ACCEPTED);
    }

    // The name and the message are typed on a phone, whose keyboard leaves
    // spaces at their ends: what is measured is what is stored.
    let inbound = InboundLead {
        seller_id,
        name: submission.name.trim().to_owned(),
        phone: normalize_phone(&submission.phone),
        message: submission.message.trim().to_owned(),
        source: Source::WebForm,
        campaign: None,
        external_id: Some(submission.submission_id.to_string()),
    };
    match ingest(&mut tx, inbound).await {
        Ok(_) => {}
        // The intake's own refusal is the form's too, and its check runs
        // before any write. The phone is told in the form's words; the rest
        // in the intake's, which name their field.
        Err(LeadsError::Invalid(InvalidLead::Phone)) => {
            return Err(AppError::Validation(BAD_PHONE.to_owned()));
        }
        Err(LeadsError::Invalid(field)) => {
            return Err(AppError::Validation(field.to_string()));
        }
        Err(LeadsError::Job(cause)) => {
            return Err(AppError::Internal(format!(
                "the lead's arrival was not queued: {cause}"
            )));
        }
        Err(LeadsError::Database(cause)) => return Err(cause.into()),
    }
    tx.commit().await?;

    Ok(StatusCode::ACCEPTED)
}
