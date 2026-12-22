//! In-memory + optional on-disk structured log store matching the legacy
//! `AppLogger` contract in `a422a06:guangyapan/web_server.py`.
//!
//! D46 (G-12): timestamps are formatted in the host's local time zone
//! (`time.localtime(now)` in the legacy server) instead of UTC. The offset is
//! resolved through the platform's C runtime so no extra crate is required; if
//! it cannot be resolved the formatter falls back to UTC.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

pub const DEFAULT_MAX_IN_MEMORY: usize = 2000;
pub const DEFAULT_MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;
pub const LOG_FILE_NAME: &str = "app.log";

/// Legacy categories that are always present in the `categories` map.
const KNOWN_CATEGORIES: [&str; 4] = ["download", "cloud", "strm", "system"];

#[derive(Clone)]
pub struct LogStore {
    state: Arc<Mutex<LogState>>,
    max_file_bytes: u64,
}

struct LogState {
    seq: u64,
    max_in_memory: usize,
    log_file: Option<PathBuf>,
    items: Vec<Map<String, Value>>,
}

fn now_parts() -> (i64, f64) {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = duration.as_secs() as i64;
    (secs, duration.as_secs_f64())
}

/// Platform local UTC offset (seconds east of UTC) for `secs`.
///
/// - Unix: `localtime_r` after `tzset` (honours `TZ` and `/etc/localtime`).
/// - Windows: `GetTimeZoneInformation` bias (standard/daylight base offset).
/// - Any failure: 0 (UTC), never panics.
#[cfg(unix)]
fn local_offset_secs(secs: i64) -> i64 {
    // glibc/musl `struct tm` prefix: 9 `c_int` fields followed by the
    // platform-dependent tail. Only the first 9 fields are read/written by
    // localtime_r for the layout below; allocate generous padding.
    #[repr(C)]
    struct Tm {
        tm_sec: i32,
        tm_min: i32,
        tm_hour: i32,
        tm_mday: i32,
        tm_mon: i32,
        tm_year: i32,
        tm_wday: i32,
        tm_yday: i32,
        tm_isdst: i32,
        tm_gmtoff: i64,
        tm_zone: *const std::os::raw::c_char,
        _pad: [u8; 64],
    }
    unsafe extern "C" {
        fn tzset();
        fn localtime_r(timep: *const i64, result: *mut Tm) -> *mut Tm;
    }
    let mut tm = Tm {
        tm_sec: 0,
        tm_min: 0,
        tm_hour: 0,
        tm_mday: 0,
        tm_mon: 0,
        tm_year: 0,
        tm_wday: 0,
        tm_yday: 0,
        tm_isdst: 0,
        tm_gmtoff: 0,
        tm_zone: std::ptr::null(),
        _pad: [0; 64],
    };
    let time = secs;
    // SAFETY: `tm` is a zeroed, properly aligned buffer large enough for the
    // C runtime's `struct tm`; `time` outlives the call.
    let ok = unsafe {
        tzset();
        !localtime_r(&time, &mut tm).is_null()
    };
    if ok { tm.tm_gmtoff } else { 0 }
}

#[cfg(windows)]
fn local_offset_secs(_secs: i64) -> i64 {
    #[repr(C)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    #[repr(C)]
    struct TimeZoneInformation {
        bias: i32,
        standard_name: [u16; 32],
        standard_date: SystemTime,
        standard_bias: i32,
        daylight_name: [u16; 32],
        daylight_date: SystemTime,
        daylight_bias: i32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetTimeZoneInformation(tz: *mut TimeZoneInformation) -> u32;
    }
    let mut tz = TimeZoneInformation {
        bias: 0,
        standard_name: [0; 32],
        standard_date: SystemTime {
            year: 0,
            month: 0,
            day_of_week: 0,
            day: 0,
            hour: 0,
            minute: 0,
            second: 0,
            milliseconds: 0,
        },
        standard_bias: 0,
        daylight_name: [0; 32],
        daylight_date: SystemTime {
            year: 0,
            month: 0,
            day_of_week: 0,
            day: 0,
            hour: 0,
            minute: 0,
            second: 0,
            milliseconds: 0,
        },
        daylight_bias: 0,
    };
    // SAFETY: `tz` is a valid, zeroed TIME_ZONE_INFORMATION buffer.
    let kind = unsafe { GetTimeZoneInformation(&mut tz) };
    // TIME_ZONE_INFORMATION bias is in minutes west of UTC; 2 = daylight time.
    let minutes = if kind == 2 {
        tz.bias + tz.daylight_bias
    } else {
        tz.bias + tz.standard_bias
    };
    -(minutes as i64) * 60
}

#[cfg(not(any(unix, windows)))]
fn local_offset_secs(_secs: i64) -> i64 {
    0
}

/// Format Unix seconds as `YYYY-MM-DD HH:MM:SS` in local time using an
/// explicit offset (pure, used by tests and by `format_time`).
pub fn format_time_with_offset(secs: i64, offset_secs: i64) -> String {
    let local = secs.saturating_add(offset_secs);
    let days = local.div_euclid(86_400);
    let rem = local.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}")
}

/// `YYYY-MM-DD HH:MM:SS` in the host's local time zone from Unix seconds.
pub fn format_time(secs: i64) -> String {
    format_time_with_offset(secs, local_offset_secs(secs))
}

/// Compact `YYYYmmdd_HHMMSS` in local time used for the export attachment name.
pub fn format_compact_with_offset(secs: i64, offset_secs: i64) -> String {
    let local = secs.saturating_add(offset_secs);
    let days = local.div_euclid(86_400);
    let rem = local.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;
    format!("{year:04}{month:02}{day:02}_{hour:02}{minute:02}{second:02}")
}

pub fn format_compact(secs: i64) -> String {
    format_compact_with_offset(secs, local_offset_secs(secs))
}

/// Howard Hinnant's civil-from-days algorithm (days since 1970-01-01).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

impl Default for LogStore {
    fn default() -> Self {
        Self::new()
    }
}

impl LogStore {
    /// Memory-only store (`max_in_memory = 2000`, no file).
    pub fn new() -> Self {
        Self::with_limits(DEFAULT_MAX_IN_MEMORY, DEFAULT_MAX_FILE_BYTES, None)
    }

    /// Store that mirrors the legacy `AppLogger(log_dir=...)` setup.
    pub fn with_log_dir(dir: &Path) -> Self {
        Self::with_limits(DEFAULT_MAX_IN_MEMORY, DEFAULT_MAX_FILE_BYTES, Some(dir))
    }

    pub fn with_limits(max_in_memory: usize, max_file_bytes: u64, log_dir: Option<&Path>) -> Self {
        let log_file = log_dir.and_then(setup_log_file);
        Self {
            state: Arc::new(Mutex::new(LogState {
                seq: 0,
                max_in_memory: max_in_memory.max(1),
                log_file,
                items: Vec::new(),
            })),
            max_file_bytes,
        }
    }

    /// Re-point the on-disk mirror; mirrors legacy `setup_log_file`.
    pub fn setup_log_file(&self, dir: &Path) -> bool {
        let Some(file) = setup_log_file(dir) else {
            return false;
        };
        let mut state = self.lock();
        state.log_file = Some(file);
        true
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, LogState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn log(&self, level: &str, category: &str, message: &str, details: &str) {
        let level = {
            let trimmed = level.trim();
            if trimmed.is_empty() {
                "INFO".to_string()
            } else {
                trimmed.to_uppercase()
            }
        };
        let category = {
            let trimmed = category.trim();
            if trimmed.is_empty() {
                "system".to_string()
            } else {
                trimmed.to_lowercase()
            }
        };
        let message = message.trim().to_string();
        let details = details.trim().to_string();
        let (secs, ts) = now_parts();
        let time = format_time(secs);

        let mut state = self.lock();
        state.seq += 1;
        let id = state.seq;
        let mut item = Map::new();
        item.insert("id".into(), json!(id));
        item.insert("time".into(), json!(time));
        item.insert("ts".into(), json!(ts));
        item.insert("level".into(), json!(level));
        item.insert("category".into(), json!(category));
        item.insert("message".into(), json!(message));
        item.insert("details".into(), json!(details));
        state.items.push(item);
        if state.items.len() > state.max_in_memory {
            let overflow = state.items.len() - state.max_in_memory;
            state.items.drain(0..overflow);
        }
        let log_file = state.log_file.clone();
        drop(state);

        if let Some(path) = log_file {
            let line = append_line(&time, &level, &category, &message, &details);
            let _ = append_and_rotate(&path, &line, self.max_file_bytes);
        }
    }

    /// Mirrors `AppLogger.get_logs` filtering and response envelope.
    pub fn get_logs(
        &self,
        category: Option<&str>,
        level: Option<&str>,
        keyword: Option<&str>,
        limit: i64,
        since_id: i64,
    ) -> Value {
        let state = self.lock();
        let all_logs = state.items.clone();
        let max_id = state.seq;
        drop(state);

        let mut categories = Map::new();
        categories.insert("all".into(), json!(all_logs.len()));
        for name in KNOWN_CATEGORIES {
            let count = all_logs
                .iter()
                .filter(|item| item.get("category").and_then(Value::as_str) == Some(name))
                .count();
            categories.insert(name.into(), json!(count));
        }

        let mut filtered: Vec<Map<String, Value>> = all_logs;
        if since_id > 0 {
            filtered.retain(|item| item.get("id").and_then(Value::as_i64).unwrap_or(0) > since_id);
        }
        if let Some(category) = category
            && !category.is_empty()
            && !category.eq_ignore_ascii_case("all")
        {
            let wanted = category.to_lowercase();
            filtered.retain(|item| item.get("category").and_then(Value::as_str) == Some(&wanted));
        }
        if let Some(level) = level
            && !level.is_empty()
            && !level.eq_ignore_ascii_case("ALL")
        {
            let wanted = level.to_uppercase();
            filtered.retain(|item| item.get("level").and_then(Value::as_str) == Some(&wanted));
        }
        if let Some(keyword) = keyword {
            let kw = keyword.to_lowercase();
            let kw = kw.trim();
            if !kw.is_empty() {
                filtered.retain(|item| {
                    let message = item
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_lowercase();
                    let details = item
                        .get("details")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_lowercase();
                    message.contains(kw) || details.contains(kw)
                });
            }
        }
        let total = filtered.len();
        if limit > 0 {
            let lim = limit as usize;
            if filtered.len() > lim {
                filtered = filtered.split_off(filtered.len() - lim);
            }
        }

        json!({
            "logs": filtered,
            "total": total,
            "max_id": max_id,
            "categories": categories
        })
    }

    /// Mirrors `AppLogger.clear`: truncate file, clear memory, then record the
    /// clear event itself (so one `system` entry remains).
    pub fn clear(&self) {
        let (log_file, had_file) = {
            let mut state = self.lock();
            state.items.clear();
            (state.log_file.clone(), state.log_file.is_some())
        };
        if had_file
            && let Some(path) = log_file
            && path.exists()
            && let Err(_err) = fs::write(&path, b"")
        {
            // Legacy clears ignore I/O failures.
        }
        self.log("INFO", "system", "🧹 用户清空了系统运行日志", "");
    }

    /// Mirrors `AppLogger.export_text` (without trailing newline).
    pub fn export_text(&self) -> String {
        let items = {
            let state = self.lock();
            state.items.clone()
        };
        let (secs, _) = now_parts();
        let mut lines = vec![
            "# 光鸭网盘 fnOS 原生客户端系统运行日志".to_string(),
            format!("# 导出时间: {}", format_time(secs)),
            format!("# 记录条数: {}", items.len()),
            "-".repeat(60),
            String::new(),
        ];
        for item in &items {
            let time = item.get("time").and_then(Value::as_str).unwrap_or("");
            let level = item.get("level").and_then(Value::as_str).unwrap_or("");
            let category = item.get("category").and_then(Value::as_str).unwrap_or("");
            let message = item.get("message").and_then(Value::as_str).unwrap_or("");
            let mut line = format!("[{time}] [{level:<7}] [{category:<8}] {message}");
            let details = item.get("details").and_then(Value::as_str).unwrap_or("");
            if !details.is_empty() {
                line.push_str(&format!("\n    详情: {details}"));
            }
            lines.push(line);
        }
        lines.join("\n")
    }
}

fn setup_log_file(dir: &Path) -> Option<PathBuf> {
    if dir.as_os_str().is_empty() || fs::create_dir_all(dir).is_err() {
        return None;
    }
    Some(dir.join(LOG_FILE_NAME))
}

fn append_line(time: &str, level: &str, category: &str, message: &str, details: &str) -> String {
    let mut line = format!("[{time}] [{level:<7}] [{category:<8}] {message}\n");
    if !details.is_empty() {
        line.push_str(&format!("    详情: {details}\n"));
    }
    line
}

fn append_and_rotate(path: &Path, line: &str, max_bytes: u64) -> std::io::Result<()> {
    {
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        file.write_all(line.as_bytes())?;
    }
    let size = fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
    if size > max_bytes {
        let mut backup = path.as_os_str().to_os_string();
        backup.push(".1");
        let _ = fs::rename(path, PathBuf::from(backup));
    }
    Ok(())
}
