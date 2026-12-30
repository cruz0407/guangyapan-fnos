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
    /// Automatic mode on one rotational disk: pinned to one sequential lane.
    /// No sampling, probing or back-off may widen it or hoist it to two.
    sequential: bool,
    awaiting_baseline: bool,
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
    fn new(now: Instant, limit: Option<u64>, conservative: bool, sequential: bool) -> Self {
        Self {
            // Start baseline requests concurrently. Only speculative lanes
            // wait for measured gains; retain the slow-origin and rate caps.
            target: if sequential {
                1
            } else {
                limit
                    .map_or(BASE, shaped_width)
                    .min(if conservative { 2 } else { BASE })
            },
            sequential,
            awaiting_baseline: true,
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
        if self.awaiting_baseline {
            // Admission and first response latency are not payload service.
            self.awaiting_baseline = false;
            self.set(now, self.target);
        }
    }

    fn back_off(&mut self, now: Instant, width: usize, quiet: Duration) {
        self.awaiting_baseline = false;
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
        if self.sequential {
            return;
        }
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
    slow_headers: usize,
    quick_bodies: usize,
    stagger: bool,
    group: bool,
    grouped: usize,
}

const COSTLY_SETUP: Duration = Duration::from_millis(40);
const GROUP: usize = 3;
const FIRST_WAVE: usize = 1 + (BASE - 1) * GROUP;

impl State {
    // A short leading request frees a lane while the other three keep
    // streaming. Leave six descriptors available for work sharing. When
    // setup dominates, refill with shorter pairs to avoid a single long tail.
    fn group_size(&self, index: usize) -> usize {
        if self.stagger && index < FIRST_WAVE {
            if index == 0 { 1 } else { GROUP }
        } else if self.group {
            if self.stagger { 2 } else { GROUP }
        } else {
            1
        }
    }

    // The first requests can finish before the normal throughput sampler
    // even ticks. Permit one bounded refill per pair of fast independent
    // bodies, only when *all four* paid real setup latency. Never grant a
    // standing width increase for a large file or a queued/retried origin.
    fn observe_body(&mut self, quick: bool) {
        self.quick_bodies += usize::from(quick);
        let p = &mut self.policy;
        if self.stagger
            && self.slow_headers == BASE
            && self.ready >= BASE
            && p.limit.is_none()
            && p.reductions == 0
            && p.target >= BASE
            && p.target < CEILING.min(BASE + self.quick_bodies / 2)
            && self.pending.len() >= 2
        {
            self.group = true;
            p.target += 1;
            p.probes += 1;
        }
    }

    fn take(&mut self) -> Option<(usize, Segment, VecDeque<Segment>)> {
        if self.assigned >= self.policy.target {
            return None;
        }
        let (index, segment) = self.pending.pop_front()?;
        let mut adjacent = VecDeque::new();
        let count = self.group_size(index);
        if count > 1
            && segment.written == 0
            && self.policy.target >= BASE
            && self.policy.limit.is_none()
        {
            // Amortize expensive HTTP setup across only consecutive, untouched
            // descriptors. Preserve enough independent work for other lanes.
            while adjacent.len() + 1 < count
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
    sequential: bool,
    observer: Option<SegmentObserver>,
}

impl Dispatch {
    pub(super) fn new(
        segments: &[Segment],
        limit: Option<u64>,
        conservative: bool,
        sequential: bool,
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
        // A sequential (single rotational disk) plan always keeps file offset
        // order so resume writes contiguously instead of seeking backwards.
        if !sequential && segments.iter().any(|s| s.written > 0) {
            pending.sort_by_key(|(_, s)| (std::cmp::Reverse(s.length() - s.written), s.start));
        }
        Arc::new(Self {
            state: Mutex::new(State {
                policy: Policy::new(Instant::now(), limit, conservative, sequential),
                slow_headers: 0,
                quick_bodies: 0,
                // Bound speculative grouping to small pieces. Larger pieces
                // already amortize setup and should stay independently movable.
                stagger: !sequential
                    && limit.is_none()
                    && !conservative
                    && pending.len() == MAX_CONNECTIONS as usize
                    && segments
                        .iter()
                        .all(|s| s.written == 0 && s.length() <= 32 << 20)
                    && segments.last().is_some_and(|s| s.end >= MIN_TOTAL - 1),
                pending: pending.into(),
                assigned: 0,
                ready: 0,
                group: false,
                grouped: 0,
            }),
            changed: Notify::new(),
            sequential,
            observer,
        })
    }

    /// Base write/read width for a claimed piece. A sequential plan uses one
    /// lane so write batches keep the full user buffer instead of cap / N.
    pub(super) fn lane_width(&self) -> usize {
        if self.sequential {
            1
        } else {
            AUTO_CONNECTIONS as usize
        }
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
                    setup: Duration::ZERO,
                    sampled: false,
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
    setup: Duration,
    sampled: bool,
    header: Option<Instant>,
}

impl Claim {
    pub(super) fn ready(&mut self, setup: Duration) {
        self.ready = true;
        self.setup = setup;
        self.header = Some(Instant::now());
        self.owner.update(|s| {
            if self.index < FIRST_WAVE && setup >= COSTLY_SETUP {
                s.slow_headers += 1;
            }
            s.ready += 1;
            s.policy.peak = s.policy.peak.max(s.ready);
            if s.ready >= s.policy.target {
                s.policy.ready(Instant::now());
            }
        });
    }
    pub(super) fn finished(&self) {
        if let Some(header) = self.header
            && self.setup >= COSTLY_SETUP
            && header.elapsed() <= self.setup.saturating_mul(2)
        {
            self.owner.update(|s| s.group = true);
        }
    }
    pub(super) fn record(&mut self, bytes: usize, disk: Duration, rate: Option<u64>) -> usize {
        self.owner.update(|s| {
            s.policy
                .record(Instant::now(), bytes as u64, disk, rate, s.ready);
            if s.stagger && !self.sampled && self.index < FIRST_WAVE {
                self.sampled = true;
                let budget = self.setup.min(COSTLY_SETUP) / 2;
                s.observe_body(
                    bytes >= 256 << 10
                        && disk < budget / 2
                        && self.header.is_some_and(|h| h.elapsed() <= budget),
                );
            }
            // When a cap is enabled during an upward probe, size subsequent
            // grants for all draining lanes, not only the new target.
            if s.policy.sequential {
                1
            } else {
                s.assigned.max(s.policy.target).max(BASE)
            }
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
