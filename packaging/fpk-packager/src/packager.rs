//! FPK packaging core.
//!
//! Two payload profiles share the same outer package contract captured from
//! the legacy `build_fpk.py`:
//!
//! * `legacy-python` — mirrors the legacy Python payload byte-for-byte in
//!   entries/content/permissions/manifest; used for parity verification.
//! * `rust` — packages the compiled Rust server artifact plus fnOS lifecycle
//!   scripts; uses the independent Rust test-package metadata under
//!   `packaging/rust/` (its own appname/version/service_port/ui config) so a
//!   Rust test package can coexist with the legacy Python package while keeping
//!   the shared cmd/config layout, LF normalisation, tar ownership and
//!   permission conventions.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::gzip::gzip_stored;
use crate::json::sanitize_config_example;
use crate::tar::{tar_ustar, TarEntry};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Profile {
    LegacyPython,
    Rust,
}

impl Profile {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "legacy-python" => Ok(Self::LegacyPython),
            "rust" => Ok(Self::Rust),
            other => Err(format!(
                "unknown profile '{other}' (expected: legacy-python, rust)"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::LegacyPython => "legacy-python",
            Self::Rust => "rust",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Arch {
    X86_64,
    Arm,
}

impl Arch {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "x86_64" => Ok(Self::X86_64),
            "arm" => Ok(Self::Arm),
            other => Err(format!("unknown arch '{other}' (expected: x86_64, arm)")),
        }
    }

    pub fn tag(self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64",
            Self::Arm => "arm",
        }
    }

    pub fn platform(self) -> &'static str {
        match self {
            Self::X86_64 => "x86",
            Self::Arm => "arm",
        }
    }

    pub fn arch_value(self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64",
            Self::Arm => "arm64 aarch64 arm",
        }
    }

    pub fn upper_tag(self) -> &'static str {
        match self {
            Self::X86_64 => "X86_64",
            Self::Arm => "ARM",
        }
    }
}

pub struct BuildRequest {
    pub repo: PathBuf,
    pub arch: Arch,
    pub profile: Profile,
    pub out_dir: PathBuf,
    pub app_tgz_out: Option<PathBuf>,
    pub work_dir: Option<PathBuf>,
    pub binary: Option<PathBuf>,
    pub scripts_dir: Option<PathBuf>,
    pub config_dir: Option<PathBuf>,
}

pub struct BuildResult {
    pub fpk_path: PathBuf,
    pub version: String,
    pub app_tgz_bytes: Vec<u8>,
    pub payload_entries: usize,
    pub outer_entries: usize,
}

struct PayloadEntry {
    mode: u32,
    data: Vec<u8>,
}

type PayloadMap = BTreeMap<String, PayloadEntry>;

pub fn build(req: &BuildRequest) -> Result<BuildResult, String> {
    let (manifest_bytes, version) = build_manifest(&req.repo, req.profile, req.arch)?;
    let icon = official_icon(&req.repo)?;
    let payload = match req.profile {
        Profile::LegacyPython => legacy_payload(&req.repo)?,
        Profile::Rust => {
            let binary = req.binary.as_ref().ok_or_else(|| {
                "profile rust requires --binary <path-to-guangyapan-rs>".to_string()
            })?;
            rust_payload(&req.repo, binary)?
        }
    };
    let app_tgz = payload_to_tgz(&payload)?;

    let cmd_dir = match req.profile {
        Profile::LegacyPython => req.repo.join("cmd"),
        Profile::Rust => req
            .scripts_dir
            .clone()
            .unwrap_or_else(|| req.repo.join("packaging").join("rust").join("cmd")),
    };
    let cmd_files = lf_normalized_dir_files(&cmd_dir, "cmd")?;
    if cmd_files.is_empty() {
        return Err(format!(
            "cmd directory contains no files: {}",
            cmd_dir.display()
        ));
    }
    let config_dir = req
        .config_dir
        .clone()
        .unwrap_or_else(|| req.repo.join("config"));
    let config_files = lf_normalized_dir_files(&config_dir, "config")?;

    let (outer_gz, outer_entries) =
        build_outer_archive(&manifest_bytes, &app_tgz, &icon, &cmd_files, &config_files)?;

    fs::create_dir_all(&req.out_dir).map_err(|err| {
        format!(
            "cannot create output directory {}: {err}",
            req.out_dir.display()
        )
    })?;
    let fpk_path = req
        .out_dir
        .join(format!("guangyapan-{version}-{}.fpk", req.arch.tag()));
    fs::write(&fpk_path, &outer_gz)
        .map_err(|err| format!("cannot write {}: {err}", fpk_path.display()))?;

    if let Some(app_tgz_out) = &req.app_tgz_out {
        if let Some(parent) = app_tgz_out.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
            }
        }
        fs::write(app_tgz_out, &app_tgz)
            .map_err(|err| format!("cannot write {}: {err}", app_tgz_out.display()))?;
    }
    if let Some(work_dir) = &req.work_dir {
        fs::create_dir_all(work_dir)
            .map_err(|err| format!("cannot create {}: {err}", work_dir.display()))?;
        fs::write(work_dir.join("app.tgz"), &app_tgz)
            .map_err(|err| format!("cannot write app.tgz in {}: {err}", work_dir.display()))?;
        fs::write(work_dir.join("manifest"), &manifest_bytes)
            .map_err(|err| format!("cannot write manifest in {}: {err}", work_dir.display()))?;
    }

    Ok(BuildResult {
        fpk_path,
        version,
        app_tgz_bytes: app_tgz,
        payload_entries: payload.len(),
        outer_entries,
    })
}

fn read_bytes(path: &Path) -> Result<Vec<u8>, String> {
    fs::read(path).map_err(|err| format!("cannot read {}: {err}", path.display()))
}

fn read_utf8(path: &Path) -> Result<String, String> {
    let bytes = read_bytes(path)?;
    String::from_utf8(bytes).map_err(|_| format!("{} is not valid UTF-8", path.display()))
}

pub fn normalize_lf(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let text =
        std::str::from_utf8(bytes).map_err(|_| "text file is not valid UTF-8".to_string())?;
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(ch);
        }
    }
    Ok(out.into_bytes())
}

fn read_text_lf(path: &Path) -> Result<Vec<u8>, String> {
    let raw = read_bytes(path)?;
    normalize_lf(&raw).map_err(|err| format!("{}: {err}", path.display()))
}

fn official_icon(repo: &Path) -> Result<Vec<u8>, String> {
    let primary = repo.join("icon.png");
    if primary.is_file() {
        return read_bytes(&primary);
    }
    let fallback = repo.join("guangyapan_real_icon_256.png");
    if fallback.is_file() {
        return read_bytes(&fallback);
    }
    Err(format!(
        "missing official icon: expected icon.png or guangyapan_real_icon_256.png under {}",
        repo.display()
    ))
}

fn payload_mode(path: &str) -> u32 {
    let base = path.rsplit('/').next().unwrap_or(path);
    if base.ends_with(".py") || base.ends_with(".sh") || base == "guangyapan-rs" {
        0o755
    } else {
        0o644
    }
}

fn add_payload(map: &mut PayloadMap, path: &str, mode: u32, data: Vec<u8>) -> Result<(), String> {
    if path == "config.json" || path.ends_with("/config.json") {
        return Err(format!(
            "refusing to bundle runtime secret config in payload: {path}"
        ));
    }
    if map.contains_key(path) {
        return Err(format!("duplicate payload entry: {path}"));
    }
    map.insert(path.to_string(), PayloadEntry { mode, data });
    Ok(())
}

fn sized_icon_bytes(
    repo: &Path,
    size: u32,
    icon: &[u8],
    prefer_repo_sized_icons: bool,
) -> Result<Vec<u8>, String> {
    // D28: the Rust test package must carry the same multi-resolution
    // `ui/images` icons as the installed Python package (16/32/48/64/128/256/
    // 512). The sealed `a422a06` `build_fpk.py` only looked for root
    // `icon-{size}.png` files (which never existed) and flattened every size to
    // the 256px `icon.png`; the canonical per-size PNGs live under
    // `guangyapan/icon-{size}.png` and `ui/images/`. Keep the legacy-python
    // profile byte-identical to that sealed builder (fallback/root only) and
    // opt the Rust profile into the canonical repo icons.
    let mut candidates = vec![repo.join(format!("icon-{size}.png"))];
    if prefer_repo_sized_icons {
        candidates.push(repo.join("guangyapan").join(format!("icon-{size}.png")));
        candidates.push(
            repo.join("ui")
                .join("images")
                .join(format!("icon_{size}.png")),
        );
        candidates.push(repo.join("ui").join("images").join(format!("{size}.png")));
    }
    for candidate in candidates {
        if candidate.is_file() {
            return read_bytes(&candidate);
        }
    }
    Ok(icon.to_vec())
}

fn add_ui_config_and_images(
    map: &mut PayloadMap,
    repo: &Path,
    ui_config_source: &Path,
    icon: &[u8],
    prefer_repo_sized_icons: bool,
) -> Result<(), String> {
    for size in [16u32, 32, 48, 64, 128, 256, 512] {
        let bytes = sized_icon_bytes(repo, size, icon, prefer_repo_sized_icons)?;
        for name in [
            format!("{size}.png"),
            format!("icon_{size}.png"),
            format!("icon-{size}.png"),
        ] {
            add_payload(map, &format!("ui/images/{name}"), 0o644, bytes.clone())?;
        }
    }
    for special in [
        "icon_{0}.png",
        "{0}.png",
        "icon-{0}.png",
        "0.png",
        "icon_0.png",
        "icon.png",
    ] {
        add_payload(map, &format!("ui/images/{special}"), 0o644, icon.to_vec())?;
    }
    if !ui_config_source.is_file() {
        return Err(format!("missing ui/config: {}", ui_config_source.display()));
    }
    add_payload(map, "ui/config", 0o644, read_text_lf(ui_config_source)?)?;
    Ok(())
}

fn legacy_payload(repo: &Path) -> Result<PayloadMap, String> {
    let mut map = PayloadMap::new();
    let guangyapan = repo.join("guangyapan");
    for name in [
        "client.py",
        "downloader.py",
        "hash_utils.py",
        "web_server.py",
        "ratelimit.py",
        "integration.py",
        "__init__.py",
    ] {
        let path = guangyapan.join(name);
        if !path.is_file() {
            return Err(format!("missing legacy payload source: {}", path.display()));
        }
        add_payload(
            &mut map,
            &format!("guangyapan/{name}"),
            payload_mode(name),
            read_text_lf(&path)?,
        )?;
    }

    let icon = official_icon(repo)?;
    add_payload(&mut map, "icon.png", payload_mode("icon.png"), icon.clone())?;
    add_payload(
        &mut map,
        "guangyapan/icon.png",
        payload_mode("guangyapan/icon.png"),
        icon.clone(),
    )?;

    let favicon = repo.join("favicon.ico");
    if favicon.is_file() {
        add_payload(
            &mut map,
            "favicon.ico",
            payload_mode("favicon.ico"),
            read_bytes(&favicon)?,
        )?;
    }

    let qrcode = repo.join("qrcode.min.js");
    if qrcode.is_file() {
        let bytes = read_bytes(&qrcode)?;
        add_payload(
            &mut map,
            "qrcode.min.js",
            payload_mode("qrcode.min.js"),
            bytes.clone(),
        )?;
        add_payload(
            &mut map,
            "guangyapan/qrcode.min.js",
            payload_mode("guangyapan/qrcode.min.js"),
            bytes,
        )?;
    }

    for asset in ["empty.png", "brand_guangya_txt.svg", "brand_logo_text.png"] {
        let src = guangyapan.join(asset);
        if src.is_file() {
            let bytes = read_bytes(&src)?;
            add_payload(&mut map, asset, payload_mode(asset), bytes.clone())?;
            add_payload(
                &mut map,
                &format!("guangyapan/{asset}"),
                payload_mode(&format!("guangyapan/{asset}")),
                bytes,
            )?;
        }
    }

    for root_py in ["cli.py", "main.py"] {
        let path = repo.join(root_py);
        if path.is_file() {
            add_payload(
                &mut map,
                root_py,
                payload_mode(root_py),
                read_text_lf(&path)?,
            )?;
        }
    }

    let config_example = repo.join("config.example.json");
    if config_example.is_file() {
        let text = read_utf8(&config_example)?;
        let sanitized =
            sanitize_config_example(&text).map_err(|err| format!("config.example.json: {err}"))?;
        add_payload(
            &mut map,
            "config.example.json",
            0o644,
            sanitized.into_bytes(),
        )?;
    }

    let ui_config = repo.join("ui").join("config");
    add_ui_config_and_images(&mut map, repo, &ui_config, &icon, false)?;
    Ok(map)
}

fn rust_payload(repo: &Path, binary: &Path) -> Result<PayloadMap, String> {
    if !binary.is_file() {
        return Err(format!(
            "missing Rust build artifact (--binary): {}",
            binary.display()
        ));
    }
    let mut map = PayloadMap::new();
    add_payload(&mut map, "guangyapan-rs", 0o755, read_bytes(binary)?)?;

    let icon = official_icon(repo)?;
    add_payload(&mut map, "icon.png", 0o644, icon.clone())?;
    let favicon = repo.join("favicon.ico");
    if favicon.is_file() {
        add_payload(&mut map, "favicon.ico", 0o644, read_bytes(&favicon)?)?;
    }

    let config_example = repo.join("config.example.json");
    if config_example.is_file() {
        let text = read_utf8(&config_example)?;
        let sanitized =
            sanitize_config_example(&text).map_err(|err| format!("config.example.json: {err}"))?;
        add_payload(
            &mut map,
            "config.example.json",
            0o644,
            sanitized.into_bytes(),
        )?;
    }

    let ui_config = repo
        .join("packaging")
        .join("rust")
        .join("ui")
        .join("config");
    add_ui_config_and_images(&mut map, repo, &ui_config, &icon, true)?;
    Ok(map)
}

fn payload_to_tgz(payload: &PayloadMap) -> Result<Vec<u8>, String> {
    let entries: Vec<TarEntry> = payload
        .iter()
        .map(|(path, entry)| TarEntry::file(path.clone(), entry.mode, entry.data.clone()))
        .collect();
    let tar = tar_ustar(&entries)?;
    Ok(gzip_stored(&tar))
}

fn lf_normalized_dir_files(dir: &Path, label: &str) -> Result<Vec<(String, Vec<u8>)>, String> {
    if !dir.is_dir() {
        return Err(format!("missing {label} directory: {}", dir.display()));
    }
    let mut files = Vec::new();
    let read_dir =
        fs::read_dir(dir).map_err(|err| format!("cannot list {}: {err}", dir.display()))?;
    for entry in read_dir {
        let entry = entry.map_err(|err| format!("cannot list {}: {err}", dir.display()))?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| format!("non-UTF-8 file name under {}", dir.display()))?;
        files.push((name, read_text_lf(&path)?));
    }
    files.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(files)
}

fn build_outer_archive(
    manifest: &[u8],
    app_tgz: &[u8],
    icon: &[u8],
    cmd_files: &[(String, Vec<u8>)],
    config_files: &[(String, Vec<u8>)],
) -> Result<(Vec<u8>, usize), String> {
    let mut entries = vec![
        TarEntry::dir("cmd", 0o755),
        TarEntry::dir("config", 0o755),
        TarEntry::file("app.tgz", 0o644, app_tgz.to_vec()),
        TarEntry::file("manifest", 0o644, manifest.to_vec()),
    ];
    for (name, data) in cmd_files {
        entries.push(TarEntry::file(format!("cmd/{name}"), 0o755, data.clone()));
    }
    for (name, data) in config_files {
        entries.push(TarEntry::file(
            format!("config/{name}"),
            0o644,
            data.clone(),
        ));
    }
    for icon_name in ["ICON.PNG", "ICON_256.PNG", "icon.png"] {
        entries.push(TarEntry::file(icon_name, 0o644, icon.to_vec()));
    }
    let count = entries.len();
    let tar = tar_ustar(&entries)?;
    Ok((gzip_stored(&tar), count))
}

fn parse_repo_manifest(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if let Some((key, raw_value)) = line.split_once('=') {
            let key = key.trim();
            let mut value = raw_value.trim();
            if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
                value = &value[1..value.len() - 1];
            }
            map.insert(key.to_string(), value.to_string());
        }
    }
    map
}

fn manifest_path(repo: &Path, profile: Profile) -> PathBuf {
    match profile {
        Profile::LegacyPython => repo.join("manifest"),
        Profile::Rust => repo.join("packaging").join("rust").join("manifest"),
    }
}

fn build_manifest(repo: &Path, profile: Profile, arch: Arch) -> Result<(Vec<u8>, String), String> {
    let manifest_path = manifest_path(repo, profile);
    if !manifest_path.is_file() {
        return Err(format!(
            "missing {:?} profile manifest: {}",
            profile,
            manifest_path.display()
        ));
    }
    let text = read_utf8(&manifest_path)?;
    let map = parse_repo_manifest(&text);
    let required = |key: &str| -> Result<String, String> {
        map.get(key)
            .cloned()
            .ok_or_else(|| format!("manifest missing required field: {key}"))
    };
    let version = required("version")?;
    if version.is_empty() {
        return Err("manifest version is empty".to_string());
    }
    let changelog_text = map
        .get("changelog")
        .cloned()
        .unwrap_or_else(|| format!("{version}: 稳定性、并发安全与 Web 访问密码增强版本。"));
    let changelog = format!("[{} 架构] {}", arch.upper_tag(), changelog_text);

    let fields: Vec<(&str, String)> = vec![
        ("appname", required("appname")?),
        ("version", version.clone()),
        ("desc", required("desc")?),
        ("arch", arch.arch_value().to_string()),
        ("platform", arch.platform().to_string()),
        ("maintainer", required("maintainer")?),
        ("maintainer_url", required("maintainer_url")?),
        ("distributor", required("distributor")?),
        ("distributor_url", required("distributor_url")?),
        ("display_name", required("display_name")?),
        ("desktop_uidir", required("desktop_uidir")?),
        ("desktop_applaunchname", required("desktop_applaunchname")?),
        ("service_port", required("service_port")?),
        ("source", required("source")?),
        ("reloadui", required("reloadui")?),
        ("install_type", required("install_type")?),
        ("checkport", required("checkport")?),
        ("micro_app", required("micro_app")?),
        (
            "disable_authorization_path",
            required("disable_authorization_path")?,
        ),
        ("changelog", changelog),
    ];

    let mut out = String::new();
    for (key, value) in fields {
        out.push_str(key);
        out.push_str("=\"");
        out.push_str(&value);
        out.push_str("\"\n");
    }
    Ok((out.into_bytes(), version))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalises_crlf_and_cr_to_lf() {
        assert_eq!(normalize_lf(b"a\r\nb\rc\n").unwrap(), b"a\nb\nc\n".to_vec());
        assert!(normalize_lf(&[0xff, 0xfe]).is_err());
    }

    #[test]
    fn payload_modes_follow_legacy_rule() {
        assert_eq!(payload_mode("guangyapan/client.py"), 0o755);
        assert_eq!(payload_mode("cli.py"), 0o755);
        assert_eq!(payload_mode("main.py"), 0o755);
        assert_eq!(payload_mode("guangyapan-rs"), 0o755);
        assert_eq!(payload_mode("install.sh"), 0o755);
        assert_eq!(payload_mode("ui/config"), 0o644);
        assert_eq!(payload_mode("ui/images/icon.png"), 0o644);
    }

    #[test]
    fn profile_manifest_paths_are_independent() {
        let root = Path::new("/repo");
        assert_eq!(
            manifest_path(root, Profile::LegacyPython),
            root.join("manifest")
        );
        assert_eq!(
            manifest_path(root, Profile::Rust),
            root.join("packaging").join("rust").join("manifest")
        );
    }

    #[test]
    fn rust_profile_uses_canonical_multi_resolution_ui_icons() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock after epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "gyp_fpk_packager_sized_{}_{}",
            std::process::id(),
            stamp
        ));
        fs::create_dir_all(root.join("guangyapan")).expect("create fixture guangyapan dir");
        fs::create_dir_all(root.join("ui").join("images")).expect("create fixture ui images dir");
        fs::create_dir_all(root.join("packaging").join("rust").join("ui"))
            .expect("create fixture rust ui dir");
        fs::write(root.join("icon.png"), b"official").expect("write official icon");
        fs::write(root.join("guangyapan").join("icon-16.png"), b"size16").expect("write 16px icon");
        fs::write(root.join("guangyapan").join("icon-32.png"), b"size32").expect("write 32px icon");
        fs::write(
            root.join("ui").join("images").join("icon_48.png"),
            b"size48",
        )
        .expect("write 48px icon");
        fs::write(root.join("ui").join("images").join("64.png"), b"size64")
            .expect("write 64px icon");
        let ui_config = root
            .join("packaging")
            .join("rust")
            .join("ui")
            .join("config");
        fs::write(&ui_config, b"{\"fixture\": true}\n").expect("write ui config");

        let mut rust_map = PayloadMap::new();
        add_ui_config_and_images(&mut rust_map, &root, &ui_config, b"official", true)
            .expect("build rust ui payload");
        assert_eq!(rust_map.len(), 28);
        for name in ["16.png", "icon_16.png", "icon-16.png"] {
            assert_eq!(rust_map[&format!("ui/images/{name}")].data, b"size16");
        }
        for name in ["32.png", "icon_32.png", "icon-32.png"] {
            assert_eq!(rust_map[&format!("ui/images/{name}")].data, b"size32");
        }
        for name in ["48.png", "icon_48.png", "icon-48.png"] {
            assert_eq!(rust_map[&format!("ui/images/{name}")].data, b"size48");
        }
        for name in ["64.png", "icon_64.png", "icon-64.png"] {
            assert_eq!(rust_map[&format!("ui/images/{name}")].data, b"size64");
        }
        for size in [128, 256, 512] {
            for name in [
                format!("{size}.png"),
                format!("icon_{size}.png"),
                format!("icon-{size}.png"),
            ] {
                assert_eq!(rust_map[&format!("ui/images/{name}")].data, b"official");
            }
        }
        for special in [
            "icon_{0}.png",
            "{0}.png",
            "icon-{0}.png",
            "0.png",
            "icon_0.png",
            "icon.png",
        ] {
            assert_eq!(rust_map[&format!("ui/images/{special}")].data, b"official");
        }

        // Legacy parity keeps the sealed builder's behavior: no sized repos.
        let mut legacy_map = PayloadMap::new();
        add_ui_config_and_images(&mut legacy_map, &root, &ui_config, b"official", false)
            .expect("build legacy ui payload");
        assert_eq!(legacy_map["ui/images/16.png"].data, b"official");
        assert_eq!(legacy_map["ui/images/icon_64.png"].data, b"official");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_manifest_lines_and_changelog_quotes() {
        let map = parse_repo_manifest("appname=\"guangyapan\"\nchangelog=\"a=b\"\nempty=\n");
        assert_eq!(map.get("appname").map(String::as_str), Some("guangyapan"));
        assert_eq!(map.get("changelog").map(String::as_str), Some("a=b"));
        assert_eq!(map.get("empty").map(String::as_str), Some(""));
    }
}
