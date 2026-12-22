//! The public endpoints of a seller's form: what the page reads, and what a
//! lead submits to it.

use axum::Json;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::HeaderValue;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use sqlx::PgConnection;
use ts_rs::TS;
use uuid::Uuid;

use crate::AppError;
use crate::AppState;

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

/// The name of the seller whose form is at `slug`, when the form exists and
/// is on. `None` for an unknown slug and for a form that is off alike: the
/// two are one answer. Of the seller, only the name is read: the email is
/// never the public's.
pub(super) async fn seller_name_of(
    db: &mut PgConnection,
    slug: &str,
) -> Result<Option<String>, AppError> {
    sqlx::query_scalar!(
        "SELECT sellers.name FROM lead_forms
         JOIN sellers ON sellers.id = lead_forms.seller_id
         WHERE lead_forms.slug = $1 AND lead_forms.enabled",
        slug,
    )
    .fetch_optional(db)
    .await
    .map_err(AppError::from)
}

/// Handles `GET /api/public/forms/:slug`: what the page needs. The id is
/// fresh on every call, so the answer is for the one page view that asked,
/// and nothing may store it.
pub(super) async fn page(
    State(state): State<AppState>,
    slug: Result<Path<String>, PathRejection>,
) -> Result<Response, AppError> {
    let slug = slug.map_err(|_| AppError::NotFound)?.0;
    let mut conn = state.db.acquire().await?;
    let seller_name = seller_name_of(&mut conn, &slug)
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
