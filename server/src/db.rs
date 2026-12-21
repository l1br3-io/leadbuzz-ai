//! Postgres connection pool and embedded SQL migrations.

use std::time::{Duration, Instant};

use sqlx::PgPool;
use sqlx::migrate::Migrator;
use sqlx::postgres::PgPoolOptions;

/// Maximum number of pooled Postgres connections.
pub const MAX_CONNECTIONS: u32 = 10;

/// Maximum time `connect` retries before returning the last connection error.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

const INITIAL_RETRY_DELAY: Duration = Duration::from_millis(200);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(2);
const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(5);

/// Embedded SQL migrations compiled from `server/migrations/`.
pub static MIGRATOR: Migrator = sqlx::migrate!();

/// Connects to Postgres using `database_url`, retrying for up to 30 seconds.
pub async fn connect(database_url: &str) -> Result<PgPool, sqlx::Error> {
    connect_with_timeout(database_url, CONNECT_TIMEOUT).await
}

/// Connects to Postgres with a caller-selected retry deadline.
pub async fn connect_with_timeout(
    database_url: &str,
    timeout: Duration,
) -> Result<PgPool, sqlx::Error> {
    let deadline = Instant::now() + timeout;
    let mut delay = INITIAL_RETRY_DELAY;

    loop {
        let attempt = PgPoolOptions::new()
            .max_connections(MAX_CONNECTIONS)
            .acquire_timeout(ACQUIRE_TIMEOUT.min(timeout.max(Duration::from_millis(200))))
            .connect(database_url)
            .await;

        match attempt {
            Ok(pool) => return Ok(pool),
            Err(err) => {
                let now = Instant::now();
                if now >= deadline {
                    return Err(err);
                }
                tracing::warn!(
                    error = %err,
                    retry_in_ms = delay.as_millis(),
                    "database connection failed; retrying"
                );
                let remaining = deadline.saturating_duration_since(now);
                tokio::time::sleep(delay.min(remaining)).await;
                delay = (delay * 2).min(MAX_RETRY_DELAY);
            }
        }
    }
}

/// Applies all embedded migrations and returns the number newly applied.
pub async fn migrate(pool: &PgPool) -> Result<usize, sqlx::migrate::MigrateError> {
    let before = count_applied_migrations(pool).await?;
    MIGRATOR.run(pool).await?;
    let after = count_applied_migrations(pool).await?;
    let applied = after.saturating_sub(before);
    Ok(usize::try_from(applied).unwrap_or(0))
}

async fn count_applied_migrations(pool: &PgPool) -> Result<i64, sqlx::Error> {
    let exists: bool =
        sqlx::query_scalar("SELECT to_regclass('public._sqlx_migrations') IS NOT NULL")
            .fetch_one(pool)
            .await?;
    if !exists {
        return Ok(0);
    }
    sqlx::query_scalar("SELECT count(*) FROM _sqlx_migrations WHERE success = true")
        .fetch_one(pool)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[sqlx::test(migrations = false)]
    async fn migrate_creates_jobs_table_and_is_idempotent(pool: PgPool) {
        let first = migrate(&pool).await.expect("first migration run");
        assert_eq!(
            first,
            MIGRATOR.iter().count(),
            "the first run applies every embedded migration"
        );

        let table_exists: bool =
            sqlx::query_scalar("SELECT to_regclass('public.jobs') IS NOT NULL")
                .fetch_one(&pool)
                .await
                .expect("check jobs table");
        assert!(table_exists, "jobs table must exist after migrate");

        let version_after_first: i64 =
            sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations WHERE success = true")
                .fetch_one(&pool)
                .await
                .expect("read migration version");

        let second = migrate(&pool).await.expect("second migration run");
        assert_eq!(second, 0, "second migration run should apply nothing");

        let version_after_second: i64 =
            sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations WHERE success = true")
                .fetch_one(&pool)
                .await
                .expect("read migration version after second run");
        assert_eq!(version_after_first, version_after_second);
    }

    #[sqlx::test]
    async fn jobs_status_check_constraint_rejects_unknown_status(pool: PgPool) {
        let result = sqlx::query("INSERT INTO jobs (kind, status) VALUES ('test.job', 'bogus')")
            .execute(&pool)
            .await;
        assert!(
            result.is_err(),
            "CHECK constraint must reject invalid status"
        );
    }

    #[tokio::test]
    async fn connect_with_timeout_returns_error_when_database_unreachable() {
        let started = Instant::now();
        let result = connect_with_timeout(
            "postgres://127.0.0.1:1/leadbuzz_unreachable",
            Duration::from_millis(450),
        )
        .await;
        assert!(result.is_err(), "expected connection error on closed port");
        assert!(
            started.elapsed() >= Duration::from_millis(400),
            "connect should retry until deadline, elapsed: {:?}",
            started.elapsed()
        );
    }
}
