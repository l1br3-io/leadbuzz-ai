use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration as StdDuration;

use chrono::{Duration, Utc};
use serde_json::json;
use sqlx::PgPool;
use tokio::sync::{Mutex, Notify, watch};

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

#[test]
fn backoff_doubles_from_one_second_and_caps_at_ten_minutes() {
    assert_eq!(backoff(0), StdDuration::from_secs(1));
    assert_eq!(backoff(1), StdDuration::from_secs(1));
    assert_eq!(backoff(2), StdDuration::from_secs(2));
    assert_eq!(backoff(3), StdDuration::from_secs(4));
    assert_eq!(backoff(4), StdDuration::from_secs(8));
    assert_eq!(backoff(10), StdDuration::from_secs(512));
    assert_eq!(backoff(11), StdDuration::from_secs(600));
    assert_eq!(backoff(30), StdDuration::from_secs(600));
    assert_eq!(backoff(u32::MAX), StdDuration::from_secs(600));
}

#[sqlx::test]
async fn handler_failing_twice_then_succeeding_ends_done_with_three_attempts(pool: PgPool) {
    let id = {
        let mut conn = pool.acquire().await.expect("acquire conn");
        let id = enqueue(&mut conn, "flaky.job", json!({"v": 1}), Utc::now())
            .await
            .expect("enqueue");
        sqlx::query("UPDATE jobs SET max_attempts = 5 WHERE id = $1")
            .bind(id)
            .execute(&mut *conn)
            .await
            .expect("set max_attempts");
        id
    };

    let seen = Arc::new(AtomicU32::new(0));
    let seen_handler = Arc::clone(&seen);
    let handlers = Handlers::new().register("flaky.job", move |_payload| {
        let seen = Arc::clone(&seen_handler);
        async move {
            let attempt = seen.fetch_add(1, Ordering::SeqCst) + 1;
            if attempt < 3 {
                Err(format!("attempt {attempt} failed"))
            } else {
                Ok(())
            }
        }
    });

    let worker = Worker::new(pool.clone(), handlers)
        .with_poll_interval(StdDuration::from_millis(20))
        .with_backoff_base(StdDuration::from_millis(30));

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let handle = tokio::spawn(async move {
        worker
            .run(async move {
                let mut rx = shutdown_rx;
                let _ = rx.wait_for(|&s| s).await;
            })
            .await;
    });

    let done = wait_for_status(&pool, id, JobStatus::Done, StdDuration::from_secs(5)).await;
    let _ = shutdown_tx.send(true);
    handle.await.expect("worker task");

    assert_eq!(done.status, JobStatus::Done);
    assert_eq!(done.attempts, 3);
    assert_eq!(seen.load(Ordering::SeqCst), 3);
}

#[sqlx::test]
async fn handler_always_failing_ends_failed_after_max_attempts_with_last_error(pool: PgPool) {
    let id = {
        let mut conn = pool.acquire().await.expect("acquire conn");
        let id = enqueue(&mut conn, "always.fail", json!({}), Utc::now())
            .await
            .expect("enqueue");
        sqlx::query("UPDATE jobs SET max_attempts = 3 WHERE id = $1")
            .bind(id)
            .execute(&mut *conn)
            .await
            .expect("set max_attempts");
        id
    };

    let calls = Arc::new(AtomicU32::new(0));
    let calls_handler = Arc::clone(&calls);
    let handlers = Handlers::new().register("always.fail", move |_payload| {
        let calls = Arc::clone(&calls_handler);
        async move {
            let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
            Err(format!("failure #{n}"))
        }
    });

    let worker = Worker::new(pool.clone(), handlers)
        .with_poll_interval(StdDuration::from_millis(20))
        .with_backoff_base(StdDuration::from_millis(25));

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let handle = tokio::spawn(async move {
        worker
            .run(async move {
                let mut rx = shutdown_rx;
                let _ = rx.wait_for(|&s| s).await;
            })
            .await;
    });

    let failed = wait_for_status(&pool, id, JobStatus::Failed, StdDuration::from_secs(5)).await;
    let _ = shutdown_tx.send(true);
    handle.await.expect("worker task");

    assert_eq!(failed.status, JobStatus::Failed);
    assert_eq!(failed.attempts, 3);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert_eq!(failed.last_error.as_deref(), Some("failure #3"));
}

#[sqlx::test]
async fn unknown_job_kind_fails_immediately_with_clear_error(pool: PgPool) {
    let id = {
        let mut conn = pool.acquire().await.expect("acquire conn");
        let id = enqueue(&mut conn, "typo.unregistered", json!({}), Utc::now())
            .await
            .expect("enqueue");
        sqlx::query("UPDATE jobs SET max_attempts = 5 WHERE id = $1")
            .bind(id)
            .execute(&mut *conn)
            .await
            .expect("set max_attempts");
        id
    };

    let worker =
        Worker::new(pool.clone(), Handlers::new()).with_poll_interval(StdDuration::from_millis(20));

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let handle = tokio::spawn(async move {
        worker
            .run(async move {
                let mut rx = shutdown_rx;
                let _ = rx.wait_for(|&s| s).await;
            })
            .await;
    });

    let failed = wait_for_status(&pool, id, JobStatus::Failed, StdDuration::from_secs(3)).await;
    let _ = shutdown_tx.send(true);
    handle.await.expect("worker task");

    assert_eq!(failed.status, JobStatus::Failed);
    assert_eq!(
        failed.attempts, 1,
        "unknown kind must fail immediately without retrying"
    );
    let err = failed.last_error.expect("clear error recorded");
    assert!(
        err.contains("typo.unregistered"),
        "expected error to name unregistered kind, got: {err}"
    );
}

#[sqlx::test]
async fn two_workers_over_twenty_jobs_run_each_job_exactly_once(pool: PgPool) {
    let mut expected_ids = HashSet::new();
    {
        let mut conn = pool.acquire().await.expect("acquire conn");
        for i in 0..20 {
            let id = enqueue(&mut conn, "batch.item", json!({ "i": i }), Utc::now())
                .await
                .expect("enqueue batch job");
            expected_ids.insert(id);
        }
    }

    let counts: Arc<Mutex<HashMap<Uuid, u32>>> = Arc::new(Mutex::new(HashMap::new()));
    let counts_handler = Arc::clone(&counts);
    let handlers = Handlers::new().register("batch.item", move |payload| {
        let counts = Arc::clone(&counts_handler);
        async move {
            let id_str = payload["job_id"]
                .as_str()
                .ok_or_else(|| "missing job_id".to_owned())?;
            let id = Uuid::parse_str(id_str).map_err(|e| e.to_string())?;
            let mut guard = counts.lock().await;
            *guard.entry(id).or_insert(0) += 1;
            Ok(())
        }
    });

    // Tag each job's payload with its own id so the handler can count invocations per id.
    for id in &expected_ids {
        sqlx::query(
            "UPDATE jobs SET payload = jsonb_build_object('job_id', $2::text) WHERE id = $1",
        )
        .bind(id)
        .bind(id.to_string())
        .execute(&pool)
        .await
        .expect("tag payload");
    }

    let worker_a = Worker::new(pool.clone(), handlers.clone())
        .with_poll_interval(StdDuration::from_millis(10));
    let worker_b =
        Worker::new(pool.clone(), handlers).with_poll_interval(StdDuration::from_millis(10));

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let rx_a = shutdown_rx.clone();
    let rx_b = shutdown_rx;
    let handle_a = tokio::spawn(async move {
        worker_a
            .run(async move {
                let mut rx = rx_a;
                let _ = rx.wait_for(|&s| s).await;
            })
            .await;
    });
    let handle_b = tokio::spawn(async move {
        worker_b
            .run(async move {
                let mut rx = rx_b;
                let _ = rx.wait_for(|&s| s).await;
            })
            .await;
    });

    let deadline = tokio::time::Instant::now() + StdDuration::from_secs(10);
    loop {
        let done_count: i64 = sqlx::query_scalar("SELECT count(*) FROM jobs WHERE status = 'done'")
            .fetch_one(&pool)
            .await
            .expect("count done");
        if done_count == 20 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for 20 jobs to complete (done={done_count})"
        );
        tokio::time::sleep(StdDuration::from_millis(25)).await;
    }

    let _ = shutdown_tx.send(true);
    handle_a.await.expect("worker a");
    handle_b.await.expect("worker b");

    let recorded = counts.lock().await;
    assert_eq!(recorded.len(), 20);
    for id in &expected_ids {
        assert_eq!(
            recorded.get(id).copied(),
            Some(1),
            "job {id} must run exactly once"
        );
    }
}

#[sqlx::test]
async fn worker_finishes_in_flight_job_before_stopping_on_shutdown(pool: PgPool) {
    let id = {
        let mut conn = pool.acquire().await.expect("acquire conn");
        enqueue(&mut conn, "slow.job", json!({}), Utc::now())
            .await
            .expect("enqueue")
    };

    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let started_h = Arc::clone(&started);
    let release_h = Arc::clone(&release);

    let handlers = Handlers::new().register("slow.job", move |_payload| {
        let started = Arc::clone(&started_h);
        let release = Arc::clone(&release_h);
        async move {
            started.notify_one();
            release.notified().await;
            Ok(())
        }
    });

    let worker =
        Worker::new(pool.clone(), handlers).with_poll_interval(StdDuration::from_millis(15));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let handle = tokio::spawn(async move {
        worker
            .run(async move {
                let mut rx = shutdown_rx;
                let _ = rx.wait_for(|&s| s).await;
            })
            .await;
    });

    started.notified().await;
    // Signal shutdown while the job is still running, then allow the job to finish.
    let _ = shutdown_tx.send(true);
    release.notify_one();

    tokio::time::timeout(StdDuration::from_secs(3), handle)
        .await
        .expect("worker should exit shortly after finishing its job")
        .expect("worker join");

    let finished = fetch_job(&pool, id).await;
    assert_eq!(finished.status, JobStatus::Done);
}

async fn wait_for_status(
    pool: &PgPool,
    id: Uuid,
    expected: JobStatus,
    timeout: StdDuration,
) -> Job {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let job = fetch_job(pool, id).await;
        if job.status == expected {
            return job;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for job {id} to reach {expected:?}; current={:?}",
            job.status
        );
        tokio::time::sleep(StdDuration::from_millis(20)).await;
    }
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
