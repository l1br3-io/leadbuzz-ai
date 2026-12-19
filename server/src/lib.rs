//! Core API library for leadbuzz.

pub mod config;
pub mod health;

use axum::Router;
use config::Config;

#[derive(Debug, Clone)]
pub struct AppState {
    pub config: Config,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", axum::routing::get(health::check))
        .with_state(state)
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
