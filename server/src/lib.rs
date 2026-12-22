//! Core API library for leadbuzz.

pub mod config;
pub mod db;
pub mod error;
pub mod health;
pub mod identity;
pub mod jobs;
pub mod leads;
pub mod web;
pub mod web_forms;

use std::sync::Arc;

use axum::Router;
use axum::middleware::from_fn_with_state;
use config::Config;
use error::AppError;
use sqlx::PgPool;

#[derive(Debug, Clone)]
pub struct AppState {
    pub config: Config,
    pub db: PgPool,
}

/// Builds the app the binary serves: the API under `/api`, `/healthz`, and
/// the PWA.
pub fn router(state: AppState) -> Router {
    let services = identity::Services::new(&state.config);
    // One limiter for the whole API: its keys name their route, so the form's
    // and identity's buckets never meet.
    let limiter = Arc::clone(&services.limiter);
    let modules = Router::new()
        .merge(identity::routes(services))
        .merge(leads::routes())
        .merge(web_forms::routes(limiter));
    let api = api_router(&state, modules);
    web::router_with_assets(state, Arc::new(web::EmbeddedAssets::new()), api)
}

/// Builds the `/api` router: every module's routes, over the API's 404
/// fallback, under the Origin check.
///
/// The Origin check is layered last, so it covers the module routes and the
/// fallback alike; a module's own `Extension`s stay with its routes.
pub fn api_router(state: &AppState, modules: Router<AppState>) -> Router<AppState> {
    modules.fallback(api_not_found).layer(from_fn_with_state(
        state.clone(),
        identity::origin::origin_check,
    ))
}

async fn api_not_found() -> AppError {
    AppError::NotFound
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
