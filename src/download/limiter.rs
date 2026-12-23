//! D58: fair, shared, low-burst download rate limiter.
//!
//! The previous implementation (`gosh_dl::RateLimiter`) used a debt-based token
//! bucket with a one-second burst ([`max(rate, 8 KiB)`]) and no fair queue:
//! every concurrent task/connection booked its whole batch immediately (going
//! negative) and slept independently. Two tasks sharing one bucket could
//! therefore burst a combined 2 s of credit up-front and then starve/fight over
//! the debt, which showed up as 0.8 s speed samples swinging between ~14 MB/s
//! and ~48 MB/s and an aggregate well above the configured limit.
//!
//! This limiter keeps the compatible surface (`new` / `limit` / `set_limit` /
//! `acquire`) but changes the accounting:
//!
//! - **Small burst**: `rate / 4` clamped to `16 KiB..=1 MiB` (at most 250 ms of
//!   data; at 50 MB/s that is 1 MiB = 20 ms). An idle bucket never accumulates
//!   a full second of credit.
//! - **FIFO fair queue**: waiters are served strictly in arrival order. Tokens
//!   accrue only for the head waiter; when it has collected its full request it
//!   consumes them and the next waiter takes its turn. A task with several
//!   connections therefore gets one batch per connection in rotation, and every
//!   task with the same batch budget receives the same bytes per round.
//! - **Requests larger than the burst**: while a head waiter is pending the
//!   bucket is allowed to fill to `max(burst, head_request)` (never beyond the
//!   head's need), so a large batch cannot deadlock waiting for more credit than
//!   the bucket cap.
//! - **Prompt cancellation**: `acquire` only reserves credit when its future
//!   completes. Dropping the future (a cancelled download or paused task) removes
//!   the waiter from the FIFO queue and hands the turn to the next waiter; no
//!   ghost debt is left behind.
//! - **Immediate limit changes**: `set_limit` only reacts when the effective
//!   rate actually changes, resets the bucket to the new small burst (never
//!   old-rate debt) and wakes every waiter, so 5 -> 50 MB/s recovers promptly
//!   while repeated same-value refreshes stay a cheap no-op.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Notify;

/// Burst floor so very slow limits still make progress.
const MIN_BURST: u64 = 16 * 1024;
/// Hard burst ceiling (never a one-second hoard at high rates).
const MAX_BURST: u64 = 1024 * 1024;
/// Target burst: one quarter of a second of budget, bounded to 16 KiB..=1 MiB
/// so tiny limits still progress and high limits never hoard a full second of
/// credit (at 50 MB/s the 1 MiB cap is only ~20 ms of data).
const BURST_DIVISOR: u64 = 4;

/// Small, bounded burst for `rate` bytes/second.
pub fn burst_for(rate: u64) -> u64 {
    (rate / BURST_DIVISOR).clamp(MIN_BURST, MAX_BURST)
}

struct Waiter {
    id: u64,
    bytes: u64,
    notify: Notify,
}

struct State {
    /// Bytes per second; `None` = unlimited.
    rate: Option<u64>,
    /// Available credit in bytes (floating point to keep fractional accrual).
    tokens: f64,
    last: Instant,
    queue: VecDeque<Arc<Waiter>>,
    next_id: u64,
}

impl State {
    fn refill(&mut self, rate: u64) {
        let now = Instant::now();
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.last = now;
        let front_need = self.queue.front().map_or(0, |waiter| waiter.bytes);
        let cap = burst_for(rate).max(front_need) as f64;
        self.tokens = (self.tokens + elapsed * rate as f64).min(cap);
    }
}

/// Bounded waiters are released when this guard is dropped without completing
/// (cancelled `acquire` future), so no abandoned entry blocks the FIFO queue.
struct Registration<'a> {
    limiter: &'a RateLimiter,
    waiter: Arc<Waiter>,
    armed: bool,
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let next = {
            let mut state = self
                .limiter
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let mut removed_front = false;
            if let Some(index) = state
                .queue
                .iter()
                .position(|waiter| waiter.id == self.waiter.id)
            {
                removed_front = index == 0;
                state.queue.remove(index);
            }
            removed_front
                .then(|| state.queue.front().cloned())
                .flatten()
        };
        if let Some(next) = next {
            next.notify.notify_one();
        }
    }
}

/// Fair shared byte-rate limiter. See the module documentation.
pub struct RateLimiter {
    state: Mutex<State>,
}

impl RateLimiter {
    /// Create a limiter. `limit` is bytes/second; `None` or `Some(0)` means
    /// unlimited.
    pub fn new(limit: Option<u64>) -> Self {
        let rate = normalize(limit);
        Self {
            state: Mutex::new(State {
                rate,
                tokens: rate.map_or(0.0, |rate| burst_for(rate) as f64),
                last: Instant::now(),
                queue: VecDeque::new(),
                next_id: 0,
            }),
        }
    }

    /// Current limit in bytes/second (`None` = unlimited).
    pub fn limit(&self) -> Option<u64> {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .rate
    }

    /// Replace the limit immediately. `None` or `Some(0)` means unlimited.
    /// Unchanged values are a no-op (the per-chunk refresh calls this often).
    pub fn set_limit(&self, limit: Option<u64>) {
        let rate = normalize(limit);
        let waiters: Vec<Arc<Waiter>> = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.rate == rate {
                return;
            }
            state.rate = rate;
            state.last = Instant::now();
            // Reset to the new small burst: an old-rate debt is useless and an
            // old-rate hoard must not leak a burst into the new limit.
            state.tokens = rate.map_or(0.0, |rate| burst_for(rate) as f64);
            state.queue.iter().cloned().collect()
        };
        for waiter in waiters {
            waiter.notify.notify_one();
        }
    }

    /// Wait until `bytes` of credit are available at the shared aggregate rate
    /// and consume them. Dropping the returned future cancels the wait cleanly.
    pub async fn acquire(&self, bytes: u64) {
        if bytes == 0 {
            return;
        }
        let waiter = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(rate) = state.rate else { return };
            state.refill(rate);
            state.next_id = state.next_id.wrapping_add(1);
            let waiter = Arc::new(Waiter {
                id: state.next_id,
                bytes,
                notify: Notify::new(),
            });
            state.queue.push_back(waiter.clone());
            waiter
        };
        let mut registration = Registration {
            limiter: self,
            waiter: waiter.clone(),
            armed: true,
        };
        loop {
            let wait: Option<Duration> = {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                let Some(rate) = state.rate else {
                    if let Some(index) = state.queue.iter().position(|entry| entry.id == waiter.id)
                    {
                        let was_front = index == 0;
                        state.queue.remove(index);
                        let next = was_front.then(|| state.queue.front().cloned()).flatten();
                        drop(state);
                        registration.armed = false;
                        if let Some(next) = next {
                            next.notify.notify_one();
                        }
                        return;
                    }
                    drop(state);
                    registration.armed = false;
                    return;
                };
                state.refill(rate);
                let is_front = state
                    .queue
                    .front()
                    .is_some_and(|entry| entry.id == waiter.id);
                if !is_front {
                    // Another waiter owns the accruing credit; wake when it is
                    // served (or when the limit changes).
                    None
                } else if state.tokens >= waiter.bytes as f64 {
                    state.tokens -= waiter.bytes as f64;
                    state.queue.pop_front();
                    let next = state.queue.front().cloned();
                    drop(state);
                    registration.armed = false;
                    if let Some(next) = next {
                        next.notify.notify_one();
                    }
                    return;
                } else {
                    let remaining = waiter.bytes as f64 - state.tokens;
                    let seconds = remaining / rate as f64;
                    Some(Duration::from_secs_f64(seconds.max(0.000_5)))
                }
            };
            match wait {
                Some(duration) => {
                    tokio::select! {
                        _ = tokio::time::sleep(duration) => {}
                        _ = waiter.notify.notified() => {}
                    }
                }
                None => waiter.notify.notified().await,
            }
        }
    }
}

fn normalize(limit: Option<u64>) -> Option<u64> {
    limit.filter(|rate| *rate > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn assert_close(actual: f64, expected: f64, tolerance: f64) {
        assert!(
            (actual - expected).abs() <= tolerance,
            "actual {actual} not within {tolerance} of {expected}"
        );
    }

    #[test]
    fn burst_is_small_and_bounded() {
        assert_eq!(burst_for(16 * 1024), 16 * 1024);
        assert_eq!(burst_for(256 * 1024), 65_536);
        assert_eq!(burst_for(512 * 1024), 131_072);
        assert_eq!(burst_for(4 * 1024 * 1024), 1024 * 1024);
        assert_eq!(burst_for(50 * 1024 * 1024), 1024 * 1024);
        assert_eq!(burst_for(1024 * 1024 * 1024), 1024 * 1024);
        // Burst is capped at 1 MiB and never exceeds a quarter second for rates
        // above 64 KiB/s (in particular never a full second at high rates).
        for rate in [256 * 1024u64, 1024 * 1024, 50 * 1024 * 1024] {
            assert!(burst_for(rate) <= rate / 4);
            assert!(burst_for(rate) <= 1024 * 1024);
        }
    }

    #[tokio::test]
    async fn unlimited_and_zero_never_wait() {
        for limit in [None, Some(0)] {
            let limiter = RateLimiter::new(limit);
            assert_eq!(limiter.limit(), None);
            let start = Instant::now();
            limiter.acquire(100 * 1024 * 1024).await;
            assert!(start.elapsed() < Duration::from_millis(100));
        }
    }

    #[tokio::test]
    async fn aggregate_rate_stays_close_and_two_waiters_share_fairly() {
        // D58 steady-state check: two waiters share 16 MiB/s for 80 MiB total
        // (~5 s). The 5-second average must stay within 1.05x of the limit and
        // both tasks must receive a comparable share (no 14 vs 48 MB/s split).
        let rate = 16 * 1024 * 1024u64;
        let limiter = Arc::new(RateLimiter::new(Some(rate)));
        let start = Instant::now();
        let mut tasks = Vec::new();
        for _ in 0..2 {
            let limiter = limiter.clone();
            tasks.push(tokio::spawn(async move {
                for _ in 0..160 {
                    limiter.acquire(256 * 1024).await;
                }
                start.elapsed().as_secs_f64()
            }));
        }
        let mut finishes = Vec::new();
        for task in tasks {
            finishes.push(task.await.unwrap());
        }
        let slowest = finishes.iter().copied().fold(0.0f64, f64::max);
        let total = 2.0 * 160.0 * 256.0 * 1024.0;
        let measured = total / slowest.max(0.001);
        assert!(
            measured <= rate as f64 * 1.05,
            "5 s aggregate rate {measured} exceeded 1.05x limit {rate}"
        );
        assert!(
            measured >= rate as f64 * 0.90,
            "5 s aggregate rate {measured} far below limit {rate}"
        );
        let fastest = finishes.iter().copied().fold(f64::INFINITY, f64::min);
        assert!(
            slowest <= fastest * 1.25,
            "tasks were not served fairly: finishes {finishes:?}"
        );
    }

    #[tokio::test]
    async fn fifo_order_is_preserved_between_waiters() {
        let limiter = Arc::new(RateLimiter::new(Some(512 * 1024)));
        // Consume the initial burst so every waiter is genuinely queued.
        limiter.acquire(512 * 1024).await;
        let order = Arc::new(Mutex::new(Vec::<u8>::new()));
        let mut tasks = Vec::new();
        for id in 0..4u8 {
            let limiter = limiter.clone();
            let order = order.clone();
            tasks.push(tokio::spawn(async move {
                limiter.acquire(16 * 1024).await;
                order.lock().unwrap().push(id);
            }));
            // Register each waiter in deterministic order.
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        for task in tasks {
            task.await.unwrap();
        }
        assert_eq!(*order.lock().unwrap(), vec![0, 1, 2, 3]);
    }

    #[tokio::test]
    async fn request_larger_than_burst_completes_without_deadlock() {
        let limiter = RateLimiter::new(Some(1024 * 1024)); // burst 102 KiB
        let start = Instant::now();
        limiter.acquire(512 * 1024).await;
        let elapsed = start.elapsed().as_secs_f64();
        // ~512 KiB at 1 MiB/s minus the 256 KiB burst.
        assert_close(elapsed, (512.0 - 256.0) / 1024.0, 0.25);
    }

    #[tokio::test]
    async fn dropping_waiter_releases_queue_for_next() {
        let limiter = Arc::new(RateLimiter::new(Some(64 * 1024))); // burst 16 KiB
        // Exhaust the burst.
        limiter.acquire(16 * 1024).await;
        let first = {
            let limiter = limiter.clone();
            tokio::spawn(async move {
                limiter.acquire(1024 * 1024).await;
            })
        };
        tokio::time::sleep(Duration::from_millis(30)).await;
        let second = {
            let limiter = limiter.clone();
            tokio::spawn(async move {
                limiter.acquire(16 * 1024).await;
            })
        };
        tokio::time::sleep(Duration::from_millis(30)).await;
        // Cancel the blocking head; the small waiter must complete promptly.
        first.abort();
        let start = Instant::now();
        tokio::time::timeout(Duration::from_millis(700), second)
            .await
            .expect("cancelled head blocked the next waiter")
            .unwrap();
        assert!(start.elapsed() < Duration::from_millis(700));
    }

    #[tokio::test]
    async fn raising_limit_releases_blocked_waiter_quickly_and_lowering_slows() {
        let limiter = Arc::new(RateLimiter::new(Some(16 * 1024)));
        limiter.acquire(16 * 1024).await; // drain burst
        let waiter = {
            let limiter = limiter.clone();
            tokio::spawn(async move {
                limiter.acquire(2 * 1024 * 1024).await;
            })
        };
        tokio::time::sleep(Duration::from_millis(80)).await;
        let raised_at = Instant::now();
        limiter.set_limit(Some(32 * 1024 * 1024)); // 16 KiB/s -> 32 MiB/s
        tokio::time::timeout(Duration::from_millis(500), waiter)
            .await
            .expect("raise did not release waiter promptly")
            .unwrap();
        assert!(raised_at.elapsed() < Duration::from_millis(500));

        // Lowering takes effect on the next waiter instead of keeping old credit.
        limiter.set_limit(Some(256 * 1024)); // burst 64 KiB
        let start = Instant::now();
        limiter.acquire(256 * 1024).await;
        let elapsed = start.elapsed().as_secs_f64();
        assert!(elapsed >= 0.40, "lowered limit not applied: {elapsed}s");
    }

    #[tokio::test]
    async fn set_limit_same_value_keeps_credit() {
        let limiter = RateLimiter::new(Some(2 * 1024 * 1024));
        limiter.acquire(64 * 1024).await;
        let before = limiter.limit();
        limiter.set_limit(before);
        limiter.set_limit(before);
        // No reset: the remaining ~144 KiB burst is still immediately available.
        let start = Instant::now();
        limiter.acquire(64 * 1024).await;
        assert!(start.elapsed() < Duration::from_millis(50));
    }
}
