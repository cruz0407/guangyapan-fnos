//! Shared display-speed smoothing (bytes/second or bytes per elapsed second).
//!
//! High-star downloaders do not display the single latest progress delta:
//! aria2 `SpeedCalc` averages a 10 s time window, Transmission `bandwidth.cc`
//! keeps a time-window history, and qBittorrent `SpeedMonitor` averages a
//! bounded circular buffer of recent samples. This module applies the same
//! idea to every displayed transfer speed: a bounded sliding time window over
//! cumulative byte samples. Real byte accounting, progress, schedulers and
//! rate limiters are never changed here; only the displayed speed (and the
//! ETA divisor derived from it) is smoothed.
//!
//! The window is 5 s with the existing 0.8 s display cadence: a single noisy
//! sample is diluted by roughly one sixth of the window and a step change
//! (pause/resume, limiter change) fully converges within one window length.
use std::collections::VecDeque;

/// Display/sample cadence shared with the legacy D49 speed meter.
pub const SPEED_SAMPLE_SECS: f64 = 0.8;
/// Sliding smoothing window in seconds.
pub const SPEED_WINDOW_SECS: f64 = 5.0;
/// Hard memory bound: 5 s / 0.8 s ≈ 7 samples, plus margin for clock jitter.
const MAX_SAMPLES: usize = 32;
const MIN_ELAPSED_SECS: f64 = 0.001;

/// Bounded sliding-window average over cumulative byte samples.
#[derive(Debug, Clone, Default)]
pub struct SpeedSampler {
    window: f64,
    /// `(timestamp_secs, cumulative_bytes)`, ascending timestamps.
    points: VecDeque<(f64, f64)>,
}

impl SpeedSampler {
    pub fn new(window: f64) -> Self {
        Self {
            window: window.max(MIN_ELAPSED_SECS),
            points: VecDeque::new(),
        }
    }

    /// Seed a baseline (for example a resumed download's existing prefix) so
    /// pre-existing bytes are never counted as fresh throughput.
    pub fn seeded(t0: f64, bytes: f64, window: f64) -> Self {
        let mut sampler = Self::new(window);
        if t0.is_finite() && bytes.is_finite() {
            sampler.points.push_back((t0, bytes.max(0.0)));
        }
        sampler
    }

    pub fn from_points<I>(points: I, window: f64) -> Self
    where
        I: IntoIterator<Item = (f64, f64)>,
    {
        let mut sampler = Self::new(window);
        for (t, bytes) in points {
            if t.is_finite() && bytes.is_finite() {
                sampler.points.push_back((t, bytes.max(0.0)));
            }
        }
        sampler
    }

    pub fn points(&self) -> impl Iterator<Item = (f64, f64)> + '_ {
        self.points.iter().copied()
    }

    /// Feed one cumulative byte observation at `now` seconds.
    ///
    /// Returns `None` when the sample is newer than `min_interval` (the caller
    /// keeps displaying the previous value) or when the first baseline was
    /// just seeded. Returns `Some(bytes_per_second)` when the smoothed window
    /// average is due, including `Some(0.0)` on a byte reset or full idle.
    pub fn observe(&mut self, now: f64, bytes: f64, min_interval: f64) -> Option<f64> {
        if !now.is_finite() || !bytes.is_finite() {
            return None;
        }
        let bytes = bytes.max(0.0);
        let Some(&(last_t, last_b)) = self.points.back() else {
            self.points.push_back((now, bytes));
            return None;
        };
        if bytes < last_b {
            // Progress restarted (a 200 answer resetting a Range resume or a
            // new folder file counter): never average across the discontinuity.
            self.points.clear();
            self.points.push_back((now, bytes));
            return Some(0.0);
        }
        // Tolerate float rounding in the caller's timestamp arithmetic (for
        // example 2.4 - 1.6 = 0.7999999999999998 at an exact 0.8 s cadence).
        if now - last_t + 1e-9 < min_interval.max(0.0) {
            return None;
        }
        self.points.push_back((now, bytes));
        self.prune(now);
        Some(self.window_speed(now))
    }

    fn prune(&mut self, now: f64) {
        let cutoff = now - self.window;
        // Keep the newest point at or before the window start as the anchor;
        // the first point after it is then interpolated to the exact cutoff.
        while self.points.len() >= 2 && self.points[1].0 <= cutoff {
            self.points.pop_front();
        }
        while self.points.len() > MAX_SAMPLES {
            self.points.pop_front();
        }
    }

    fn window_speed(&self, now: f64) -> f64 {
        let Some(&(first_t, first_b)) = self.points.front() else {
            return 0.0;
        };
        let Some(&(last_t, last_b)) = self.points.back() else {
            return 0.0;
        };
        if last_t <= first_t {
            return 0.0;
        }
        let cutoff = now - self.window;
        let (base_b, elapsed) = if first_t >= cutoff {
            // The task is younger than the window: average from its start.
            (first_b, last_t - first_t)
        } else if self.points.len() >= 2 {
            let (a_t, a_b) = (self.points[0].0, self.points[0].1);
            let (b_t, b_b) = (self.points[1].0, self.points[1].1);
            let span = b_t - a_t;
            let frac = if span > 0.0 {
                ((cutoff - a_t) / span).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let base = a_b + (b_b - a_b) * frac;
            (base, self.window)
        } else {
            (first_b, last_t - first_t)
        };
        let elapsed = elapsed.max(MIN_ELAPSED_SECS);
        ((last_b - base_b).max(0.0) / elapsed).max(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mib(n: f64) -> f64 {
        n * 1024.0 * 1024.0
    }

    #[test]
    fn steady_rate_stays_exact_and_resume_prefix_is_not_counted() {
        let resume = mib(100.0);
        let mut sampler = SpeedSampler::seeded(0.0, resume, SPEED_WINDOW_SECS);
        let rate = mib(10.0);
        let mut values = Vec::new();
        for step in 1..=20 {
            let t = step as f64 * SPEED_SAMPLE_SECS;
            let bytes = resume + rate * t;
            if let Some(speed) = sampler.observe(t, bytes, SPEED_SAMPLE_SECS) {
                values.push(speed);
            }
        }
        assert_eq!(values.len(), 20);
        for (i, speed) in values.iter().enumerate() {
            let expected = rate;
            assert!(
                (speed - expected).abs() <= expected * 0.02,
                "step {}: {speed} vs {expected}",
                i + 1
            );
        }
    }

    #[test]
    fn single_spike_and_zero_tick_are_heavily_damped() {
        // True 10 MB/s with a one-window 70 MB/s spike in the middle.
        let rate = mib(10.0);
        let mut sampler = SpeedSampler::seeded(0.0, 0.0, SPEED_WINDOW_SECS);
        let mut bytes = 0.0;
        let mut values = Vec::new();
        for step in 1..=24 {
            let t = step as f64 * SPEED_SAMPLE_SECS;
            let instant = if step == 10 { mib(70.0) } else { rate };
            bytes += instant * SPEED_SAMPLE_SECS;
            values.push(
                sampler
                    .observe(t, bytes, SPEED_SAMPLE_SECS)
                    .expect("sample due"),
            );
        }
        let spike = values[9];
        let flushed = values[23];
        assert!(
            spike < rate + mib(12.0),
            "spike not damped: {spike} vs {rate}"
        );
        assert!(
            spike > rate,
            "spike should still show some increase: {spike}"
        );
        assert!(
            (flushed - rate).abs() < rate * 0.02,
            "spike did not flush out of the window: {flushed} vs {rate}"
        );

        // A single zero-throughput tick in steady state only eases the average.
        let mut sampler = SpeedSampler::seeded(0.0, 0.0, SPEED_WINDOW_SECS);
        let mut bytes = 0.0;
        let mut t = 0.0;
        for _ in 0..12 {
            t += SPEED_SAMPLE_SECS;
            bytes += rate * SPEED_SAMPLE_SECS;
            sampler.observe(t, bytes, SPEED_SAMPLE_SECS).unwrap();
        }
        t += SPEED_SAMPLE_SECS;
        let zero = sampler.observe(t, bytes, SPEED_SAMPLE_SECS).unwrap();
        assert!(
            zero > rate * 0.75,
            "single zero tick collapsed speed: {zero} vs {rate}"
        );
        assert!(
            zero < rate,
            "zero tick should still ease the average down: {zero}"
        );
        // It recovers to the steady rate once that window rolls out.
        for _ in 0..8 {
            t += SPEED_SAMPLE_SECS;
            bytes += rate * SPEED_SAMPLE_SECS;
            sampler.observe(t, bytes, SPEED_SAMPLE_SECS).unwrap();
        }
        let recovered = sampler
            .observe(
                t + SPEED_SAMPLE_SECS,
                bytes + rate * SPEED_SAMPLE_SECS,
                SPEED_SAMPLE_SECS,
            )
            .unwrap();
        assert!(
            (recovered - rate).abs() < rate * 0.02,
            "zero tick did not recover: {recovered} vs {rate}"
        );
    }

    #[test]
    fn step_change_converges_within_one_window_and_idle_decays_to_zero() {
        let low = mib(1.0);
        let high = mib(5.0);
        let mut sampler = SpeedSampler::seeded(0.0, 0.0, SPEED_WINDOW_SECS);
        let mut bytes = 0.0;
        let mut step = 0;
        let mut t = 0.0;
        let mut low_before = 0.0;
        // 8 s at low rate.
        while t < 8.0 {
            step += 1;
            t = step as f64 * SPEED_SAMPLE_SECS;
            bytes += low * SPEED_SAMPLE_SECS;
            low_before = sampler
                .observe(t, bytes, SPEED_SAMPLE_SECS)
                .expect("sample due");
        }
        // Step up at t; the old window is fully replaced after 5 s.
        let step_at = t;
        let mut rise = Vec::new();
        while t < step_at + SPEED_WINDOW_SECS + 1.6 {
            step += 1;
            t = step as f64 * SPEED_SAMPLE_SECS;
            bytes += high * SPEED_SAMPLE_SECS;
            rise.push((
                t - step_at,
                sampler.observe(t, bytes, SPEED_SAMPLE_SECS).unwrap(),
            ));
        }
        assert!(low_before <= low * 1.02, "low steady {low_before}");
        let after_window = rise
            .iter()
            .find(|(at, _)| *at >= SPEED_WINDOW_SECS + SPEED_SAMPLE_SECS)
            .map(|(_, speed)| *speed)
            .expect("sample after full window");
        assert!(
            (after_window - high).abs() <= high * 0.03,
            "not converged after one window: {after_window} vs {high}"
        );
        assert!(
            rise.windows(2).all(|pair| pair[1].1 >= pair[0].1 - 1.0),
            "step response should rise smoothly: {rise:?}"
        );
        // Now sample zero throughput over the next window: speed decays to 0.
        let mut idle = Vec::new();
        while t < step_at + 2.0 * SPEED_WINDOW_SECS + 3.2 {
            step += 1;
            t = step as f64 * SPEED_SAMPLE_SECS;
            idle.push(sampler.observe(t, bytes, SPEED_SAMPLE_SECS).unwrap());
        }
        let final_speed = idle.last().copied().unwrap();
        assert!(
            final_speed <= 1.0,
            "idle speed did not decay to zero: {final_speed}"
        );
    }

    #[test]
    fn periodic_spikes_and_zero_ticks_are_suppressed() {
        // Alternating 0 / 20 MB/s samples: raw swings 0..20 MB/s while the
        // 5 s window holds near the true 10 MB/s average.
        let rate = mib(10.0);
        let mut sampler = SpeedSampler::seeded(0.0, 0.0, SPEED_WINDOW_SECS);
        let mut bytes = 0.0;
        let mut smoothed = Vec::new();
        for step in 1..=60 {
            let t = step as f64 * SPEED_SAMPLE_SECS;
            let instant = if step % 2 == 0 { mib(20.0) } else { 0.0 };
            bytes += instant * SPEED_SAMPLE_SECS;
            smoothed.push(sampler.observe(t, bytes, SPEED_SAMPLE_SECS).unwrap());
        }
        for speed in smoothed.iter().skip(20) {
            assert!(
                (speed - rate).abs() <= rate * 0.1,
                "alternating noise leaked through: {speed} vs {rate}"
            );
        }

        // 10 MB/s baseline with periodic 70 MB/s spikes and zero ticks.
        let mut sampler = SpeedSampler::seeded(0.0, 0.0, SPEED_WINDOW_SECS);
        let mut bytes = 0.0;
        let mut values = Vec::new();
        for step in 1..=80 {
            let t = step as f64 * SPEED_SAMPLE_SECS;
            let instant = if step % 10 == 5 {
                mib(70.0)
            } else if step % 5 == 2 {
                0.0
            } else {
                rate
            };
            bytes += instant * SPEED_SAMPLE_SECS;
            values.push(sampler.observe(t, bytes, SPEED_SAMPLE_SECS).unwrap());
        }
        let steady = &values[20..];
        let min = steady.iter().copied().fold(f64::INFINITY, f64::min);
        let max = steady.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        assert!(
            max - min <= mib(12.0),
            "periodic noise was not damped: {min}..{max}"
        );
        assert!(
            max <= mib(20.0) && min >= mib(5.0),
            "smoothed band escaped the expected range: {min}..{max}"
        );
    }

    #[test]
    fn long_idle_gap_does_not_replay_old_bytes_and_reset_starts_fresh() {
        let mut sampler = SpeedSampler::seeded(0.0, 0.0, SPEED_WINDOW_SECS);
        let rate = mib(4.0);
        assert!(
            sampler
                .observe(1.0, rate, SPEED_SAMPLE_SECS)
                .is_some_and(|v| v > 0.0)
        );
        // No progress for 10 s, then bytes resume.
        let resumed = sampler
            .observe(11.0, rate + mib(1.0), SPEED_SAMPLE_SECS)
            .unwrap();
        assert!(
            resumed <= mib(2.0),
            "stale window bytes replayed: {resumed}"
        );
        // A counter reset (200 answer) reports None/0 immediately and restarts.
        assert_eq!(sampler.observe(12.0, 0.0, SPEED_SAMPLE_SECS), Some(0.0));
        let fresh = sampler.observe(12.8, mib(2.0), SPEED_SAMPLE_SECS).unwrap();
        assert!(
            (fresh - mib(2.5)).abs() < mib(0.1),
            "fresh window after reset: {fresh}"
        );
    }

    #[test]
    fn buffer_is_bounded_and_min_interval_suppresses_fast_callbacks() {
        let mut sampler = SpeedSampler::seeded(0.0, 0.0, SPEED_WINDOW_SECS);
        let mut bytes = 0.0;
        for i in 1..=7 {
            let t = i as f64 / 10.0;
            bytes += 1024.0;
            assert!(
                sampler.observe(t, bytes, SPEED_SAMPLE_SECS).is_none(),
                "callbacks faster than the cadence must not emit"
            );
        }
        assert!(
            sampler
                .observe(0.8, bytes + 1024.0, SPEED_SAMPLE_SECS)
                .is_some()
        );
        assert!(
            sampler
                .observe(1.0, bytes + 2048.0, SPEED_SAMPLE_SECS)
                .is_none()
        );
        let mut t = 0.8;
        let mut bytes = bytes + 2048.0;
        for _ in 0..2000 {
            t += SPEED_SAMPLE_SECS;
            bytes += 1024.0;
            let _ = sampler.observe(t, bytes, SPEED_SAMPLE_SECS);
        }
        assert!(sampler.points().count() <= MAX_SAMPLES);
    }
}
