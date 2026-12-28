//! Production wiring from a config snapshot to the physical OSS port.
//!
//! The official provider endpoint domains returned by the authenticated STS
//! reply are accepted by default, so physical uploads work on a clean install
//! without `oss_allowed_hosts`. That key (and `GUANGYAPAN_OSS_ALLOWED_HOSTS`)
//! only adds extra exact hosts; malformed entries still fail explicitly. Loopback
//! HTTP remains test-only in `oss_http.rs`; production builds require verified
//! HTTPS.
use super::UploadError as Error;
use super::oss::{Physical, RateLimiter, StsProvider, Target};
use super::oss_http::{OssConfig, OssHttpProvider};
use crate::hash::CancelToken;
use serde_json::{Map, Value};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_RATE_BPS: u64 = 1024 * 1024 * 1024;
const MIN_BURST_BYTES: u64 = 16 * 1024;
const BURST_SECONDS: f64 = 0.25;
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Build the opt-in physical upload port from a config snapshot.
pub fn physical_from_config(config: &Map<String, Value>) -> Physical {
    let provider = Arc::new(ConfiguredOss::from_config(config));
    let limiter = upload_rate_bps(config).map(|rate| shared_rate_limiter(Arc::new(move || rate)));
    Physical { provider, limiter }
}

/// D80 M3: build a Physical transfer that uses the process-wide shared upload
/// limiter so concurrent upload tasks share one aggregate budget.
pub fn physical_from_config_with_limiter(
    config: &Map<String, Value>,
    limiter: Option<Arc<dyn RateLimiter>>,
) -> Physical {
    Physical {
        provider: Arc::new(ConfiguredOss::from_config(config)),
        limiter,
    }
}

/// Public helper for the Web host's live config provider (bytes/second).
pub fn upload_rate_bps_from_config(config: &Map<String, Value>) -> Option<u64> {
    upload_rate_bps(config)
}

/// D80 M3: blocking token bucket whose rate/capacity are read live from a
/// provider on every wait cycle. All upload tasks share one instance, so the
/// aggregate upload rate never exceeds `upload_limit_kbps`, and changing the
/// setting takes effect within their next 50 ms poll slice.
pub struct SharedTokenBucket {
    wire: crate::download::RateLimiter,
    rate_bps: Arc<dyn Fn() -> u64 + Send + Sync>,
    state: Mutex<BucketState>,
}

impl SharedTokenBucket {
    pub fn new(rate_bps: Arc<dyn Fn() -> u64 + Send + Sync>) -> Self {
        Self {
            wire: crate::download::RateLimiter::new(None),
            rate_bps,
            state: Mutex::new(BucketState {
                tokens: 0.0,
                last: Instant::now(),
            }),
        }
    }

    fn rate(&self) -> u64 {
        (self.rate_bps)().min(MAX_RATE_BPS)
    }
}

impl RateLimiter for SharedTokenBucket {
    fn grant<'a>(
        &'a self,
        bytes: usize,
        cancel: &'a CancelToken,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = usize> + Send + 'a>> {
        Box::pin(async move {
            let refresh = || {
                self.wire
                    .refresh_limit(|| Some(self.rate()).filter(|n| *n > 0))
            };
            refresh();
            let requested = bytes.min(64 * 1024);
            let acquire = self.wire.acquire_prefix(requested as u64, 1);
            tokio::pin!(acquire);
            loop {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return 0,
                    paid = &mut acquire => return paid as usize,
                    _ = tokio::time::sleep(Duration::from_millis(250)) => refresh(),
                }
            }
        })
    }

    fn active(&self) -> bool {
        self.rate() > 0
    }

    fn consume(&self, bytes: usize, cancel: &CancelToken) -> bool {
        if bytes == 0 {
            return true;
        }
        let needed = bytes as f64;
        loop {
            if cancel.is_cancelled() {
                return false;
            }
            let rate_bps = self.rate();
            if rate_bps == 0 {
                return true;
            }
            let capacity = ((rate_bps as f64 * BURST_SECONDS) as u64).max(MIN_BURST_BYTES) as f64;
            let mut state = self.state.lock().unwrap_or_else(|err| err.into_inner());
            let now = Instant::now();
            let elapsed = now.saturating_duration_since(state.last).as_secs_f64();
            state.last = now;
            state.tokens = (state.tokens + elapsed * rate_bps as f64).min(capacity);
            if state.tokens >= needed {
                state.tokens -= needed;
                return true;
            }
            if needed > capacity && state.tokens >= capacity {
                state.tokens -= needed;
                return true;
            }
            let wait = if needed > capacity {
                (capacity - state.tokens) / rate_bps as f64
            } else {
                (needed - state.tokens) / rate_bps as f64
            };
            drop(state);
            std::thread::sleep(Duration::from_secs_f64(
                wait.clamp(0.001, POLL_INTERVAL.as_secs_f64()),
            ));
        }
    }
}

pub fn shared_rate_limiter(rate_bps: Arc<dyn Fn() -> u64 + Send + Sync>) -> Arc<dyn RateLimiter> {
    Arc::new(SharedTokenBucket::new(rate_bps))
}

/// Lazily configured provider: config errors surface only when physical bytes
/// are actually required, so flash/156 uploads still work without OSS settings.
struct ConfiguredOss {
    config: Result<OssConfig, &'static str>,
}

impl ConfiguredOss {
    fn from_config(config: &Map<String, Value>) -> Self {
        let hosts = configured_hosts(config);
        let config = match OssConfig::new(hosts) {
            Ok(config) => Ok(config),
            Err(Error::Config(reason)) => Err(reason),
            Err(_) => Err("allowed hosts"),
        };
        Self { config }
    }
}

impl StsProvider for ConfiguredOss {
    fn session(&self, target: Target<'_>) -> Result<Box<dyn super::oss::OssSession>, Error> {
        match &self.config {
            Ok(config) => OssHttpProvider::new(config.clone()).session(target),
            Err(reason) => Err(Error::Config(reason)),
        }
    }
}

fn configured_hosts(config: &Map<String, Value>) -> Vec<String> {
    let mut hosts = Vec::new();
    match config.get("oss_allowed_hosts") {
        Some(Value::Array(items)) => {
            for item in items {
                if let Some(text) = item.as_str() {
                    hosts.push(text.to_owned());
                }
            }
        }
        Some(Value::String(text)) => hosts.extend(split_hosts(text)),
        _ => (),
    }
    if let Ok(env) = std::env::var("GUANGYAPAN_OSS_ALLOWED_HOSTS") {
        hosts.extend(split_hosts(&env));
    }
    hosts
}

fn split_hosts(raw: &str) -> Vec<String> {
    raw.split([',', ';', ' ', '\t', '\r', '\n'])
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect()
}

fn upload_rate_bps(config: &Map<String, Value>) -> Option<u64> {
    let kbps = match config.get("upload_limit_kbps") {
        Some(Value::Number(number)) => number.as_f64(),
        Some(Value::String(text)) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
    .unwrap_or(0.0);
    if !kbps.is_finite() || kbps <= 0.0 {
        return None;
    }
    let capped = kbps.min(1024.0 * 1024.0);
    let bps = (capped * 1024.0).round() as u64;
    Some(bps.clamp(1, MAX_RATE_BPS))
}

/// Blocking token bucket shared per physical job; mirrors the legacy
/// `max(16 KiB, rate * 0.25 s)` burst and cancellation polling.
pub struct TokenBucket {
    rate_bps: u64,
    capacity: u64,
    state: Mutex<BucketState>,
}

struct BucketState {
    tokens: f64,
    last: Instant,
}

impl TokenBucket {
    pub fn new(rate_bps: u64) -> Self {
        let rate_bps = rate_bps.min(MAX_RATE_BPS);
        let capacity = ((rate_bps as f64 * BURST_SECONDS) as u64).max(MIN_BURST_BYTES);
        Self {
            rate_bps,
            capacity,
            state: Mutex::new(BucketState {
                tokens: 0.0,
                last: Instant::now(),
            }),
        }
    }
}

impl RateLimiter for TokenBucket {
    fn active(&self) -> bool {
        self.rate_bps > 0
    }

    fn consume(&self, bytes: usize, cancel: &CancelToken) -> bool {
        if bytes == 0 {
            return true;
        }
        let needed = bytes as f64;
        loop {
            if cancel.is_cancelled() {
                return false;
            }
            let mut state = self.state.lock().unwrap_or_else(|err| err.into_inner());
            let now = Instant::now();
            let elapsed = now.saturating_duration_since(state.last).as_secs_f64();
            state.last = now;
            let capacity = self.capacity as f64;
            state.tokens = (state.tokens + elapsed * self.rate_bps as f64).min(capacity);
            if state.tokens >= needed {
                state.tokens -= needed;
                return true;
            }
            if needed > capacity && state.tokens >= capacity {
                state.tokens -= needed;
                return true;
            }
            let wait = if needed > capacity {
                (capacity - state.tokens) / self.rate_bps as f64
            } else {
                (needed - state.tokens) / self.rate_bps as f64
            };
            drop(state);
            std::thread::sleep(Duration::from_secs_f64(
                wait.clamp(0.001, POLL_INTERVAL.as_secs_f64()),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn d80_shared_token_bucket_tracks_live_rate_and_shares_aggregate() {
        let rate = Arc::new(AtomicU64::new(0));
        let read = rate.clone();
        let limiter = SharedTokenBucket::new(Arc::new(move || read.load(Ordering::Relaxed)));
        assert!(!RateLimiter::active(&limiter));
        let cancel = CancelToken::new();
        // Rate 0 = unlimited.
        assert!(limiter.consume(8 * 1024 * 1024, &cancel));
        rate.store(128 * 1024, Ordering::Relaxed);
        assert!(RateLimiter::active(&limiter));
        let started = Instant::now();
        let limiter = Arc::new(limiter);
        let mut handles = Vec::new();
        for _ in 0..2 {
            let limiter = limiter.clone();
            let cancel = cancel.clone();
            handles.push(std::thread::spawn(move || {
                // 32 KiB per thread => 64 KiB total; burst is 32 KiB, so the
                // shared aggregate needs >= (64-32)/128 = 0.25 s.
                assert!(limiter.consume(32 * 1024, &cancel));
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        let elapsed = started.elapsed().as_secs_f64();
        assert!(
            elapsed >= 0.12,
            "two consumers bypassed the shared aggregate limit: {elapsed}s"
        );
        assert!(
            elapsed < 2.0,
            "shared limiter stalled unexpectedly: {elapsed}s"
        );
        // Turning the setting to 0 releases immediately (dynamic disable).
        rate.store(0, Ordering::Relaxed);
        let started = Instant::now();
        for _ in 0..4 {
            assert!(limiter.consume(1024 * 1024, &cancel));
        }
        assert!(started.elapsed() < Duration::from_millis(200));
    }

    #[test]
    fn d80_upload_rate_bps_from_config_matches_clamp_semantics() {
        let mut map = serde_json::Map::new();
        map.insert("upload_limit_kbps".into(), serde_json::json!(0));
        assert_eq!(upload_rate_bps_from_config(&map), None);
        map.insert("upload_limit_kbps".into(), serde_json::json!(512));
        assert_eq!(upload_rate_bps_from_config(&map), Some(512 * 1024));
        map.insert("upload_limit_kbps".into(), serde_json::json!("2048"));
        assert_eq!(upload_rate_bps_from_config(&map), Some(2048 * 1024));
    }
}
