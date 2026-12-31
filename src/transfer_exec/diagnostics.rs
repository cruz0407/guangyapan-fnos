//! D90: low-noise, redacted download diagnostics.
//!
//! D91: opt-in via the persisted `download_diagnostics_enabled` switch (default
//! off, read live). When off no samples, limit-change events or detailed
//! pause/resume/completion summaries are emitted; base transfer logs remain.
//!
//! Emits one `INFO download` line per active downloading task about once per
//! second with pacing, settings, segment and queue state, plus start / limit
//! change / pause / resume / completion summaries. The sampler never holds the
//! queue lock while reading the sidecar or formatting, and stops as soon as a
//! task is no longer `downloading` (idle/paused/terminal).
use super::*;
use std::time::{Duration, Instant};

pub(super) const DIAG_SAMPLE_INTERVAL: Duration = Duration::from_millis(1000);
const DIAG_SCHEMA: &str = "d90v1";
const FALLBACK_BUFFER_KB: u64 = 512;
const MAX_NAME_CHARS: usize = 160;

/// One sanitized token for `key=value` details: control characters, newlines,
/// `|` and `=` are replaced, trailing spaces trimmed, and anything that looks
/// like a URL is hidden. Never pass credentials/URLs to this function.
pub(super) fn diag_token(value: &str) -> String {
    let lower = value.to_ascii_lowercase();
    if lower.contains("http://") || lower.contains("https://") {
        return "<redacted>".to_owned();
    }
    let mut out = String::with_capacity(value.len().min(MAX_NAME_CHARS));
    for ch in value.chars() {
        if out.chars().count() >= MAX_NAME_CHARS {
            out.push('…');
            break;
        }
        out.push(
            if ch.is_control() || matches!(ch, '|' | '=' | '\r' | '\n') {
                '_'
            } else {
                ch
            },
        );
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        "-".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn join_fields(fields: &[String]) -> String {
    fields.join(" | ")
}

fn fmt_limit(fields: &mut Vec<String>, limit: Option<u64>) {
    match limit {
        Some(bps) => {
            fields.push("limitMode=limited".into());
            fields.push(format!("limitKib={}", bps / 1024));
            fields.push(format!("limitBps={bps}"));
        }
        None => {
            fields.push("limitMode=unlimited".into());
            fields.push("limitKib=0".into());
            fields.push("limitBps=0".into());
        }
    }
}

fn fmt_connections(fields: &mut Vec<String>, configured: u64, effective: usize) {
    let label = match configured {
        0 => "auto".to_owned(),
        1 => "single".to_owned(),
        n => n.min(download::segments::MAX_CONNECTIONS).to_string(),
    };
    fields.push(format!("connections={label}"));
    fields.push(format!("effectiveConnections={effective}"));
}

/// Settings snapshot, read without holding the queue lock.
#[derive(Clone)]
pub(super) struct DiagSettings {
    pub configured_limit: Option<u64>,
    pub limiter_limit: Option<u64>,
    pub connections: u64,
    pub effective_connections: usize,
    pub buffer_kb: u64,
    pub storage: download::StorageKind,
}

impl Scheduler {
    /// Settings snapshot for diagnostics. Uses the attempt metadata recorded
    /// once when the attempt started (storage class, configured connections,
    /// source hint); this function performs no filesystem I/O.
    pub(super) fn diag_settings(&self, total: u64, id: &str) -> DiagSettings {
        let configured_limit = self
            .download_limit_provider
            .as_ref()
            .and_then(|provider| provider())
            .or_else(|| self.download_limiter.limit());
        let attempt = self.attempt_meta_for(id);
        let connections = attempt.map_or_else(
            || {
                self.download_connections_provider
                    .as_ref()
                    .map(|provider| provider())
                    .unwrap_or(0)
            },
            |meta| meta.configured,
        );
        let storage = attempt.map_or(download::StorageKind::Unknown, |meta| meta.storage);
        let hint = attempt.and_then(|meta| meta.auto_hint);
        // Report the actual planned width for this attempt: one sequential
        // lane for automatic HDD, two (cautious, still growable) for a slow
        // origin, unchanged widths for SSD/unknown and manual 1..=16.
        let effective_connections =
            download::segments::planned_connections(total, connections, hint, storage);
        let buffer_kb = self
            .download_buffer_cap_provider
            .as_ref()
            .and_then(|provider| provider())
            .map(|bytes| bytes / 1024)
            .filter(|kb| *kb > 0)
            .unwrap_or(FALLBACK_BUFFER_KB);
        DiagSettings {
            configured_limit,
            limiter_limit: self.download_limiter.limit(),
            connections,
            effective_connections,
            buffer_kb,
            storage,
        }
    }

    fn diag_ema_smoothed(&self) -> f64 {
        let ema = self
            .summary_ema
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if ema.primed && ema.total.is_finite() {
            ema.total.max(0.0)
        } else {
            0.0
        }
    }

    /// Brief queue lock: counts, top speed/remaining, the task row and lock wait.
    pub(super) fn diag_queue_snapshot(&self, id: &str) -> Option<DiagQueueSnapshot> {
        let started = Instant::now();
        let guard = self.lock();
        let lock_wait_us = started.elapsed().as_micros();
        let mut downloading = 0usize;
        let mut pending = 0usize;
        let mut paused = 0usize;
        let mut top_speed = 0.0_f64;
        let mut remaining = 0.0_f64;
        let mut unknown_size = false;
        for task in guard.tasks.values() {
            let status = task["status"].as_str().unwrap_or_default();
            match status {
                "downloading" => {
                    downloading += 1;
                    let speed = task["speedBytes"]
                        .as_f64()
                        .filter(|value| value.is_finite() && *value != 0.0)
                        .unwrap_or(0.0);
                    top_speed += speed;
                }
                "pending" | "getting_url" => pending += 1,
                "paused" => paused += 1,
                _ => {}
            }
            if matches!(status, "downloading" | "pending" | "getting_url") {
                let size = task["fileSize"]
                    .as_u64()
                    .filter(|n| *n > 0)
                    .map(|n| n as f64);
                if let Some(size) = size {
                    let done = task["downloadedBytes"]
                        .as_u64()
                        .map(|n| n as f64)
                        .unwrap_or_else(|| size * task["percent"].as_f64().unwrap_or(0.0) / 100.0);
                    remaining += (size - done).clamp(0.0, size);
                } else {
                    unknown_size = true;
                }
            }
        }
        let active = guard.active.len();
        let task = guard.tasks.get(id)?;
        let status = task["status"].as_str().unwrap_or_default().to_owned();
        let downloaded = task["downloadedBytes"].as_u64().unwrap_or(0);
        let total = task["fileSize"]
            .as_u64()
            .filter(|n| *n > 0)
            .or_else(|| task["totalBytes"].as_u64().filter(|n| *n > 0));
        let percent = task["percent"].as_u64().unwrap_or(0) as u8;
        let speed_bytes = task["speedBytes"].as_f64().unwrap_or(0.0);
        let speed_display = task["speed"].as_str().unwrap_or_default().to_owned();
        let eta_display = task["eta"].as_str().unwrap_or_default().to_owned();
        let error_code = task["errorCode"].as_str().unwrap_or_default().to_owned();
        drop(guard);
        Some(DiagQueueSnapshot {
            status,
            downloaded,
            total,
            percent,
            speed_bytes,
            speed_display,
            eta_display,
            error_code,
            lock_wait_us,
            active_slots: active,
            slots: self.max_concurrent(),
            downloading,
            pending,
            paused,
            top_speed,
            remaining,
            unknown_size,
        })
    }
}

pub(super) struct DiagQueueSnapshot {
    pub status: String,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub percent: u8,
    pub speed_bytes: f64,
    pub speed_display: String,
    pub eta_display: String,
    pub error_code: String,
    pub lock_wait_us: u128,
    pub active_slots: usize,
    pub slots: usize,
    pub downloading: usize,
    pub pending: usize,
    pub paused: usize,
    pub top_speed: f64,
    pub remaining: f64,
    pub unknown_size: bool,
}

/// Segment sidecar summary. Returns the formatted fields and the per-segment
/// written counters (for the 1 s active-segment delta), never the part identity.
fn diag_segment_counters(segments: &[download::segments::Segment]) -> (Vec<String>, Vec<u64>) {
    let mut fields = Vec::new();
    let completed = segments
        .iter()
        .filter(|segment| segment.written >= segment.length())
        .count();
    let written: Vec<u64> = segments.iter().map(|segment| segment.written).collect();
    let lengths: Vec<u64> = segments.iter().map(|segment| segment.length()).collect();
    let total_written: u64 = written.iter().sum();
    let total_bytes: u64 = lengths.iter().sum();
    fields.push("segMode=segmented".into());
    fields.push(format!("segments={}", segments.len()));
    fields.push(format!("segmentsCompleted={completed}"));
    fields.push(format!(
        "segmentsActive={}",
        segments.len().saturating_sub(completed)
    ));
    fields.push(format!("segWrittenBytes={total_written}"));
    fields.push(format!(
        "segRemainingBytes={}",
        total_bytes.saturating_sub(total_written)
    ));
    let progress: Vec<String> = written
        .iter()
        .zip(lengths.iter())
        .map(|(w, l)| format!("{w}/{l}"))
        .collect();
    fields.push(format!("segProgress={}", progress.join(",")));
    (fields, written)
}

fn diag_segments(part: &Path, downloaded: u64, total: Option<u64>) -> (Vec<String>, Vec<u64>) {
    let mut fields = Vec::new();
    match download::segments::load_meta(part) {
        download::segments::MetaLoad::Valid(meta) => diag_segment_counters(&meta.segments),
        download::segments::MetaLoad::Absent => {
            fields.push("segMode=single".into());
            fields.push("segments=1".into());
            let done = total.is_some_and(|total| downloaded >= total);
            fields.push(format!("segmentsCompleted={}", u64::from(done)));
            fields.push(format!("segmentsActive={}", u64::from(!done)));
            fields.push(format!("segWrittenBytes={downloaded}"));
            let remaining = total.map_or(0, |total| total.saturating_sub(downloaded));
            fields.push(format!("segRemainingBytes={remaining}"));
            fields.push(format!("segProgress={downloaded}/{}", total.unwrap_or(0)));
            (fields, vec![downloaded])
        }
        download::segments::MetaLoad::Invalid => {
            fields.push("segMode=invalid".into());
            fields.push("segments=0".into());
            fields.push("segmentsCompleted=0".into());
            fields.push("segmentsActive=0".into());
            fields.push("segWrittenBytes=0".into());
            fields.push("segRemainingBytes=0".into());
            fields.push("segProgress=-".into());
            (fields, Vec::new())
        }
    }
}

fn base_state_fields(
    out: &mut Vec<String>,
    id: &str,
    name: &str,
    status: &str,
    snapshot_opt: Option<&DiagQueueSnapshot>,
) {
    out.push(format!("taskId={}", diag_token(id)));
    out.push(format!("fileName={}", diag_token(name)));
    out.push(format!("status={}", diag_token(status)));
    if let Some(snapshot) = snapshot_opt {
        out.push(format!("taskStatus={}", diag_token(&snapshot.status)));
        out.push(format!("downloadedBytes={}", snapshot.downloaded));
        out.push(format!("totalBytes={}", snapshot.total.unwrap_or(0)));
        out.push(format!("percent={}", snapshot.percent.min(100)));
        let remaining = snapshot
            .total
            .map_or(0, |total| total.saturating_sub(snapshot.downloaded));
        out.push(format!("remainingBytes={remaining}"));
        out.push(format!(
            "taskSpeedBytes={:.0}",
            snapshot.speed_bytes.max(0.0)
        ));
        out.push(format!("taskSpeed={}", diag_token(&snapshot.speed_display)));
        out.push(format!("eta={}", diag_token(&snapshot.eta_display)));
    }
}

fn append_settings(out: &mut Vec<String>, settings: &DiagSettings) {
    fmt_limit(out, settings.configured_limit);
    if settings.limiter_limit != settings.configured_limit {
        let limiter = settings.limiter_limit;
        out.push(format!(
            "limiterLimitKib={}",
            limiter.map_or(0, |bps| bps / 1024)
        ));
    }
    fmt_connections(out, settings.connections, settings.effective_connections);
    out.push(format!("bufferKib={}", settings.buffer_kb));
    out.push(format!("storageKind={}", settings.storage.label()));
}

fn append_queue(out: &mut Vec<String>, snapshot: &DiagQueueSnapshot) {
    out.push(format!("activeTasks={}", snapshot.downloading));
    out.push(format!("activeSlots={}", snapshot.active_slots));
    out.push(format!("slots={}", snapshot.slots));
    out.push(format!("queueDownloading={}", snapshot.downloading));
    out.push(format!("queuePending={}", snapshot.pending));
    out.push(format!("queuePaused={}", snapshot.paused));
    out.push(format!("unknownSize={}", snapshot.unknown_size));
    out.push(format!("queueLockWaitUs={}", snapshot.lock_wait_us));
}

/// Public within the scheduler for callers that captured segment state before
/// publishing/removing the `.part` sidecar.
pub(super) fn diag_segment_fields(part: &Path, downloaded: u64, total: Option<u64>) -> Vec<String> {
    diag_segments(part, downloaded, total).0
}

impl Scheduler {
    /// Resolve the deterministic part path for a task without holding the lock.
    pub(super) fn diag_part_for(&self, id: &str) -> Option<PathBuf> {
        let guard = self.lock();
        let task = guard.tasks.get(id)?;
        let path = task["path"].as_str()?;
        let file_id = task["fileId"].as_str().unwrap_or_default();
        Some(part_path(Path::new(path), id, file_id))
    }
}

/// Existing start log details plus diagnostic fields (`event=start`).
pub(super) fn diag_start_details(
    scheduler: &Scheduler,
    task: &Value,
    id: &str,
    existing: &str,
) -> String {
    let total = task["fileSize"].as_u64().unwrap_or(0);
    let settings = scheduler.diag_settings(total, id);
    let mut fields = vec![format!("schema={DIAG_SCHEMA}"), "event=start".into()];
    base_state_fields(
        &mut fields,
        id,
        task["fileName"].as_str().unwrap_or_default(),
        task["status"].as_str().unwrap_or_default(),
        None,
    );
    fields.push(format!(
        "downloadedBytes={}",
        task["downloadedBytes"].as_u64().unwrap_or(0)
    ));
    fields.push(format!("totalBytes={total}"));
    fields.push(format!("percent={}", task["percent"].as_u64().unwrap_or(0)));
    fields.push(format!(
        "remainingBytes={}",
        total.saturating_sub(task["downloadedBytes"].as_u64().unwrap_or(0))
    ));
    append_settings(&mut fields, &settings);
    if let Some(snapshot) = scheduler.diag_queue_snapshot(id) {
        append_queue(&mut fields, &snapshot);
        fields.push(format!("topSpeedBytes={:.0}", snapshot.top_speed));
        fields.push(format!(
            "summarySmoothedBytes={:.0}",
            scheduler.diag_ema_smoothed()
        ));
        let eta = if snapshot.top_speed > 1.0 && snapshot.remaining > 0.0 {
            snapshot.remaining / snapshot.top_speed
        } else {
            0.0
        };
        fields.push(format!("etaSeconds={:.0}", eta));
    }
    if existing.is_empty() {
        join_fields(&fields)
    } else {
        format!("{existing} | [DL_DIAG] {}", join_fields(&fields))
    }
}

/// Rich details for the existing pause / resume event log.
pub(super) fn diag_event_details(
    scheduler: &Scheduler,
    event: &str,
    id: &str,
    name: &str,
    status: &str,
    part: &Path,
) -> String {
    let snapshot = scheduler.diag_queue_snapshot(id);
    let total = snapshot.as_ref().and_then(|s| s.total).unwrap_or(0);
    let settings = scheduler.diag_settings(total, id);
    let downloaded = snapshot.as_ref().map_or(0, |s| s.downloaded);
    let mut fields = vec![format!("schema={DIAG_SCHEMA}"), format!("event={event}")];
    base_state_fields(&mut fields, id, name, status, snapshot.as_ref());
    append_settings(&mut fields, &settings);
    let (seg_fields, _) = diag_segments(part, downloaded, snapshot.as_ref().and_then(|s| s.total));
    fields.extend(seg_fields);
    if let Some(snapshot) = &snapshot {
        append_queue(&mut fields, snapshot);
        fields.push(format!("topSpeedBytes={:.0}", snapshot.top_speed));
        fields.push(format!(
            "summarySmoothedBytes={:.0}",
            scheduler.diag_ema_smoothed()
        ));
    }
    join_fields(&fields)
}

/// Map the final task status to the diagnostic event name.
pub(super) fn diag_event_for_status(status: &str) -> &'static str {
    match status {
        "completed" => "complete",
        "failed" => "failed",
        "paused" => "paused",
        "pending" => "pause_unwound",
        "cancelled" => "cancelled",
        _ => "summary",
    }
}

/// Completion / failure / pause / cancel summary with average rate and elapsed.
pub(super) struct DiagSummary<'a> {
    pub event: &'a str,
    pub id: &'a str,
    pub name: &'a str,
    pub part: &'a Path,
    pub elapsed_ms: u64,
    pub start_bytes: u64,
    pub written_bytes: Option<u64>,
    pub segment_hint: Option<&'a [String]>,
}

pub(super) fn diag_summary_details(scheduler: &Scheduler, summary: DiagSummary<'_>) -> String {
    let DiagSummary {
        event,
        id,
        name,
        part,
        elapsed_ms,
        start_bytes,
        written_bytes,
        segment_hint,
    } = summary;
    let snapshot = scheduler.diag_queue_snapshot(id);
    let final_status = snapshot
        .as_ref()
        .map(|s| s.status.clone())
        .unwrap_or_else(|| event.to_owned());
    let final_bytes = snapshot.as_ref().map_or(0, |s| s.downloaded);
    let total = snapshot.as_ref().and_then(|s| s.total).unwrap_or(0);
    let settings = scheduler.diag_settings(total, id);
    let elapsed_ms = elapsed_ms.max(1);
    let delta = written_bytes.unwrap_or_else(|| final_bytes.saturating_sub(start_bytes));
    let avg_bps = delta as f64 * 1000.0 / elapsed_ms as f64;
    let mut fields = vec![format!("schema={DIAG_SCHEMA}"), format!("event={event}")];
    base_state_fields(&mut fields, id, name, &final_status, snapshot.as_ref());
    fields.push(format!(
        "finalStatus={}",
        diag_token(snapshot.as_ref().map_or("unknown", |s| s.status.as_str()))
    ));
    fields.push(format!("elapsedMs={elapsed_ms}"));
    fields.push(format!("startBytes={start_bytes}"));
    fields.push(format!("finalBytes={final_bytes}"));
    fields.push(format!("writtenBytes={delta}"));
    fields.push(format!("avgBytesPerSec={avg_bps:.0}"));
    if let Some(snapshot) = &snapshot
        && !snapshot.error_code.is_empty()
    {
        fields.push(format!("errorCode={}", diag_token(&snapshot.error_code)));
    }
    append_settings(&mut fields, &settings);
    match segment_hint {
        Some(segment_hint) => fields.extend(segment_hint.iter().cloned()),
        None => {
            let (seg_fields, _) =
                diag_segments(part, final_bytes, snapshot.as_ref().and_then(|s| s.total));
            fields.extend(seg_fields);
        }
    }
    if let Some(snapshot) = &snapshot {
        append_queue(&mut fields, snapshot);
    }
    join_fields(&fields)
}

/// Per-task sampler state, kept by the sampler task (no shared lock).
struct SamplerWindow {
    started: Instant,
    previous_at: Instant,
    previous_bytes: u64,
    /// Bytes written during this attempt, accumulated across progress resets
    /// (a 200 answer to a Range resume starts progress from zero again).
    written_bytes: u64,
    previous_segments: Vec<u64>,
    last_limit: Option<u64>,
}

impl SamplerWindow {
    fn new(initial_bytes: u64, initial_limit: Option<u64>) -> Self {
        Self::new_at(initial_bytes, initial_limit, Instant::now())
    }

    fn new_at(initial_bytes: u64, initial_limit: Option<u64>, now: Instant) -> Self {
        Self {
            started: now,
            previous_at: now,
            previous_bytes: initial_bytes,
            written_bytes: 0,
            previous_segments: Vec::new(),
            last_limit: initial_limit,
        }
    }

    /// Deterministic window arithmetic: (elapsed ms, interval ms, interval
    /// bytes, interval bytes/s, average bytes/s since start).
    fn interval(&mut self, bytes: u64, now: Instant) -> (u64, u64, u64, f64, f64) {
        let interval_ms = now
            .saturating_duration_since(self.previous_at)
            .as_millis()
            .max(1) as u64;
        let interval_bytes = if bytes >= self.previous_bytes {
            bytes - self.previous_bytes
        } else {
            bytes
        };
        self.written_bytes = self.written_bytes.saturating_add(interval_bytes);
        let interval_bps = interval_bytes as f64 * 1000.0 / interval_ms as f64;
        let elapsed_ms = now
            .saturating_duration_since(self.started)
            .as_millis()
            .max(1) as u64;
        let avg_bps = self.written_bytes as f64 * 1000.0 / elapsed_ms as f64;
        self.previous_at = now;
        self.previous_bytes = bytes;
        (
            elapsed_ms,
            interval_ms,
            interval_bytes,
            interval_bps,
            avg_bps,
        )
    }
}

/// The caller-owned sampler handle a running download must abort when it ends.
pub(super) struct DiagSampler {
    pub(super) segments: download::segments::SegmentObserver,
    handle: tokio::task::JoinHandle<()>,
}

impl DiagSampler {
    pub(super) fn abort(&self) {
        self.handle.abort();
    }
}

impl Scheduler {
    /// Spawn the once-per-second diagnostic sampler for one active download.
    /// Returns `None` when no logger is installed so tests/CLI pay nothing.
    pub(super) fn spawn_diag_sampler(
        &self,
        id: &str,
        name: &str,
        part: &Path,
        token: &CancellationToken,
        initial_bytes: u64,
        total: Option<u64>,
    ) -> Option<DiagSampler> {
        self.logs.as_ref()?;
        let scheduler = self.clone();
        let id = id.to_owned();
        let name = name.to_owned();
        let part = part.to_path_buf();
        let token = token.clone();
        let initial_limit = self.diag_settings(total.unwrap_or(0), &id).configured_limit;
        let segments = download::segments::SegmentObserver::default();
        let live = segments.clone();
        let handle = tokio::spawn(async move {
            let mut interval = tokio::time::interval(DIAG_SAMPLE_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            interval.tick().await;
            let mut window = SamplerWindow::new(initial_bytes, initial_limit);
            loop {
                tokio::select! { biased;
                    _ = token.cancelled() => break,
                    _ = interval.tick() => {}
                }
                // D91: the detailed sampler is opt-in and read live on every
                // tick. Disabled ticks do no queue/sidecar work and emit
                // nothing; re-enabling resumes at the next scheduled tick.
                if !scheduler.diagnostics_enabled() {
                    continue;
                }
                let Some(snapshot) = scheduler.diag_queue_snapshot(&id) else {
                    break;
                };
                // Idle / paused / terminal tasks stop emitting periodic lines.
                if snapshot.status != "downloading" {
                    break;
                }
                let now = Instant::now();
                let (elapsed_ms, interval_ms, interval_bytes, interval_bps, _avg) =
                    window.interval(snapshot.downloaded, now);
                let attempt_written = scheduler
                    .diag_written
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .get(&id)
                    .copied()
                    .unwrap_or(window.written_bytes);
                let avg_bps = attempt_written as f64 * 1000.0 / elapsed_ms as f64;
                let task_total = snapshot.total.or(total).unwrap_or(0);
                let settings = scheduler.diag_settings(task_total, &id);
                // The durable sidecar intentionally trails live progress. Don't
                // turn that lag into false one-second stalls in diagnostics.
                let current = live.snapshot();
                let (seg_fields, seg_written) = if current.is_empty() {
                    diag_segments(&part, snapshot.downloaded, snapshot.total.or(total))
                } else {
                    diag_segment_counters(&current)
                };
                let active_segments: usize = if window.previous_segments.is_empty() {
                    seg_written.iter().filter(|written| **written > 0).count()
                } else {
                    seg_written
                        .iter()
                        .zip(window.previous_segments.iter())
                        .filter(|(now, before)| now > before)
                        .count()
                };
                let smoothed = scheduler.diag_ema_smoothed();
                let fields_base = |event: &str| {
                    let mut fields =
                        vec![format!("schema={DIAG_SCHEMA}"), format!("event={event}")];
                    base_state_fields(&mut fields, &id, &name, &snapshot.status, Some(&snapshot));
                    fields
                };
                if window.last_limit != settings.configured_limit {
                    let mut fields = fields_base("limit_change");
                    fields.push(format!(
                        "oldLimitMode={}",
                        if window.last_limit.is_some() {
                            "limited"
                        } else {
                            "unlimited"
                        }
                    ));
                    fields.push(format!(
                        "oldLimitKib={}",
                        window.last_limit.map_or(0, |bps| bps / 1024)
                    ));
                    fields.push(format!(
                        "newLimitMode={}",
                        if settings.configured_limit.is_some() {
                            "limited"
                        } else {
                            "unlimited"
                        }
                    ));
                    fields.push(format!(
                        "newLimitKib={}",
                        settings.configured_limit.map_or(0, |bps| bps / 1024)
                    ));
                    append_settings(&mut fields, &settings);
                    fields.push(format!("elapsedMs={elapsed_ms}"));
                    scheduler.log(
                        "INFO",
                        "download",
                        &format!(
                            "📊 下载诊断: 限速变化 {} (ID: {})",
                            diag_token(&name),
                            diag_token(&id)
                        ),
                        &join_fields(&fields),
                    );
                    window.last_limit = settings.configured_limit;
                }
                let mut fields = fields_base("sample");
                fields.push(format!("elapsedMs={elapsed_ms}"));
                fields.push(format!("intervalMs={interval_ms}"));
                fields.push(format!("intervalBytes={interval_bytes}"));
                fields.push(format!("intervalBytesPerSec={interval_bps:.0}"));
                fields.push(format!("attemptWrittenBytes={attempt_written}"));
                fields.push(format!("avgBytesPerSec={avg_bps:.0}"));
                append_settings(&mut fields, &settings);
                fields.extend(seg_fields);
                fields.push(format!("activeSegments={active_segments}"));
                let ordered_peak = live.ordered_peak();
                if ordered_peak > 0 {
                    fields.push(format!(
                        "orderedReadersPeak={ordered_peak} orderedWriters=1"
                    ));
                }
                if let Some(auto) = live.dispatch_stats() {
                    fields.push(format!(
                        "autoTarget={} autoPeak={} autoPending={} autoProbes={} autoReductions={} autoGrouped={}",
                        auto.target, auto.peak, auto.pending, auto.probes, auto.reductions, auto.grouped
                    ));
                }
                append_queue(&mut fields, &snapshot);
                fields.push(format!("topSpeedBytes={:.0}", snapshot.top_speed));
                fields.push(format!("summaryDownloadBytes={:.0}", snapshot.top_speed));
                fields.push(format!("summarySmoothedBytes={smoothed:.0}"));
                let eta_seconds = if snapshot.top_speed > 1.0 && snapshot.remaining > 0.0 {
                    snapshot.remaining / snapshot.top_speed
                } else {
                    0.0
                };
                fields.push(format!("summaryRemainingBytes={:.0}", snapshot.remaining));
                fields.push(format!("etaSeconds={eta_seconds:.0}"));
                scheduler.log(
                    "INFO",
                    "download",
                    &format!(
                        "📊 下载诊断: {} (ID: {})",
                        diag_token(&name),
                        diag_token(&id)
                    ),
                    &join_fields(&fields),
                );
                window.previous_segments = seg_written;
            }
        });
        Some(DiagSampler { handle, segments })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(base: Instant) -> Instant {
        base + Duration::from_secs(1)
    }

    #[test]
    fn diag_window_computes_interval_and_average_deterministically() {
        let base = Instant::now();
        let mut window = SamplerWindow::new_at(1000, Some(50 * 1024 * 1024), base);
        let at = secs(base);
        let (elapsed, ms, bytes, bps, avg) = window.interval(3000, at);
        assert_eq!(elapsed, 1000);
        assert_eq!(ms, 1000);
        assert_eq!(bytes, 2000);
        assert!((bps - 2000.0).abs() < 0.001);
        assert!((avg - 2000.0).abs() < 0.001);
        let at2 = at + Duration::from_millis(500);
        let (elapsed2, ms2, bytes2, bps2, avg2) = window.interval(4500, at2);
        assert_eq!(elapsed2, 1500);
        assert_eq!(ms2, 500);
        assert_eq!(bytes2, 1500);
        assert!((bps2 - 3000.0).abs() < 0.001);
        assert!((avg2 - 2333.333).abs() < 1.0);
    }

    #[test]
    fn diag_token_redacts_urls_and_control_characters() {
        assert_eq!(diag_token("http://x/y?sig=SECRET"), "<redacted>");
        assert_eq!(diag_token("https://x"), "<redacted>");
        assert_eq!(diag_token("a\nb|c=d"), "a_b_c_d");
        assert_eq!(diag_token("   "), "-");
        let long = "x".repeat(400);
        assert!(diag_token(&long).chars().count() <= MAX_NAME_CHARS + 1);
    }

    #[test]
    fn diag_fields_have_no_secret_or_url() {
        let mut fields = vec![];
        fmt_limit(&mut fields, Some(5000 * 1024));
        fmt_connections(&mut fields, 0, 4);
        let joined = join_fields(&fields);
        assert!(joined.contains("limitKib=5000"));
        assert!(joined.contains("limitMode=limited"));
        assert!(joined.contains("connections=auto"));
        assert!(joined.contains("effectiveConnections=4"));
        assert!(!joined.contains("http"));
        assert!(!joined.contains("token"));
    }
}
