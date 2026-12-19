//! Health check endpoint (`GET /healthz`).

use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

use crate::AppState;

const DB_HEALTH_TIMEOUT: Duration = Duration::from_secs(2);

/// Response body returned by `GET /healthz`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Health {
    pub status: String,
}

impl Health {
    /// Healthy response payload (`{"status":"ok"}`).
    pub fn ok() -> Self {
        Self {
            status: "ok".to_owned(),
        }
    }

    /// Unhealthy response payload (`{"status":"error"}`).
    pub fn error() -> Self {
        Self {
            status: "error".to_owned(),
        }
    }
}

/// Handles `GET /healthz`, verifying database connectivity within a 2-second budget.
pub async fn check(State(state): State<AppState>) -> (StatusCode, Json<Health>) {
    let probe = tokio::time::timeout(
        DB_HEALTH_TIMEOUT,
        sqlx::query_scalar!("SELECT 1").fetch_one(&state.db),
    )
    .await;

    match probe {
        Ok(Ok(Some(1))) => (StatusCode::OK, Json(Health::ok())),
        Ok(Ok(_)) => {
            tracing::warn!("database health check returned unexpected value");
            (StatusCode::SERVICE_UNAVAILABLE, Json(Health::error()))
        }
        Ok(Err(err)) => {
            tracing::warn!(error = %err, "database health check failed");
            (StatusCode::SERVICE_UNAVAILABLE, Json(Health::error()))
        }
        Err(_) => {
            tracing::warn!("database health check timed out");
            (StatusCode::SERVICE_UNAVAILABLE, Json(Health::error()))
        }
    }
}
