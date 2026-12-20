//! Session rows, and the cookie that carries one.

use std::time::Duration;

use axum::Extension;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::auth::CurrentSeller;
use crate::AppError;
use crate::AppState;
use crate::config::{Config, Env};

/// The cookie a session rides in.
pub const COOKIE_NAME: &str = "leadbuzz_session";

/// How many random bytes a token is made of: a session's, and a link's.
const TOKEN_BYTES: usize = 32;

/// A session, as a signed-in request carries it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Session {
    pub id: Uuid,
    pub seller_id: Uuid,
}

/// Starts a session for `seller` that lasts `ttl`, and returns the token for
/// the cookie: 32 random bytes in base64url. The row holds their SHA-256.
pub async fn start(
    db: &mut PgConnection,
    seller_id: Uuid,
    ttl: Duration,
) -> Result<String, AppError> {
    let bytes = random_bytes()?;
    let hash = Sha256::digest(bytes);
    sqlx::query!(
        "INSERT INTO sessions (id, seller_id, token_hash, expires_at)
         VALUES ($1, $2, $3, now() + $4)",
        Uuid::now_v7(),
        seller_id,
        hash.as_slice(),
        // An interval is Postgres's type for a duration.
        ttl as _,
    )
    .execute(db)
    .await?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// 32 bytes from the operating system, as every token is made of.
pub(super) fn random_bytes() -> Result<[u8; TOKEN_BYTES], AppError> {
    let mut bytes = [0u8; TOKEN_BYTES];
    getrandom::fill(&mut bytes)
        .map_err(|err| AppError::Internal(format!("random bytes were not available: {err}")))?;
    Ok(bytes)
}

/// The session a token belongs to, while it has not expired. `token_hash` is
/// the token's SHA-256.
pub async fn find(db: &PgPool, token_hash: &[u8]) -> Result<Option<Session>, AppError> {
    sqlx::query_as!(
        Session,
        "SELECT id, seller_id FROM sessions
         WHERE token_hash = $1 AND expires_at > now()",
        token_hash,
    )
    .fetch_optional(db)
    .await
    .map_err(AppError::from)
}

/// Ends the session: its row goes, so its token stops working.
pub async fn end(db: &PgPool, id: Uuid) -> Result<(), AppError> {
    sqlx::query!("DELETE FROM sessions WHERE id = $1", id)
        .execute(db)
        .await?;
    Ok(())
}

/// Moves a session's `last_seen_at` to now, unless it moved within the hour.
pub async fn touch(db: &PgPool, id: Uuid) -> Result<(), AppError> {
    sqlx::query!(
        "UPDATE sessions SET last_seen_at = now()
         WHERE id = $1 AND last_seen_at < now() - interval '1 hour'",
        id,
    )
    .execute(db)
    .await?;
    Ok(())
}

/// The value of the cookie `name`, as the request's `Cookie` headers carry
/// it: the value and nothing else, so what it means is the caller's to say.
pub(super) fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|header| header.to_str().ok())
        .flat_map(|header| header.split(';'))
        .map(|pair| pair.trim())
        .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
}

/// The session token a request carries, as the bytes that are hashed. A
/// request without the cookie, or with one that is not a token, has none.
pub fn token_from(headers: &HeaderMap) -> Option<Vec<u8>> {
    let bytes = URL_SAFE_NO_PAD
        .decode(cookie_value(headers, COOKIE_NAME)?)
        .ok()?;
    // A token is the bytes a session was started with. The cleared cookie is
    // shorter, and so is anything else that is not a token.
    (bytes.len() == TOKEN_BYTES).then_some(bytes)
}

/// Builds the `Set-Cookie` value that signs a browser in with `token`, for
/// as long as the session lasts. `secure` adds `Secure`, as production does.
pub fn cookie(token: &str, ttl: Duration, secure: bool) -> String {
    set_cookie(token, ttl.as_secs(), secure)
}

/// Builds the `Set-Cookie` value that makes the browser drop the session
/// cookie. It carries the same attributes as the cookie it replaces, since a
/// browser refuses to overwrite a `Secure` cookie with one that is not.
pub fn cleared_cookie(secure: bool) -> String {
    set_cookie("", 0, secure)
}

fn set_cookie(token: &str, max_age: u64, secure: bool) -> String {
    let mut value =
        format!("{COOKIE_NAME}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}");
    if secure {
        value.push_str("; Secure");
    }
    value
}

/// Whether the session cookie is `Secure`: in production, and only there.
pub(super) fn secure(config: &Config) -> bool {
    config.env == Env::Production
}

/// Handles `POST /api/auth/logout`: the session ends, and the cookie goes.
pub(super) async fn logout(
    State(state): State<AppState>,
    CurrentSeller(_): CurrentSeller,
    session: Extension<Session>,
) -> Result<SignedOut, AppError> {
    end(&state.db, session.id).await?;
    Ok(SignedOut::new(secure(&state.config)))
}

/// A 204 that carries the cookie, cleared.
pub(super) struct SignedOut(String);

impl SignedOut {
    /// The cookie cleared with `secure`, which must be that of the cookie it
    /// replaces: a browser refuses to overwrite a `Secure` cookie otherwise.
    pub(super) fn new(secure: bool) -> Self {
        Self(cleared_cookie(secure))
    }
}

impl IntoResponse for SignedOut {
    fn into_response(self) -> Response {
        (StatusCode::NO_CONTENT, [(header::SET_COOKIE, self.0)]).into_response()
    }
}
