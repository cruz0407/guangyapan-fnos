//! D58/D76: fair, shared, low-burst download rate limiter.
//!
//! History: the original `gosh_dl::RateLimiter` was a debt-based token bucket
//! with a one-second burst and no fair queue, so concurrent connections booked
//! whole batches immediately, swung between ~14 MB/s and ~48 MB/s and could
//! exceed the aggregate limit. D58 replaced it with a FIFO token bucket where
//! only the head waiter accrued credit. That fixed fairness but introduced the
//! D76 regression: each head waiter slept for its exact remaining time and
//! re-checked a capped bucket, so every timer overshoot and wake-up hop either
//! hit the 1 MiB burst cap (losing credit) or serialised the next waiter behind
//! the previous wake-up. At high rates (50 MB/s) and larger batches that cost
//! 20-40 % of the configured throughput and made 0.8 s speed samples jump.
//!
//! D76 schedules every request on an absolute virtual-time calendar instead
//! (GCRA / virtual scheduling with a byte burst):
//!
//! - `tat` (theoretical arrival time) is the instant at which the bucket would
//!   become full again after serving every reservation made so far.
//! - Arriving in FIFO order, a request of `bytes` reserves `bytes / rate` of
//!   calendar time; its deadline is `max(now, tat + d - burst_time)` so up to
//!   `burst_for(rate)` bytes (never more than 250 ms or 1 MiB) may start
//!   immediately after an idle period.
//! - Deadlines are absolute: when a woken task is late (timer granularity,
//!   scheduler delay) the following reservations keep their ideal times, and
//!   overdue requests catch up immediately. No credit is clamped away, there is
//!   no head-to-next wake-up chain, and the long-run aggregate stays at the
//!   configured rate for any batch size or connection count.
//! - Cancellation removes the waiter and shifts every later reservation
//!   earlier by the cancelled slot, so a paused/cancelled connection never
//!   blocks the others.
//! - `set_limit` (only when the effective rate changes; unchanged refreshes are
//!   a cheap no-op) rebuilds the calendar at the new rate with the new burst and
//!   wakes every sleeper, so 5 -> 50 MB/s converges immediately.

use std::{
    collections::VecDeque,
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::sync::watch;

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

fn add_secs(at: Instant, secs: f64) -> Instant {
    let secs = if secs.is_finite() && secs > 0.0 {
        secs
    } else {
        0.0
    };
    at.checked_add(Duration::from_secs_f64(secs)).unwrap_or(at)
}

fn duration_secs(bytes: u64, rate: u64) -> f64 {
    bytes as f64 / rate.max(1) as f64
}

struct Waiter {
    id: u64,
    bytes: u64,
    deadline: Instant,
}

struct State {
    /// Bytes per second; `None` = unlimited.
    rate: Option<u64>,
    /// Virtual time at which the bucket becomes full again after every
    /// reservation made so far (meaningful while `rate` is `Some`).
    tat: Instant,
    queue: VecDeque<Waiter>,
    next_id: u64,
}

impl State {
    /// Reserve `bytes` for a request arriving at `now` and return its deadline.
    /// Keeps FIFO order: the calendar extends from the current `tat`.
    fn reserve(&mut self, rate: u64, now: Instant, bytes: u64) -> Instant {
        if self.tat < now {
            self.tat = now;
        }
        let burst_time = duration_secs(burst_for(rate), rate);
        let duration = duration_secs(bytes, rate);
        let wait = (self.tat.saturating_duration_since(now).as_secs_f64() + duration - burst_time)
            .max(0.0);
        let deadline = add_secs(now, wait);
        self.tat = add_secs(self.tat, duration);
        deadline
    }

    /// Rebuild every queued reservation from `now` at `rate`.
    fn rebuild(&mut self, rate: u64, now: Instant) {
        self.tat = now;
        let queued: Vec<(u64, u64)> = self
            .queue
            .iter()
            .map(|waiter| (waiter.id, waiter.bytes))
            .collect();
        self.queue.clear();
        for (id, bytes) in queued {
            let deadline = self.reserve(rate, now, bytes);
            self.queue.push_back(Waiter {
                id,
                bytes,
                deadline,
            });
        }
    }

    fn remove(&mut self, id: u64, reallocate: bool) -> Option<usize> {
        let index = self.queue.iter().position(|waiter| waiter.id == id)?;
        let removed = self.queue.remove(index)?;
        if reallocate && let Some(rate) = self.rate {
            let now = Instant::now();
            let duration = Duration::from_secs_f64(duration_secs(removed.bytes, rate));
            let earlier = |at: Instant| -> Instant {
                let shifted = at.checked_sub(duration).unwrap_or(now);
                if shifted < now { now } else { shifted }
            };
            self.tat = earlier(self.tat);
            for waiter in self.queue.iter_mut().skip(index) {
                waiter.deadline = earlier(waiter.deadline);
            }
        }
        Some(index)
    }
}

/// Bounded waiters are released when this guard is dropped without completing
/// (cancelled `acquire` future), so no abandoned reservation blocks others.
struct Registration<'a> {
    limiter: &'a RateLimiter,
    id: u64,
    armed: bool,
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let wake = {
            let mut state = self
                .limiter
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let removed = state.remove(self.id, true).is_some();
            removed && !state.queue.is_empty()
        };
        if wake {
            self.limiter.bump();
        }
    }
}

/// Fair shared byte-rate limiter. See the module documentation.
pub struct RateLimiter {
    state: Mutex<State>,
    changed: watch::Sender<u64>,
}

impl RateLimiter {
    /// Create a limiter. `limit` is bytes/second; `None` or `Some(0)` means
    /// unlimited.
    pub fn new(limit: Option<u64>) -> Self {
        let rate = normalize(limit);
        let (changed, _) = watch::channel(0u64);
        Self {
            state: Mutex::new(State {
                rate,
                tat: Instant::now(),
                queue: VecDeque::new(),
                next_id: 0,
            }),
            changed,
        }
    }

    fn bump(&self) {
        self.changed.send_modify(|generation| {
            *generation = generation.wrapping_add(1);
        });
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
        let changed = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.rate == rate {
                return;
            }
            state.rate = rate;
            if let Some(rate) = rate {
                // Reset to the new burst and reschedule every queued waiter in
                // FIFO order: old-rate debt never leaks into the new limit.
                state.rebuild(rate, Instant::now());
            } else {
                state.queue.clear();
            }
            true
        };
        if changed {
            self.bump();
        }
    }

    /// Wait until `bytes` fit the shared aggregate limit, then return.
    /// Dropping the returned future cancels the reservation cleanly.
    pub async fn acquire(&self, bytes: u64) {
        if bytes == 0 {
            return;
        }
        let mut wakeups = self.changed.subscribe();
        let id = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(rate) = state.rate else { return };
            state.next_id = state.next_id.wrapping_add(1);
            let id = state.next_id;
            let now = Instant::now();
            let deadline = state.reserve(rate, now, bytes);
            state.queue.push_back(Waiter {
                id,
                bytes,
                deadline,
            });
            id
        };
        let mut registration = Registration {
            limiter: self,
            id,
            armed: true,
        };
        loop {
            let deadline = {
                let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                if state.rate.is_none() {
                    drop(state);
                    return registration.finish_unlimited();
                }
                let Some(waiter) = state.queue.iter().find(|waiter| waiter.id == id) else {
                    drop(state);
                    registration.armed = false;
                    return;
                };
                waiter.deadline
            };
            let now = Instant::now();
            if now >= deadline {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                if state.rate.is_none() {
                    drop(state);
                    return registration.finish_unlimited();
                }
                let due = state
                    .queue
                    .iter()
                    .position(|waiter| waiter.id == id)
                    .is_some_and(|index| state.queue[index].deadline <= now);
                if due {
                    // Its slot has arrived: consume it. Absent a concurrent
                    // cancellation no later reservation changes, so there is
                    // nothing to wake.
                    state.remove(id, false);
                    drop(state);
                    registration.armed = false;
                    return;
                }
                // Rescheduled to a later deadline while we were waking.
                continue;
            }
            tokio::select! {
                _ = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)) => {}
                _ = wakeups.changed() => {}
            }
        }
    }
}

impl Registration<'_> {
    fn finish_unlimited(&mut self) {
        let wake = {
            let mut state = self
                .limiter
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let removed = state.remove(self.id, true).is_some();
            self.armed = false;
            removed && !state.queue.is_empty()
        };
        if wake {
            self.limiter.bump();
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
        // both tasks must receive a comparable share.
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
        let limiter = RateLimiter::new(Some(1024 * 1024)); // burst 256 KiB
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

    fn state_with(rate: u64, base: Instant) -> State {
        State {
            rate: Some(rate),
            tat: base,
            queue: VecDeque::new(),
            next_id: 0,
        }
    }

    fn secs(at: Instant, base: Instant) -> f64 {
        at.saturating_duration_since(base).as_secs_f64()
    }

    #[test]
    fn virtual_calendar_delivers_exact_long_run_rate_without_credit_loss() {
        // D76: the old FIFO token bucket booked each waiter's exact remaining
        // sleep and re-checked a capped bucket, so timer overshoot was clamped
        // away at the 1 MiB burst cap: 4 waiters x 1 MiB at 50 MB/s delivered
        // ~32 MB/s. The virtual calendar reserves absolute `bytes / rate`
        // slices, so the long-run pacing is exact for every batch size.
        let rate = 50 * 1024 * 1024u64;
        for request in [128 * 1024u64, 512 * 1024, 1024 * 1024] {
            let base = Instant::now();
            let mut state = state_with(rate, base);
            let burst_time = duration_secs(burst_for(rate), rate);
            let slot = duration_secs(request, rate);
            let requests = 32u64;
            let deadlines: Vec<f64> = (0..requests)
                .map(|_| secs(state.reserve(rate, base, request), base))
                .collect();
            // Every request's reservation is its ideal token-bucket slot:
            // max(0, (i + 1) * slot - burst_time).
            for (index, deadline) in deadlines.iter().enumerate() {
                let ideal = ((index + 1) as f64 * slot - burst_time).max(0.0);
                assert!(
                    (deadline - ideal).abs() < 1e-6,
                    "request {request}: deadline {deadline} != ideal {ideal}"
                );
            }
            // After the bounded burst, consecutive requests are paced exactly
            // one slot apart, so total time for all bytes is bytes / rate
            // minus at most the burst (never timer-rounded per batch).
            let last = deadlines.last().copied().unwrap();
            let ideal_total = (requests as f64 * slot - burst_time).max(0.0);
            assert!(
                (last - ideal_total).abs() < 1e-6,
                "request {request}: last deadline {last} != {ideal_total}"
            );
        }
    }

    #[test]
    fn late_wakes_do_not_shift_later_reservations() {
        // A waiter that wakes late must only delay its own bytes: the next
        // request keeps its ideal slot instead of inheriting the lateness
        // (single-stream throughput stays at the limit under timer jitter).
        let rate = 50 * 1024 * 1024u64;
        let request = 512 * 1024u64;
        let slot = duration_secs(request, rate);
        let base = Instant::now();
        let mut state = state_with(rate, base);
        // Two immediate requests use the 1 MiB burst.
        assert_eq!(secs(state.reserve(rate, base, request), base), 0.0);
        assert_eq!(secs(state.reserve(rate, base, request), base), 0.0);
        // Third request is due 10 ms after start; suppose it wakes 15 ms late
        // and the fourth request is enqueued only after that late write.
        let third = secs(state.reserve(rate, base, request), base);
        assert!((third - slot).abs() < 1e-6, "third deadline {third}");
        let late_enqueue = base + Duration::from_secs_f64(third + 0.015);
        // The overdue request runs immediately (catch-up) instead of adding
        // the 15 ms lateness to the schedule...
        let fourth = secs(state.reserve(rate, late_enqueue, request), base);
        assert!(
            (fourth - secs(late_enqueue, base)).abs() < 1e-6,
            "overdue request was not released immediately: {fourth}"
        );
        // ...and the following reservation keeps its ideal slot (5th request:
        // 5 * slot - burst = 30 ms), so long-run throughput is unchanged.
        let fifth = secs(state.reserve(rate, late_enqueue, request), base);
        let ideal = 5.0 * slot - duration_secs(burst_for(rate), rate);
        assert!(
            (fifth - ideal).abs() < 1e-6,
            "later slot drifted after a late wake: {fifth} vs {ideal}"
        );
    }

    #[test]
    fn rebuild_applies_new_rate_and_burst_to_queued_waiters() {
        // 5 -> 50 MB/s with queued waiters: the old-rate calendar is discarded
        // and every waiter is rescheduled from now at the new rate, so the
        // whole queue drains at 50 MB/s after a bounded 1 MiB burst.
        let low = 5 * 1024 * 1024u64;
        let high = 50 * 1024 * 1024u64;
        let request = 512 * 1024u64;
        let base = Instant::now();
        let mut state = state_with(low, base);
        for id in 0..4u64 {
            let deadline = state.reserve(low, base, request);
            state.queue.push_back(Waiter {
                id,
                bytes: request,
                deadline,
            });
        }
        // At 5 MB/s the four 512 KiB requests take ~400 ms (2 MiB minus the
        // 1.25 MiB burst ... clamped to 1 MiB -> 1 MiB left at 5 MB/s = 200 ms).
        let old_last = secs(state.queue.back().unwrap().deadline, base);
        assert!(
            old_last >= 0.15,
            "old rate calendar not applied: {old_last}"
        );

        let raised_at = base;
        state.rebuild(high, raised_at);
        let burst_time = duration_secs(burst_for(high), high);
        let slot = duration_secs(request, high);
        let deadlines: Vec<f64> = state
            .queue
            .iter()
            .map(|waiter| secs(waiter.deadline, raised_at))
            .collect();
        for (index, deadline) in deadlines.iter().enumerate() {
            let ideal = ((index + 1) as f64 * slot - burst_time).max(0.0);
            assert!(
                (deadline - ideal).abs() < 1e-6,
                "rebuilt deadline {index}: {deadline} != {ideal}"
            );
        }
        // 4 x 512 KiB = 2 MiB at 50 MiB/s is 40 ms; the first 1 MiB is burst.
        let last = *deadlines.last().unwrap();
        assert!(last <= 0.025, "new rate not applied to the queue: {last}");
    }

    #[tokio::test]
    async fn raising_from_5_to_50_mb_per_second_converges_without_swings() {
        // End-to-end measurement of the same transition lives in
        // `download::d76_tests` and `transfers::exec::tests`; here the live
        // `set_limit` switch is checked against the real clock with a small
        // wait so CI scheduling jitter cannot mask a stale old-rate calendar.
        let limiter = Arc::new(RateLimiter::new(Some(5 * 1024 * 1024)));
        let consumed = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let mut tasks = Vec::new();
        for _ in 0..4 {
            let limiter = limiter.clone();
            let consumed = consumed.clone();
            tasks.push(tokio::spawn(async move {
                loop {
                    limiter.acquire(128 * 1024).await;
                    consumed.fetch_add(128 * 1024, std::sync::atomic::Ordering::Relaxed);
                }
            }));
        }
        let started = Instant::now();
        let mut last = 0u64;
        let mut windows = Vec::new();
        let mut raised = false;
        while started.elapsed() < Duration::from_millis(2600) {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let bytes = consumed.load(std::sync::atomic::Ordering::Relaxed);
            windows.push(((bytes - last) as f64 / 0.5, started.elapsed().as_secs_f64()));
            last = bytes;
            if !raised && started.elapsed() >= Duration::from_millis(900) {
                limiter.set_limit(Some(50 * 1024 * 1024));
                raised = true;
            }
        }
        for task in tasks {
            task.abort();
        }
        // Last window is the steady 50 MB/s phase (the earlier windows cover
        // the 5 MB/s phase and the switch): a stale 5 MB/s calendar reads ~0.1x
        // of the new limit, while the loose band leaves CI CPU contention room
        // (the exact 0.93x..=1.05x contract is asserted end-to-end in
        // `download::d76_tests`).
        let last_rate = windows.last().map(|entry| entry.0).unwrap_or(0.0);
        assert!(
            last_rate >= 0.70 * 50.0 * 1024.0 * 1024.0,
            "raise to 50 MB/s did not take effect: windows {windows:?}"
        );
        assert!(
            last_rate <= 1.10 * 50.0 * 1024.0 * 1024.0,
            "raise exceeded 50 MB/s: windows {windows:?}"
        );
    }

    #[tokio::test]
    async fn set_limit_same_value_keeps_credit() {
        let limiter = RateLimiter::new(Some(2 * 1024 * 1024));
        limiter.acquire(64 * 1024).await;
        let before = limiter.limit();
        limiter.set_limit(before);
        limiter.set_limit(before);
        // No reset: the remaining burst is still immediately available.
        let start = Instant::now();
        limiter.acquire(64 * 1024).await;
        assert!(start.elapsed() < Duration::from_millis(50));
    }
}
