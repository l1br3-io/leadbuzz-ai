//! Who is calling.

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use sha2::{Digest, Sha256};

use super::seller::{Seller, get_seller};
use super::session;
use crate::AppError;
use crate::AppState;

/// The signed-in seller. A request without a valid session answers 401
/// before the handler runs.
///
/// The session the request was signed in by is left in the request's
/// extensions, as a [`session::Session`].
#[derive(Debug, Clone)]
pub struct CurrentSeller(pub Seller);

impl FromRequestParts<AppState> for CurrentSeller {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        // Every failure is the same answer, so nothing tells a caller which.
        let Some(token) = session::token_from(&parts.headers) else {
            return Err(AppError::Unauthorized);
        };
        let hash = Sha256::digest(token);
        let session = session::find(&state.db, hash.as_slice())
            .await?
            .ok_or(AppError::Unauthorized)?;
        let seller = get_seller(&state.db, session.seller_id).await?;
        parts.extensions.insert(session);
        Ok(Self(seller))
    }
}
