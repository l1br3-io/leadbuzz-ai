//! Persistent Postgres-backed job queue and background worker.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool};
use thiserror::Error;
use uuid::Uuid;

/// Base retry delay for attempt 1 (1 second).
pub const BASE_BACKOFF: Duration = Duration::from_secs(1);

/// Maximum retry delay cap (10 minutes).
pub const MAX_BACKOFF: Duration = Duration::from_secs(10 * 60);

const DEFAULT_POLL_INTERVAL: Duration = Duration::from_millis(250);

/// Exponential retry backoff doubling from 1 second, capped at 10 minutes.
pub fn backoff(attempt: u32) -> Duration {
    backoff_with_base(attempt, BASE_BACKOFF)
}

fn backoff_with_base(attempt: u32, base: Duration) -> Duration {
    let shift = attempt.saturating_sub(1).min(30);
    let factor = 1u32.checked_shl(shift).unwrap_or(u32::MAX);
    base.saturating_mul(factor).min(MAX_BACKOFF)
}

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

/// Records a handler failure using an explicit retry timestamp when requeued.
pub async fn fail_with_retry_at(
    tx: &mut PgConnection,
    id: Uuid,
    error: &str,
    retry_at: DateTime<Utc>,
) -> Result<JobStatus, JobError> {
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
                ELSE $3
            END,
            updated_at = now()
        WHERE id = $1 AND status = 'running'
        RETURNING status
        "#,
    )
    .bind(id)
    .bind(error)
    .bind(retry_at)
    .fetch_optional(tx)
    .await?;

    let Some(status_text) = status_text else {
        return Err(JobError::AlreadyClaimed(id));
    };
    JobStatus::try_from(status_text).map_err(JobError::InvalidStatus)
}

/// Marks a running job permanently `failed` without retrying (e.g. unknown job kind).
pub async fn fail_permanently(
    tx: &mut PgConnection,
    id: Uuid,
    error: &str,
) -> Result<(), JobError> {
    let result = sqlx::query!(
        r#"
        UPDATE jobs
        SET status = 'failed',
            last_error = $2,
            updated_at = now()
        WHERE id = $1 AND status = 'running'
        "#,
        id,
        error
    )
    .execute(tx)
    .await?;

    if result.rows_affected() == 0 {
        return Err(JobError::AlreadyClaimed(id));
    }
    Ok(())
}

/// Boxed future returned by a registered job handler.
pub type JobFuture = Pin<Box<dyn Future<Output = Result<(), String>> + Send>>;

/// Type-erased async handler invoked for a claimed job's JSON payload.
pub type JobHandler = Arc<dyn Fn(serde_json::Value) -> JobFuture + Send + Sync>;

/// Registry mapping job `kind` strings to async handlers.
#[derive(Clone, Default)]
pub struct Handlers {
    inner: Arc<HashMap<String, JobHandler>>,
}

impl std::fmt::Debug for Handlers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Handlers")
            .field("kinds", &self.inner.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl Handlers {
    /// Creates an empty handler registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers `handler` for `kind`, replacing any prior registration with the same name.
    pub fn register<F, Fut>(mut self, kind: impl Into<String>, handler: F) -> Self
    where
        F: Fn(serde_json::Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), String>> + Send + 'static,
    {
        let map = Arc::make_mut(&mut self.inner);
        map.insert(
            kind.into(),
            Arc::new(move |payload| Box::pin(handler(payload))),
        );
        self
    }

    /// Looks up the handler registered for `kind`.
    pub fn get(&self, kind: &str) -> Option<&JobHandler> {
        self.inner.get(kind)
    }
}

/// Background worker that polls Postgres for ready jobs and dispatches registered handlers.
#[derive(Debug, Clone)]
pub struct Worker {
    pool: PgPool,
    handlers: Handlers,
    poll_interval: Duration,
    backoff_base: Duration,
}

impl Worker {
    /// Creates a worker using the given pool and handler registry.
    pub fn new(pool: PgPool, handlers: Handlers) -> Self {
        Self {
            pool,
            handlers,
            poll_interval: DEFAULT_POLL_INTERVAL,
            backoff_base: BASE_BACKOFF,
        }
    }

    /// Overrides how long the worker sleeps when no ready jobs exist.
    pub fn with_poll_interval(mut self, poll_interval: Duration) -> Self {
        self.poll_interval = poll_interval;
        self
    }

    /// Overrides the base retry backoff delay (primarily for fast deterministic tests).
    pub fn with_backoff_base(mut self, base: Duration) -> Self {
        self.backoff_base = base;
        self
    }

    /// Runs the poll loop until `shutdown` resolves, finishing any in-flight job first.
    pub async fn run(&self, shutdown: impl Future<Output = ()>) {
        tokio::pin!(shutdown);
        let mut next_poll = tokio::time::Instant::now();

        loop {
            let sleep = tokio::time::sleep_until(next_poll);
            tokio::pin!(sleep);
            tokio::select! {
                biased;
                () = &mut shutdown => {
                    tracing::info!("job worker shutting down");
                    break;
                }
                () = &mut sleep => {}
            }

            match self.process_one().await {
                Ok(true) => {
                    next_poll = tokio::time::Instant::now();
                }
                Ok(false) => {
                    next_poll = tokio::time::Instant::now() + self.poll_interval;
                }
                Err(err) => {
                    tracing::error!(error = %err, "job worker poll failed");
                    next_poll = tokio::time::Instant::now() + self.poll_interval;
                }
            }
        }
    }

    async fn process_one(&self) -> Result<bool, JobError> {
        let maybe_job = {
            let mut conn = self.pool.acquire().await?;
            claim(&mut conn).await?
        };

        let Some(job) = maybe_job else {
            return Ok(false);
        };

        let Some(handler) = self.handlers.get(&job.kind) else {
            let message = format!("no handler registered for job kind '{}'", job.kind);
            tracing::error!(job_id = %job.id, kind = %job.kind, "{message}");
            let mut conn = self.pool.acquire().await?;
            fail_permanently(&mut conn, job.id, &message).await?;
            return Ok(true);
        };

        match handler(job.payload.clone()).await {
            Ok(()) => {
                let mut conn = self.pool.acquire().await?;
                complete(&mut conn, job.id).await?;
            }
            Err(error) => {
                let attempt = u32::try_from(job.attempts.max(1)).unwrap_or(1);
                let delay = backoff_with_base(attempt, self.backoff_base);
                let retry_delay = chrono::Duration::from_std(delay)
                    .unwrap_or_else(|_| chrono::Duration::seconds(600));
                let retry_at = Utc::now() + retry_delay;
                let status = {
                    let mut conn = self.pool.acquire().await?;
                    fail_with_retry_at(&mut conn, job.id, &error, retry_at).await?
                };
                tracing::warn!(
                    job_id = %job.id,
                    kind = %job.kind,
                    attempt = job.attempts,
                    status = status.as_str(),
                    error = %error,
                    "job handler failed"
                );
            }
        }

        Ok(true)
    }
}

#[cfg(test)]
mod tests;
