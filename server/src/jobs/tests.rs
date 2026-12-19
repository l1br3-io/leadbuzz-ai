use std::collections::HashSet;

use chrono::{Duration, Utc};
use serde_json::json;
use sqlx::PgPool;

use super::*;

#[sqlx::test]
async fn concurrent_claims_on_single_job_award_exactly_one_winner(pool: PgPool) {
    let id = {
        let mut conn = pool.acquire().await.expect("acquire conn");
        enqueue(&mut conn, "leads.arrived", json!({"lead": 1}), Utc::now())
            .await
            .expect("enqueue job")
    };

    let pool_a = pool.clone();
    let pool_b = pool.clone();
    let (res_a, res_b) = tokio::join!(
        tokio::spawn(async move {
            let mut conn = pool_a.acquire().await.expect("acquire conn a");
            claim(&mut conn).await.expect("claim a")
        }),
        tokio::spawn(async move {
            let mut conn = pool_b.acquire().await.expect("acquire conn b");
            claim(&mut conn).await.expect("claim b")
        }),
    );

    let claimed_a = res_a.expect("join a");
    let claimed_b = res_b.expect("join b");

    let winners: Vec<Job> = [claimed_a, claimed_b].into_iter().flatten().collect();
    assert_eq!(
        winners.len(),
        1,
        "exactly one concurrent claim must win the job"
    );
    assert_eq!(winners[0].id, id);
    assert_eq!(winners[0].status, JobStatus::Running);
    assert_eq!(winners[0].attempts, 1);
}

#[sqlx::test]
async fn claim_skips_future_jobs_and_picks_oldest_ready_run_at_first(pool: PgPool) {
    let now = Utc::now();
    let future_id = {
        let mut conn = pool.acquire().await.expect("acquire conn");
        let f = enqueue(
            &mut conn,
            "future.job",
            json!({}),
            now + Duration::minutes(5),
        )
        .await
        .expect("enqueue future");
        let _newer = enqueue(
            &mut conn,
            "newer.ready",
            json!({}),
            now - Duration::seconds(10),
        )
        .await
        .expect("enqueue newer ready");
        let _oldest = enqueue(
            &mut conn,
            "oldest.ready",
            json!({}),
            now - Duration::minutes(2),
        )
        .await
        .expect("enqueue oldest ready");
        f
    };

    let mut conn = pool.acquire().await.expect("acquire conn");
    let first = claim(&mut conn)
        .await
        .expect("first claim")
        .expect("has ready job");
    assert_eq!(first.kind, "oldest.ready");
    assert_ne!(first.id, future_id);

    let second = claim(&mut conn)
        .await
        .expect("second claim")
        .expect("has second ready job");
    assert_eq!(second.kind, "newer.ready");

    let third = claim(&mut conn).await.expect("third claim");
    assert!(
        third.is_none(),
        "future job with run_at > now() must not be claimed early"
    );
}

#[sqlx::test]
async fn fail_requeues_below_max_attempts_and_marks_failed_at_max_attempts(pool: PgPool) {
    let id = {
        let mut conn = pool.acquire().await.expect("acquire conn");
        let id = enqueue(&mut conn, "retry.job", json!({"n": 1}), Utc::now())
            .await
            .expect("enqueue");
        sqlx::query("UPDATE jobs SET max_attempts = 2 WHERE id = $1")
            .bind(id)
            .execute(&mut *conn)
            .await
            .expect("set max_attempts");
        id
    };

    let mut conn = pool.acquire().await.expect("acquire conn");
    let first_claim = claim(&mut conn)
        .await
        .expect("claim 1")
        .expect("job available");
    assert_eq!(first_claim.id, id);
    assert_eq!(first_claim.attempts, 1);

    let status_1 = fail(&mut conn, id, "transient network error 1")
        .await
        .expect("fail 1");
    assert_eq!(status_1, JobStatus::Queued);

    let after_fail_1 = fetch_job(&pool, id).await;
    assert_eq!(after_fail_1.status, JobStatus::Queued);
    assert_eq!(
        after_fail_1.last_error.as_deref(),
        Some("transient network error 1")
    );
    assert!(
        after_fail_1.run_at > first_claim.run_at,
        "fail below max_attempts must schedule a later run_at (old={}, new={})",
        first_claim.run_at,
        after_fail_1.run_at
    );

    // Force run_at back to now so claim picks it up immediately for attempt 2.
    sqlx::query("UPDATE jobs SET run_at = now() WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .expect("make ready for attempt 2");

    let second_claim = claim(&mut conn)
        .await
        .expect("claim 2")
        .expect("job available on attempt 2");
    assert_eq!(second_claim.attempts, 2);

    let status_2 = fail(&mut conn, id, "permanent error 2")
        .await
        .expect("fail 2");
    assert_eq!(status_2, JobStatus::Failed);

    let after_fail_2 = fetch_job(&pool, id).await;
    assert_eq!(after_fail_2.status, JobStatus::Failed);
    assert_eq!(
        after_fail_2.last_error.as_deref(),
        Some("permanent error 2")
    );
}

#[sqlx::test]
async fn complete_marks_running_job_done_and_records_attempts(pool: PgPool) {
    let mut conn = pool.acquire().await.expect("acquire conn");
    let id = enqueue(&mut conn, "complete.job", json!({}), Utc::now())
        .await
        .expect("enqueue");

    let claimed = claim(&mut conn)
        .await
        .expect("claim")
        .expect("job available");
    assert_eq!(claimed.id, id);

    complete(&mut conn, id).await.expect("complete");

    let done = fetch_job(&pool, id).await;
    assert_eq!(done.status, JobStatus::Done);
    assert_eq!(done.attempts, 1);
    assert!(done.last_error.is_none());
}

#[sqlx::test]
async fn enqueue_rolls_back_with_caller_transaction(pool: PgPool) {
    let mut tx = pool.begin().await.expect("begin tx");
    let _id = enqueue(&mut tx, "tx.job", json!({"k": "v"}), Utc::now())
        .await
        .expect("enqueue inside tx");
    tx.rollback().await.expect("rollback tx");

    let mut conn = pool.acquire().await.expect("acquire conn");
    let claimed = claim(&mut conn).await.expect("claim after rollback");
    assert!(claimed.is_none(), "rolled-back job must not be visible");

    let ids: HashSet<Uuid> = sqlx::query_scalar("SELECT id FROM jobs")
        .fetch_all(&pool)
        .await
        .expect("select ids")
        .into_iter()
        .collect();
    assert!(ids.is_empty());
}

async fn fetch_job(pool: &PgPool, id: Uuid) -> Job {
    sqlx::query_as::<_, Job>(
        r#"SELECT id, kind, payload, run_at, attempts, max_attempts, status, last_error, created_at, updated_at
           FROM jobs WHERE id = $1"#,
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .expect("fetch job")
}
