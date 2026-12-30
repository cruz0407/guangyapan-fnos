//! Conservative feedback for the next fresh automatic download. Never change
//! an in-flight segment plan or retain an authenticated URL.
use super::*;
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Sources(HashMap<String, Sample>);
struct Sample {
    observed: Instant,
    slow: u8,
    bps: f64,
    setup_bound: bool,
}

impl Sources {
    pub(super) fn plan(&self, origin: &str, now: Instant) -> u64 {
        match self
            .0
            .get(origin)
            .filter(|s| now.saturating_duration_since(s.observed) < Duration::from_secs(60))
        {
            Some(s) if s.slow >= 2 => 2,
            Some(s) if s.setup_bound => download::segments::AUTO_CONNECTIONS,
            _ => 0,
        }
    }
    pub(super) fn observe(
        &mut self,
        origin: String,
        lanes: u64,
        bytes: u64,
        first: Duration,
        elapsed: Duration,
    ) {
        let now = Instant::now();
        let bps = bytes as f64 / elapsed.as_secs_f64().max(0.001);
        let previous = self
            .0
            .get(&origin)
            .filter(|s| now.duration_since(s.observed) < Duration::from_secs(60));
        // Two slow observations before reducing fan-out. If the reduction
        // hurts useful throughput or the origin recovers, return to auto.
        // A long wait for the first progress event can be entirely setup.
        // Use post-start transfer time for the slow-source classification;
        // still compare whole attempts for regression and layout selection.
        let body_time = elapsed.saturating_sub(first).as_secs_f64();
        let slow = if first >= Duration::from_secs(1)
            && (bytes as f64) < body_time * 1024.0 * 1024.0
            && !(lanes == 2 && previous.is_some_and(|s| bps < 0.95 * s.bps))
        {
            previous.map_or(1, |s| (s.slow + 1).min(2))
        } else {
            0
        };
        if self.0.len() >= 32
            && !self.0.contains_key(&origin)
            && let Some(key) = self
                .0
                .iter()
                .min_by_key(|(_, v)| v.observed)
                .map(|(k, _)| k.clone())
        {
            self.0.remove(&key);
        }
        self.0.insert(
            origin,
            Sample {
                observed: now,
                slow,
                bps,
                // If the first payload took longer than a whole piece at
                // aggregate speed, try four long requests on the next file.
                // Never renew a successful trial forever: remeasure auto.
                setup_bound: lanes == 0
                    && bytes >= download::segments::AUTO_DISPATCH_MIN
                    && first >= Duration::from_millis(40)
                    && first.as_secs_f64() * bps
                        >= bytes as f64 / download::segments::MAX_CONNECTIONS as f64,
            },
        );
    }
}

#[test]
fn costly_setup_selects_a_single_compact_trial_before_reprobing() {
    let mut sources = Sources::default();
    for (lanes, expected) in [(0, 4), (4, 0)] {
        sources.observe(
            "a".into(),
            lanes,
            256 << 20,
            Duration::from_millis(80),
            Duration::from_millis(500),
        );
        assert_eq!(sources.plan("a", Instant::now()), expected);
        assert_eq!(sources.plan("b", Instant::now()), 0);
        assert_eq!(
            sources.plan("a", Instant::now() + Duration::from_secs(61)),
            0
        );
    }
}

#[test]
fn expensive_setup_does_not_make_a_fast_body_a_slow_source() {
    let mut sources = Sources::default();
    for _ in 0..2 {
        sources.observe(
            "a".into(),
            0,
            8 << 20,
            Duration::from_secs(10),
            Duration::from_secs(11),
        );
    }
    assert_eq!(sources.plan("a", Instant::now()), 0);
}

#[test]
fn slow_origin_feedback_expires_and_reverts_on_regression() {
    let mut sources = Sources::default();
    let lag = Duration::from_secs(2);
    for _ in 0..2 {
        assert_eq!(sources.plan("a", Instant::now()), 0);
        sources.observe("a".into(), 0, 8 << 20, lag, Duration::from_secs(12));
    }
    assert_eq!(sources.plan("a", Instant::now()), 2);
    assert_eq!(sources.plan("b", Instant::now()), 0);
    assert_eq!(
        sources.plan("a", Instant::now() + Duration::from_secs(61)),
        0
    );
    sources.observe("a".into(), 2, 8 << 20, lag, Duration::from_secs(16));
    assert_eq!(sources.plan("a", Instant::now()), 0);
}
