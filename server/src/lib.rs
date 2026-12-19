//! Core API library for leadbuzz.

pub mod config;
pub mod db;
pub mod error;
pub mod health;
pub mod jobs;

use axum::Router;
use axum::http::{StatusCode, Uri};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use config::Config;
use error::{AppError, request_id_middleware};
use sqlx::PgPool;

#[derive(Debug, Clone)]
pub struct AppState {
    pub config: Config,
    pub db: PgPool,
}

async fn api_not_found() -> AppError {
    AppError::NotFound
}

async fn fallback(uri: Uri) -> Response {
    let path = uri.path();
    if path == "/api" || path.starts_with("/api/") {
        AppError::NotFound.into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

pub fn router(state: AppState) -> Router {
    let api = Router::new().fallback(api_not_found);

    Router::new()
        .route("/healthz", axum::routing::get(health::check))
        .nest("/api", api)
        .fallback(fallback)
        .with_state(state)
        .layer(middleware::from_fn(request_id_middleware))
}

/// Returns the crate version compiled from `Cargo.toml`.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_valid_semver_triple() {
        let parts: Vec<&str> = version().split('.').collect();
        assert_eq!(
            parts.len(),
            3,
            "expected major.minor.patch, got {}",
            version()
        );
        for part in parts {
            assert!(
                part.parse::<u64>().is_ok(),
                "version component '{part}' in '{}' is not numeric",
                version()
            );
        }
    }
}
