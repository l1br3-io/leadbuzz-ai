//! The sellers table: who every row in the app belongs to.

use axum::extract::State;
use axum::{Extension, Json};
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{FromRow, PgConnection, PgPool};
use ts_rs::TS;
use uuid::Uuid;

use super::auth::CurrentSeller;
use super::session::{self, Session};
use crate::AppError;
use crate::AppState;

/// A seller: one person signed in, the owner of every row they create.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, FromRow, TS)]
#[ts(export_to = "Seller.ts")]
pub struct Seller {
    pub id: Uuid,
    pub email: String,
    pub name: String,
    /// Google's id for the account, once it has signed in with Google.
    pub google_sub: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Creates a seller on the caller's connection or transaction, and returns
/// the row. The email must already be lowercase, as the table checks.
pub async fn create(
    db: &mut PgConnection,
    email: &str,
    name: &str,
    google_sub: Option<&str>,
) -> Result<Seller, AppError> {
    sqlx::query_as!(
        Seller,
        r#"INSERT INTO sellers (id, email, name, google_sub)
           VALUES ($1, $2, $3, $4)
           RETURNING id, email, name, google_sub, created_at, updated_at"#,
        Uuid::now_v7(),
        email,
        name,
        google_sub,
    )
    .fetch_one(db)
    .await
    .map_err(AppError::from)
}

/// Reads a seller by id: the one function every later module reads a seller
/// through. A seller that does not exist is [`AppError::NotFound`].
pub async fn get_seller(db: &PgPool, id: Uuid) -> Result<Seller, AppError> {
    sqlx::query_as!(
        Seller,
        "SELECT id, email, name, google_sub, created_at, updated_at
         FROM sellers WHERE id = $1",
        id,
    )
    .fetch_one(db)
    .await
    .map_err(AppError::from)
}

/// The seller an address has, created if it has none: with the local part of
/// the address as a placeholder name, to change on the account page. Two
/// sign-ins racing for one new address still make one seller.
pub async fn get_or_create_by_email(
    db: &mut PgConnection,
    email: &str,
) -> Result<Seller, AppError> {
    let local = email.split_once('@').map_or(email, |(local, _)| local);

    sqlx::query!(
        "INSERT INTO sellers (id, email, name, google_sub)
         VALUES ($1, $2, $3, NULL)
         ON CONFLICT (email) DO NOTHING",
        Uuid::now_v7(),
        email,
        local,
    )
    .execute(&mut *db)
    .await?;
    sqlx::query_as!(
        Seller,
        "SELECT id, email, name, google_sub, created_at, updated_at
         FROM sellers WHERE email = $1",
        email,
    )
    .fetch_one(db)
    .await
    .map_err(AppError::from)
}

/// Handles `GET /api/me`: the signed-in seller, whose session is noted as seen.
pub(super) async fn me(
    State(state): State<AppState>,
    CurrentSeller(seller): CurrentSeller,
    session: Extension<Session>,
) -> Result<Json<Seller>, AppError> {
    session::touch(&state.db, session.id).await?;
    Ok(Json(seller))
}
