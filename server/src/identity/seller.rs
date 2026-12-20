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

/// The seller a Google account has signed in as, by Google's id for the
/// account: what a returning account is found by, whatever its address says.
pub async fn get_by_google_sub(
    db: &mut PgConnection,
    google_sub: &str,
) -> Result<Option<Seller>, AppError> {
    sqlx::query_as!(
        Seller,
        "SELECT id, email, name, google_sub, created_at, updated_at
         FROM sellers WHERE google_sub = $1",
        google_sub,
    )
    .fetch_optional(db)
    .await
    .map_err(AppError::from)
}

/// The seller an address has, when one has it. Read only: what a Google
/// account claiming the address may do with it is the caller's decision.
pub async fn find_by_email(db: &mut PgConnection, email: &str) -> Result<Option<Seller>, AppError> {
    sqlx::query_as!(
        Seller,
        "SELECT id, email, name, google_sub, created_at, updated_at
         FROM sellers WHERE email = $1",
        email,
    )
    .fetch_optional(db)
    .await
    .map_err(AppError::from)
}

/// Makes the seller `id` the one the Google account `google_sub` signs in as,
/// and returns it. `None` when another Google account already holds it: the
/// account is left as it is. One statement, so two accounts racing for one
/// seller cannot both hold it.
pub async fn link_google(
    db: &mut PgConnection,
    id: Uuid,
    google_sub: &str,
) -> Result<Option<Seller>, AppError> {
    sqlx::query_as!(
        Seller,
        "UPDATE sellers SET google_sub = $1, updated_at = now()
         WHERE id = $2 AND google_sub IS NULL
         RETURNING id, email, name, google_sub, created_at, updated_at",
        google_sub,
        id,
    )
    .fetch_optional(db)
    .await
    .map_err(AppError::from)
}

/// Creates the seller a Google account signs in as for the first time. `None`
/// when the address is taken meanwhile, by a request racing this one: the
/// address is not linked by a statement meant to create.
pub async fn create_with_google(
    db: &mut PgConnection,
    email: &str,
    name: &str,
    google_sub: &str,
) -> Result<Option<Seller>, AppError> {
    sqlx::query_as!(
        Seller,
        "INSERT INTO sellers (id, email, name, google_sub)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (email) DO NOTHING
         RETURNING id, email, name, google_sub, created_at, updated_at",
        Uuid::now_v7(),
        email,
        name,
        google_sub,
    )
    .fetch_optional(db)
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
