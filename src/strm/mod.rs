//! Pure local STRM helper logic extracted from legacy
//! `guangyapan/web_server.py` at sealed commit `a422a06`.
//!
//! Scope: file/folder name sanitising, local directory/relative path
//! mapping, extension/ignore classification, output directory and stream URL
//! construction, `.strm` write decisions, and lexical path-safety guards.
//! No network, cloud API, filesystem, permission, or threading code lives
//! here; callers keep ownership of I/O, retries, logging and cancellation.
//!
//! Legacy semantics are reproduced for valid inputs. Places where the legacy
//! behaviour is host-dependent, under-specified or unsafe are documented in
//! `README.md` and exposed through explicit `checked_*` helpers instead of
//! silently changing the legacy-compatible helpers.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Legacy `STRM_VIDEO_EXTS` (`web_server.py` @ a422a06 line 29).
pub const STRM_VIDEO_EXTS: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "wmv", "flv", "webm", "ts", "m2ts", "m4v", "rmvb", "rm", "iso",
    "mpg", "mpeg", "vob", "3gp", "f4v",
];
/// Legacy `STRM_SUB_EXTS` (`web_server.py` line 33).
pub const STRM_SUB_EXTS: &[&str] = &["srt", "ass", "ssa", "vtt", "sub", "idx", "sup", "smi"];
/// Legacy `STRM_META_EXTS` (`web_server.py` line 34).
pub const STRM_META_EXTS: &[&str] = &["nfo", "jpg", "jpeg", "png", "tbn"];
/// Legacy `IGNORED_PATTERNS` (`web_server.py` line 36).
pub const IGNORED_PATTERNS: &[&str] = &[
    "@eaDir",
    ".DS_Store",
    "Thumbs.db",
    "desktop.ini",
    ".git",
    ".svn",
    ".hg",
    "__MACOSX",
    ".upload_tmp_",
    ".stversions",
    ".debris",
];

/// Legacy auxiliary subtitle size cap: `30 * 1024 * 1024` bytes (inclusive).
pub const SUBTITLE_MAX_BYTES: i64 = 30 * 1024 * 1024;
/// Legacy auxiliary metadata size cap: `20 * 1024 * 1024` bytes (inclusive).
pub const METADATA_MAX_BYTES: i64 = 20 * 1024 * 1024;
/// Legacy `resType == 2` marks a cloud folder.
pub const FOLDER_RES_TYPE: i64 = 2;
/// Legacy cloud folder skipped during STRM scanning.
pub const SKIPPED_CLOUD_FOLDER: &str = "保险箱";
/// Default Web port embedded in the legacy STRM base URL.
pub const DEFAULT_PORT: u16 = 8998;
/// Default sub-directory created under the download directory.
pub const DEFAULT_STRM_DIR_NAME: &str = "STRM影视库";
/// Default cloud folder display path.
pub const DEFAULT_CLOUD_FOLDER_PATH: &str = "全部文件";
/// Legacy `detect_local_ip` final fallback (network detection is out of scope).
pub const DEFAULT_LOCAL_IP: &str = "127.0.0.1";
/// Legacy fallback name for sanitised files/folders.
pub const UNNAMED: &str = "unnamed";
/// Legacy fallback name for cloud-add wrapper folders.
pub const CLOUD_FOLDER_FALLBACK: &str = "云添加任务";

/// Errors from the guarded STRM path/URL helpers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StrmError {
    /// Output directory was empty after stripping (legacy `尚未配置 STRM 输出目录`).
    EmptyOutputDir,
    /// Output directory is not an absolute path under `/volN/...`.
    NotStorageVolume(String),
    /// A single path component sanitised to `.` or `..`.
    IllegalPathComponent(String),
    /// Joined path lexically escaped the configured output root.
    EscapesOutputRoot { root: String, candidate: String },
    /// No `fileId` could be extracted from the STRM request.
    MissingFileId,
}

impl fmt::Display for StrmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StrmError::EmptyOutputDir => write!(f, "尚未配置 STRM 输出目录"),
            StrmError::NotStorageVolume(dir) => {
                write!(f, "输出目录不在 NAS 存储卷内，已拒绝批量删除: {dir}")
            }
            StrmError::IllegalPathComponent(name) => {
                write!(f, "非法的路径片段: {name:?}")
            }
            StrmError::EscapesOutputRoot { root, candidate } => {
                write!(f, "路径越界: {candidate} 不在 {root} 内")
            }
            StrmError::MissingFileId => write!(f, "Missing fileId for STRM stream"),
        }
    }
}

impl std::error::Error for StrmError {}

// ---------------------------------------------------------------------------
// Python string primitives
// ---------------------------------------------------------------------------

/// Python `str.isspace()` differs from Rust `char::is_whitespace()` only for
/// the C0 separators U+001C..=U+001F, which Python also strips.
fn is_py_whitespace(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
}

/// Python `str.strip()` with no argument.
pub fn python_strip(value: &str) -> &str {
    value.trim_matches(is_py_whitespace)
}

/// Python `str.strip(chars)` for a predicate.
fn trim_matches_chars(value: &str, pred: impl Fn(char) -> bool) -> &str {
    value.trim_matches(pred)
}

/// Rust `char::is_numeric()` covers Unicode decimal, letter-number and other
/// numeric categories; Python `str.isdigit()` covers decimal digits plus
/// digit-valued superscripts, but not Roman numerals or fractions. This
/// approximation matches all ASCII and Arabic-Indic decimal digits; the
/// letter-number/fraction divergence is recorded in `README.md`.
fn is_python_digit(c: char) -> bool {
    c.is_numeric()
}

// ---------------------------------------------------------------------------
// Name sanitising (legacy module-level helpers)
// ---------------------------------------------------------------------------

/// Legacy `sanitize_fs_name(name)` (`web_server.py` line 72).
///
/// Empty input yields `"unnamed"`; `/`, `\`, `:` and NUL are replaced with
/// `_`; the result is Python-stripped; an empty result yields `"unnamed"`.
/// Note that legacy leaves `* ? " < > |`, control characters, reserved
/// Windows names and the exact components `.` / `..` untouched.
pub fn sanitize_fs_name(name: &str) -> String {
    if name.is_empty() {
        return UNNAMED.to_string();
    }
    let mut replaced = String::with_capacity(name.len());
    for c in name.chars() {
        match c {
            '/' | '\\' | ':' | '\0' => replaced.push('_'),
            _ => replaced.push(c),
        }
    }
    let cleaned = python_strip(&replaced);
    if cleaned.is_empty() {
        UNNAMED.to_string()
    } else {
        cleaned.to_string()
    }
}

/// Legacy `_sanitize_cloud_folder_name(name)` (`web_server.py` line 1667).
///
/// Collapses runs of `\ / : * ? " < > | CR LF TAB` into a single `_`, strips
/// only ASCII space and `.` from both ends, truncates to 120 Unicode code
/// points, and falls back to `"云添加任务"`. `None` is modelled as `""`.
pub fn sanitize_cloud_folder_name(name: &str) -> String {
    let mut replaced = String::with_capacity(name.len());
    let mut in_forbidden_run = false;
    for c in name.chars() {
        let forbidden = matches!(
            c,
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\r' | '\n' | '\t'
        );
        if forbidden {
            if !in_forbidden_run {
                replaced.push('_');
                in_forbidden_run = true;
            }
        } else {
            replaced.push(c);
            in_forbidden_run = false;
        }
    }
    let trimmed = trim_matches_chars(&replaced, |c| c == ' ' || c == '.');
    let truncated: String = trimmed.chars().take(120).collect();
    if truncated.is_empty() {
        CLOUD_FOLDER_FALLBACK.to_string()
    } else {
        truncated
    }
}

/// Legacy `is_ignored_entry(name)` (`web_server.py` line 41).
///
/// An empty string is ignored. Otherwise the name is Python-stripped and
/// compared against [`IGNORED_PATTERNS`]; names starting with `"._"` or
/// `".upload_tmp_"` are ignored. A whitespace-only name is *not* ignored
/// (legacy quirk). Legacy applies this only when walking a local NAS folder
/// for upload, not in the cloud STRM scanner.
pub fn is_ignored_entry(name: &str) -> bool {
    if name.is_empty() {
        return true;
    }
    let clean = python_strip(name);
    if IGNORED_PATTERNS.contains(&clean) {
        return true;
    }
    clean.starts_with("._") || clean.starts_with(".upload_tmp_")
}

/// Legacy `fname == "保险箱"` folder skip inside `scan_folder` (the caller has
/// already Python-stripped `fileName`).
pub fn is_skipped_cloud_folder(name: &str) -> bool {
    name == SKIPPED_CLOUD_FOLDER
}

/// Legacy `res_type == 2` folder test.
pub fn is_folder_res_type(res_type: i64) -> bool {
    res_type == FOLDER_RES_TYPE
}

// ---------------------------------------------------------------------------
// Extension helpers and media classification
// ---------------------------------------------------------------------------

/// POSIX `os.path.splitext(name)` semantics (legacy ran on the Linux NAS).
///
/// Returns `(stem, raw_ext)` where `raw_ext` includes the leading dot or is
/// empty. Leading dots are skipped when finding the extension, so `".hidden"`
/// and `"..mp4"` have no extension. Backslashes are treated as ordinary
/// characters because legacy sanitising already replaced them with `_`.
pub fn split_extension(name: &str) -> (&str, &str) {
    let sep_index = name.rfind('/').map(|i| i as isize).unwrap_or(-1);
    if let Some(dot_index) = name.rfind('.')
        && dot_index as isize > sep_index
    {
        let filename_start = (sep_index + 1) as usize;
        let prefix = &name[filename_start..dot_index];
        if prefix.chars().any(|c| c != '.') {
            return (&name[..dot_index], &name[dot_index..]);
        }
    }
    (name, "")
}

/// Legacy extension extraction in `scan_folder`:
/// `fname.rsplit(".", 1)[-1].lower() if "." in fname else ""`.
pub fn lower_extension(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((_, ext)) => ext.to_lowercase(),
        None => String::new(),
    }
}

/// What legacy STRM scanning does with a cloud file entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrmEntryKind {
    /// Video extension: generate/update a `.strm` file (no size cap).
    Video,
    /// Subtitle extension, `download_subtitles` enabled and `file_size <= 30 MiB`.
    Subtitle,
    /// Metadata extension, `download_metadata` enabled and `file_size <= 20 MiB`.
    Metadata,
    /// Everything else, including files rejected by size caps.
    Ignore,
}

/// Legacy `scan_folder` item dispatch.
///
/// `raw_file_name` is Python-stripped first, mirroring
/// `fname = (item.get("fileName") or "").strip()` in the legacy scanner.
/// `file_size` mirrors `int(item.get("fileSize") or 0)`; negative values pass
/// the inclusive caps just like legacy Python.
pub fn classify_strm_entry(
    raw_file_name: &str,
    file_size: i64,
    download_subtitles: bool,
    download_metadata: bool,
) -> StrmEntryKind {
    let fname = python_strip(raw_file_name);
    let ext = lower_extension(fname);
    if STRM_VIDEO_EXTS.contains(&ext.as_str()) {
        StrmEntryKind::Video
    } else if download_subtitles
        && STRM_SUB_EXTS.contains(&ext.as_str())
        && file_size <= SUBTITLE_MAX_BYTES
    {
        StrmEntryKind::Subtitle
    } else if download_metadata
        && STRM_META_EXTS.contains(&ext.as_str())
        && file_size <= METADATA_MAX_BYTES
    {
        StrmEntryKind::Metadata
    } else {
        StrmEntryKind::Ignore
    }
}

/// Legacy `fname.lower().endswith(".strm")` used by bulk clear and orphan
/// cleanup (Unicode lowercase, so `.STRM` also matches).
pub fn is_strm_file_name(name: &str) -> bool {
    name.to_lowercase().ends_with(".strm")
}

// ---------------------------------------------------------------------------
// Output directory and local path mapping
// ---------------------------------------------------------------------------

/// Legacy `.replace("\\", "/")` used by config initialisation.
pub fn slashify(path: &str) -> String {
    path.replace('\\', "/")
}

/// POSIX `posixpath.join(base, name)` followed by `.replace("\\", "/")`.
///
/// `name` is expected to be a relative component produced by sanitising;
/// an absolute `name` still overrides `base` like `os.path.join`.
pub fn join_local_path(base: &str, name: &str) -> String {
    let joined = if name.starts_with('/') || base.is_empty() {
        name.to_string()
    } else if base.ends_with('/') {
        format!("{base}{name}")
    } else {
        format!("{base}/{name}")
    };
    slashify(&joined)
}

/// Legacy `save_strm_config` normalisation:
/// `str(v).strip().rstrip("/\\").replace("\\", "/")`.
pub fn normalize_output_dir(raw: &str) -> String {
    python_strip(raw)
        .trim_end_matches(['/', '\\'])
        .replace('\\', "/")
}

/// Legacy `start_strm_sync_task` normalisation:
/// `(output_dir or config["output_dir"]).rstrip("/\\").replace("\\", "/")`
/// (no whitespace strip).
pub fn normalize_task_output_dir(raw: &str) -> String {
    raw.trim_end_matches(['/', '\\']).replace('\\', "/")
}

/// Legacy default output dir: `os.path.join(download_dir, "STRM影视库")`
/// with backslashes converted to `/`.
pub fn default_output_dir(download_dir: &str) -> String {
    join_local_path(download_dir, DEFAULT_STRM_DIR_NAME)
}

/// Legacy config-load resolution of `strm_config.output_dir`:
/// empty/absent falls back to [`default_output_dir`], then `\` becomes `/`.
pub fn resolve_config_output_dir(saved_output_dir: Option<&str>, download_dir: &str) -> String {
    match saved_output_dir {
        Some(value) if !value.is_empty() => slashify(value),
        _ => default_output_dir(download_dir),
    }
}

/// Legacy initial `rel_display`: `target_cloud_path or "全部文件"`.
pub fn initial_rel_display(cloud_folder_path: Option<&str>) -> String {
    match cloud_folder_path {
        Some(path) if !path.is_empty() => path.to_string(),
        _ => DEFAULT_CLOUD_FOLDER_PATH.to_string(),
    }
}

/// Legacy child `rel_display`: `f"{rel_display}/{fname}" if rel_display else fname`.
pub fn next_rel_display(rel_display: &str, folder_name: &str) -> String {
    if rel_display.is_empty() {
        folder_name.to_string()
    } else {
        format!("{rel_display}/{folder_name}")
    }
}

/// Legacy raw local child mapping:
/// `os.path.join(current_local_dir, sanitize_fs_name(fname)).replace("\\", "/")`.
pub fn next_local_dir(current_local_dir: &str, folder_name: &str) -> String {
    join_local_path(current_local_dir, &sanitize_fs_name(folder_name))
}

/// Legacy `keep_root_folder` start directory computation.
///
/// When enabled and `cloud_folder_path` is non-empty and not `"全部文件"`, the
/// last `/` segment is Python-stripped and sanitised into a child of
/// `base_out_dir`. A trailing `/` yields an empty last segment and therefore
/// keeps `base_out_dir` unchanged, matching legacy `split("/")[-1]`.
pub fn resolve_start_local_dir(
    base_out_dir: &str,
    keep_root_folder: bool,
    cloud_folder_path: &str,
) -> String {
    if keep_root_folder
        && !cloud_folder_path.is_empty()
        && cloud_folder_path != DEFAULT_CLOUD_FOLDER_PATH
    {
        let last = cloud_folder_path.rsplit('/').next().unwrap_or("");
        let root_folder_name = python_strip(last);
        if !root_folder_name.is_empty() && root_folder_name != DEFAULT_CLOUD_FOLDER_PATH {
            return join_local_path(base_out_dir, &sanitize_fs_name(root_folder_name));
        }
    }
    base_out_dir.to_string()
}

/// POSIX `posixpath.normpath` lexical normalisation.
pub fn lexical_normpath(path: &str) -> String {
    if path.is_empty() {
        return ".".to_string();
    }
    let initial_slashes = if path.starts_with("//") && !path.starts_with("///") {
        2
    } else if path.starts_with('/') {
        1
    } else {
        0
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if let Some(last) = parts.last()
                    && *last != ".."
                {
                    parts.pop();
                    continue;
                }
                if initial_slashes == 0 {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    let joined = parts.join("/");
    if initial_slashes == 0 {
        if joined.is_empty() {
            ".".to_string()
        } else {
            joined
        }
    } else if joined.is_empty() {
        "/".repeat(initial_slashes)
    } else {
        format!("{}{}", "/".repeat(initial_slashes), joined)
    }
}

/// Legacy `os.path.normcase(os.path.abspath(path))` comparison key.
///
/// The legacy NAS is Linux, so the default key is POSIX-normalised with
/// original case. For Windows hosts (where legacy `ntpath.normcase` lowercases
/// and normalises separators) pass `case_insensitive = true`; the returned
/// key uses `/` separators and is comparison-equivalent to the legacy key.
/// Relative paths are only normalised lexically; legacy prepends the process
/// cwd, which cannot be reproduced by a pure helper.
pub fn normalize_path_key(path: &str, case_insensitive: bool) -> String {
    if case_insensitive {
        lexical_normpath(&slashify(path)).to_lowercase()
    } else {
        lexical_normpath(path)
    }
}

/// POSIX `posixpath.abspath` for absolute inputs; relative inputs return
/// `None` because the pure helper does not know the process cwd.
fn absolute_posix_path(path: &str) -> Option<String> {
    if path.starts_with('/') {
        Some(lexical_normpath(path))
    } else {
        None
    }
}

/// Legacy `clear_generated_strm_files` storage-volume guard
/// (`web_server.py` lines 1249-1255).
///
/// Requires a non-empty output dir, then after `abspath(...).replace("\\","/")`
/// at least three non-empty path segments where segment 0 starts with `vol`
/// and its remainder is all digits (legacy `str.isdigit()`). Returns the
/// normalised absolute directory on success.
pub fn validate_strm_output_dir(output_dir: &str) -> Result<String, StrmError> {
    let out_dir = python_strip(output_dir);
    if out_dir.is_empty() {
        return Err(StrmError::EmptyOutputDir);
    }
    // Legacy runs `os.path.abspath(out_dir)` (POSIX on the NAS) and only then
    // replaces backslashes with `/`.
    let Some(absolute) = absolute_posix_path(out_dir) else {
        return Err(StrmError::NotStorageVolume(slashify(out_dir)));
    };
    let abs_dir = slashify(&absolute);
    let parts: Vec<&str> = abs_dir.split('/').filter(|p| !p.is_empty()).collect();
    let valid = parts.len() >= 3
        && parts[0].starts_with("vol")
        && !parts[0][3..].is_empty()
        && parts[0][3..].chars().all(is_python_digit);
    if valid {
        Ok(abs_dir)
    } else {
        Err(StrmError::NotStorageVolume(abs_dir))
    }
}

/// Lexical containment check: does `candidate` stay at or below `root`?
///
/// Both paths are POSIX-normalised. Symlinks are not resolved (legacy has no
/// symlink handling either).
pub fn is_within_root(root: &str, candidate: &str) -> bool {
    let normalized_root = lexical_normpath(root);
    let normalized_candidate = lexical_normpath(candidate);
    if normalized_candidate == normalized_root {
        return true;
    }
    if normalized_root == "/" {
        normalized_candidate.starts_with('/')
    } else {
        normalized_candidate.starts_with(&format!("{normalized_root}/"))
    }
}

/// Sanitise a single path component and reject `.` / `..`.
pub fn checked_local_component(name: &str) -> Result<String, StrmError> {
    let sanitized = sanitize_fs_name(name);
    if sanitized == "." || sanitized == ".." {
        return Err(StrmError::IllegalPathComponent(name.to_string()));
    }
    Ok(sanitized)
}

/// Guarded join of one cloud item name below an output root.
///
/// Applies the same legacy sanitising as [`next_local_dir`] but rejects
/// components that sanitise to `.` / `..` and verifies containment.
pub fn checked_local_join(root: &str, component: &str) -> Result<String, StrmError> {
    if root.is_empty() {
        return Err(StrmError::EmptyOutputDir);
    }
    let sanitized = checked_local_component(component)?;
    let candidate = join_local_path(root, &sanitized);
    if !is_within_root(root, &candidate) {
        return Err(StrmError::EscapesOutputRoot {
            root: lexical_normpath(root),
            candidate: lexical_normpath(&candidate),
        });
    }
    Ok(candidate)
}

/// Guarded child-directory mapping for a recursive scan step.
pub fn checked_child_dir(
    root: &str,
    current_local_dir: &str,
    folder_name: &str,
) -> Result<String, StrmError> {
    if root.is_empty() {
        return Err(StrmError::EmptyOutputDir);
    }
    if !is_within_root(root, current_local_dir) {
        return Err(StrmError::EscapesOutputRoot {
            root: lexical_normpath(root),
            candidate: lexical_normpath(current_local_dir),
        });
    }
    let sanitized = checked_local_component(folder_name)?;
    let candidate = join_local_path(current_local_dir, &sanitized);
    if !is_within_root(root, &candidate) {
        return Err(StrmError::EscapesOutputRoot {
            root: lexical_normpath(root),
            candidate: lexical_normpath(&candidate),
        });
    }
    Ok(candidate)
}

/// Guarded variant of [`resolve_start_local_dir`].
pub fn checked_start_local_dir(
    base_out_dir: &str,
    keep_root_folder: bool,
    cloud_folder_path: &str,
) -> Result<String, StrmError> {
    if base_out_dir.is_empty() {
        return Err(StrmError::EmptyOutputDir);
    }
    if keep_root_folder
        && !cloud_folder_path.is_empty()
        && cloud_folder_path != DEFAULT_CLOUD_FOLDER_PATH
    {
        let last = cloud_folder_path.rsplit('/').next().unwrap_or("");
        let root_folder_name = python_strip(last);
        if !root_folder_name.is_empty() && root_folder_name != DEFAULT_CLOUD_FOLDER_PATH {
            return checked_local_join(base_out_dir, root_folder_name);
        }
    }
    Ok(base_out_dir.to_string())
}

// ---------------------------------------------------------------------------
// Stream URL construction and parsing
// ---------------------------------------------------------------------------

/// Python `urllib.parse.quote(value, safe="")` over UTF-8 bytes.
///
/// Unreserved characters `A-Z a-z 0-9 _ . - ~` stay literal; everything else
/// is percent-encoded with uppercase hex digits.
pub fn percent_encode_url_component(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        let literal = matches!(
            byte,
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~'
        );
        if literal {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    out
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Python `urllib.parse.unquote(value)` (UTF-8, `errors="replace"`).
///
/// `+` is not converted to a space; malformed `%` escapes are kept literally.
pub fn percent_decode_url_component(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) =
                (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
        {
            decoded.push((high << 4) | low);
            index += 3;
            continue;
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// Legacy base URL normalisation: `.rstrip("/")` (only forward slashes).
pub fn normalize_base_url(base_url: &str) -> String {
    base_url.trim_end_matches('/').to_string()
}

/// Legacy default base URL: `http://<local_ip>:8998`.
///
/// `detect_local_ip` itself is network/environment I/O and stays outside this
/// module; an empty `local_ip` falls back to `127.0.0.1`.
pub fn default_base_url(local_ip: &str) -> String {
    let ip = if local_ip.is_empty() {
        DEFAULT_LOCAL_IP
    } else {
        local_ip
    };
    format!("http://{ip}:{DEFAULT_PORT}")
}

/// Legacy `base_url` resolution: configured non-empty value wins (backslashes
/// are kept, only trailing `/` stripped), otherwise the detected-IP default.
pub fn resolve_base_url(configured_base_url: Option<&str>, local_ip: &str) -> String {
    match configured_base_url {
        Some(value) if !value.is_empty() => normalize_base_url(value),
        _ => normalize_base_url(&default_base_url(local_ip)),
    }
}

/// D46 (G-02): default base URL with the host's real listen port instead of the
/// legacy hard-coded 8998 (the Rust FPK package listens on 8999).
pub fn default_base_url_for_port(local_ip: &str, port: u16) -> String {
    let ip = if local_ip.is_empty() {
        DEFAULT_LOCAL_IP
    } else {
        local_ip
    };
    let port = if port == 0 { DEFAULT_PORT } else { port };
    format!("http://{ip}:{port}")
}

/// D46 (G-02): configured value wins, otherwise `<detected_ip>:<runtime_port>`.
pub fn resolve_base_url_for_port(
    configured_base_url: Option<&str>,
    local_ip: &str,
    port: u16,
) -> String {
    match configured_base_url {
        Some(value) if !value.is_empty() => normalize_base_url(value),
        _ => normalize_base_url(&default_base_url_for_port(local_ip, port)),
    }
}

/// Legacy stream URL:
/// `f"{base_url}/strm/{quote(fid)}/{quote(fname)}{'?proxy=1' if use_proxy else ''}"`.
///
/// `file_name` is encoded raw (not sanitised); the legacy directory scanner
/// passes the stripped `fileName`, while single-file sync passes it untrimmed.
pub fn build_stream_url(base_url: &str, file_id: &str, file_name: &str, use_proxy: bool) -> String {
    let base = normalize_base_url(base_url);
    let enc_fid = percent_encode_url_component(file_id);
    let enc_name = percent_encode_url_component(file_name);
    let proxy_query = if use_proxy { "?proxy=1" } else { "" };
    format!("{base}/strm/{enc_fid}/{enc_name}{proxy_query}")
}

/// Legacy `_handle_strm_stream` `fileId` extraction.
///
/// For paths starting with `/strm/`, `split("/")[2]` is percent-decoded and
/// stripped; otherwise (or when empty) the already-decoded query `fileId` is
/// stripped. Empty result maps to [`StrmError::MissingFileId`].
pub fn file_id_from_strm_request(
    path: &str,
    query_file_id: Option<&str>,
) -> Result<String, StrmError> {
    let mut file_id = String::new();
    if path.starts_with("/strm/") {
        let parts: Vec<&str> = path.split('/').collect();
        if parts.len() > 2 {
            file_id = python_strip(&percent_decode_url_component(parts[2])).to_string();
        }
    }
    if file_id.is_empty() {
        let fallback = query_file_id.map(python_strip).unwrap_or("");
        file_id = fallback.to_string();
    }
    if file_id.is_empty() {
        Err(StrmError::MissingFileId)
    } else {
        Ok(file_id)
    }
}

/// Legacy proxy-mode selection:
/// `query_proxy in ("1", "true") or config_use_proxy`.
pub fn resolve_use_proxy(query_proxy: Option<&str>, config_use_proxy: bool) -> bool {
    config_use_proxy || matches!(query_proxy, Some("1") | Some("true"))
}

// ---------------------------------------------------------------------------
// `.strm` content, write decisions and collision planning
// ---------------------------------------------------------------------------

/// Content written to a `.strm` file (URL plus a single trailing newline).
pub fn strm_content(stream_url: &str) -> String {
    format!("{stream_url}\n")
}

/// Legacy write action for an existing/new `.strm` path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrmWriteAction {
    Created,
    Updated,
    Skipped,
}

/// Legacy write/skip decision in `write_strm_file`.
///
/// `existing` is `None` when the file does not exist. A present file whose
/// stripped content equals `stream_url` is skipped; otherwise it is updated
/// when `overwrite` is true, else skipped. A file that exists but cannot be
/// read should be represented as `Some("")` (legacy catches the read error
/// and treats the old content as empty).
pub fn decide_strm_write(
    existing: Option<&str>,
    stream_url: &str,
    overwrite: bool,
) -> StrmWriteAction {
    match existing {
        None => StrmWriteAction::Created,
        Some(old_content) => {
            if python_strip(old_content) == stream_url {
                StrmWriteAction::Skipped
            } else if overwrite {
                StrmWriteAction::Updated
            } else {
                StrmWriteAction::Skipped
            }
        }
    }
}

/// Planned `.strm` target returned by [`StrmPathPlanner::plan`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedStrm {
    /// Sanitised source file name (`sanitize_fs_name(file_name)`).
    pub safe_name: String,
    /// Final `.strm` file name after same-directory collision handling.
    pub strm_name: String,
    /// Forward-slash local path `local_dir/strm_name`.
    pub strm_path: String,
    /// Collision/ownership key (`normcase(abspath(strm_path))` equivalent).
    pub path_key: String,
    /// Stream URL written to the `.strm` file.
    pub stream_url: String,
}

/// Legacy `strm_path_owners` / `expected_strm_set` bookkeeping from
/// `start_strm_sync_task`.
///
/// Reproduces the legacy single-retry collision rule: when the base
/// `stem.strm` path is already owned by a different file id, the file is
/// retried as `stem_<ext>.strm` (`ext` = lowercased raw extension without
/// leading dots, or `alt`). The legacy map is only re-checked once, so a
/// third file with the same stem/extension overwrites the owner entry and
/// reuses the same `_ext` path; this is preserved.
#[derive(Debug, Clone, Default)]
pub struct StrmPathPlanner {
    owners: BTreeMap<String, String>,
    expected: BTreeSet<String>,
    case_insensitive_keys: bool,
}

impl StrmPathPlanner {
    /// New planner with POSIX/NAS case-sensitive path keys (legacy Linux).
    pub fn new() -> Self {
        Self::default()
    }

    /// New planner with explicit key case folding (set `true` for Windows
    /// hosts to mirror legacy `ntpath.normcase`).
    pub fn with_case_insensitive_keys(case_insensitive_keys: bool) -> Self {
        Self {
            owners: BTreeMap::new(),
            expected: BTreeSet::new(),
            case_insensitive_keys,
        }
    }

    /// Register one cloud file and return its planned `.strm` target.
    pub fn plan(
        &mut self,
        local_dir: &str,
        file_name: &str,
        file_id: &str,
        base_url: &str,
        use_proxy: bool,
    ) -> PlannedStrm {
        let safe_name = sanitize_fs_name(file_name);
        let (stem, raw_ext) = split_extension(&safe_name);
        let mut strm_name = format!("{stem}.strm");
        let mut strm_path = join_local_path(local_dir, &strm_name);
        let mut path_key = normalize_path_key(&strm_path, self.case_insensitive_keys);

        if let Some(owner) = self.owners.get(&path_key)
            && owner != file_id
        {
            let ext_tag = raw_ext.trim_start_matches('.').to_lowercase();
            let ext_tag = if ext_tag.is_empty() {
                "alt".to_string()
            } else {
                ext_tag
            };
            strm_name = format!("{stem}_{ext_tag}.strm");
            strm_path = join_local_path(local_dir, &strm_name);
            path_key = normalize_path_key(&strm_path, self.case_insensitive_keys);
        }

        self.owners.insert(path_key.clone(), file_id.to_string());
        self.expected.insert(path_key.clone());
        let stream_url = build_stream_url(base_url, file_id, file_name, use_proxy);

        PlannedStrm {
            safe_name,
            strm_name,
            strm_path,
            path_key,
            stream_url,
        }
    }

    /// Keys of every `.strm` path generated in this scan (legacy
    /// `expected_strm_set`).
    pub fn expected_keys(&self) -> &BTreeSet<String> {
        &self.expected
    }

    /// Owner map key -> file id (legacy `strm_path_owners`).
    pub fn owners(&self) -> &BTreeMap<String, String> {
        &self.owners
    }

    /// Is an orphan-cleanup candidate expected (legacy `norm_p not in expected`)?
    pub fn is_expected(&self, path: &str) -> bool {
        self.expected
            .contains(&normalize_path_key(path, self.case_insensitive_keys))
    }
}

#[cfg(test)]
mod tests;
