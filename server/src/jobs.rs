//! Persistent Postgres-backed job queue and background worker.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use thiserror::Error;
use uuid::Uuid;

/// Lifecycle state of a row in `jobs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobStatus {
    Queued,
    Running,
    Done,
    Failed,
}

impl JobStatus {
    /// Returns the canonical database string representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }
}

impl TryFrom<String> for JobStatus {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "queued" => Ok(Self::Queued),
            "running" => Ok(Self::Running),
            "done" => Ok(Self::Done),
            "failed" => Ok(Self::Failed),
            other => Err(format!("unknown job status: {other}")),
        }
    }
}

/// One persisted row from the `jobs` table.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow, Serialize, Deserialize)]
pub struct Job {
    pub id: Uuid,
    pub kind: String,
    pub payload: serde_json::Value,
    pub run_at: DateTime<Utc>,
    pub attempts: i32,
    pub max_attempts: i32,
    #[sqlx(try_from = "String")]
    pub status: JobStatus,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Errors returned by job queue operations.
#[derive(Debug, Error)]
pub enum JobError {
    #[error("job {0} was already claimed")]
    AlreadyClaimed(Uuid),
    #[error("invalid job status: {0}")]
    InvalidStatus(String),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Queues one unit of work inside the caller's transaction or connection.
pub async fn enqueue(
    tx: &mut PgConnection,
    kind: &str,
    payload: serde_json::Value,
    run_at: DateTime<Utc>,
) -> Result<Uuid, JobError> {
    let id = sqlx::query_scalar!(
        r#"INSERT INTO jobs (kind, payload, run_at) VALUES ($1, $2, $3) RETURNING id"#,
        kind,
        payload,
        run_at
    )
    .fetch_one(tx)
    .await?;
    Ok(id)
}

/// Claims the oldest ready queued job with `FOR UPDATE SKIP LOCKED` and marks it `running`.
pub async fn claim(tx: &mut PgConnection) -> Result<Option<Job>, JobError> {
    let row = sqlx::query_as::<_, Job>(
        r#"
        WITH next_job AS (
            SELECT id
            FROM jobs
            WHERE status = 'queued' AND run_at <= now()
            ORDER BY run_at ASC, created_at ASC
            FOR UPDATE SKIP LOCKED
            LIMIT 1
        )
        UPDATE jobs
        SET status = 'running',
            attempts = jobs.attempts + 1,
            updated_at = now()
        FROM next_job
        WHERE jobs.id = next_job.id
        RETURNING
            jobs.id,
            jobs.kind,
            jobs.payload,
            jobs.run_at,
            jobs.attempts,
            jobs.max_attempts,
            jobs.status,
            jobs.last_error,
            jobs.created_at,
            jobs.updated_at
        "#,
    )
    .fetch_optional(tx)
    .await?;
    Ok(row)
}

/// Marks a running job `done`.
pub async fn complete(tx: &mut PgConnection, id: Uuid) -> Result<(), JobError> {
    let result = sqlx::query!(
        r#"
        UPDATE jobs
        SET status = 'done',
            updated_at = now()
        WHERE id = $1 AND status = 'running'
        "#,
        id
    )
    .execute(tx)
    .await?;

    if result.rows_affected() == 0 {
        return Err(JobError::AlreadyClaimed(id));
    }
    Ok(())
}

/// Records a handler failure, either requeuing with a later `run_at` or marking `failed`.
pub async fn fail(tx: &mut PgConnection, id: Uuid, error: &str) -> Result<JobStatus, JobError> {
    let status_text: Option<String> = sqlx::query_scalar(
        r#"
        UPDATE jobs
        SET status = CASE
                WHEN attempts >= max_attempts THEN 'failed'
                ELSE 'queued'
            END,
            last_error = $2,
            run_at = CASE
                WHEN attempts >= max_attempts THEN run_at
                ELSE now() + make_interval(secs => LEAST(600.0, POWER(2.0, GREATEST(attempts - 1, 0)))::double precision)
            END,
            updated_at = now()
        WHERE id = $1 AND status = 'running'
        RETURNING status
        "#,
    )
    .bind(id)
    .bind(error)
    .fetch_optional(tx)
    .await?;

    let Some(status_text) = status_text else {
        return Err(JobError::AlreadyClaimed(id));
    };
    JobStatus::try_from(status_text).map_err(JobError::InvalidStatus)
}

#[cfg(test)]
mod tests;
