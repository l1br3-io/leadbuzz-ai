//! The `lead_forms` row: a seller's one public form, made the first time the
//! seller asks for it, the slug its link carries, and whether it is on.

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use ts_rs::TS;
use uuid::Uuid;

use crate::AppError;
use crate::AppState;
use crate::identity::auth::CurrentSeller;

const BAD_SWITCH: &str = "send a JSON body with enabled, true or false";

/// How many random bytes a slug is made of. Twelve encode to sixteen
/// base64url characters exactly, so there is no padding to cut off the end.
const SLUG_BYTES: usize = 12;

/// A seller's form, as its row holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LeadForm {
    pub seller_id: Uuid,
    pub slug: String,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// What `GET /api/form` answers: where the seller's form is, and whether it
/// is on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export_to = "FormSettings.ts")]
pub struct FormSettings {
    pub slug: String,
    /// The form's page on this origin: `/f/`, then the slug.
    pub path: String,
    pub enabled: bool,
}

/// What `PATCH /api/form` is sent: whether the form is on.
#[derive(Debug, Deserialize, TS)]
#[ts(export_to = "FormSwitch.ts")]
pub struct FormSwitch {
    pub enabled: bool,
}

/// A fresh slug: random bytes in base64url, which is a letter, a digit, `-`,
/// or `_` in every character.
pub(super) fn a_slug() -> Result<String, AppError> {
    let mut bytes = [0u8; SLUG_BYTES];
    getrandom::fill(&mut bytes)
        .map_err(|err| AppError::Internal(format!("random bytes were not available: {err}")))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// The seller's form, made now if the seller has none. Two asks racing for
/// one seller still leave one form, and both answer it: the seller is the
/// primary key, so the second insert writes nothing, and the read that
/// follows finds the first.
pub(super) async fn get_or_create(db: &PgPool, seller_id: Uuid) -> Result<LeadForm, AppError> {
    sqlx::query!(
        "INSERT INTO lead_forms (seller_id, slug) VALUES ($1, $2)
         ON CONFLICT (seller_id) DO NOTHING",
        seller_id,
        a_slug()?,
    )
    .execute(db)
    .await?;
    sqlx::query_as!(
        LeadForm,
        "SELECT seller_id, slug, enabled, created_at, updated_at
         FROM lead_forms WHERE seller_id = $1",
        seller_id,
    )
    .fetch_one(db)
    .await
    .map_err(AppError::from)
}

/// Switches the seller's form on or off, and returns it as it is now. `None`
/// when the seller has no form: one is made by asking for it, never by
/// switching it.
pub(super) async fn set_enabled(
    db: &PgPool,
    seller_id: Uuid,
    enabled: bool,
) -> Result<Option<LeadForm>, AppError> {
    sqlx::query_as!(
        LeadForm,
        "UPDATE lead_forms SET enabled = $2, updated_at = now()
         WHERE seller_id = $1
         RETURNING seller_id, slug, enabled, created_at, updated_at",
        seller_id,
        enabled,
    )
    .fetch_optional(db)
    .await
    .map_err(AppError::from)
}

/// Handles `GET /api/form`: the signed-in seller's form, made now if the
/// seller has none. The page composes the link from the browser's own origin
/// and the path.
pub(super) async fn settings(
    State(state): State<AppState>,
    CurrentSeller(seller): CurrentSeller,
) -> Result<Json<FormSettings>, AppError> {
    let form = get_or_create(&state.db, seller.id).await?;
    let path = format!("/f/{}", form.slug);

    Ok(Json(FormSettings {
        slug: form.slug,
        path,
        enabled: form.enabled,
    }))
}

/// Handles `PATCH /api/form`: the signed-in seller's form is switched on or
/// off, and the answer is 204.
pub(super) async fn switch(
    State(state): State<AppState>,
    CurrentSeller(seller): CurrentSeller,
    payload: Result<Json<FormSwitch>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let Json(switch) = payload.map_err(|_| AppError::Validation(BAD_SWITCH.to_owned()))?;

    set_enabled(&state.db, seller.id, switch.enabled)
        .await?
        .ok_or(AppError::NotFound)?;
    Ok(StatusCode::NO_CONTENT)
}
