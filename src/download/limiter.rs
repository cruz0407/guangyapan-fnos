//! D58/D76/D78: fair, shared, low-burst download rate limiter.
//!
//! History: the original `gosh_dl::RateLimiter` was a debt-based token bucket
//! with a one-second burst and no fair queue, so concurrent connections booked
//! whole batches immediately, swung between ~14 MB/s and ~48 MB/s and could
//! exceed the aggregate limit. D58 replaced it with a FIFO token bucket where
//! only the head waiter accrued credit. D76 moved to an absolute virtual-time
//! calendar (GCRA / virtual scheduling with a byte burst) so timer overshoot
//! and late wakes no longer serialise waiters or clamp credit away.
//!
//! D78 reviewed mature implementations (`governor` GCRA, `flux-limiter`,
//! `rclone`/`golang.org/x/time/rate` token buckets) and hardened this calendar:
//!
//! - **Exact integer fixed-point time**: the virtual calendar is measured in
//!   `1 / 2^64` seconds stored in `u128`. Byte costs are
//!   `bytes * 2^64 / rate` (exact floor, at most 1/2^64 s truncation per
//!   request) instead of `f64` seconds, so long-running cumulative pacing has
//!   no floating-point drift and high rates keep sub-nanosecond precision (at
//!   `u64::MAX` bytes/s a single byte is still at least one time unit).
//! - **bounded burst**: `burst_for(rate) = clamp(rate / 4, 16 KiB, 1 MiB)`.
//!   Reservations larger than the burst are scheduled normally (they wait for
//!   the excess) instead of being rejected or silently let through.
//! - **FIFO absolute calendar**: a request of `bytes` reserves `bytes / rate`
//!   and its deadline is `max(now, finish - burst_time)`. Late wake-ups only
//!   delay their own request; later reservations keep their ideal slots.
//! - **Cancellation reclaims its slot**: dropping the `acquire` future removes
//!   the waiter, shifts later reservations earlier by that slot and wakes only
//!   the waiters whose deadlines became earlier. No ghost debt or broadcast
//!   thundering herd.
//! - **Dynamic `set_limit`**: only an effective rate change acts. The bucket
//!   balance is converted to the new rate without discarding existing credit
//!   or handing out a free burst (credit is capped at the new burst, debt is
//!   kept), every queued reservation is rescheduled at the new rate in FIFO
//!   order, and only waiters whose deadline moved earlier are woken. Identical
//!   refreshes stay a cheap no-op.
//! - **Wake path**: each waiter sleeps until its absolute fixed-point deadline
//!   (rounded up to the next nanosecond, capped so timers cannot overflow, and
//!   using an absolute timer so CPU preemption cannot add delay to every small
//!   batch) and is interrupted by its own `Notify` when its deadline is
//!   shortened or the limiter becomes unlimited. Immediate reservations
//!   complete on a single lock acquisition without allocating a waiter.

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
/// Fixed-point time scale: `1 << 64` units per second.
const TIME_SCALE: u128 = 1u128 << 64;
/// Cap for a single timer sleep. Deadlines are absolute and re-checked, so a
/// very long wait is simply slept in bounded chunks (also avoids tokio's timer
/// horizon). Cancellation and limit changes still interrupt via `Notify`.
const MAX_SLEEP: Duration = Duration::from_secs(3600);
/// `MAX_SLEEP` expressed in fixed-point virtual-time units.
const MAX_SLEEP_UNITS: u128 = 3600u128 << 64;

/// Small, bounded burst for `rate` bytes/second.
pub fn burst_for(rate: u64) -> u64 {
    (rate / BURST_DIVISOR).clamp(MIN_BURST, MAX_BURST)
}

/// Virtual time (1/2^64 s units) needed to transfer `bytes` at `rate` B/s.
/// Exact floor: multiplication cannot overflow because `bytes <= u64::MAX` and
/// `u64::MAX << 64 < u128::MAX`.
fn time_units_for_bytes(bytes: u64, rate: u64) -> u128 {
    ((bytes as u128) << 64) / (rate.max(1) as u128)
}

fn nanos_to_units(nanos: u128) -> u128 {
    nanos
        .checked_mul(TIME_SCALE)
        .map_or(u128::MAX, |scaled| scaled / 1_000_000_000)
}

/// Convert virtual-time units to a `Duration`, rounding up so a waiter never
/// wakes before its deadline.
fn units_to_duration_ceil(units: u128) -> Duration {
    let secs = units >> 64;
    let frac = units & (TIME_SCALE - 1);
    let nanos = (frac * 1_000_000_000 + (TIME_SCALE - 1)) >> 64;
    let extra_secs = (nanos / 1_000_000_000) as u64;
    let subsec_nanos = (nanos % 1_000_000_000) as u32;
    if secs > u64::MAX as u128 {
        return Duration::MAX;
    }
    Duration::new((secs as u64).saturating_add(extra_secs), subsec_nanos)
}

struct Waiter {
    id: u64,
    bytes: u64,
    deadline: u128,
    notify: Arc<Notify>,
}

struct State {
    /// Bytes per second; `None` = unlimited.
    rate: Option<u64>,
    /// Virtual time (fixed-point units) at which the bucket becomes full again
    /// after every reservation made so far (meaningful while `rate` is `Some`).
    tat: u128,
    queue: VecDeque<Waiter>,
    next_id: u64,
}

impl State {
    /// Reserve `bytes` for a request arriving at `now` and return its deadline.
    /// Keeps FIFO order: the calendar extends from the current `tat`.
    fn reserve(&mut self, rate: u64, now: u128, bytes: u64) -> u128 {
        if self.tat < now {
            self.tat = now;
        }
        let burst_time = time_units_for_bytes(burst_for(rate), rate);
        let duration = time_units_for_bytes(bytes, rate);
        let finish = self.tat.saturating_add(duration);
        let deadline = finish.saturating_sub(burst_time).max(now);
        self.tat = finish;
        deadline
    }

    /// Replace the rate at `now`, preserving the current bucket balance (credit
    /// or debt) in bytes across the change, and reschedule queued waiters at
    /// the new rate in FIFO order. Returns only the waiters whose deadline
    /// became earlier and therefore need an early wake-up.
    fn set_rate(&mut self, new_rate: Option<u64>, now: u128) -> Vec<Arc<Notify>> {
        if self.rate == new_rate {
            return Vec::new();
        }
        let old_rate = self.rate;
        let Some(new_rate) = new_rate else {
            let wakes: Vec<Arc<Notify>> = self.queue.iter().map(|w| w.notify.clone()).collect();
            self.queue.clear();
            self.rate = None;
            self.tat = now;
            return wakes;
        };
        let new_burst = burst_for(new_rate);
        let full_new = (new_burst as i128) << 64;
        // Convert the balance to `bytes * 2^64` (signed: positive = credit,
        // negative = debt). Pending reservations are already encoded in `tat`;
        // undo them first so they are not counted twice when rescheduled.
        let balance_scaled: i128 = match old_rate {
            Some(old_rate) => {
                let pending: u128 = self.queue.iter().fold(0u128, |acc, waiter| {
                    acc.saturating_add(time_units_for_bytes(waiter.bytes, old_rate))
                });
                let base_tat = self.tat.saturating_sub(pending).max(now);
                let burst_time = time_units_for_bytes(burst_for(old_rate), old_rate);
                let remaining = base_tat.saturating_sub(now);
                if remaining <= burst_time {
                    ((burst_time - remaining).saturating_mul(old_rate as u128) as i128)
                        .min(full_new)
                } else {
                    let debt = (remaining - burst_time)
                        .saturating_mul(old_rate as u128)
                        .min(i128::MAX as u128) as i128;
                    -debt
                }
            }
            // Enabling a limit starts with one full (bounded) burst.
            None => full_new,
        };
        // Credit is capped at the new burst so an old-rate hoard cannot leak
        // through, while debt is preserved (no free fresh burst on a raise).
        let balance = balance_scaled.min(full_new);
        let burst_time_new = time_units_for_bytes(new_burst, new_rate);
        let time_to_full = (full_new - balance) as u128 / new_rate as u128;
        let mut tat = now.saturating_add(time_to_full);
        self.rate = Some(new_rate);
        let mut wakes = Vec::new();
        for waiter in &mut self.queue {
            let old_deadline = waiter.deadline;
            let duration = time_units_for_bytes(waiter.bytes, new_rate);
            let finish = tat.saturating_add(duration);
            waiter.deadline = finish.saturating_sub(burst_time_new).max(now);
            tat = finish;
            if waiter.deadline < old_deadline {
                wakes.push(waiter.notify.clone());
            }
        }
        self.tat = tat;
        wakes
    }

    /// Remove a waiter. With `reallocate`, its reserved slot is given back by
    /// shifting later reservations earlier (clamped at `now`), returning the
    /// waiters whose deadline became earlier.
    fn remove(&mut self, id: u64, reallocate: bool, now: u128) -> Vec<Arc<Notify>> {
        let Some(index) = self.queue.iter().position(|waiter| waiter.id == id) else {
            return Vec::new();
        };
        let Some(removed) = self.queue.remove(index) else {
            return Vec::new();
        };
        let mut wakes = Vec::new();
        if reallocate && let Some(rate) = self.rate {
            let duration = time_units_for_bytes(removed.bytes, rate);
            self.tat = self.tat.saturating_sub(duration).max(now);
            for waiter in self.queue.iter_mut().skip(index) {
                let old = waiter.deadline;
                let new = old.saturating_sub(duration).max(now);
                waiter.deadline = new;
                if new < old {
                    wakes.push(waiter.notify.clone());
                }
            }
        }
        wakes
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
        let wakes = {
            let mut state = self
                .limiter
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let now = self.limiter.now_units();
            state.remove(self.id, true, now)
        };
        for waiter in wakes {
            waiter.notify_one();
        }
    }
}

/// Fair shared byte-rate limiter. See the module documentation.
pub struct RateLimiter {
    origin: Instant,
    state: Mutex<State>,
}

impl RateLimiter {
    /// Create a limiter. `limit` is bytes/second; `None` or `Some(0)` means
    /// unlimited.
    pub fn new(limit: Option<u64>) -> Self {
        let rate = normalize(limit);
        Self {
            origin: Instant::now(),
            state: Mutex::new(State {
                rate,
                tat: 0,
                queue: VecDeque::new(),
                next_id: 0,
            }),
        }
    }

    fn now_units(&self) -> u128 {
        nanos_to_units(self.origin.elapsed().as_nanos())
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
        let wakes = {
            let now = self.now_units();
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.set_rate(rate, now)
        };
        for waiter in wakes {
            waiter.notify_one();
        }
    }

    /// Wait until `bytes` fit the shared aggregate limit, then return.
    /// Dropping the returned future cancels the reservation cleanly.
    pub async fn acquire(&self, bytes: u64) {
        if bytes == 0 {
            return;
        }
        let (id, notify) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(rate) = state.rate else { return };
            let now = self.now_units();
            let deadline = state.reserve(rate, now, bytes);
            // Fast path: an immediate reservation needs no waiter allocation,
            // no queue entry and no second lock acquisition.
            if state.queue.is_empty() && deadline <= now {
                return;
            }
            state.next_id = state.next_id.wrapping_add(1);
            let id = state.next_id;
            let notify = Arc::new(Notify::new());
            state.queue.push_back(Waiter {
                id,
                bytes,
                deadline,
                notify: notify.clone(),
            });
            (id, notify)
        };
        let mut registration = Registration {
            limiter: self,
            id,
            armed: true,
        };
        loop {
            let deadline = {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                if state.rate.is_none() {
                    drop(state);
                    registration.armed = false;
                    return;
                }
                if let Some(waiter) = state.queue.iter().find(|waiter| waiter.id == id) {
                    waiter.deadline
                } else {
                    // The queue was cleared while the limit flipped to
                    // unlimited and back before this future was polled: book
                    // the request again at the current rate rather than
                    // letting it through unaccounted.
                    let Some(rate) = state.rate else {
                        drop(state);
                        registration.armed = false;
                        return;
                    };
                    let now = self.now_units();
                    let deadline = state.reserve(rate, now, bytes);
                    state.queue.push_back(Waiter {
                        id,
                        bytes,
                        deadline,
                        notify: notify.clone(),
                    });
                    deadline
                }
            };
            let now = self.now_units();
            if now >= deadline {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                if state.rate.is_none() {
                    drop(state);
                    registration.armed = false;
                    return;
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
                    let _ = state.remove(id, false, now);
                    drop(state);
                    registration.armed = false;
                    return;
                }
                // Rescheduled to a later deadline while we were waking.
                continue;
            }
            // Sleep on the absolute deadline rather than a relative wait:
            // under CPU contention a task can be preempted between reading
            // `now` and registering a relative timer, which would add that
            // preemption delay to every small batch. `sleep_until` fires
            // immediately if the deadline has already passed.
            let remaining = deadline.saturating_sub(now);
            let timer = if remaining <= MAX_SLEEP_UNITS {
                match self.origin.checked_add(units_to_duration_ceil(deadline)) {
                    Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)),
                    None => tokio::time::sleep(MAX_SLEEP),
                }
            } else {
                tokio::time::sleep(MAX_SLEEP)
            };
            tokio::select! {
                _ = timer => {}
                _ = notify.notified() => {}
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

    /// Fixed-point units for an exact power-of-two number of seconds.
    fn secs_units(secs: u64) -> u128 {
        (secs as u128) << 64
    }

    fn secs(at: u128, base: u128) -> f64 {
        (at.saturating_sub(base) as f64) / (TIME_SCALE as f64)
    }

    fn assert_close(actual: f64, expected: f64, tolerance: f64) {
        assert!(
            (actual - expected).abs() <= tolerance,
            "actual {actual} not within {tolerance} of {expected}"
        );
    }

    fn state_with(rate: u64) -> State {
        State {
            rate: Some(rate),
            tat: 0,
            queue: VecDeque::new(),
            next_id: 0,
        }
    }

    /// Reserve bytes and treat them as already consumed (history only).
    fn reserve_only(state: &mut State, rate: u64, now: u128, bytes: u64) -> u128 {
        state.reserve(rate, now, bytes)
    }

    /// Append a waiter at `now` and return its deadline.
    fn enqueue(state: &mut State, rate: u64, now: u128, bytes: u64) -> u128 {
        state.next_id = state.next_id.wrapping_add(1);
        let id = state.next_id;
        let deadline = state.reserve(rate, now, bytes);
        state.queue.push_back(Waiter {
            id,
            bytes,
            deadline,
            notify: Arc::new(Notify::new()),
        });
        deadline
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

    #[test]
    fn virtual_calendar_delivers_exact_long_run_rate_without_credit_loss() {
        // 64 MiB/s = 2^26 B/s, 256 KiB = 2^18 B: one slot is exactly 2^56
        // units (2^-8 s) and the 1 MiB burst is exactly four slots (2^58).
        let rate = 64 * 1024 * 1024u64;
        let request = 256 * 1024u64;
        let slot = 1u128 << 56;
        let mut state = state_with(rate);
        let deadlines: Vec<u128> = (0..8)
            .map(|_| enqueue(&mut state, rate, 0, request))
            .collect();
        assert_eq!(
            deadlines,
            vec![0, 0, 0, 0, slot, 2 * slot, 3 * slot, 4 * slot]
        );
        // The calendar after all reservations is exactly total bytes / rate.
        assert_eq!(state.tat, 8 * slot);
    }

    #[test]
    fn late_wakes_do_not_shift_later_reservations() {
        // Rate 64 MiB/s, request 256 KiB, burst 4 slots (exact powers of two).
        let rate = 64 * 1024 * 1024u64;
        let request = 256 * 1024u64;
        let slot = 1u128 << 56;
        let mut state = state_with(rate);
        for _ in 0..4 {
            assert_eq!(enqueue(&mut state, rate, 0, request), 0);
        }
        // Fifth request is due one slot after start, but arrives two slots
        // late (timer/scheduler delay).
        let late = 2 * slot;
        let fifth = enqueue(&mut state, rate, late, request);
        assert_eq!(fifth, late, "overdue request must run immediately");
        // Sixth is also overdue (ideal slot 2*slot) and runs immediately too.
        let sixth = enqueue(&mut state, rate, late, request);
        assert_eq!(sixth, late);
        // Seventh keeps its ideal slot (7*slot - 4*slot = 3*slot).
        let seventh = enqueue(&mut state, rate, late, request);
        assert_eq!(seventh, 3 * slot);
    }

    #[test]
    fn set_limit_preserves_credit_without_borrowing_or_discarding_it() {
        // Old: 64 MiB/s, burst 1 MiB (4 slots of 256 KiB = 2^58 units).
        // Consume the full burst at t=0, then advance half the refill time.
        let old_rate = 64 * 1024 * 1024u64;
        let new_rate = 128 * 1024 * 1024u64;
        let mut state = state_with(old_rate);
        let request = 1024 * 1024u64;
        assert_eq!(reserve_only(&mut state, old_rate, 0, request), 0);
        let half_refill = 1u128 << 57; // 2^58 / 2
        assert!(state.set_rate(Some(new_rate), half_refill).is_empty());

        // The 0.5 MiB credit built up at the old rate is kept at the new rate:
        // a 512 KiB request is served immediately...
        let half = 512 * 1024u64;
        let first = reserve_only(&mut state, new_rate, half_refill, half);
        assert_eq!(first, half_refill);
        // ...and the next 512 KiB waits exactly one new-rate slot (2^56).
        let second = reserve_only(&mut state, new_rate, half_refill, half);
        assert_eq!(second, half_refill + (1u128 << 56));
    }

    #[test]
    fn raising_an_empty_bucket_does_not_grant_a_fresh_burst() {
        // Drain the 1 MiB burst at 64 MiB/s, then raise to 128 MiB/s at the
        // same instant: the debt (empty bucket) is preserved, so a 1 MiB
        // request waits a full burst time at the new rate instead of starting
        // immediately.
        let old_rate = 64 * 1024 * 1024u64;
        let new_rate = 128 * 1024 * 1024u64;
        let mut state = state_with(old_rate);
        assert_eq!(reserve_only(&mut state, old_rate, 0, 1024 * 1024), 0);
        assert!(state.set_rate(Some(new_rate), 0).is_empty());
        let deadline = reserve_only(&mut state, new_rate, 0, 1024 * 1024);
        // 1 MiB at 128 MiB/s = 2^-7 s = 2^57 units (not 0).
        assert_eq!(deadline, 1u128 << 57);
    }

    #[test]
    fn set_limit_reschedules_queued_waiters_in_order_without_double_charging() {
        // Six 256 KiB waiters at 64 MiB/s: four use the 1 MiB burst, the last
        // two are queued (deadlines slot..2*slot).
        let old_rate = 64 * 1024 * 1024u64;
        let new_rate = 128 * 1024 * 1024u64;
        let request = 256 * 1024u64;
        let mut state = state_with(old_rate);
        let old_deadlines: Vec<u128> = (0..6)
            .map(|_| enqueue(&mut state, old_rate, 0, request))
            .collect();
        assert_eq!(old_deadlines[4], 1u128 << 56);
        let wakes = state.set_rate(Some(new_rate), 0);
        // Only waiters whose deadline moved earlier are woken (the two queued
        // ones; the first four were already due at t=0).
        assert_eq!(wakes.len(), 2);
        let new_deadlines: Vec<u128> = state.queue.iter().map(|w| w.deadline).collect();
        let new_slot = 1u128 << 55; // 256 KiB at 128 MiB/s
        assert_eq!(new_deadlines, vec![0, 0, 0, 0, new_slot, 2 * new_slot]);
    }

    #[test]
    fn lowering_caps_old_credit_to_the_new_burst_and_keeps_debt() {
        // Old 128 MiB/s full 1 MiB credit lowered to 256 KiB/s (64 KiB burst):
        // the 1 MiB credit is capped at 64 KiB, so a 128 KiB request waits
        // for the remaining 64 KiB at 256 KiB/s = 0.25 s (2^62).
        let old_rate = 128 * 1024 * 1024u64;
        let new_rate = 256 * 1024u64;
        let mut state = state_with(old_rate);
        assert!(state.set_rate(Some(new_rate), 0).is_empty());
        let deadline = reserve_only(&mut state, new_rate, 0, 128 * 1024);
        assert_eq!(deadline, 1u128 << 62);

        // Debt is not forgiven: 2 MiB reserved at 64 MiB/s (1 MiB debt after
        // the 1 MiB burst), lowered to 128 MiB/s, still leaves 1 MiB of debt
        // plus the new request's bytes.
        let old_rate = 64 * 1024 * 1024u64;
        let new_rate = 128 * 1024 * 1024u64;
        let mut state = state_with(old_rate);
        reserve_only(&mut state, old_rate, 0, 1024 * 1024);
        reserve_only(&mut state, old_rate, 0, 1024 * 1024);
        assert!(state.set_rate(Some(new_rate), 0).is_empty());
        let deadline = reserve_only(&mut state, new_rate, 0, 1024 * 1024);
        // 1 MiB debt + 1 MiB request at 128 MiB/s = 2^-6 s = 2^58 units.
        assert_eq!(deadline, 1u128 << 58);
    }

    #[test]
    fn cancellation_reclaims_only_its_slot_and_wakes_affected_waiters() {
        let rate = 64 * 1024 * 1024u64;
        let request = 256 * 1024u64;
        let slot = 1u128 << 56;
        let mut state = state_with(rate);
        for _ in 0..6 {
            enqueue(&mut state, rate, 0, request);
        }
        // Queue deadlines: [0, 0, 0, 0, slot, 2*slot]. Cancel the fifth
        // waiter (id 5): only the sixth deadline moves earlier (to slot) and
        // only it is woken; waiters before the cancelled slot are untouched.
        let wakes = state.remove(5, true, 0);
        assert_eq!(wakes.len(), 1);
        let deadlines: Vec<u128> = state.queue.iter().map(|w| w.deadline).collect();
        assert_eq!(deadlines, vec![0, 0, 0, 0, slot]);
        assert_eq!(state.tat, 5 * slot);

        // Cancel an already-due waiter with no later waiters: tat drops by its
        // slot but never below `now`.
        let mut state = state_with(rate);
        enqueue(&mut state, rate, 0, request);
        let wakes = state.remove(1, true, 10 * slot);
        assert!(wakes.is_empty());
        assert_eq!(state.tat, 10 * slot);
    }

    #[test]
    fn set_limit_unlimited_releases_all_and_same_value_is_a_noop() {
        let rate = 64 * 1024 * 1024u64;
        let mut state = state_with(rate);
        for _ in 0..3 {
            enqueue(&mut state, rate, 0, 1024 * 1024);
        }
        assert!(state.set_rate(Some(rate), 0).is_empty());
        assert_eq!(state.queue.len(), 3);
        let wakes = state.set_rate(None, 0);
        assert_eq!(wakes.len(), 3);
        assert!(state.queue.is_empty());
        assert_eq!(state.rate, None);
    }

    #[test]
    fn tiny_and_extreme_rates_keep_precision_and_never_panic() {
        // 1 B/s with a 16 KiB floor burst: one byte past the burst waits 1 s.
        let mut state = state_with(1);
        assert_eq!(enqueue(&mut state, 1, 0, 16 * 1024), 0);
        assert_eq!(enqueue(&mut state, 1, 0, 1), secs_units(1));

        // Highest u64 rate: even one byte advances the calendar by at least one
        // fixed-point unit (an f64/Duration::from_secs_f64 implementation
        // rounds 5e-20 s to zero and loses pacing entirely).
        assert!(time_units_for_bytes(1, u64::MAX) >= 1);
        let mut state = state_with(u64::MAX);
        for _ in 0..100_000 {
            reserve_only(&mut state, u64::MAX, 0, 1);
        }
        // Every one-byte cost floors to exactly one unit at u64::MAX bytes/s.
        assert_eq!(state.tat, 100_000);

        // Largest possible request at the lowest rate must not overflow.
        let mut state = state_with(1);
        let deadline = reserve_only(&mut state, 1, 0, u64::MAX);
        assert_eq!(deadline, ((u64::MAX - MIN_BURST) as u128) * TIME_SCALE);
        assert_eq!(
            units_to_duration_ceil(u128::MAX),
            Duration::new(u64::MAX, 0)
        );
        assert_eq!(units_to_duration_ceil(u128::MAX).min(MAX_SLEEP), MAX_SLEEP);
    }

    #[test]
    fn long_run_fixed_point_accumulation_has_no_float_drift() {
        // 1,000,000 x 1 KiB requests at 50 MiB/s: exact total is 20.48 s.
        // Each request truncates by <1 unit, so the accumulated error is
        // bounded by the request count in 1/2^64 s units.
        let rate = 50 * 1024 * 1024u64;
        let request = 1024u64;
        let count = 1_000_000u64;
        let mut state = state_with(rate);
        for _ in 0..count {
            // Reserve at the current calendar point so every reservation just
            // extends `tat` by its exact cost.
            let base = state.tat;
            enqueue(&mut state, rate, base, request);
        }
        let total_bytes = count * request;
        let exact = time_units_for_bytes(total_bytes, rate);
        let drift = state.tat.abs_diff(exact);
        assert!(
            drift < count as u128,
            "fixed-point drift {drift} units exceeds request count bound"
        );
        assert_close(secs(state.tat, 0), total_bytes as f64 / rate as f64, 1e-9);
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
        while started.elapsed() < Duration::from_millis(4100) {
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
        // D80 L-4: use the median of the last 3 complete 0.5 s windows so one
        // CI preemption slice cannot cause a false failure while a stale
        // old-rate calendar is still rejected.
        let tail = windows
            .iter()
            .rev()
            .take(3)
            .map(|entry| entry.0)
            .collect::<Vec<_>>();
        let mut tail_sorted = tail.clone();
        tail_sorted.sort_by(|a, b| a.total_cmp(b));
        let steady_rate = tail_sorted
            .get(tail_sorted.len() / 2)
            .copied()
            .unwrap_or(0.0);
        // Live-clock smoke: deterministic tests above verify exact GCRA math.
        // Windows/CI timer granularity can cap wakeups (~15 ms), so require the
        // raise to clearly take effect (>=55% of 50 MB/s) rather than exact rate.
        assert!(
            steady_rate >= 0.55 * 50.0 * 1024.0 * 1024.0,
            "raise to 50 MB/s did not take effect: windows {windows:?}"
        );
        assert!(
            steady_rate <= 1.10 * 50.0 * 1024.0 * 1024.0,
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
