//! Admission changes only at immutable piece boundaries. No in-flight Range
//! or granted limiter prefix can be reassigned to another writer.
use super::*;
use std::{collections::VecDeque, time::Instant};
use tokio::sync::Notify;

#[cfg(test)]
mod tests;

pub(super) const MIN_TOTAL: u64 = 256 << 20;
pub(super) const CEILING: usize = 6;
const BASE: usize = AUTO_CONNECTIONS as usize;
const SAMPLE: Duration = Duration::from_millis(500);

/// The 16-entry v2 limit also bounds queued descriptors, not HTTP bodies.
pub(super) fn layout(total: u64, configured: u64) -> Option<Vec<Segment>> {
    if configured == 0 && total >= MIN_TOTAL {
        // Spread whole MiB first, leaving only a sub-MiB tail at EOF.
        // This also keeps the last piece within 1 MiB of all its peers.
        let units = total >> 20;
        let edge = |i: u64| (i * (units / MAX_CONNECTIONS) + i.min(units % MAX_CONNECTIONS)) << 20;
        Some(
            (0..MAX_CONNECTIONS)
                .map(|i| Segment {
                    start: edge(i),
                    end: if i + 1 == MAX_CONNECTIONS {
                        total - 1
                    } else {
                        edge(i + 1) - 1
                    },
                    written: 0,
                })
                .collect(),
        )
    } else {
        plan_segments(total, configured)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DispatchStats {
    pub target: usize,
    pub peak: usize,
    pub probes: usize,
    pub reductions: usize,
    pub pending: usize,
    pub grouped: usize,
}

struct Policy {
    target: usize,
    warm: bool,
    limit: Option<u64>,
    last: Instant,
    bytes: u64,
    busy: Duration,
    sample: Option<f64>,
    trial: Option<f64>,
    next_probe: Instant,
    peak: usize,
    probes: usize,
    reductions: usize,
}

fn shaped_width(rate: u64) -> usize {
    // A quarter-second of shared service should supply useful 256 KiB
    // batches. Keep at least one lane, never probe past four while shaped.
    ((rate / (1 << 20)).clamp(1, BASE as u64)) as usize
}

impl Policy {
    fn new(now: Instant, limit: Option<u64>, conservative: bool) -> Self {
        Self {
            target: limit.map_or(2, |r| shaped_width(r).min(2)),
            warm: !conservative,
            limit,
            last: now,
            bytes: 0,
            busy: Duration::ZERO,
            sample: None,
            trial: None,
            next_probe: now,
            peak: 0,
            probes: 0,
            reductions: 0,
        }
    }

    fn set(&mut self, now: Instant, target: usize) {
        self.reductions += usize::from(target < self.target);
        self.target = target;
        self.last = now;
        self.bytes = 0;
        self.busy = Duration::ZERO;
        self.sample = None;
        self.trial = None;
    }

    fn ready(&mut self, now: Instant) {
        if self.warm {
            self.warm = false;
            self.set(now, self.limit.map_or(BASE, shaped_width));
        }
    }

    fn back_off(&mut self, now: Instant, width: usize, quiet: Duration) {
        self.warm = false;
        self.next_probe = self.next_probe.max(now + quiet);
        self.set(now, width.min(self.target));
    }

    fn record(
        &mut self,
        now: Instant,
        bytes: u64,
        disk: Duration,
        rate: Option<u64>,
        active: usize,
    ) {
        if rate != self.limit {
            self.limit = rate;
            let target = rate.map_or(BASE, shaped_width);
            self.set(
                now,
                if now < self.next_probe {
                    target.min(self.target)
                } else {
                    target
                },
            );
        }
        self.bytes += bytes;
        self.busy += disk;
        let elapsed = now.saturating_duration_since(self.last);
        if elapsed < SAMPLE {
            return;
        }
        let speed = self.bytes as f64 / elapsed.as_secs_f64();
        let saturated = self.busy.as_secs_f64() >= 0.8 * elapsed.as_secs_f64();
        self.last = now;
        self.busy = Duration::ZERO;
        self.bytes = 0;
        if saturated {
            // Keep a second reader feeding the single writer; a one-lane
            // disk collapse lost throughput to refill and request latency.
            self.back_off(now, self.target.div_ceil(2).max(2), Duration::from_secs(4));
            return;
        }
        // Do not judge a probe while it is still waiting for a validated
        // response, or an old wider wave while its bodies drain.
        if active != self.target || now < self.next_probe {
            self.sample = None;
            return;
        }
        let Some(previous) = self.sample.take() else {
            self.sample = Some(speed);
            return;
        };
        let mean = (previous + speed) / 2.0;
        if let Some(before) = self.trial.take()
            && mean < before * 1.08
        {
            self.back_off(
                now,
                self.target.saturating_sub(1).max(1),
                Duration::from_secs(8),
            );
            return;
        }
        if self.limit.is_none() && mean < (1 << 20) as f64 && self.target > 2 {
            self.back_off(now, 2, Duration::from_secs(6));
            return;
        }
        let ceiling = self.limit.map_or(CEILING, shaped_width);
        if self.target < ceiling && self.limit.is_none_or(|r| mean < r as f64 * 0.95) {
            self.set(now, self.target + 1);
            self.trial = Some(mean);
            self.probes += 1;
        }
    }
}

struct State {
    policy: Policy,
    pending: VecDeque<(usize, Segment)>,
    assigned: usize,
    ready: usize,
    group: bool,
    grouped: usize,
}

impl State {
    fn take(&mut self) -> Option<(usize, Segment, VecDeque<Segment>)> {
        if self.assigned >= self.policy.target {
            return None;
        }
        let (index, segment) = self.pending.pop_front()?;
        let mut adjacent = VecDeque::new();
        if self.group
            && segment.written == 0
            && self.policy.target >= BASE
            && self.policy.limit.is_none()
        {
            // Amortize expensive HTTP setup across only consecutive, untouched
            // descriptors. Preserve enough independent work for other lanes.
            while adjacent.len() < 2
                && self.pending.len() > self.policy.target.saturating_sub(self.assigned + 1)
            {
                let Some(&(i, next)) = self.pending.front() else {
                    break;
                };
                if i != index + 1 + adjacent.len() || next.written != 0 {
                    break;
                }
                adjacent.push_back(next);
                self.pending.pop_front();
                self.grouped += 1;
            }
        }
        self.assigned += 1;
        Some((index, segment, adjacent))
    }
}

pub(super) struct Dispatch {
    state: Mutex<State>,
    changed: Notify,
    observer: Option<SegmentObserver>,
}

impl Dispatch {
    pub(super) fn new(
        segments: &[Segment],
        limit: Option<u64>,
        conservative: bool,
        observer: Option<SegmentObserver>,
    ) -> Arc<Self> {
        let mut pending: Vec<_> = segments
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, s)| s.written < s.length())
            .collect();
        // Fresh plans walk forward. On resume tackle large outstanding
        // ranges before small tails, while keeping equal-size holes ordered.
        if segments.iter().any(|s| s.written > 0) {
            pending.sort_by_key(|(_, s)| (std::cmp::Reverse(s.length() - s.written), s.start));
        }
        Arc::new(Self {
            state: Mutex::new(State {
                policy: Policy::new(Instant::now(), limit, conservative),
                pending: pending.into(),
                assigned: 0,
                ready: 0,
                group: false,
                grouped: 0,
            }),
            changed: Notify::new(),
            observer,
        })
    }

    fn update<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let previous = (state.policy.target, state.assigned, state.ready);
        let out = f(&mut state);
        if previous != (state.policy.target, state.assigned, state.ready) {
            let p = &state.policy;
            if let Some(observer) = &self.observer {
                *observer.1.lock().unwrap_or_else(|e| e.into_inner()) = Some(DispatchStats {
                    target: p.target,
                    peak: p.peak,
                    probes: p.probes,
                    reductions: p.reductions,
                    pending: state.pending.len(),
                    grouped: state.grouped,
                });
            }
            self.changed.notify_waiters();
        }
        out
    }

    pub(super) async fn claim(
        self: &Arc<Self>,
        token: &CancellationToken,
    ) -> Result<Option<Claim>, DownloadError> {
        loop {
            if token.is_cancelled() {
                return Err(DownloadError::Cancelled);
            }
            let changed = self.changed.notified();
            let (item, empty) = self.update(|s| (s.take(), s.pending.is_empty()));
            if let Some((index, segment, adjacent)) = item {
                return Ok(Some(Claim {
                    owner: self.clone(),
                    index,
                    segment,
                    adjacent,
                    ready: false,
                    start: Instant::now(),
                    header: None,
                }));
            }
            if empty {
                return Ok(None);
            }
            tokio::select! {biased; _=token.cancelled()=>return Err(DownloadError::Cancelled), _=changed=>()}
        }
    }

    pub(super) fn refused(&self) {
        self.update(|s| {
            s.policy
                .back_off(Instant::now(), 1, Duration::from_secs(60))
        });
    }
}

pub(super) struct Claim {
    owner: Arc<Dispatch>,
    pub(super) index: usize,
    pub(super) segment: Segment,
    pub(super) adjacent: VecDeque<Segment>,
    ready: bool,
    start: Instant,
    header: Option<Instant>,
}

impl Claim {
    pub(super) fn ready(&mut self) {
        self.ready = true;
        self.header = Some(Instant::now());
        self.owner.update(|s| {
            s.ready += 1;
            s.policy.peak = s.policy.peak.max(s.ready);
            if s.ready >= s.policy.target {
                s.policy.ready(Instant::now());
            }
        });
    }
    pub(super) fn finished(&self) {
        if let Some(header) = self.header {
            let setup = header.duration_since(self.start);
            if setup >= Duration::from_millis(40) && header.elapsed() <= setup.saturating_mul(2) {
                self.owner.update(|s| s.group = true);
            }
        }
    }
    pub(super) fn record(&self, bytes: usize, disk: Duration, rate: Option<u64>) -> usize {
        self.owner.update(|s| {
            s.policy
                .record(Instant::now(), bytes as u64, disk, rate, s.ready);
            // When a cap is enabled during an upward probe, size subsequent
            // grants for all draining lanes, not only the new target.
            s.assigned.max(s.policy.target).max(BASE)
        })
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        self.owner.update(|s| {
            s.assigned -= 1;
            s.ready -= usize::from(self.ready);
        });
    }
}
