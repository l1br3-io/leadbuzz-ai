//! The keyed limiter every module reuses: so many events per window, per key.

use std::collections::HashMap;
use std::fmt;
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use governor::Quota;
use governor::middleware::NoOpMiddleware;
use governor::state::keyed::DefaultKeyedStateStore;

/// The time a limiter reads, so a test can move it instead of waiting.
pub trait Clock: fmt::Debug + Send + Sync {
    /// How much time has passed since this clock began.
    fn elapsed(&self) -> Duration;
}

/// The clock of the running binary.
#[derive(Debug, Clone)]
struct RealClock {
    start: Instant,
}

impl RealClock {
    fn new() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

impl Clock for RealClock {
    fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }
}

/// A clock that moves only when a test says so.
#[derive(Debug, Default)]
pub struct FakeClock {
    nanos: AtomicU64,
}

impl FakeClock {
    /// Moves the clock forward by `by`.
    pub fn advance(&self, by: Duration) {
        let nanos = u64::try_from(by.as_nanos()).expect("a duration below 584 years");
        self.nanos.fetch_add(nanos, Ordering::Relaxed);
    }
}

impl Clock for FakeClock {
    fn elapsed(&self) -> Duration {
        Duration::from_nanos(self.nanos.load(Ordering::Relaxed))
    }
}

/// Lets governor read a [`Clock`], as the time since that clock began.
#[derive(Debug, Clone)]
struct GovernorClock(Arc<dyn Clock>);

impl governor::clock::Clock for GovernorClock {
    type Instant = Duration;

    fn now(&self) -> Duration {
        self.0.elapsed()
    }
}

/// One limit, with a bucket for every key seen under it.
type Buckets = governor::RateLimiter<
    String,
    DefaultKeyedStateStore<String>,
    GovernorClock,
    NoOpMiddleware<Duration>,
>;

/// An in-memory, keyed limiter, with a bucket per key: a key may act `limit`
/// times in a burst, then once every `window / limit`. What it may not do
/// yet, [`Self::check`] refuses with the time left to wait.
///
/// A key, once seen, stays in memory until the process restarts.
#[derive(Debug)]
pub struct RateLimiter {
    clock: Arc<dyn Clock>,
    limits: Mutex<HashMap<(u32, Duration), Arc<Buckets>>>,
}

impl RateLimiter {
    /// A limiter on the running binary's clock.
    pub fn new() -> Self {
        Self::with_clock(Arc::new(RealClock::new()))
    }

    /// A limiter on a clock the caller supplies, as a test does.
    pub fn with_clock(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            limits: Mutex::new(HashMap::new()),
        }
    }

    /// Records one event for `key` against `limit` events per `window`, and
    /// returns how long the key must wait when it is over the limit.
    ///
    /// `limit` is at least one, and `window` at least a nanosecond per event.
    pub fn check(&self, key: &str, limit: u32, window: Duration) -> Option<Duration> {
        // Read before the check, so the wait errs on the long side.
        let now = self.clock.elapsed();
        self.buckets(limit, window)
            .check_key(&key.to_owned())
            .err()
            .map(|not_until| not_until.wait_time_from(now))
    }

    fn buckets(&self, limit: u32, window: Duration) -> Arc<Buckets> {
        let mut limits = self.limits.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(limits.entry((limit, window)).or_insert_with(|| {
            Arc::new(Buckets::new(
                quota(limit, window),
                DefaultKeyedStateStore::default(),
                GovernorClock(Arc::clone(&self.clock)),
            ))
        }))
    }
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

/// `limit` events spread evenly over `window`, all of them available at once.
fn quota(limit: u32, window: Duration) -> Quota {
    let limit = NonZeroU32::new(limit).expect("a limit is at least one");
    Quota::with_period(window / limit.get())
        .expect("a window holds at least a nanosecond per event")
        .allow_burst(limit)
}
