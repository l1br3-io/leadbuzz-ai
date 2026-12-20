//! Health check endpoint (`GET /healthz`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::AppState;

const DB_HEALTH_TIMEOUT: Duration = Duration::from_secs(2);

/// Directory where generated TypeScript API types are written, anchored to the repository root.
pub fn types_export_dir() -> PathBuf {
    match Path::new(env!("CARGO_MANIFEST_DIR")).parent() {
        Some(root) => root.join("web/src/api/types"),
        None => PathBuf::from("web/src/api/types"),
    }
}

/// Response body returned by `GET /healthz`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export_to = "Health.ts")]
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

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use ts_rs::Config;

    use super::{Health, TS, types_export_dir};

    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn health_typescript_binding_matches_rust_type() -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir(
            std::env::temp_dir().join(format!("leadbuzz-ts-test-{}", uuid::Uuid::now_v7())),
        );
        fs::create_dir_all(&tmp.0)?;

        let cfg = Config::new().with_out_dir(&tmp.0);
        Health::export(&cfg)?;

        let rel = Health::output_path().ok_or("Health must declare an export path")?;
        let generated_path = tmp.0.join(rel);
        let generated = fs::read_to_string(&generated_path)?;

        let first_line = generated.lines().next().unwrap_or_default();
        assert!(
            first_line.contains("generated") && first_line.contains("Do not edit"),
            "generated TypeScript must carry a do-not-edit header, got: {first_line:?}"
        );

        let committed_path = types_export_dir().join("Health.ts");
        assert!(
            committed_path.exists(),
            "missing generated binding {}; run `just types`",
            committed_path.display()
        );
        let committed = fs::read_to_string(&committed_path)?;
        assert_eq!(
            committed,
            generated,
            "{} is out of date with Health in server/src/health.rs; run `just types`",
            committed_path.display()
        );
        Ok(())
    }

    #[test]
    #[ignore = "run via `just types`"]
    fn export_typescript_bindings() -> Result<(), Box<dyn std::error::Error>> {
        let out_dir = types_export_dir();
        fs::create_dir_all(&out_dir)?;
        let cfg = Config::new().with_out_dir(&out_dir);
        Health::export(&cfg)?;
        Ok(())
    }
}
