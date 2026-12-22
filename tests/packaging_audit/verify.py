"""Contract verification for the B12 packaging audit.

Compares a legacy (Python) FPK and a new (Rust packager) FPK member by member,
validates the manifest independently, and checks the fnOS lifecycle script
conventions against the sealed legacy scripts. Every check records explicit
denominators so the report can state coverage numbers.
"""

from __future__ import annotations

import hashlib
import re
import subprocess
import tempfile
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from . import rawtar
from .rawtar import Package, RawTarEntry

ARCH_EXPECT = {
    "x86_64": {"platform": "x86", "arch": "x86_64", "upper_tag": "X86_64"},
    "arm": {"platform": "arm", "arch": "arm64 aarch64 arm", "upper_tag": "ARM"},
}

MANIFEST_ORDER = [
    "appname",
    "version",
    "desc",
    "arch",
    "platform",
    "maintainer",
    "maintainer_url",
    "distributor",
    "distributor_url",
    "display_name",
    "desktop_uidir",
    "desktop_applaunchname",
    "service_port",
    "source",
    "reloadui",
    "install_type",
    "checkport",
    "micro_app",
    "disable_authorization_path",
    "changelog",
]

SECRET_KEYS = [
    "access_token",
    "refresh_token",
    "sub",
    "web_password_hash",
    "web_session_secret",
]

CMD_SCRIPTS = [
    "config_callback",
    "config_init",
    "install_callback",
    "install_init",
    "main",
    "uninstall_callback",
    "uninstall_init",
    "upgrade_callback",
    "upgrade_init",
]

ICON_ENTRIES = ["ICON.PNG", "ICON_256.PNG", "icon.png"]


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def parse_repo_manifest(text: str) -> dict[str, str]:
    fields: dict[str, str] = {}
    for line in text.splitlines():
        line = line.rstrip("\r")
        if "=" not in line:
            continue
        key, raw = line.split("=", 1)
        value = raw.strip()
        if len(value) >= 2 and value[0] == '"' and value[-1] == '"':
            value = value[1:-1]
        fields[key.strip()] = value
    return fields


@dataclass
class ManifestCheck:
    ok: bool
    errors: list[str]
    order: list[str]
    fields: dict[str, str]
    bytes_len: int


def check_manifest(
    manifest: bytes, repo_manifest_text: str, arch: str
) -> ManifestCheck:
    errors: list[str] = []
    order: list[str] = []
    fields: dict[str, str] = {}
    try:
        text = manifest.decode("utf-8")
    except UnicodeDecodeError as exc:
        return ManifestCheck(False, [f"manifest not UTF-8: {exc}"], [], {}, len(manifest))
    if "\r" in text:
        errors.append("manifest contains CR byte")
    if not text.endswith("\n"):
        errors.append("manifest missing trailing newline")
    lines = text.split("\n")
    if lines and lines[-1] == "":
        lines = lines[:-1]
    for idx, line in enumerate(lines, start=1):
        match = re.fullmatch(r'([a-z_]+)="([^"]*)"', line)
        if not match:
            errors.append(f"manifest line {idx} malformed: {line!r}")
            continue
        key, value = match.group(1), match.group(2)
        if key in fields:
            errors.append(f"manifest duplicate field: {key}")
        order.append(key)
        fields[key] = value
    if order != MANIFEST_ORDER:
        missing = [k for k in MANIFEST_ORDER if k not in order]
        extra = [k for k in order if k not in MANIFEST_ORDER]
        errors.append(
            "manifest field order mismatch: "
            f"missing={missing} extra={extra} actual={order}"
        )
    repo = parse_repo_manifest(repo_manifest_text)
    expected_arch = ARCH_EXPECT[arch]
    for key in MANIFEST_ORDER:
        if key in ("arch", "platform", "changelog"):
            continue
        if key not in fields:
            continue
        if key not in repo:
            errors.append(f"repo manifest missing field required by packager: {key}")
            continue
        if fields[key] != repo[key]:
            errors.append(
                f"manifest {key} mismatch: expected repo value {repo[key]!r}, "
                f"got {fields[key]!r}"
            )
    if fields.get("platform") != expected_arch["platform"]:
        errors.append(
            f"manifest platform mismatch: expected {expected_arch['platform']!r}, "
            f"got {fields.get('platform')!r}"
        )
    if fields.get("arch") != expected_arch["arch"]:
        errors.append(
            f"manifest arch mismatch: expected {expected_arch['arch']!r}, "
            f"got {fields.get('arch')!r}"
        )
    changelog = fields.get("changelog", "")
    prefix = f"[{expected_arch['upper_tag']} 架构] "
    if not changelog.startswith(prefix):
        errors.append(f"manifest changelog missing prefix {prefix!r}: {changelog[:40]!r}")
    elif "changelog" in repo and changelog != prefix + repo["changelog"]:
        errors.append("manifest changelog body does not match repo manifest changelog")
    if not fields.get("version"):
        errors.append("manifest version empty")
    return ManifestCheck(not errors, errors, order, fields, len(manifest))


def compare_entry_lists(
    expected: list[RawTarEntry],
    actual: list[RawTarEntry],
    label: str,
    *,
    skip_content_for: frozenset[str] = frozenset(),
) -> dict[str, Any]:
    errors: list[str] = []
    expected_map: dict[str, RawTarEntry] = {}
    actual_map: dict[str, RawTarEntry] = {}
    for entry in expected:
        expected_map[entry.canonical_name] = entry
    for entry in actual:
        actual_map[entry.canonical_name] = entry
    for name in sorted(expected_map.keys() - actual_map.keys()):
        errors.append(f"{label}: missing entry: {name}")
    for name in sorted(actual_map.keys() - expected_map.keys()):
        errors.append(f"{label}: unexpected entry: {name}")
    compared = 0
    for name in sorted(expected_map.keys() & actual_map.keys()):
        compared += 1
        exp, act = expected_map[name], actual_map[name]
        if exp.kind != act.kind:
            errors.append(
                f"{label}: type mismatch for {name}: expected {exp.kind}, got {act.kind}"
            )
            continue
        if exp.mode != act.mode:
            errors.append(
                f"{label}: mode mismatch for {name}: expected {oct(exp.mode)}, "
                f"got {oct(act.mode)}"
            )
        if (exp.uid, exp.gid, exp.uname, exp.gname) != (
            act.uid,
            act.gid,
            act.uname,
            act.gname,
        ):
            errors.append(
                f"{label}: owner mismatch for {name}: expected "
                f"{exp.uid}:{exp.gid} {exp.uname}:{exp.gname}, got "
                f"{act.uid}:{act.gid} {act.uname}:{act.gname}"
            )
        if name in skip_content_for:
            continue
        if exp.size != act.size:
            errors.append(
                f"{label}: size mismatch for {name}: expected {exp.size}, got {act.size}"
            )
        if exp.data != act.data:
            errors.append(
                f"{label}: content mismatch for {name}: expected sha256 "
                f"{sha256(exp.data)}, got {sha256(act.data)}"
            )
    expected_order = [e.canonical_name for e in expected]
    actual_order = [e.canonical_name for e in actual]
    return {
        "label": label,
        "errors": errors,
        "compared": compared,
        "expected_count": len(expected),
        "actual_count": len(actual),
        "order_equal": expected_order == actual_order,
        "expected_order": expected_order,
        "actual_order": actual_order,
    }


def _entry_digest(
    entries: list[RawTarEntry], *, skip_names: frozenset[str] = frozenset()
) -> str:
    h = hashlib.sha256()
    for entry in entries:
        if entry.canonical_name in skip_names:
            continue
        h.update(
            f"{entry.canonical_name}|{entry.kind}|{oct(entry.mode)}|"
            f"{entry.uid}:{entry.gid}:{entry.uname}:{entry.gname}|"
            f"{sha256(entry.data)}\n".encode()
        )
    return h.hexdigest()


def package_digest(pkg: Package) -> dict[str, Any]:
    # app.tgz raw bytes depend on gzip compression and are compared through
    # the parsed inner entry digest instead.
    return {
        "outer": _entry_digest(pkg.outer, skip_names=frozenset({"app.tgz"})),
        "app": _entry_digest(pkg.app or []),
        "manifest_sha256": sha256(pkg.manifest),
    }


def verify_legacy_pair(
    old_pkg: Package,
    new_pkg: Package,
    arch: str,
    repo_manifest_text: str,
) -> dict[str, Any]:
    errors: list[str] = []
    outer_cmp = compare_entry_lists(
        old_pkg.outer, new_pkg.outer, "outer", skip_content_for=frozenset({"app.tgz"})
    )
    errors.extend(outer_cmp["errors"])
    app_cmp = compare_entry_lists(old_pkg.app or [], new_pkg.app or [], "app.tgz")
    errors.extend(app_cmp["errors"])

    if old_pkg.manifest != new_pkg.manifest:
        errors.append(
            "manifest bytes differ: old sha256 "
            f"{sha256(old_pkg.manifest)} vs new {sha256(new_pkg.manifest)}"
        )
    manifest_check = check_manifest(new_pkg.manifest, repo_manifest_text, arch)
    errors.extend(manifest_check.errors)

    # Structural contract of the new package.
    old_map = old_pkg.outer_map()
    new_map = new_pkg.outer_map()
    if "app.tgz" not in new_map:
        errors.append("new package has no app.tgz")
    for name in CMD_SCRIPTS:
        entry = new_map.get(f"cmd/{name}")
        if entry is None:
            errors.append(f"outer missing lifecycle script cmd/{name}")
            continue
        if entry.mode != 0o755:
            errors.append(f"cmd/{name} mode {oct(entry.mode)} != 0o755")
        if b"\r" in entry.data:
            errors.append(f"cmd/{name} contains CR byte after packing")
        if not entry.data.startswith(b"#!/bin/bash"):
            errors.append(f"cmd/{name} missing #!/bin/bash shebang")
    for name in ("config/privilege", "config/resource"):
        entry = new_map.get(name)
        if entry is None:
            errors.append(f"outer missing {name}")
        elif entry.mode != 0o644:
            errors.append(f"{name} mode {oct(entry.mode)} != 0o644")
        elif b"\r" in entry.data:
            errors.append(f"{name} contains CR byte after packing")
    for name in ICON_ENTRIES:
        entry = new_map.get(name)
        old_entry = old_map.get(name)
        if entry is None:
            errors.append(f"outer missing {name}")
        elif old_entry is not None and entry.data != old_entry.data:
            errors.append(f"{name} bytes differ from legacy package")
    if new_pkg.app:
        for entry in new_pkg.app:
            if entry.canonical_name.endswith("config.json"):
                errors.append(f"runtime config.json leaked into payload: {entry.name}")
            if b"\r" in entry.data and entry.canonical_name.endswith(
                (".py", ".sh", "ui/config", "config.example.json")
            ):
                errors.append(f"payload {entry.name} contains CR byte after packing")
        config_example = new_pkg.app_map().get("config.example.json")
        errors.extend(
            check_config_example(
                config_example.data if config_example else b"", "legacy payload"
            )
        )

    new_mtimes = sorted({entry.mtime for entry in new_pkg.outer} | {
        entry.mtime for entry in (new_pkg.app or [])
    })
    if new_mtimes != [0]:
        errors.append(f"new package mtimes not normalised to 0: {new_mtimes}")
    new_gzip_errors = rawtar.validate_gzip_header_stored(new_pkg.gzip_header)
    errors.extend(new_gzip_errors)

    return {
        "ok": not errors,
        "errors": errors,
        "outer": outer_cmp,
        "app": app_cmp,
        "manifest": {
            "old_sha256": sha256(old_pkg.manifest),
            "new_sha256": sha256(new_pkg.manifest),
            "bytes_equal": old_pkg.manifest == new_pkg.manifest,
            "check": {
                "ok": manifest_check.ok,
                "errors": check_manifest(
                    new_pkg.manifest, repo_manifest_text, arch
                ).errors,
                "field_count": len(manifest_check.order),
                "order": manifest_check.order,
                "fields": manifest_check.fields,
            },
            "old_field_count": len(
                check_manifest(old_pkg.manifest, repo_manifest_text, arch).order
            ),
        },
        "structure": {
            "outer_entries": len(new_pkg.outer),
            "app_entries": len(new_pkg.app or []),
            "old_outer_entries": len(old_pkg.outer),
            "old_app_entries": len(old_pkg.app or []),
            "outer_order_equal": outer_cmp["order_equal"],
            "app_order_equal": app_cmp["order_equal"],
            "new_mtimes": new_mtimes,
            "old_nonzero_mtime_entries": sum(
                1
                for entry in old_pkg.outer + (old_pkg.app or [])
                if entry.mtime != 0
            ),
            "new_gzip_mtime": new_pkg.gzip_header.mtime,
            "old_gzip_mtime": old_pkg.gzip_header.mtime,
            "new_fpk_bytes": new_pkg.gzip_header.compressed_size,
            "old_fpk_bytes": old_pkg.gzip_header.compressed_size,
            "new_app_tgz_bytes": len(new_pkg.app_tgz_bytes),
            "old_app_tgz_bytes": len(old_pkg.app_tgz_bytes),
        },
    }


def check_config_example(data: bytes, label: str) -> list[str]:
    import json

    errors: list[str] = []
    if not data:
        return [f"{label}: config.example.json missing"]
    if b"\r" in data:
        errors.append(f"{label}: config.example.json contains CR")
    if not data.endswith(b"\n"):
        errors.append(f"{label}: config.example.json missing trailing newline")
    try:
        parsed = json.loads(data.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        errors.append(f"{label}: config.example.json invalid JSON: {exc}")
        return errors
    if not isinstance(parsed, dict):
        errors.append(f"{label}: config.example.json top-level is not an object")
        return errors
    for key in SECRET_KEYS:
        if key in parsed and parsed[key] != "":
            errors.append(
                f"{label}: config.example.json secret field {key} is not blank"
            )
    return errors


def verify_rust_package(
    pkg: Package,
    arch: str,
    binary_bytes: bytes,
    rust_manifest_text: str,
    legacy_manifest: bytes,
) -> dict[str, Any]:
    errors: list[str] = []
    app = pkg.app_map()
    outer = pkg.outer_map()
    if len(pkg.outer) != 18:
        errors.append(f"rust outer entry count expected 18, got {len(pkg.outer)}")
    if len(pkg.app or []) != 32:
        errors.append(f"rust payload entry count expected 32, got {len(pkg.app or [])}")
    binary_entry = app.get("guangyapan-rs")
    if binary_entry is None:
        errors.append("rust payload missing guangyapan-rs")
    else:
        if binary_entry.mode != 0o755:
            errors.append(f"guangyapan-rs mode {oct(binary_entry.mode)} != 0o755")
        if binary_entry.data != binary_bytes:
            errors.append("guangyapan-rs bytes differ from --binary input")
    for name, entry in app.items():
        if name.endswith((".py", "/main.py")) or name in ("cli.py", "main.py"):
            errors.append(f"rust payload unexpectedly contains Python file: {name}")
        if name.endswith("config.json"):
            errors.append(f"rust payload contains runtime config.json: {name}")
        expected_mode = 0o755 if name == "guangyapan-rs" else 0o644
        if entry.mode != expected_mode:
            errors.append(
                f"rust payload {name} mode {oct(entry.mode)} != {oct(expected_mode)}"
            )
        if entry.kind != "file":
            errors.append(f"rust payload entry {name} is not a file")
    ui_images = [name for name in app if name.startswith("ui/images/")]
    if len(ui_images) != 27:
        errors.append(f"rust ui/images count expected 27, got {len(ui_images)}")
    for required in (
        "config.example.json",
        "ui/config",
        "icon.png",
        "favicon.ico",
        "ui/images/icon_{0}.png",
        "ui/images/icon.png",
    ):
        if required not in app:
            errors.append(f"rust payload missing {required}")
    if "config.example.json" in app:
        errors.extend(
            check_config_example(app["config.example.json"].data, "rust payload")
        )
    if "ui/config" in app and b"\r" in app["ui/config"].data:
        errors.append("rust ui/config contains CR")
    if pkg.manifest == legacy_manifest:
        errors.append("rust manifest must differ from legacy Python manifest")
    manifest_check = check_manifest(pkg.manifest, rust_manifest_text, arch)
    errors.extend(manifest_check.errors)
    rust_fields = manifest_check.fields
    legacy_fields = check_manifest(legacy_manifest, rust_manifest_text, arch).fields
    if rust_fields.get("appname") == "guangyapan":
        errors.append("rust manifest reuses legacy guangyapan appid")
    if rust_fields.get("service_port") == "8998":
        errors.append("rust manifest reuses legacy service_port 8998")
    if rust_fields.get("version") == legacy_fields.get("version"):
        errors.append("rust manifest reuses legacy version")
    ui_entry = app.get("ui/config")
    if ui_entry is not None:
        import json as _json
        try:
            parsed_ui = _json.loads(ui_entry.data.decode("utf-8"))
        except (UnicodeDecodeError, _json.JSONDecodeError) as exc:
            errors.append(f"rust ui/config invalid JSON: {exc}")
        else:
            apps = parsed_ui.get(".url") if isinstance(parsed_ui, dict) else None
            entry_name = rust_fields.get("desktop_applaunchname", "")
            if not isinstance(apps, dict) or entry_name not in apps:
                errors.append(f"rust ui/config missing entrypoint {entry_name!r}")
            elif str(apps[entry_name].get("port")) != rust_fields.get("service_port"):
                errors.append("rust ui/config port mismatches manifest service_port")
            if isinstance(apps, dict) and "guangyapan.Application" in apps:
                errors.append("rust ui/config leaks legacy guangyapan.Application")
    for name in CMD_SCRIPTS:
        entry = outer.get(f"cmd/{name}")
        if entry is None:
            errors.append(f"rust outer missing cmd/{name}")
        elif entry.mode != 0o755:
            errors.append(f"rust cmd/{name} mode {oct(entry.mode)} != 0o755")
        elif b"\r" in entry.data:
            errors.append(f"rust cmd/{name} contains CR")
    for entry in pkg.outer:
        if entry.kind == "dir" and entry.mode != 0o755:
            errors.append(f"rust outer dir {entry.name} mode {oct(entry.mode)} != 0o755")
        if entry.kind == "file" and not entry.name.startswith("cmd/") and entry.mode != 0o644:
            errors.append(
                f"rust outer file {entry.name} mode {oct(entry.mode)} != 0o644"
            )
        if (entry.uid, entry.gid, entry.uname, entry.gname) != (0, 0, "root", "root"):
            errors.append(f"rust outer owner mismatch: {entry.name}")
    return {
        "ok": not errors,
        "errors": errors,
        "outer_entries": len(pkg.outer),
        "app_entries": len(pkg.app or []),
        "ui_images": len(ui_images),
        "manifest_fields": len(manifest_check.order),
    }


def _python_invocations(data: bytes) -> list[str]:
    hits: list[str] = []
    for raw in data.decode("utf-8", errors="replace").splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        code = line.split(" #", 1)[0]
        if re.search(r"(^|[;&|(\s])(python[0-9.]*|pip[0-9.]*)(\s|$)", code):
            hits.append(line)
    return hits


def _old_safety_tokens(script_name: str) -> list[tuple[str, str]]:
    """Conventions the sealed legacy scripts rely on that must survive."""
    common_dir = [
        ("TRIM_APPDEST", "TRIM_APPDEST"),
        ("TRIM_PKGVAR", "TRIM_PKGVAR"),
        ("@appcenter/guangyapan", "@appcenter/guangyapan"),
        ("@appdata/guangyapan", "@appdata/guangyapan"),
    ]
    if script_name in ("install_callback", "upgrade_init", "upgrade_callback", "main"):
        tokens = common_dir
    else:
        tokens = []
    extra: dict[str, list[tuple[str, str]]] = {
        "install_callback": [
            ("groupadd", "groupadd guangyapan"),
            ("useradd", "useradd"),
            ("config.json.bak", "config.json.bak migration"),
            ("config.example.json", "config.example.json template init"),
            ("chmod 600", "chmod 600 config"),
            ("chown -R guangyapan:guangyapan", "chown guangyapan"),
        ],
        "upgrade_init": [
            ("has_user_config", "has_user_config guard"),
            ("config.json.bak", "backup config.json"),
            ("chmod 600", "chmod 600 config"),
            ("pkill -TERM", "graceful TERM stop"),
            ("pkill -9", "forced KILL stop"),
            ("fuser -k 8998/tcp", "release port 8998"),
            ("sleep 1", "grace period"),
        ],
        "upgrade_callback": [
            ("config.json.bak", "restore backup config"),
            ("chmod 600", "chmod 600 config"),
            ("chown -R guangyapan:guangyapan", "chown guangyapan"),
        ],
        "uninstall_init": [
            ("pkill -TERM", "graceful TERM stop"),
            ("pkill -9", "forced KILL stop"),
            ("fuser -k 8998/tcp", "release port 8998"),
            ("systemctl stop guangyapan", "systemctl stop"),
        ],
        "main": [
            ("APP_PORT=8998", "fixed port 8998"),
            ("app.pid", "PID file app.pid"),
            ("info.log", "log file info.log"),
            ("10485760", "10MB log rotation threshold"),
            ("CONFIG_PATH", "CONFIG_PATH env"),
            ("PORT=", "PORT env"),
            ("seq 1 15", "15s readiness loop"),
            ("exit 3", "status not-running exit 3"),
            ("rm -f", "remove PID file on stop"),
            ("pkill -u guangyapan -f main.py", "legacy user pkill"),
        ],
    }
    return tokens + extra.get(script_name, [])


def _rust_safety_markers(script_name: str) -> list[tuple[str, str]]:
    """Static contract for the D25 safe process discovery + independent appid."""
    common_trim = [
        ("TRIM_APPDEST", "TRIM_APPDEST resolution"),
        ("TRIM_PKGVAR", "TRIM_PKGVAR resolution"),
        ("@appcenter/guangyapan-rust", "@appcenter guangyapan-rust path"),
        ("@appdata/guangyapan-rust", "@appdata guangyapan-rust path"),
    ]
    discovery = [
        ('SERVICE_BIN="${TARGET_DIR}/guangyapan-rs"', "service path from TARGET_DIR"),
        ("SERVICE_BIN_REAL", "realpath resolution"),
        ("is_self_or_parent", "self/parent guard helper"),
        ('[ "$1" -eq "$$" ]', "excludes own pid"),
        ('[ "$1" -eq "${PPID:-0}" ]', "excludes parent pid"),
        ("is_service_pid", "exact service identity helper"),
        ("/proc/${pid}/exe", "proc exe inspection"),
        ('readlink "/proc/${pid}/exe"', "readlink proc exe"),
        ("exe=${exe% (deleted)}", "deleted exe suffix normalisation"),
        ('[ "$exe" = "$SERVICE_BIN" ]', "exact exe equality with service path"),
        ('[ "$exe" = "$SERVICE_BIN_REAL" ]', "exact exe equality with realpath"),
        ("/proc/${pid}/cmdline", "proc cmdline inspection"),
        ('[ "$index" -eq 1 ]', "only argv[1] interpreter target inspected"),
        ("bash|sh|dash|zsh|env|py*", "interpreter whitelist"),
        ('[ "$token" = "$SERVICE_BIN" ]', "exact argv[1] equality"),
        ('[ "$token" = "$SERVICE_BIN_REAL" ]', "exact argv[1] realpath equality"),
        ("find_service_pids", "service discovery function"),
        ("/proc/[0-9]*", "procfs orphan scan"),
        ("pgrep -x guangyapan-rs", "comm exact pgrep fallback"),
        ("stop_pids TERM", "TERM before KILL"),
        ("stop_pids KILL", "KILL escalation"),
        ("kill -0", "liveness check"),
    ]
    if script_name == "main":
        return (
            common_trim
            + discovery
            + [
                ('APP_PORT="${APP_PORT:-8999}"', "default independent port 8999"),
                ("app.pid", "PID file app.pid"),
                ("info.log", "log file info.log"),
                ("10485760", "10MB rotation threshold"),
                ("CONFIG_PATH", "CONFIG_PATH env"),
                ('export PORT="${APP_PORT}"', "PORT env exported"),
                ("seq 1 15", "15s readiness loop"),
                ("exit 3", "status exit 3"),
                ('rm -f "$PID_FILE"', "remove PID file on stop"),
                ("/dev/tcp/127.0.0.1", "bash /dev/tcp probe"),
                ("pidfile_pid=$(find_pid)", "pidfile read before scan"),
                ('find_service_pids "$pidfile_pid"', "pidfile validated via identity"),
                ('if [ -n "$service_pids" ]', "idempotent empty stop guard"),
                ("wait_pids_gone", "wait for service exit"),
                ('nohup "$run_bin"', "launch service binary"),
                ("chmod 600", "config permission"),
            ]
        )
    if script_name == "upgrade_init":
        return (
            common_trim
            + discovery
            + [
                ("has_user_config", "user config detection"),
                ("config.json.bak", "config backup"),
                ("chmod 600", "config permission"),
                ("sleep 1", "grace period before KILL"),
                ('find_service_pids "$(cat "${DATA_DIR}/app.pid" 2>/dev/null || true)"', "pidfile read before scan"),
                ("exit 0", "successful exit"),
            ]
        )
    if script_name == "uninstall_init":
        return (
            common_trim
            + discovery
            + [
                ("systemctl stop guangyapan-rust", "systemctl stop guangyapan-rust"),
                ('find_service_pids "$(cat "${DATA_DIR}/app.pid" 2>/dev/null || true)"', "pidfile read before scan"),
                ("exit 0", "successful exit"),
            ]
        )
    if script_name == "install_callback":
        return common_trim + [
            ("groupadd", "groupadd guangyapan-rust"),
            ("useradd", "useradd"),
            ("config.json.bak", "config backup migration"),
            ("config.example.json", "template init"),
            ("chmod 600", "chmod 600 config"),
            ("chown -R guangyapan-rust:guangyapan-rust", "chown guangyapan-rust"),
            ('chmod 755 "${TARGET_DIR}/guangyapan-rs"', "guangyapan-rs executable"),
            ("exit 0", "successful exit"),
        ]
    if script_name == "upgrade_callback":
        return common_trim + [
            ("config.json.bak", "restore backup config"),
            ("chmod 600", "chmod 600 config"),
            ("chown -R guangyapan-rust:guangyapan-rust", "chown guangyapan-rust"),
            ('chmod 755 "${TARGET_DIR}/guangyapan-rs"', "guangyapan-rs executable"),
            ("exit 0", "successful exit"),
        ]
    return [("exit 0", "trivial callback exit 0")]


def check_lifecycle_scripts(
    outer_map: dict[str, RawTarEntry],
    old_outer_map: dict[str, RawTarEntry],
    *,
    require_rust_markers: bool,
    bash_path: str | None = None,
) -> dict[str, Any]:
    errors: list[str] = []
    checks: list[dict[str, Any]] = []
    warnings: list[str] = []
    bash_results: dict[str, Any] = {}
    if bash_path:
        with tempfile.TemporaryDirectory(prefix="gyp_script_check_") as tmp:
            tmp_path = Path(tmp)
            for name in CMD_SCRIPTS:
                entry = outer_map.get(f"cmd/{name}")
                if not entry:
                    continue
                target = tmp_path / name
                target.write_bytes(entry.data)
                try:
                    proc = subprocess.run(
                        [bash_path, "-n", str(target)],
                        capture_output=True,
                        text=True,
                        encoding="utf-8",
                        errors="replace",
                    )
                    bash_results[name] = proc.returncode == 0
                    if proc.returncode != 0:
                        errors.append(
                            f"bash -n failed for cmd/{name}: {proc.stderr.strip()}"
                        )
                except OSError as exc:
                    warnings.append(f"bash -n unavailable for cmd/{name}: {exc}")
                    bash_results[name] = None
    else:
        warnings.append("bash -n skipped: bash not found")

    old_names = sorted(
        name.split("/", 1)[1]
        for name in old_outer_map
        if name.startswith("cmd/")
    )
    new_names = sorted(
        name.split("/", 1)[1] for name in outer_map if name.startswith("cmd/")
    )
    checks.append(
        {
            "name": "cmd_entry_set_matches_legacy",
            "ok": old_names == new_names == sorted(CMD_SCRIPTS),
            "detail": f"old={len(old_names)} new={len(new_names)} expected={len(CMD_SCRIPTS)}",
        }
    )
    if old_names != new_names:
        errors.append(f"cmd script set mismatch: old={old_names} new={new_names}")

    for name in CMD_SCRIPTS:
        entry = outer_map.get(f"cmd/{name}")
        old_entry = old_outer_map.get(f"cmd/{name}")
        if entry is None:
            continue
        text = entry.data.decode("utf-8", errors="replace")
        if entry.mode != 0o755:
            errors.append(f"cmd/{name} mode {oct(entry.mode)} != 0o755")
        if b"\r" in entry.data:
            errors.append(f"cmd/{name} retains CR after packing")
        if not entry.data.startswith(b"#!/bin/bash"):
            errors.append(f"cmd/{name} missing bash shebang")
        if require_rust_markers:
            py_hits = _python_invocations(entry.data)
            checks.append(
                {
                    "name": f"{name}:no_python_or_pip_invocation",
                    "ok": not py_hits,
                    "detail": f"hits={len(py_hits)}",
                }
            )
            if py_hits:
                errors.append(f"cmd/{name} invokes python/pip: {py_hits[:2]}")
            single_lf = entry.data.endswith(b"\n") and not entry.data.endswith(b"\n\n")
            checks.append(
                {
                    "name": f"{name}:ends_with_single_lf",
                    "ok": single_lf,
                    "detail": f"tail={entry.data[-4:]!r}",
                }
            )
            if not single_lf:
                errors.append(f"cmd/{name} must end with a single LF")
            broadcast = [word for word in ("pkill", "fuser", "killall") if word in text]
            checks.append(
                {
                    "name": f"{name}:no_broadcast_process_kill",
                    "ok": not broadcast,
                    "detail": f"forbidden={broadcast}",
                }
            )
            if broadcast:
                errors.append(
                    f"cmd/{name} still uses broadcast process stop: {broadcast}"
                )
            if "pgrep -f" in text:
                errors.append(f"cmd/{name} uses pgrep -f substring matching")
            legacy_hit = re.search(
                r"@(?:appdata|appcenter)/guangyapan(?![A-Za-z0-9_-])"
                r"|/var/apps/guangyapan(?![A-Za-z0-9_-])"
                r"|systemctl stop guangyapan(?![A-Za-z0-9_-])"
                r"|main\.py",
                text,
            )
            checks.append(
                {
                    "name": f"{name}:isolated_from_legacy_python_package",
                    "ok": legacy_hit is None,
                    "detail": "no legacy guangyapan appid/main.py references",
                }
            )
            if legacy_hit:
                errors.append(
                    f"cmd/{name} still references legacy guangyapan appid/python: {legacy_hit.group(0)!r}"
                )
            tokens = _rust_safety_markers(name)
            missing = [label for needle, label in tokens if needle not in text]
            checks.append(
                {
                    "name": f"{name}:rust_safe_stop_contract",
                    "ok": not missing,
                    "detail": f"checked={len(tokens)} missing={missing}",
                }
            )
            if missing:
                errors.append(f"cmd/{name} missing rust safe-stop contract: {missing}")
        else:
            tokens = _old_safety_tokens(name)
            missing = [label for needle, label in tokens if needle not in text]
            checks.append(
                {
                    "name": f"{name}:legacy_safety_conventions",
                    "ok": not missing,
                    "detail": f"checked={len(tokens)} missing={missing}",
                }
            )
            if missing:
                errors.append(f"cmd/{name} lost legacy convention(s): {missing}")
        if name == "main" and require_rust_markers:
            dev_tcp = "/dev/tcp/127.0.0.1" in text
            checks.append(
                {
                    "name": "main:port_probe_uses_bash_dev_tcp",
                    "ok": dev_tcp,
                    "detail": "python3 socket replaced by /dev/tcp",
                }
            )
            if not dev_tcp:
                errors.append("cmd/main does not use bash /dev/tcp port probe")
            for needle in ("guangyapan-rs", "app.pid", "info.log"):
                if needle not in text:
                    errors.append(f"cmd/main missing {needle}")
        if require_rust_markers and name in (
            "uninstall_init",
            "upgrade_init",
            "upgrade_callback",
            "install_callback",
        ):
            rust_ok = "guangyapan-rs" in text
            checks.append(
                {
                    "name": f"{name}:handles_rust_binary",
                    "ok": rust_ok,
                    "detail": "guangyapan-rs marker present",
                }
            )
            if not rust_ok:
                errors.append(f"cmd/{name} does not handle guangyapan-rs")
        if require_rust_markers and name in ("install_callback", "upgrade_callback"):
            chmod_rs = 'chmod 755 "${TARGET_DIR}/guangyapan-rs"' in text
            checks.append(
                {
                    "name": f"{name}:chmod_guangyapan_rs",
                    "ok": chmod_rs,
                    "detail": "guangyapan-rs kept executable on install/upgrade",
                }
            )
            if not chmod_rs:
                errors.append(f"cmd/{name} missing chmod 755 guangyapan-rs")
        if name == "uninstall_init":
            destructive = re.search(r"rm\s+-[a-z]*r[a-z]*f?\s+[^\n]*@appdata", text)
            checks.append(
                {
                    "name": "uninstall_init:preserves_appdata",
                    "ok": destructive is None,
                    "detail": "no rm -rf @appdata",
                }
            )
            if destructive:
                errors.append("cmd/uninstall_init deletes @appdata")
        if old_entry is not None:
            old_normalized = old_entry.data.replace(b"\r\n", b"\n").replace(b"\r", b"\n")
            if not require_rust_markers:
                same = entry.data == old_normalized
                checks.append(
                    {
                        "name": f"{name}:byte_equal_to_legacy_after_lf_normalisation",
                        "ok": same,
                        "detail": f"old_norm={len(old_normalized)} new={len(entry.data)}",
                    }
                )
                if not same:
                    errors.append(
                        f"legacy cmd/{name} differs from sealed legacy script bytes"
                    )
    return {
        "ok": not errors,
        "errors": errors,
        "warnings": warnings,
        "checks": checks,
        "check_count": len(checks),
        "bash_syntax": bash_results,
    }


def _is_normalised_text(entry: RawTarEntry, scope: str) -> bool:
    name = entry.canonical_name
    if scope == "outer":
        return (
            name == "manifest"
            or name.startswith(("cmd/", "config/"))
        ) and not name.endswith(".png")
    base = name.rsplit("/", 1)[-1]
    return (
        name.endswith((".py", ".sh"))
        or base == "main.py"
        or name == "ui/config"
        or name == "config.example.json"
    )


def diff_against_baseline(
    baseline: Package, candidate: Package
) -> list[str]:
    """Strict comparator used by fault-injection controls."""
    errors: list[str] = []
    errors.extend(
        compare_entry_lists(
            baseline.outer,
            candidate.outer,
            "outer",
            skip_content_for=frozenset({"app.tgz"}),
        )["errors"]
    )
    errors.extend(
        compare_entry_lists(baseline.app or [], candidate.app or [], "app.tgz")[
            "errors"
        ]
    )
    if baseline.manifest != candidate.manifest:
        errors.append(
            "manifest bytes differ: baseline sha256 "
            f"{sha256(baseline.manifest)}, got {sha256(candidate.manifest)}"
        )
    for entry in candidate.outer:
        if _is_normalised_text(entry, "outer") and b"\r" in entry.data:
            errors.append(f"outer entry {entry.name} contains CR")
    for entry in candidate.app or []:
        if _is_normalised_text(entry, "app") and b"\r" in entry.data:
            errors.append(f"app entry {entry.name} contains CR")
    return errors


def find_repo_files_needed(repo: Path) -> list[str]:
    """Input files the legacy build_fpk.py consumes (for fixture copying)."""
    return [
        "build_fpk.py",
        "manifest",
        "cli.py",
        "main.py",
        "config.example.json",
        "icon.png",
        "favicon.ico",
        "qrcode.min.js",
        "config/privilege",
        "config/resource",
        "ui/config",
        "guangyapan/__init__.py",
        "guangyapan/client.py",
        "guangyapan/downloader.py",
        "guangyapan/hash_utils.py",
        "guangyapan/web_server.py",
        "guangyapan/ratelimit.py",
        "guangyapan/integration.py",
        "guangyapan/brand_guangya_txt.svg",
        "guangyapan/brand_logo_text.png",
        "guangyapan/empty.png",
    ]
