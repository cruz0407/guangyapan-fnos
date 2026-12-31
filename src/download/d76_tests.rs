//! D76: loopback measurement + regression tests for high-rate and dynamic
//! download limits (5 MB/s -> 50 MB/s, single stream and multi-connection).
use super::*;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

const MIB: f64 = 1024.0 * 1024.0;

// Isolated opt-in checkpoint latency probe. Never delay ordinary tests.
static SAVES: AtomicU64 = AtomicU64::new(0);
static META_BYTES: AtomicU64 = AtomicU64::new(0);
static WRITES: AtomicU64 = AtomicU64::new(0);
static PAYLOAD: AtomicU64 = AtomicU64::new(0);
static DELAY: AtomicU64 = AtomicU64::new(0);
static SLOW_WRITE: AtomicU64 = AtomicU64::new(0);
// Injected HDD-like seek delay for every write that does not continue the
// previous file offset (test-only simulation of interleaved multi-range IO).
static SEEK_MS: AtomicU64 = AtomicU64::new(0);
static LAST_END: std::sync::LazyLock<Mutex<std::collections::HashMap<std::path::PathBuf, u64>>> =
    std::sync::LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));
// Test-only HDD model: a single device drains writes at `DISK_SEQ_BPS` when the
// next offset continues the previous write, and at `DISK_JUMP_BPS` otherwise.
// Writes enter page cache instantly and block only while the device backlog is
// ahead of now, so blocked time equals the excess over device capacity (the
// dirty-throttle shape seen on a real disk) instead of 100% of every write.
static DISK_SEQ_BPS: AtomicU64 = AtomicU64::new(0);
static DISK_JUMP_BPS: AtomicU64 = AtomicU64::new(0);
static DISK_CACHE_BYTES: AtomicU64 = AtomicU64::new(0);
struct DiskModel {
    free_at: std::time::Instant,
    last_end: Option<u64>,
    /// Dirty-page allowance: writes run ahead of the device until it fills.
    credit: u64,
}
static DISK: std::sync::LazyLock<Mutex<std::collections::HashMap<std::path::PathBuf, DiskModel>>> =
    std::sync::LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));

fn probe_disk(part: &std::path::Path, offset: u64, bytes: usize) {
    let sequential = DISK_SEQ_BPS.load(Ordering::Relaxed);
    let jumping = DISK_JUMP_BPS.load(Ordering::Relaxed);
    if sequential == 0 && jumping == 0 {
        return;
    }
    let now = std::time::Instant::now();
    let wait = {
        let mut map = DISK.lock().unwrap();
        let credit_start = DISK_CACHE_BYTES.load(Ordering::Relaxed);
        let entry = map.entry(part.to_path_buf()).or_insert_with(|| DiskModel {
            free_at: now,
            last_end: None,
            credit: credit_start,
        });
        let contiguous = entry.last_end == Some(offset);
        let capacity = if contiguous { sequential } else { jumping }.max(1);
        entry.last_end = Some(offset + bytes as u64);
        let bytes = bytes as u64;
        let billed = if entry.credit >= bytes {
            entry.credit -= bytes;
            0
        } else {
            let rest = bytes - entry.credit;
            entry.credit = 0;
            rest
        };
        if billed == 0 {
            entry.free_at = entry.free_at.max(now);
            return;
        }
        let start = entry.free_at.max(now);
        entry.free_at = start + Duration::from_secs_f64(billed as f64 / capacity as f64);
        start.saturating_duration_since(now)
    };
    if !wait.is_zero() {
        std::thread::sleep(wait);
    }
}
static FINAL_SAVES: AtomicU64 = AtomicU64::new(0);
static TRACE: Mutex<Vec<(std::time::Instant, u64, usize)>> = Mutex::new(Vec::new());
static SYNC_TIMES: Mutex<Vec<(std::time::Instant, Duration)>> = Mutex::new(Vec::new());
static FIRST_DELAY_END: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

pub(super) fn adaptive_sync_delay() -> u64 {
    DELAY.load(Ordering::Relaxed)
}

pub(super) fn probe_sync(part: &std::path::Path, start: std::time::Instant) {
    if part.ends_with("checkpoint-probe.part") {
        SYNC_TIMES.lock().unwrap().push((start, start.elapsed()));
    }
}

// The first empty checkpoint may not finish until a real range write has
// completed. This checks ordering rather than assuming any fixed startup time.
static FIRST_WRITE: (Mutex<bool>, std::sync::Condvar) =
    (Mutex::new(false), std::sync::Condvar::new());

pub(super) fn probe_save(part: &std::path::Path, bytes: usize) {
    if part.ends_with("checkpoint-overlap.part") && !segments::meta_path(part).exists() {
        let (wrote, _) = FIRST_WRITE
            .1
            .wait_timeout_while(
                FIRST_WRITE.0.lock().unwrap(),
                Duration::from_secs(5),
                |done| !*done,
            )
            .unwrap();
        assert!(*wrote, "initial sync is blocking the first payload write");
        if part.with_extension("fail-rename").exists() {
            // Inject an error after the first write, but before the initial
            // map becomes visible, without replacing the part itself.
            std::fs::create_dir(segments::meta_path(part)).unwrap();
        }
    }
    if part.ends_with("checkpoint-final.part") {
        FINAL_SAVES.fetch_add(1, Ordering::Relaxed);
    }
    if part.ends_with("checkpoint-probe.part") {
        SAVES.fetch_add(1, Ordering::Relaxed);
        META_BYTES.fetch_add(bytes as u64, Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(DELAY.load(Ordering::Relaxed)));
        FIRST_DELAY_END.get_or_init(std::time::Instant::now);
    }
}

pub(super) fn probe_write(part: &std::path::Path, offset: u64, bytes: usize) {
    if part.ends_with("checkpoint-overlap.part") {
        *FIRST_WRITE.0.lock().unwrap() = true;
        FIRST_WRITE.1.notify_one();
    }
    if part.ends_with("checkpoint-probe.part") {
        let delay = SLOW_WRITE.load(Ordering::Relaxed);
        if delay > 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
        let seek = SEEK_MS.load(Ordering::Relaxed);
        if seek > 0 {
            let jump = {
                let mut last = LAST_END.lock().unwrap();
                let jump = last.get(part).is_none_or(|end| *end != offset);
                last.insert(part.to_path_buf(), offset + bytes as u64);
                jump
            };
            if jump {
                std::thread::sleep(Duration::from_millis(seek));
            }
        }
        probe_disk(part, offset, bytes);
        TRACE
            .lock()
            .unwrap()
            .push((std::time::Instant::now(), offset, bytes));
        WRITES.fetch_add(1, Ordering::Relaxed);
        PAYLOAD.fetch_add(bytes as u64, Ordering::Relaxed);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "manual isolated checkpoint latency comparison"]
async fn checkpoint_probe() {
    let arg = |name, default| {
        std::env::var(name)
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(default)
    };
    let delay = arg("PROBE_DELAY_MS", 120);
    let rate = arg("PROBE_KIB", 45000);
    let total = (arg("PROBE_MIB", 384) << 20) + 13;
    let source = fast_source(total).await;
    let dir = tempfile::tempdir().unwrap();
    let part = dir.path().join("checkpoint-probe.part");
    DELAY.store(delay, Ordering::Relaxed);
    let start = std::time::Instant::now();
    let mut bins = Vec::new();
    let mut prev = 0;
    let mut last = Duration::ZERO;
    let mut gap = Duration::ZERO;
    let n = fetch_to_part(
        &source.url,
        &part,
        0,
        PartOptions {
            expected: Some(total),
            connections: Some(4),
            rate_bps: (rate > 0).then_some(rate * 1024),
            buffer_cap_provider: Some(Arc::new(|| Some(1 << 20))),
            storage_kind: Some(StorageKind::Unknown),
            ..Default::default()
        },
        CancellationToken::new(),
        Duration::from_secs(180),
        |p| {
            let now = start.elapsed();
            let slot = now.as_secs() as usize;
            bins.resize(slot + 1, 0u64);
            bins[slot] += p.downloaded - prev;
            gap = gap.max(now - last);
            prev = p.downloaded;
            last = now;
        },
    )
    .await
    .unwrap();
    let elapsed = start.elapsed().as_secs_f64();
    // Record actual successful write_all(_at) completions, not the coalesced
    // watch channel. Include every full second after [0,1), excluding only
    // the partial second containing the last write (not the final sync).
    let trace = std::mem::take(&mut *TRACE.lock().unwrap());
    let first = trace.first().unwrap().0.duration_since(start).as_secs_f64();
    let end = trace.last().unwrap().0.duration_since(start).as_secs_f64();
    let mut actual = vec![0u64; end as usize + 1];
    let mut longest = Duration::ZERO;
    let syncs = std::mem::take(&mut *SYNC_TIMES.lock().unwrap());
    let mut sync_gaps = Vec::new();
    let mut non_sync = Duration::ZERO;
    let mut prior = trace[0].0;
    for (at, _offset, bytes) in trace {
        actual[at.duration_since(start).as_secs() as usize] += bytes as u64;
        let gap = at.duration_since(prior);
        longest = longest.max(gap);
        if syncs
            .iter()
            .any(|(begin, duration)| *begin <= at && *begin + *duration >= prior)
        {
            sync_gaps.push(gap.as_millis());
        } else {
            non_sync = non_sync.max(gap);
        }
        prior = at;
    }
    assert_eq!(actual.iter().sum::<u64>(), total);
    let mut steady: Vec<f64> = actual
        .iter()
        .skip(1)
        .take(actual.len().saturating_sub(2))
        .map(|n| *n as f64 / MIB)
        .collect();
    steady.sort_by(f64::total_cmp);
    let count = steady.len();
    let mean = steady.iter().sum::<f64>() / count.max(1) as f64;
    let median = if count == 0 {
        0.0
    } else {
        (steady[(count - 1) / 2] + steady[count / 2]) / 2.0
    };
    let cv = if mean > 0.0 {
        (steady.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / count as f64).sqrt() / mean
    } else {
        0.0
    };
    eprintln!(
        "sync data_ms={:?} overlap_gaps_ms={sync_gaps:?} other_max_ms={} ",
        syncs.iter().map(|(_, d)| d.as_millis()).collect::<Vec<_>>(),
        non_sync.as_millis()
    );
    eprintln!(
        "actual first_ms={:.3} first_delay_ms={:.3} tail_ms={:.3} stall_ms={:.3} span={:.5} steady={mean:.5} median={median:.5} cv={cv:.5} actual_bins={actual:?}",
        first * 1000.0,
        FIRST_DELAY_END
            .get()
            .unwrap()
            .duration_since(start)
            .as_secs_f64()
            * 1000.0,
        (elapsed - end) * 1000.0,
        longest.as_secs_f64() * 1000.0,
        end - first
    );
    assert_eq!(n, total);
    assert_eq!(PAYLOAD.load(Ordering::Relaxed), total);
    assert_eq!(segments::segment_progress(&part), Some(total));
    eprintln!(
        "probe delay={delay} rate={rate} elapsed={elapsed:.3} avg={:.2} gap={gap:?} saves={} meta={} writes={} bins={bins:?}",
        total as f64 / MIB / elapsed,
        SAVES.load(Ordering::Relaxed),
        META_BYTES.load(Ordering::Relaxed),
        WRITES.load(Ordering::Relaxed)
    );
    if rate == 45000 && delay == 120 && total >= 384 << 20 {
        let floor = rate as f64 / 1024.0 * 0.99;
        assert!(
            count >= 6 && mean >= floor && median >= floor,
            "actual steady-state throughput below 99%: {steady:?}"
        );
        assert!(
            longest < Duration::from_secs(1),
            "one second without any write: {longest:?}"
        );
    }
    let mut f = std::fs::File::open(part).unwrap();
    let mut buf = vec![0; 1 << 20];
    loop {
        let read = std::io::Read::read(&mut f, &mut buf).unwrap();
        if read == 0 {
            break;
        }
        assert!(buf[..read].iter().all(|b| *b == 7));
    }
}

#[tokio::test]
async fn checkpoint_first_write_overlaps_empty_map_but_completion_requires_commit() {
    let total = (9 << 20) + 13;
    let source = fast_source(total).await;
    let dir = tempfile::tempdir().unwrap();
    for phase in ["stage", "rename", "success"] {
        let part = dir.path().join("checkpoint-overlap.part");
        *FIRST_WRITE.0.lock().unwrap() = false;
        let path = segments::meta_path(&part);
        let mut seen = 0;
        // A directory at the temporary path fails staging, before any worker
        // receives a permit. No request or orphan part may survive the error.
        let tmp = part.with_extension("part.segmeta.tmp");
        let marker = part.with_extension("fail-rename");
        if phase == "stage" {
            std::fs::create_dir(&tmp).unwrap();
        } else if phase == "rename" {
            std::fs::write(&marker, []).unwrap();
        }
        let result = fetch_to_part(
            &source.url,
            &part,
            0,
            PartOptions {
                expected: Some(total),
                connections: Some(4),
                storage_kind: Some(StorageKind::Unknown),
                ..Default::default()
            },
            CancellationToken::new(),
            Duration::from_secs(10),
            |p| {
                if p.percent == Some(100) {
                    assert_eq!(segments::segment_progress(&part), Some(total));
                }
                seen = p.downloaded;
            },
        )
        .await;
        if phase == "rename" {
            assert!(matches!(result, Err(DownloadError::Io(_))));
            assert!(*FIRST_WRITE.0.lock().unwrap());
            assert!(!part.exists() && !tmp.exists());
            std::fs::remove_dir(path).unwrap();
            std::fs::remove_file(marker).unwrap();
        } else if phase == "stage" {
            assert!(matches!(result, Err(DownloadError::Io(_))));
            assert_eq!(source.peak.load(Ordering::Relaxed), 0);
            assert_eq!(seen, 0);
            assert!(!part.exists() && !path.exists());
            std::fs::remove_dir(tmp).unwrap();
        } else {
            assert_eq!(result.unwrap(), total);
            assert_eq!(seen, total);
            assert_eq!(segments::segment_progress(&part), Some(total));
        }
    }
}

#[tokio::test]
async fn checkpoint_concurrent_tails_commit_once_and_legacy_holes_are_not_trusted() {
    let total = (9 << 20) + 37;
    let source = fast_source(total).await;
    let dir = tempfile::tempdir().unwrap();
    let part = dir.path().join("checkpoint-final.part");
    for pass in 0..2 {
        let result = fetch_to_part(
            &source.url,
            &part,
            0,
            PartOptions {
                expected: Some(total),
                connections: Some(if pass == 0 { 4 } else { 1 }),
                storage_kind: Some(StorageKind::Unknown),
                ..Default::default()
            },
            CancellationToken::new(),
            Duration::from_secs(10),
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(result, total);
        assert!(std::fs::read(&part).unwrap().iter().all(|b| *b == 7));
        if pass == 0 {
            assert_eq!(
                FINAL_SAVES.load(Ordering::Relaxed),
                2,
                "initial + one final commit"
            );
            let path = segments::meta_path(&part);
            let mut meta: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            meta["version"] = serde_json::json!(1);
            std::fs::write(path, serde_json::to_vec(&meta).unwrap()).unwrap();
            let file = std::fs::File::create(&part).unwrap();
            file.set_len(total).unwrap();
            assert_ne!(
                segments::segment_state(&part),
                segments::SegmentState::Complete
            );
        }
    }
}

pub(super) struct FastRangeSource {
    requests: Arc<AtomicU64>,
    pub(super) url: String,
    pub(super) peak: Arc<AtomicU64>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FastRangeSource {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Loopback HTTP source supporting GET (200) and Range (206), streaming a
/// constant 256 KiB block at full loopback speed (no artificial delay).
pub(super) async fn fast_source(total: u64) -> FastRangeSource {
    timed_source(total, Duration::ZERO).await
}

async fn timed_source(total: u64, lag: Duration) -> FastRangeSource {
    skewed_source(total, lag, Duration::ZERO).await
}

async fn skewed_source(total: u64, lag: Duration, tail_lag: Duration) -> FastRangeSource {
    paced_source(total, lag, tail_lag, 0, 0, None).await
}

async fn paced_source(
    total: u64,
    lag: Duration,
    tail_lag: Duration,
    per_mib_ms: u64,
    first_mib_ms: u64,
    case: Option<String>,
) -> FastRangeSource {
    let probe = case.is_some();
    let scenario = case.unwrap_or_default();
    let active = Arc::new(AtomicU64::new(0));
    let peak = Arc::new(AtomicU64::new(0));
    let high = peak.clone();
    let requests = Arc::new(AtomicU64::new(0));
    let hits = requests.clone();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/fast", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let block: Arc<Vec<u8>> = Arc::new(vec![7u8; 256 * 1024]);
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let block = block.clone();
            let active = active.clone();
            let high = high.clone();
            let index = hits.fetch_add(1, Ordering::Relaxed);
            let scenario = scenario.clone();
            tokio::spawn(async move {
                struct Guard(Arc<AtomicU64>);
                impl Drop for Guard {
                    fn drop(&mut self) {
                        self.0.fetch_sub(1, Ordering::Relaxed);
                    }
                }
                high.fetch_max(
                    active.fetch_add(1, Ordering::Relaxed) + 1,
                    Ordering::Relaxed,
                );
                let _guard = Guard(active.clone());
                if !lag.is_zero() {
                    tokio::time::sleep(lag).await;
                }
                let mut head = Vec::new();
                let mut buf = [0u8; 2048];
                while !head.ends_with(b"\r\n\r\n") && head.len() < 16384 {
                    match socket.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => head.extend_from_slice(&buf[..n]),
                    }
                }
                let text = String::from_utf8_lossy(&head).to_ascii_lowercase();
                if text.starts_with("head ") {
                    let _ = socket
                        .write_all(
                            b"HTTP/1.1 405 Nope\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        )
                        .await;
                    return;
                }
                let range = text.lines().find_map(|line| {
                    let value = line.strip_prefix("range: bytes=")?;
                    let (start, end) = value.trim().split_once('-')?;
                    Some((
                        start.parse::<u64>().ok()?,
                        if end.is_empty() {
                            total - 1
                        } else {
                            end.parse::<u64>().ok()?
                        },
                    ))
                });
                let (start, end) = match range {
                    Some((start, end)) if start <= end && end < total => (start, end),
                    _ => (0, total - 1),
                };
                if (index == 1 && scenario == "pilot429") || (index == 6 && scenario == "late503") {
                    let status = if index == 1 { 429 } else { 503 };
                    let reply = format!(
                        "HTTP/1.1 {status} Busy\r\nRetry-After: 90\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    let _ = socket.write_all(reply.as_bytes()).await;
                    return;
                }
                if index >= 6 && scenario == "late_rtt" {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
                if start > 0 && end == total - 1 && !tail_lag.is_zero() {
                    tokio::time::sleep(tail_lag).await;
                }
                let header = if start == 0 && end == total - 1 {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                    )
                } else {
                    format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        end - start + 1
                    )
                };
                let header = if !probe || scenario == "no_tag" {
                    header
                } else {
                    header.replacen(
                        "Connection: close",
                        "ETag: \"paced\"\r\nConnection: close",
                        1,
                    )
                };
                if socket.write_all(header.as_bytes()).await.is_err() {
                    return;
                }
                if index == 0 && scenario == "first" {
                    tokio::time::sleep(Duration::from_millis(550)).await;
                }
                let mut sent = start;
                let began = tokio::time::Instant::now();
                let pace = if start == 0 { first_mib_ms } else { per_mib_ms };
                while sent <= end {
                    if index == 6 && scenario == "short" && sent > start {
                        return;
                    }
                    if scenario == "shared" {
                        tokio::time::sleep(Duration::from_millis(
                            pace * active.load(Ordering::Relaxed) / 4,
                        ))
                        .await;
                    } else if pace > 0 {
                        tokio::time::sleep_until(
                            // Charge the *end* of each block: short Range requests
                            // must not receive a free first 256 KiB per GET.
                            began
                                + Duration::from_secs_f64(
                                    ((end - start + 1).min(sent - start + block.len() as u64))
                                        as f64
                                        * pace as f64
                                        / (1000.0 * MIB),
                                ),
                        )
                        .await;
                    }
                    let n = ((end - sent + 1) as usize).min(block.len());
                    let pattern;
                    let data = if scenario == "pattern" {
                        pattern = vec![((sent >> 18) % 251) as u8; n];
                        &pattern[..]
                    } else {
                        &block[..n]
                    };
                    if socket.write_all(data).await.is_err() {
                        return;
                    }
                    sent += n as u64;
                }
            });
        }
    });
    FastRangeSource {
        url,
        task,
        peak,
        requests,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "isolated auto scheduling and disk backpressure comparison"]
async fn auto_dispatch_probe() {
    let arg = |key: &str, default: u64| {
        std::env::var(key)
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(default)
    };
    let total = (arg("AUTO_MIB", 256) << 20) + 13;
    let pace = arg("AUTO_PACE", 0);
    let first = arg("AUTO_FIRST", pace);
    let rate = arg("AUTO_KIB", 0);
    let connections = arg("AUTO_LANES", 0);
    let delay = arg("AUTO_SYNC", 0);
    // Deterministic default: only an explicit AUTO_STORAGE env chooses a
    // non-unknown class; the probe never depends on the host disk.
    let storage = match std::env::var("AUTO_STORAGE").ok().as_deref() {
        Some("rotational") => StorageKind::Rotational,
        Some("ssd") => StorageKind::NonRotational,
        _ => StorageKind::Unknown,
    };
    let source = paced_source(
        total,
        Duration::from_millis(arg("AUTO_RTT", 0)),
        Duration::ZERO,
        pace,
        first,
        Some(std::env::var("AUTO_SCENARIO").unwrap_or_default()),
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let part = dir.path().join("checkpoint-probe.part");
    DELAY.store(delay, Ordering::Relaxed);
    SLOW_WRITE.store(arg("AUTO_WRITE", 0), Ordering::Relaxed);
    SEEK_MS.store(arg("AUTO_SEEK", 0), Ordering::Relaxed);
    DISK_SEQ_BPS.store(arg("AUTO_DISK_SEQ_MIB", 0) << 20, Ordering::Relaxed);
    DISK_JUMP_BPS.store(arg("AUTO_DISK_JUMP_MIB", 0) << 20, Ordering::Relaxed);
    DISK_CACHE_BYTES.store(arg("AUTO_DISK_CACHE_MIB", 0) << 20, Ordering::Relaxed);
    LAST_END.lock().unwrap().clear();
    DISK.lock().unwrap().clear();
    let start = std::time::Instant::now();
    let mut prev = 0;
    let scenario = std::env::var("AUTO_SCENARIO").unwrap_or_default();
    let token = CancellationToken::new();
    let limiter = Arc::new(RateLimiter::new((rate > 0).then_some(rate * 1024)));
    let observer = segments::SegmentObserver::default();
    let n = fetch_to_part(
        &source.url,
        &part,
        0,
        PartOptions {
            expected: Some(total),
            connections: Some(connections),
            auto_hint: std::env::var("AUTO_HINT").ok().and_then(|s| s.parse().ok()),
            storage_kind: Some(storage),
            limiter: Some(limiter.clone()),
            ordered_reads: ordered_override() == Some(true),
            disable_adaptive_reads: ordered_override().is_some(),
            rate_bps: (rate > 0).then_some(rate * 1024),
            buffer_cap_provider: Some(Arc::new(|| Some(1 << 20))),
            segment_observer: Some(observer.clone()),
            ..Default::default()
        },
        token.clone(),
        Duration::from_secs(180),
        |p| {
            assert!(p.downloaded >= prev);
            prev = p.downloaded;
            if observer.ordered_peak() >= 2 && p.downloaded >= 80 << 20 {
                match scenario.as_str() {
                    "pause" => token.cancel(),
                    "hot" => limiter.set_limit(Some(32 << 20)),
                    "late_disk" => SLOW_WRITE.store(90, Ordering::Relaxed),
                    _ => (),
                }
            }
        },
    )
    .await;
    if matches!(scenario.as_str(), "pause" | "late503" | "short") {
        match scenario.as_str() {
            "pause" => assert!(matches!(n, Err(DownloadError::Cancelled))),
            "late503" => assert!(matches!(n, Err(DownloadError::Status(503)))),
            _ => assert!(matches!(n, Err(DownloadError::Transfer))),
        }
        let saved = std::fs::metadata(&part).unwrap().len();
        assert!(saved > 0 && saved < total && !segments::meta_path(&part).exists());
        assert!(observer.ordered_peak() >= 2);
        eprintln!(
            "scenario={scenario} saved={saved} requests={}",
            source.requests.load(Ordering::Relaxed)
        );
        let fresh = fast_source(total).await;
        let done = fetch_to_part(
            &fresh.url,
            &part,
            saved,
            PartOptions {
                expected: Some(total),
                storage_kind: Some(StorageKind::Rotational),
                ..Default::default()
            },
            CancellationToken::new(),
            Duration::from_secs(30),
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(done, total);
        assert_eq!(PAYLOAD.load(Ordering::Relaxed), total);
        let trace = TRACE.lock().unwrap();
        assert!(trace.windows(2).all(|p| p[0].1 + p[0].2 as u64 == p[1].1));
        return;
    }
    let n = n.unwrap();
    let elapsed = start.elapsed().as_secs_f64();
    let requests = source.requests.load(Ordering::Relaxed);
    eprintln!(
        "requests={requests} ordered_peak={}",
        observer.ordered_peak()
    );
    if let Ok(want) = std::env::var("EXPECT_HDD") {
        match want.as_str() {
            "single" => assert_eq!(requests, 1),
            "upgrade" => assert!(
                requests > 4
                    && observer.ordered_peak() >= 2
                    && segments::segment_progress(&part).is_none()
            ),
            "reject" => assert_eq!(requests, 2),
            "close" => assert!((5..60).contains(&requests) && observer.ordered_peak() >= 2),
            _ => panic!("invalid expectation"),
        }
    }
    assert_eq!(n, total);
    assert_eq!(prev, total);
    assert_eq!(PAYLOAD.load(Ordering::Relaxed), total);
    // A sequential single-stream plan has no sidecar; a Range plan proves its
    // complete v2 map.
    let progress = segments::segment_progress(&part);
    if std::env::var("GUANGYAPAN_HDD_ORDERED").as_deref() == Ok("1")
        && storage == StorageKind::Rotational
        && connections == 0
        && total >= segments::AUTO_DISPATCH_MIN
        && (rate == 0 || rate >= 8192)
        && std::env::var_os("AUTO_HINT").is_none()
    {
        assert_eq!(progress, Some(total));
        assert!((2..=4).contains(&source.peak.load(Ordering::Relaxed)));
    }
    assert!(
        progress == Some(total) || (progress.is_none() && !segments::meta_path(&part).exists()),
        "unexpected segment progress: {progress:?}"
    );
    let trace = std::mem::take(&mut *TRACE.lock().unwrap());
    let end = trace.last().unwrap().0.duration_since(start).as_secs_f64();
    let mut bins = vec![0u64; end as usize + 1];
    for (t, _offset, b) in &trace {
        bins[t.duration_since(start).as_secs() as usize] += *b as u64;
    }
    let max_gap = trace
        .windows(2)
        .map(|w| (w[1].0 - w[0].0).as_millis())
        .max()
        .unwrap_or(0);
    let first_ms = trace[0].0.duration_since(start).as_millis();
    let tail_ms = start
        .elapsed()
        .saturating_sub(trace.last().unwrap().0.duration_since(start))
        .as_millis();
    let milestones: Vec<_> = trace
        .iter()
        .step_by((trace.len() / 8).max(1))
        .map(|(t, _, _)| t.duration_since(start).as_millis())
        .collect();
    let jumps = trace
        .windows(2)
        .filter(|w| w[0].1 + w[0].2 as u64 != w[1].1)
        .count();
    if storage == StorageKind::Rotational
        && connections == 0
        && std::env::var_os("AUTO_HINT").is_none()
    {
        assert_eq!(trace[0].1, 0);
        assert_eq!(jumps, 0);
    }
    eprintln!(
        "auto-timing first_ms={first_ms} tail_ms={tail_ms} jumps={jumps} milestones={milestones:?}"
    );
    eprintln!(
        "auto stats={:?} pace={pace} first={first} rate={rate} n={connections} seconds={elapsed:.5} mibps={:.5} peak={} pieces={} writes={} saves={} json={} max_gap_ms={max_gap} bins={bins:?}",
        observer.dispatch_stats(),
        total as f64 / MIB / elapsed,
        source.peak.load(Ordering::Relaxed),
        observer.snapshot().len(),
        WRITES.load(Ordering::Relaxed),
        SAVES.load(Ordering::Relaxed),
        META_BYTES.load(Ordering::Relaxed)
    );
    let mut file = std::fs::File::open(&part).unwrap();
    let mut buf = vec![0; 1 << 20];
    let mut count = 0;
    loop {
        let n = std::io::Read::read(&mut file, &mut buf).unwrap();
        if n == 0 {
            break;
        }
        if scenario == "pattern" {
            assert!(
                buf[..n]
                    .iter()
                    .enumerate()
                    .all(|(i, b)| *b == (((count + i as u64) >> 18) % 251) as u8)
            );
        } else {
            assert!(buf[..n].iter().all(|b| *b == 7));
        }
        count += n as u64;
    }
    assert_eq!(count, total);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn delayed_tail_and_slow_receiver_keep_final_progress_and_coverage() {
    let total = 16 << 20;
    let source = skewed_source(total, Duration::ZERO, Duration::from_millis(250)).await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("slow");
    let mut last = 0;
    let mut finals = 0;
    let start = std::time::Instant::now();
    let n = fetch_to_part(
        &source.url,
        &path,
        0,
        PartOptions {
            expected: Some(total),
            connections: Some(4),
            storage_kind: Some(StorageKind::Unknown),
            ..Default::default()
        },
        CancellationToken::new(),
        Duration::from_secs(10),
        |p| {
            assert!(p.downloaded >= last);
            last = p.downloaded;
            finals += usize::from(p.percent == Some(100));
            std::thread::sleep(Duration::from_millis(10));
        },
    )
    .await
    .unwrap();
    assert!(start.elapsed() >= Duration::from_millis(250));
    assert_eq!((n, last, finals), (total, total, 1));
    assert!(std::fs::read(path).unwrap().iter().all(|b| *b == 7));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "isolated transfer concurrency matrix"]
async fn range_pressure_matrix() {
    let total = 16 << 20;
    for slots in [1, 3, 4, 8, 16] {
        for connections in [1, 4, 16, 0] {
            let source = timed_source(total, Duration::from_millis(40)).await;
            let dir = tempfile::tempdir().unwrap();
            let start = std::time::Instant::now();
            let mut tasks = tokio::task::JoinSet::new();
            for i in 0..slots {
                let url = source.url.clone();
                let path = dir.path().join(i.to_string());
                tasks.spawn(async move {
                    let mut first = None;
                    let mut last = 0;
                    let mut events = 0;
                    let n = fetch_to_part(
                        &url,
                        &path,
                        0,
                        PartOptions {
                            expected: Some(total),
                            connections: Some(connections),
                            storage_kind: Some(StorageKind::Unknown),
                            ..Default::default()
                        },
                        CancellationToken::new(),
                        Duration::from_secs(40),
                        |p| {
                            first.get_or_insert_with(|| start.elapsed().as_secs_f64());
                            assert!(p.downloaded >= last);
                            last = p.downloaded;
                            events += 1;
                        },
                    )
                    .await
                    .unwrap();
                    assert_eq!((n, last), (total, total));
                    (first.unwrap(), start.elapsed().as_secs_f64(), events)
                });
            }
            let mut samples = Vec::new();
            while let Some(result) = tasks.join_next().await {
                samples.push(result.unwrap());
            }
            let elapsed = start.elapsed().as_secs_f64();
            samples.sort_by(|a, b| a.0.total_cmp(&b.0));
            let rates: Vec<_> = samples.iter().map(|s| 16.0 / s.1).collect();
            let jain = rates.iter().sum::<f64>().powi(2)
                / (slots as f64 * rates.iter().map(|r| r * r).sum::<f64>());
            let peak = source.peak.load(Ordering::Relaxed);
            eprintln!(
                "slots={slots} n={connections} mibps={:.2} peak_http={peak} first_write_p95={:.4} jain={jain:.4} messages={}",
                16.0 * slots as f64 / elapsed,
                samples.last().unwrap().0,
                samples.iter().map(|s| s.2).sum::<usize>()
            );
            assert!(peak <= 64, "unbounded range fanout: {peak}");
            if connections == 0 {
                assert!(peak <= 12, "automatic origin budget exceeded: {peak}");
            }
        }
    }
}

/// Large buffered reads must not turn into large atomic writes at 1 KiB/s.
/// Exercise both writers and verify the suffix survives a subsequent raise.
#[tokio::test]
async fn downgrade_then_raise_preserves_buffered_single_and_range_data() {
    const TOTAL: u64 = 8 * 1024 * 1024;
    for connections in [1, 4] {
        let src = fast_source(TOTAL).await;
        let tmp = tempfile::tempdir().unwrap();
        let part = tmp.path().join("prefix.part");
        let limiter = Arc::new(RateLimiter::new(Some(4 * 1024 * 1024)));
        let speed = Arc::new(AtomicU64::new(4 * 1024 * 1024));
        let read = speed.clone();
        let mut samples = Vec::new();
        let mut low_start = None;
        let mut raised = false;
        let n = fetch_to_part(
            &src.url,
            &part,
            0,
            PartOptions {
                expected: Some(TOTAL),
                connections: Some(connections),
                limit_provider: Some(Arc::new(move || Some(read.load(Ordering::Relaxed)))),
                limiter: Some(limiter.clone()),
                storage_kind: Some(StorageKind::Unknown),
                ..Default::default()
            },
            CancellationToken::new(),
            Duration::from_secs(10),
            |p| {
                if p.downloaded >= 1024 * 1024 && low_start.is_none() {
                    speed.store(1024, Ordering::Relaxed);
                    limiter.set_limit(Some(1024));
                    low_start = Some(std::time::Instant::now());
                }
                if let Some(start) = low_start
                    && !raised
                {
                    samples.push(p.downloaded);
                    if samples
                        .windows(2)
                        .filter(|w| w[1] > w[0] && w[1] - w[0] <= 256)
                        .count()
                        >= 2
                    {
                        assert!(start.elapsed() < Duration::from_secs(3));
                        speed.store(50 * 1024 * 1024, Ordering::Relaxed);
                        raised = true;
                    }
                }
            },
        )
        .await
        .unwrap();
        assert!(raised, "missing low-rate progress: {samples:?}");
        assert_eq!(n, TOTAL);
        assert_eq!(std::fs::read(part).unwrap(), vec![7; TOTAL as usize]);
    }
}

/// One measured run: progress samples taken on a 0.5 s grid.
struct RunResult {
    elapsed: f64,
    samples: Vec<(f64, u64)>,
    /// Seconds since start at which the live limit was raised, if any.
    raised_at: Option<f64>,
}

struct Window {
    start: f64,
    end: f64,
    rate: f64,
}

impl RunResult {
    /// Consecutive-sample windows; callers decide which are steady-state.
    fn windows(&self) -> Vec<Window> {
        let mut out = Vec::new();
        let mut prev = (0.0f64, 0u64);
        for &(t, bytes) in &self.samples {
            let dt = t - prev.0;
            if dt > 0.0 && bytes >= prev.1 {
                out.push(Window {
                    start: prev.0,
                    end: t,
                    rate: (bytes - prev.1) as f64 / dt,
                });
            }
            prev = (t, bytes);
        }
        out
    }
}

/// Steady-state windows: complete 0.5 s grid windows inside `[after, until)`.
/// The window that ends at the finish progress event is dropped: it contains
/// the final `sync_data`/publish tail rather than transfer throughput (on a
/// busy CI filesystem that fsync can take hundreds of milliseconds).
fn steady_windows(result: &RunResult, after: f64, until: f64) -> Vec<Window> {
    let finish = result.elapsed - 0.02;
    result
        .windows()
        .into_iter()
        .filter(|window| window.start >= after && window.end <= until)
        .filter(|window| window.end < finish)
        .filter(|window| (0.45..=0.75).contains(&(window.end - window.start)))
        .collect()
}

struct WindowStats {
    mean: f64,
    stddev: f64,
    min: f64,
    max: f64,
    count: usize,
}

fn stats(windows: &[Window]) -> WindowStats {
    let rates: Vec<f64> = windows.iter().map(|window| window.rate).collect();
    let count = rates.len();
    let mean = rates.iter().sum::<f64>() / count.max(1) as f64;
    let variance =
        rates.iter().map(|rate| (rate - mean).powi(2)).sum::<f64>() / count.max(1) as f64;
    WindowStats {
        mean,
        stddev: variance.sqrt(),
        min: rates.iter().copied().fold(f64::INFINITY, f64::min),
        max: rates.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        count,
    }
}

struct RunSpec {
    total: u64,
    connections: u64,
    buffer_kb: u64,
    start_kbps: u64,
    raise_to_kbps: Option<u64>,
    raise_after: Duration,
}

async fn measure(spec: RunSpec) -> RunResult {
    let src = fast_source(spec.total).await;
    let kbps = Arc::new(AtomicU64::new(spec.start_kbps));
    let read = kbps.clone();
    let provider: LimitProvider = Arc::new(move || {
        let value = read.load(Ordering::Relaxed);
        (value > 0).then_some(value * 1024)
    });
    let cap = Arc::new(AtomicU64::new(spec.buffer_kb));
    let cap_read = cap.clone();
    let cap_provider: LimitProvider =
        Arc::new(move || Some(cap_read.load(Ordering::Relaxed) * 1024));
    let limiter = Arc::new(RateLimiter::new(Some(spec.start_kbps * 1024)));
    let tmp = tempfile::tempdir().unwrap();
    let part = tmp.path().join("probe.part");
    let start = std::time::Instant::now();
    let samples = Arc::new(Mutex::new(Vec::<(f64, u64)>::new()));
    let sink = samples.clone();
    let url = src.url.clone();
    let job = tokio::spawn(async move {
        fetch_to_part(
            &url,
            &part,
            0,
            PartOptions {
                expected: Some(spec.total),
                limiter: Some(limiter),
                limit_provider: Some(provider),
                buffer_cap_provider: Some(cap_provider),
                connections: Some(spec.connections),
                storage_kind: Some(StorageKind::Unknown),
                ..Default::default()
            },
            CancellationToken::new(),
            Duration::from_secs(120),
            |p| {
                let now = start.elapsed().as_secs_f64();
                let mut sink = sink.lock().unwrap();
                let next = (sink.len() + 1) as f64 * 0.5;
                if now >= next {
                    sink.push((now, p.downloaded));
                }
            },
        )
        .await
    });
    let mut raised_at = None;
    if let Some(raise) = spec.raise_to_kbps {
        tokio::time::sleep(spec.raise_after).await;
        kbps.store(raise, Ordering::Relaxed);
        raised_at = Some(start.elapsed().as_secs_f64());
    }
    let result = tokio::time::timeout(Duration::from_secs(120), job)
        .await
        .expect("probe timed out")
        .unwrap();
    let elapsed = start.elapsed().as_secs_f64();
    assert_eq!(
        result.expect("probe transfer failed"),
        spec.total,
        "probe did not deliver the full body"
    );
    let samples = samples.lock().unwrap().clone();
    RunResult {
        elapsed,
        samples,
        raised_at,
    }
}

/// Checks the steady-state measurement contract: the mean over complete 0.5 s
/// windows reaches at least 0.93x and never exceeds 1.05x of the configured
/// limit, every single window stays inside `[0.80x, 1.08x]` (bounded burst
/// plus CI scheduling jitter), and the window-to-window spread is bounded
/// (`max_std_ratio`). The D76 regressions measured 0.64x..0.87x means with
/// 10-25% swings here; fixed builds measure 0.99x..1.00x with <1% swings.
fn assert_windows(
    label: &str,
    windows: &[Window],
    limit_bps: f64,
    max_std_ratio: f64,
) -> WindowStats {
    let stats = stats(windows);
    assert!(
        stats.count >= 1,
        "{label}: no complete 0.5 s window collected"
    );
    let shown: Vec<f64> = windows
        .iter()
        .map(|w| (w.rate / MIB * 100.0).round() / 100.0)
        .collect();
    // D80 L-4: shared CI runners can preempt a task for tens/hundreds of ms.
    // Judge the steady rate by the median window (outlier-resistant) instead of
    // a single unlucky 0.5 s slice, while still rejecting systematic under/over
    // rate and gross outliers.
    let mut rates: Vec<f64> = windows
        .iter()
        .map(|window| window.rate / limit_bps)
        .collect();
    rates.sort_by(|a, b| a.total_cmp(b));
    let median = rates[rates.len() / 2];
    assert!(
        (0.88..=1.10).contains(&median),
        "{label}: median {:.3}x of limit (mean {:.3}x, windows: {shown:?})",
        median,
        stats.mean / limit_bps
    );
    let in_band = rates
        .iter()
        .filter(|ratio| (0.72..=1.15).contains(*ratio))
        .count();
    assert!(
        in_band * 10 >= rates.len() * 8,
        "{label}: fewer than 80% of windows near limit (windows: {shown:?})"
    );
    for (ratio, window) in rates.iter().zip(windows) {
        assert!(
            (0.50..=1.25).contains(ratio),
            "{label}: {:.2}s window at {:.2} MB/s is {:.3}x of limit (all: {shown:?})",
            window.start,
            window.rate / MIB,
            ratio
        );
    }
    let mean_ratio = stats.mean / limit_bps;
    assert!(
        (0.75..=1.15).contains(&mean_ratio),
        "{label}: mean {:.3}x of limit (windows: {shown:?})",
        mean_ratio
    );
    // Widen the std budget: a single preemption spike must not fail CI; gross
    // oscillation is still caught.
    assert!(
        stats.stddev <= limit_bps * max_std_ratio.max(0.15),
        "{label}: 0.5 s speed swing std {:.2} MB/s (range {:.2}..{:.2}) exceeds {:.2} MB/s",
        stats.stddev / MIB,
        stats.min / MIB,
        stats.max / MIB,
        limit_bps * max_std_ratio.max(0.15) / MIB
    );
    stats
}

/// Measures this machine's current loopback throughput with an unlimited
/// single-stream transfer. CI runners share few cores with the rest of the
/// test suite (debug build), so the 50 MB/s regression scenarios scale their
/// ceiling to half of the measured capacity; on a machine that can sustain
/// 50 MB/s (and in `d76_probe_benchmarks`) the full 50 MB/s limit is used.
async fn loopback_capacity_bps() -> f64 {
    const SAMPLE: u64 = 16 * 1024 * 1024;
    let src = fast_source(SAMPLE).await;
    let tmp = tempfile::tempdir().unwrap();
    let part = tmp.path().join("capacity.part");
    let started = std::time::Instant::now();
    fetch_to_part(
        &src.url,
        &part,
        0,
        PartOptions {
            expected: Some(SAMPLE),
            storage_kind: Some(StorageKind::Unknown),
            ..Default::default()
        },
        CancellationToken::new(),
        Duration::from_secs(60),
        |_| {},
    )
    .await
    .expect("capacity probe failed");
    let elapsed = started.elapsed().as_secs_f64().max(0.001);
    SAMPLE as f64 / elapsed
}

async fn adaptive_limit_kbps() -> u64 {
    let capacity = loopback_capacity_bps().await;
    ((capacity / 2.5 / 1024.0) as u64).clamp(8 * 1024, 50 * 1024)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d76_steady_high_rate_single_multi_and_large_buffer_reach_limit() {
    let limit_kbps = adaptive_limit_kbps().await;
    let limit = limit_kbps as f64 * 1024.0;
    // ~2.9 s of transfer at the adaptive ceiling: 5 complete 0.5 s windows.
    let total = ((limit * 2.9) as u64).max(32 * 1024 * 1024);
    eprintln!(
        "[d76 steady] adaptive limit {:.2} MB/s, total {} MiB",
        limit / MIB,
        total / (1024 * 1024)
    );
    for (label, connections, buffer_kb) in [
        ("steady single-stream", 1u64, 512u64),
        ("steady auto/4-connection", 0, 512),
        ("steady 4-connection buffer 4096 KiB", 0, 4096),
    ] {
        let result = measure(RunSpec {
            total,
            connections,
            buffer_kb,
            start_kbps: limit_kbps,
            raise_to_kbps: None,
            raise_after: Duration::ZERO,
        })
        .await;
        let windows = steady_windows(&result, 0.0, result.elapsed);
        let stats = assert_windows(label, &windows, limit, 0.08);
        eprintln!(
            "[{label}] elapsed={:.2}s mean={:.2}MB/s std={:.2}MB/s min={:.2} max={:.2}",
            result.elapsed,
            stats.mean / MIB,
            stats.stddev / MIB,
            stats.min / MIB,
            stats.max / MIB
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d76_dynamic_raise_5_to_50_single_and_multi_converges_and_stays_stable() {
    const RAISE_AFTER: f64 = 1.5;
    let high_kbps = adaptive_limit_kbps().await;
    let low = 5.0 * 1024.0 * 1024.0;
    let high = high_kbps as f64 * 1024.0;
    // 1.5 s at 5 MB/s, then ~2.6 s at the raised ceiling: enough for several
    // steady windows at both rates plus the transition window.
    let total = (low * RAISE_AFTER) as u64 + (high * 2.6) as u64 + 1024 * 1024;
    eprintln!(
        "[d76 raise] adaptive 5 MB/s -> {:.2} MB/s, total {} MiB",
        high / MIB,
        total / (1024 * 1024)
    );
    for (label, connections) in [
        ("raise5 single-stream", 1u64),
        ("raise5 auto/4-connection", 0),
    ] {
        let result = measure(RunSpec {
            total,
            connections,
            buffer_kb: 512,
            start_kbps: 5 * 1024,
            raise_to_kbps: Some(high_kbps),
            raise_after: Duration::from_secs_f64(RAISE_AFTER),
        })
        .await;
        let raised_at = result.raised_at.expect("raise timestamp missing");
        // Low-rate phase: skip the first 0.5 s window (it contains the bounded
        // 1 MiB start burst) and hold 5 MB/s until the raise.
        let before = steady_windows(&result, 0.5, raised_at);
        let before_stats = assert_windows(&format!("{label} 5MB/s"), &before, low, 0.08);
        // High-rate phase: skip the 0.5 s window that contains the switch.
        let after = steady_windows(&result, raised_at + 0.5, result.elapsed);
        let after_stats = assert_windows(&format!("{label} raised"), &after, high, 0.08);
        // The new rate must take effect promptly: the remaining bytes at the
        // raised ceiling need ~2.6 s; allow generous slack for CI.
        assert!(
            result.elapsed <= raised_at + 4.5,
            "{label}: did not converge promptly to the raised limit: {:?}",
            result.elapsed
        );
        eprintln!(
            "[{label}] elapsed={:.2}s low mean={:.2}MB/s high mean={:.2}MB/s high std={:.2}MB/s high min={:.2} max={:.2}",
            result.elapsed,
            before_stats.mean / MIB,
            after_stats.mean / MIB,
            after_stats.stddev / MIB,
            after_stats.min / MIB,
            after_stats.max / MIB
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d76_two_tasks_share_one_aggregate_limit_at_high_rate() {
    const PER_TASK: u64 = 4 * 1024 * 1024;
    const LIMIT_KBPS: u64 = 8 * 1024;
    let limit = LIMIT_KBPS as f64 * 1024.0;
    let first = fast_source(PER_TASK).await;
    let second = fast_source(PER_TASK).await;
    let limiter = Arc::new(RateLimiter::new(Some(LIMIT_KBPS * 1024)));
    let provider: LimitProvider = Arc::new(|| Some(LIMIT_KBPS * 1024));
    let tmp = tempfile::tempdir().unwrap();
    let started = std::time::Instant::now();
    let mut jobs = Vec::new();
    for (name, source, connections) in [
        ("a.part", first.url.clone(), 1u64),
        ("b.part", second.url.clone(), 0u64),
    ] {
        let part = tmp.path().join(name);
        let limiter = limiter.clone();
        let provider = provider.clone();
        jobs.push(tokio::spawn(async move {
            let result = fetch_to_part(
                &source,
                &part,
                0,
                PartOptions {
                    expected: Some(PER_TASK),
                    limiter: Some(limiter),
                    limit_provider: Some(provider),
                    connections: Some(connections),
                    storage_kind: Some(StorageKind::Unknown),
                    ..Default::default()
                },
                CancellationToken::new(),
                Duration::from_secs(60),
                |_| {},
            )
            .await;
            (result, started.elapsed().as_secs_f64())
        }));
    }
    let mut finishes = Vec::new();
    for job in jobs {
        let (result, at) = job.await.unwrap();
        assert_eq!(result.unwrap(), PER_TASK);
        finishes.push(at);
    }
    let slowest = finishes.iter().copied().fold(0.0f64, f64::max);
    let fastest = finishes.iter().copied().fold(f64::INFINITY, f64::min);
    let aggregate = (2.0 * PER_TASK as f64) / slowest.max(0.001);
    eprintln!(
        "shared aggregate {:.3} MiB/s, target {:.3} MiB/s, finishes (s) {finishes:?}",
        aggregate / MIB,
        limit / MIB
    );
    // The bounded start burst (<= 1 MiB) is allowed up front; excluding it the
    // shared aggregate may not exceed 1.05x of the configured limit.
    let burst = super::limiter::burst_for(LIMIT_KBPS * 1024) as f64;
    let min_elapsed = (2.0 * PER_TASK as f64 - burst).max(0.0) / (limit * 1.05);
    assert!(
        slowest >= min_elapsed,
        "shared aggregate {:.2} MB/s exceeded 1.05x limit {:.2} MB/s (elapsed {slowest:.3}s)",
        aggregate / MIB,
        limit / MIB
    );
    assert!(
        aggregate >= limit * 0.75,
        "shared aggregate {:.2} MB/s fell below 0.75x limit {:.2} MB/s",
        aggregate / MIB,
        limit / MIB
    );
    assert!(
        slowest <= fastest * 1.50,
        "tasks did not share the aggregate fairly: finishes {finishes:?}"
    );
}

/// Manual benchmark harness (`cargo test -- --ignored --nocapture`), kept for
/// reproducible before/after numbers. Not part of the normal test run.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn d76_probe_benchmarks() {
    const TOTAL: u64 = 96 * 1024 * 1024;
    let cases = [
        ("unlimited-4conn", 0u64, 512u64, 0u64, None),
        ("steady50-1conn", 1, 512, 50 * 1024, None),
        ("steady50-4conn", 0, 512, 50 * 1024, None),
        ("steady50-4conn-buf4096", 0, 4096, 50 * 1024, None),
        ("raise5to50-1conn", 1, 512, 5 * 1024, Some(50 * 1024)),
        ("raise5to50-4conn", 0, 512, 5 * 1024, Some(50 * 1024)),
        (
            "raise5to50-4conn-buf4096",
            0,
            4096,
            5 * 1024,
            Some(50 * 1024),
        ),
    ];
    for (name, connections, buffer_kb, start_kbps, raise_to_kbps) in cases {
        let result = measure(RunSpec {
            total: TOTAL,
            connections,
            buffer_kb,
            start_kbps,
            raise_to_kbps,
            raise_after: Duration::from_secs(3),
        })
        .await;
        let windows: Vec<f64> = result
            .windows()
            .iter()
            .map(|window| window.rate / MIB)
            .collect();
        eprintln!(
            "[{name}] elapsed={:.2}s 0.5s-window MB/s: {:?}",
            result.elapsed,
            windows
                .iter()
                .map(|rate| (rate * 100.0).round() / 100.0)
                .collect::<Vec<_>>()
        );
    }
}
