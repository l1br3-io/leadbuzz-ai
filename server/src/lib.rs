//! Core API library for leadbuzz.

pub mod config;
pub mod db;
pub mod error;
pub mod health;
pub mod jobs;
pub mod web;

use std::sync::Arc;

use axum::Router;
use config::Config;
use sqlx::PgPool;

#[derive(Debug, Clone)]
pub struct AppState {
    pub config: Config,
    pub db: PgPool,
}

pub fn router(state: AppState) -> Router {
    web::router_with_assets(state, Arc::new(web::EmbeddedAssets::new()))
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
