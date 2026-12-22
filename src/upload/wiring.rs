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
    let limiter = upload_rate_bps(config)
        .map(|rate| Arc::new(TokenBucket::new(rate)) as Arc<dyn RateLimiter>);
    Physical { provider, limiter }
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
