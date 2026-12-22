#!/usr/bin/env python3
"""Validate a Rust-profile FPK produced by ``packaging/`` for CI.

The verifier is intentionally independent of the legacy ``build_fpk.py``
output: it validates the *actual* ELF binary compiled for the target
architecture, the generated outer/inner tar layout, manifest single-source
fields, permissions/ownership, LF-only text files and the launchable entry
point (``cmd/main`` + executable ELF payload).

Exit code is 0 only when every check passes.
"""

from __future__ import annotations

import argparse
import contextlib
import io
import json
import os
import platform
import re
import shutil
import socket
import struct
import subprocess
import sys
import tarfile
import tempfile
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any

ARCH_CONTRACT: dict[str, dict[str, Any]] = {
    "x86_64": {
        "platform": "x86",
        "arch": "x86_64",
        "upper": "X86_64",
        "target": "x86_64-unknown-linux-gnu",
        "host_machine": "x86_64",
        "elf_machine": 62,  # EM_X86_64
    },
    "arm": {
        "platform": "arm",
        "arch": "arm64 aarch64 arm",
        "upper": "ARM",
        "target": "aarch64-unknown-linux-gnu",
        "host_machine": "aarch64",
        "elf_machine": 183,  # EM_AARCH64
    },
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

REQUIRED_CMD_FILES = [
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
SECRET_KEYS = [
    "access_token",
    "refresh_token",
    "sub",
    "web_password_hash",
    "web_session_secret",
]

UI_IMAGE_NAMES: list[str] = []
for _size in (16, 32, 48, 64, 128, 256, 512):
    UI_IMAGE_NAMES.extend(
        [f"{_size}.png", f"icon_{_size}.png", f"icon-{_size}.png"]
    )
UI_IMAGE_NAMES.extend(
    ["icon_{0}.png", "{0}.png", "icon-{0}.png", "0.png", "icon_0.png", "icon.png"]
)


@dataclass
class TarEntry:
    name: str
    kind: str
    mode: int
    uid: int
    gid: int
    uname: str
    gname: str
    data: bytes


def _normalise_lf(raw: bytes) -> bytes:
    return raw.replace(b"\r\n", b"\n").replace(b"\r", b"\n")


def _python_tool_commands(data: bytes) -> list[str]:
    """Return executable shell lines invoking python/pip (comments ignored)."""
    hits: list[str] = []
    for raw_line in data.decode("utf-8", errors="replace").splitlines():
        stripped = raw_line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        code = stripped.split(" #", 1)[0]
        if re.search(r"(^|[;&|(\s])(python[0-9.]*|pip[0-9.]*)(\s|$)", code):
            hits.append(stripped)
    return hits


def _parse_manifest(text: str) -> dict[str, str]:
    fields: dict[str, str] = {}
    for line in text.splitlines():
        if "=" not in line:
            continue
        key, value = line.split("=", 1)
        value = value.strip()
        if len(value) >= 2 and value.startswith('"') and value.endswith('"'):
            value = value[1:-1]
        fields[key.strip()] = value
    return fields


def _manifest_entries(text: str) -> list[tuple[str, str]]:
    entries: list[tuple[str, str]] = []
    for line in text.splitlines():
        if "=" not in line:
            continue
        key, value = line.split("=", 1)
        value = value.strip()
        if len(value) >= 2 and value.startswith('"') and value.endswith('"'):
            value = value[1:-1]
        entries.append((key.strip(), value))
    return entries


LEGACY_APPNAME = "guangyapan"
LEGACY_SERVICE_PORT = "8998"
LEGACY_DESKTOP_ENTRY = "guangyapan.Application"
RUST_MANIFEST_REL = Path("packaging") / "rust" / "manifest"
RUST_UI_CONFIG_REL = Path("packaging") / "rust" / "ui" / "config"


def _version_key(value: str) -> tuple[int, ...]:
    parts: list[int] = []
    current = ""
    for ch in value:
        if ch.isdigit():
            current += ch
        elif current:
            parts.append(int(current))
            current = ""
    if current:
        parts.append(int(current))
    return tuple(parts)


def _check_manifest_identity(
    rust_fields: dict[str, str], legacy_fields: dict[str, str], errors: list[str]
) -> None:
    """D25: manifest identity fields must stay independent from legacy Python."""
    if legacy_fields.get("appname") != LEGACY_APPNAME:
        errors.append(
            "legacy manifest appname changed: expected "
            f"{LEGACY_APPNAME!r}, got {legacy_fields.get('appname')!r}"
        )
    if legacy_fields.get("service_port") != LEGACY_SERVICE_PORT:
        errors.append(
            "legacy manifest service_port changed: expected "
            f"{LEGACY_SERVICE_PORT!r}, got {legacy_fields.get('service_port')!r}"
        )
    if legacy_fields.get("desktop_applaunchname") != LEGACY_DESKTOP_ENTRY:
        errors.append("legacy manifest desktop_applaunchname changed")

    appname = rust_fields.get("appname", "")
    if appname == LEGACY_APPNAME:
        errors.append("rust manifest appname must not reuse legacy guangyapan appid")
    if not (3 <= len(appname) <= 32) or not re.fullmatch(r"[a-z0-9][a-z0-9._-]*", appname):
        errors.append(
            f"rust manifest appname {appname!r} violates fnOS 3-32 lowercase id constraint"
        )
    if "rust" not in appname:
        errors.append(f"rust manifest appname {appname!r} must carry a rust marker")
    if appname == legacy_fields.get("appname"):
        errors.append("rust manifest appname must differ from legacy appname")

    version = rust_fields.get("version", "")
    legacy_version = legacy_fields.get("version", "")
    if not version:
        errors.append("rust manifest version is empty")
    elif version == legacy_version:
        errors.append("rust manifest version must differ from legacy version")
    elif _version_key(version) <= _version_key(legacy_version):
        errors.append(
            f"rust manifest version {version!r} must sort above legacy {legacy_version!r}"
        )

    port = rust_fields.get("service_port", "")
    if port == LEGACY_SERVICE_PORT:
        errors.append("rust manifest service_port must differ from legacy 8998")
    try:
        port_number = int(port)
    except ValueError:
        errors.append(f"rust manifest service_port is not numeric: {port!r}")
    else:
        if not (1 <= port_number <= 65535):
            errors.append(f"rust manifest service_port out of range: {port}")

    entry = rust_fields.get("desktop_applaunchname", "")
    if not entry.startswith(f"{appname}."):
        errors.append(
            f"rust desktop_applaunchname {entry!r} must be scoped to appid {appname!r}"
        )
    if entry == LEGACY_DESKTOP_ENTRY:
        errors.append("rust desktop_applaunchname must differ from legacy application entry")


def _check_repo_package_sources(
    repo: Path, rust_fields: dict[str, str], errors: list[str]
) -> None:
    """D25: Rust ui/config and lifecycle scripts must match manifest appid/port."""
    port = rust_fields.get("service_port", "")
    entry = rust_fields.get("desktop_applaunchname", "")

    rust_ui_source = repo / RUST_UI_CONFIG_REL
    if not rust_ui_source.is_file():
        errors.append(f"missing rust ui/config source: {rust_ui_source}")
    else:
        try:
            parsed = json.loads(rust_ui_source.read_text(encoding="utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            errors.append(f"rust ui/config source invalid JSON: {exc}")
        else:
            apps = parsed.get(".url") if isinstance(parsed, dict) else None
            if not isinstance(apps, dict) or entry not in apps:
                errors.append(
                    f"rust ui/config source missing entry {entry!r}"
                )
            else:
                cfg = apps[entry]
                if isinstance(cfg, dict) and str(cfg.get("port")) != port:
                    errors.append(
                        f"rust ui/config port {cfg.get('port')!r} != manifest service_port {port!r}"
                    )

    # Lifecycle scripts must target the new appid/port and never stop the old Python service.
    legacy_path_pattern = re.compile(
        r"@(?:appdata|appcenter)/guangyapan(?![A-Za-z0-9_-])|/var/apps/guangyapan(?![A-Za-z0-9_-])|systemctl stop guangyapan(?![A-Za-z0-9_-])"
    )
    cmd_dir = repo / "packaging" / "rust" / "cmd"
    for script in sorted(cmd_dir.iterdir()):
        if not script.is_file():
            continue
        text = script.read_text(encoding="utf-8", errors="replace")
        if legacy_path_pattern.search(text):
            errors.append(
                f"packaging/rust/cmd/{script.name}: references legacy guangyapan appid/path"
            )
        if "main.py" in text:
            errors.append(
                f"packaging/rust/cmd/{script.name}: references legacy Python main.py cleanup"
            )
        if "pkill" in text or "fuser" in text:
            errors.append(
                f"packaging/rust/cmd/{script.name}: broadcast stop/pkill/fuser is forbidden"
            )
    main_script = cmd_dir / "main"
    if main_script.is_file():
        main_text = main_script.read_text(encoding="utf-8", errors="replace")
        default_port_patterns = [
            f'APP_PORT="${{APP_PORT:-{port}}}"',
            f"APP_PORT={port}",
        ]
        if not any(pattern in main_text for pattern in default_port_patterns):
            errors.append(
                f"packaging/rust/cmd/main: default APP_PORT does not match manifest service_port {port}"
            )
        if "export PORT=" not in main_text:
            errors.append("packaging/rust/cmd/main: does not export PORT to the binary")


def _expected_manifest_bytes(
    repo_fields: dict[str, str], contract: dict[str, Any]
) -> bytes:
    version = repo_fields["version"]
    changelog_text = repo_fields.get(
        "changelog", f"{version}: 稳定性、并发安全与 Web 访问密码增强版本。"
    )
    values: dict[str, str] = {
        key: repo_fields[key]
        for key in MANIFEST_ORDER
        if key not in ("arch", "platform", "changelog")
    }
    values.update(
        {
            "arch": contract["arch"],
            "platform": contract["platform"],
            "changelog": f"[{contract['upper']} 架构] {changelog_text}",
        }
    )
    return "".join(
        f'{key}="{values[key]}"\n' for key in MANIFEST_ORDER
    ).encode("utf-8")


def _diff_manifest(expected: bytes, actual: bytes, errors: list[str]) -> None:
    if b"\r" in actual:
        errors.append("manifest: contains CR bytes (must be LF-only)")
    if not actual.endswith(b"\n"):
        errors.append("manifest: missing trailing newline")
    try:
        actual_text = actual.decode("utf-8")
    except UnicodeDecodeError as exc:
        errors.append(f"manifest: not valid UTF-8: {exc}")
        return
    expected_entries = _manifest_entries(expected.decode("utf-8"))
    actual_entries = _manifest_entries(actual_text)
    expected_dict = dict(expected_entries)
    actual_dict = dict(actual_entries)
    if [k for k, _ in expected_entries] != [k for k, _ in actual_entries]:
        errors.append("manifest: field order or field set mismatch")
    for key, value in expected_dict.items():
        if key not in actual_dict:
            errors.append(f"manifest: missing field: {key}")
        elif actual_dict[key] != value:
            errors.append(
                f"manifest: value mismatch for {key}: expected {value!r}, "
                f"got {actual_dict[key]!r}"
            )
    for key in actual_dict:
        if key not in expected_dict:
            errors.append(f"manifest: unexpected field: {key}")
    if actual != expected and not errors:
        errors.append("manifest: raw bytes differ from expected rendering")


def _read_tar(
    source: Path | bytes, label: str, errors: list[str]
) -> dict[str, TarEntry]:
    entries: dict[str, TarEntry] = {}
    try:
        with contextlib.ExitStack() as stack:
            if isinstance(source, bytes):
                tar = stack.enter_context(
                    tarfile.open(fileobj=io.BytesIO(source), mode="r:gz")
                )
            else:
                tar = stack.enter_context(tarfile.open(source, mode="r:gz"))
            for member in tar.getmembers():
                raw_name = member.name
                if raw_name.startswith("/") or "\\" in raw_name:
                    errors.append(
                        f"{label}: unsafe absolute/backslash path: {raw_name!r}"
                    )
                    continue
                parts = [
                    part for part in raw_name.split("/") if part not in ("", ".")
                ]
                if ".." in parts:
                    errors.append(f"{label}: unsafe parent path: {raw_name!r}")
                    continue
                name = raw_name.rstrip("/")
                if not name:
                    errors.append(f"{label}: empty entry name")
                    continue
                if name in entries:
                    errors.append(f"{label}: duplicate entry: {name}")
                    continue
                if member.isdir():
                    kind = "dir"
                elif member.isfile():
                    kind = "file"
                else:
                    kind = "other"
                data = b""
                if kind == "file":
                    handle = tar.extractfile(member)
                    data = handle.read() if handle is not None else b""
                entries[name] = TarEntry(
                    name=name,
                    kind=kind,
                    mode=member.mode & 0o7777,
                    uid=member.uid,
                    gid=member.gid,
                    uname=member.uname,
                    gname=member.gname,
                    data=data,
                )
    except (tarfile.TarError, OSError, EOFError) as exc:
        errors.append(f"{label}: cannot read gzip tar archive: {exc}")
    return entries


def _is_root(entry: TarEntry) -> bool:
    return (entry.uid, entry.gid, entry.uname, entry.gname) == (
        0,
        0,
        "root",
        "root",
    )


def _check_elf(data: bytes, expected_machine: int, label: str, errors: list[str]) -> None:
    if len(data) < 64:
        errors.append(f"{label}: too small to be a 64-bit ELF executable")
        return
    if data[:4] != b"\x7fELF":
        errors.append(f"{label}: not an ELF binary (old/non-Rust artifact?)")
        return
    if data[4] != 2:
        errors.append(f"{label}: not a 64-bit ELF (EI_CLASS={data[4]})")
        return
    if data[5] != 1:
        errors.append(f"{label}: not little-endian ELF (EI_DATA={data[5]})")
        return
    (
        e_type,
        e_machine,
        _e_version,
        e_entry,
        _e_phoff,
        _e_shoff,
        _e_flags,
        _e_ehsize,
        e_phentsize,
        e_phnum,
        _e_shentsize,
        _e_shnum,
        _e_shstrndx,
    ) = struct.unpack_from("<HHIQQQIHHHHHH", data, 16)
    if e_type not in (2, 3):  # ET_EXEC or ET_DYN (PIE)
        errors.append(f"{label}: unexpected ELF type {e_type}")
    if e_machine != expected_machine:
        errors.append(
            f"{label}: ELF machine mismatch: expected {expected_machine}, got {e_machine}"
        )
    if e_entry == 0:
        errors.append(f"{label}: ELF entry point is zero")
    if e_phnum == 0 or e_phentsize == 0:
        errors.append(f"{label}: ELF has no program headers (not loadable)")


def _check_text_entry(
    entry: TarEntry | None, label: str, errors: list[str]
) -> bytes:
    if entry is None:
        return b""
    data = entry.data
    if b"\r" in data:
        errors.append(f"{label}: contains CR bytes (must be LF-only)")
    try:
        data.decode("utf-8")
    except UnicodeDecodeError as exc:
        errors.append(f"{label}: not valid UTF-8: {exc}")
    return data


def _repo_config_files(repo: Path, errors: list[str]) -> list[str]:
    config_dir = repo / "config"
    if not config_dir.is_dir():
        errors.append(f"repo missing config directory: {config_dir}")
        return []
    names = sorted(path.name for path in config_dir.iterdir() if path.is_file())
    if not names:
        errors.append("repo config directory contains no files")
    return names


def _expected_app_entries() -> dict[str, int]:
    expected: dict[str, int] = {
        "guangyapan-rs": 0o755,
        "config.example.json": 0o644,
        "ui/config": 0o644,
        "icon.png": 0o644,
        "favicon.ico": 0o644,
    }
    for name in UI_IMAGE_NAMES:
        expected[f"ui/images/{name}"] = 0o644
    return expected


def _check_bash_syntax(
    cmd_blobs: dict[str, bytes], errors: list[str]
) -> None:
    bash = shutil.which("bash")
    if bash is None:
        errors.append("bash is required to syntax-check cmd/* lifecycle scripts")
        return
    with tempfile.TemporaryDirectory(prefix="gyp_fpk_bash_") as temp_dir:
        for name, data in cmd_blobs.items():
            target = Path(temp_dir) / name
            target.write_bytes(data)
            try:
                result = subprocess.run(
                    [bash, "-n", target.as_posix()],
                    capture_output=True,
                    text=True,
                    encoding="utf-8",
                    errors="replace",
                    timeout=15,
                )
            except (OSError, subprocess.TimeoutExpired) as exc:
                errors.append(f"bash -n failed to run for cmd/{name}: {exc}")
                continue
            if result.returncode != 0:
                errors.append(
                    f"cmd/{name} failed bash -n: {result.stderr.strip()}"
                )


def _host_machine() -> str:
    machine = platform.machine().lower()
    if machine in ("x86_64", "amd64"):
        return "x86_64"
    if machine in ("aarch64", "arm64"):
        return "aarch64"
    return machine


def _write_tar_files(
    root: Path, entries: dict[str, TarEntry], selected: set[str] | None = None
) -> None:
    for name, entry in entries.items():
        if entry.kind != "file":
            continue
        if selected is not None and name not in selected:
            continue
        target = root / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(entry.data)
        os.chmod(target, entry.mode)


def _proc_listen_addresses(port: int) -> list[str]:
    """Return local_address hex fields listening on TCP port from /proc/net/tcp."""
    hex_port = f"{port:04X}"
    hits: list[str] = []
    for proc_file in ("/proc/net/tcp", "/proc/net/tcp6"):
        try:
            lines = Path(proc_file).read_text(encoding="utf-8").splitlines()
        except OSError:
            continue
        for line in lines[1:]:
            fields = line.split()
            if len(fields) < 4 or fields[3] != "0A":
                continue
            local = fields[1]
            if local.rsplit(":", 1)[-1].upper() == hex_port:
                hits.append(local[:-5].upper())
    return hits


def _lan_ipv4_addresses() -> list[str]:
    """Best-effort non-loopback IPv4 addresses of this host for LAN reachability."""
    addresses: set[str] = set()
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
            sock.connect(("192.0.2.1", 80))
            addresses.add(sock.getsockname()[0])
    except OSError:
        pass
    try:
        for info in socket.getaddrinfo(socket.gethostname(), None, socket.AF_INET):
            addresses.add(str(info[4][0]))
    except OSError:
        pass
    return sorted(ip for ip in addresses if not ip.startswith("127."))


def _http_get_json(port: int, path: str) -> dict[str, Any]:
    with socket.create_connection(("127.0.0.1", port), timeout=3) as conn:
        conn.sendall(
            f"GET {path} HTTP/1.0\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n".encode(
                "ascii"
            )
        )
        chunks: list[bytes] = []
        while True:
            chunk = conn.recv(4096)
            if not chunk:
                break
            chunks.append(chunk)
    raw = b"".join(chunks)
    head, sep, body = raw.partition(b"\r\n\r\n")
    if not sep:
        raise ValueError(f"HTTP response for {path} has no header separator: {raw[:80]!r}")
    first_line = head.split(b"\r\n", 1)[0]
    status = first_line.split()
    if len(status) < 2 or status[1] != b"200":
        raise ValueError(f"HTTP {path} returned {first_line!r}")
    payload = json.loads(body.decode("utf-8"))
    if not isinstance(payload, dict):
        raise ValueError(f"HTTP {path} did not return a JSON object")
    return payload


def _smoke_start(
    cmd_entries: dict[str, TarEntry],
    app_entries: dict[str, TarEntry],
    target: str,
    contract: dict[str, Any],
    service_port: int,
    expected_version: str,
    errors: list[str],
    notes: list[str],
) -> None:
    target_machine = contract["host_machine"]
    if os.name == "nt" or _host_machine() != target_machine:
        notes.append(
            f"smoke start skipped: host {platform.machine()} cannot execute {target} payload"
        )
        return
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
        probe.settimeout(0.5)
        if probe.connect_ex(("127.0.0.1", service_port)) == 0:
            errors.append(
                f"smoke start: port {service_port} is already in use; refusing ambiguous startup test"
            )
            return
    with tempfile.TemporaryDirectory(prefix="gyp_fpk_smoke_") as temp_dir:
        root = Path(temp_dir)
        target_dir = root / "target"
        var_dir = root / "var"
        target_dir.mkdir()
        var_dir.mkdir()
        _write_tar_files(
            root, cmd_entries, {f"cmd/{name}" for name in REQUIRED_CMD_FILES}
        )
        _write_tar_files(target_dir, app_entries)
        main_script = root / "cmd" / "main"
        if not main_script.is_file():
            errors.append("smoke start: cmd/main was not extracted")
            return
        env = dict(os.environ)
        env["TRIM_APPDEST"] = str(target_dir)
        env["TRIM_PKGVAR"] = str(var_dir)
        # Verify the build-time injected package version; do not let an
        # ambient runtime override mask a missing packaging injection.
        for key in (
            "PORT",
            "APP_PORT",
            "BIND_ADDR",
            "CONFIG_PATH",
            "GYP_RUNTIME_VERSION",
        ):
            env.pop(key, None)

        binary_path = target_dir / "guangyapan-rs"
        try:
            version_proc = subprocess.run(
                [str(binary_path), "--version"],
                env=env,
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                timeout=15,
            )
        except (OSError, subprocess.TimeoutExpired) as exc:
            errors.append(f"smoke start: packaged binary --version failed: {exc}")
        else:
            version_text = (version_proc.stdout or "").strip()
            if version_proc.returncode != 0 or expected_version not in version_text:
                errors.append(
                    "smoke start: packaged binary --version missing manifest version "
                    f"{expected_version!r}; exit={version_proc.returncode} "
                    f"stdout={version_text!r} stderr={version_proc.stderr.strip()!r}"
                )
            if expected_version != "1.2.19" and "1.2.19" in version_text:
                errors.append(
                    f"smoke start: packaged binary --version still reports legacy 1.2.19: {version_text!r}"
                )

        def run_main(
            action: str, extra_env: dict[str, str] | None = None
        ) -> subprocess.CompletedProcess[str]:
            run_env = dict(env)
            if extra_env:
                run_env.update(extra_env)
            return subprocess.run(
                ["bash", main_script.as_posix(), action],
                cwd=str(root),
                env=run_env,
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                timeout=40,
            )

        initial_started = False
        try:
            start = run_main("start")
            if start.returncode != 0 or "启动成功" not in start.stdout:
                log_tail = ""
                log_file = var_dir / "info.log"
                if log_file.is_file():
                    log_tail = log_file.read_text(
                        encoding="utf-8", errors="replace"
                    )[-2000:]
                errors.append(
                    "smoke start: cmd/main start failed "
                    f"(exit {start.returncode}); stdout={start.stdout.strip()!r} "
                    f"stderr={start.stderr.strip()!r} log={log_tail!r}"
                )
            else:
                initial_started = True
                status = run_main("status")
                if status.returncode != 0:
                    errors.append(
                        "smoke start: cmd/main status failed after start "
                        f"(exit {status.returncode}); stdout={status.stdout.strip()!r}"
                    )
                listen = _proc_listen_addresses(service_port)
                if "00000000" not in listen:
                    errors.append(
                        "smoke start: default BIND_ADDR did not listen on 0.0.0.0 "
                        f"for port {service_port}; /proc/net/tcp={listen!r}"
                    )
                # D47: legacy AppLogger persists structured logs to app.log in
                # the config directory (info.log is only process stdout/stderr).
                log_file = var_dir / "app.log"
                init_line = ""
                for _ in range(20):
                    if log_file.is_file():
                        for line in log_file.read_text(
                            encoding="utf-8", errors="replace"
                        ).splitlines():
                            if "光鸭网盘客户端核心引擎初始化" in line:
                                init_line = line
                                break
                    if init_line:
                        break
                    time.sleep(0.1)
                if f"版本: {expected_version}" not in init_line:
                    errors.append(
                        "smoke start: startup log init line missing manifest version "
                        f"{expected_version!r}; line={init_line!r}"
                    )
                if expected_version != "1.2.19" and "1.2.19" in init_line:
                    errors.append(
                        f"smoke start: startup log init line still reports legacy 1.2.19: {init_line!r}"
                    )
                try:
                    settings = _http_get_json(service_port, "/api/settings")
                except (OSError, ValueError, json.JSONDecodeError) as exc:
                    errors.append(f"smoke start: GET /api/settings failed: {exc}")
                else:
                    if settings.get("version") != expected_version:
                        errors.append(
                            "smoke start: /api/settings version expected "
                            f"{expected_version!r}, got {settings.get('version')!r}"
                        )
                lan_ok = False
                for ip in _lan_ipv4_addresses():
                    try:
                        with socket.create_connection((ip, service_port), timeout=1):
                            lan_ok = True
                            break
                    except OSError:
                        continue
                if lan_ok:
                    notes.append(
                        f"smoke start: LAN IPv4 reachable on port {service_port}"
                    )
                else:
                    notes.append(
                        "smoke start: no non-loopback IPv4 reachable; 0.0.0.0 bind verified via /proc"
                    )
                run_main("stop")
                # Explicit loopback override must bind 127.0.0.1 only.
                loop_start = run_main("start", {"BIND_ADDR": "127.0.0.1"})
                if loop_start.returncode != 0:
                    errors.append(
                        "smoke start: BIND_ADDR=127.0.0.1 start failed: "
                        f"{loop_start.stdout.strip()!r} {loop_start.stderr.strip()!r}"
                    )
                else:
                    loop_listen = _proc_listen_addresses(service_port)
                    if "0100007F" not in loop_listen or "00000000" in loop_listen:
                        errors.append(
                            "smoke start: BIND_ADDR=127.0.0.1 did not bind loopback only; "
                            f"/proc/net/tcp={loop_listen!r}"
                        )
                    loop_status = run_main("status")
                    if loop_status.returncode != 0:
                        errors.append(
                            "smoke start: status failed with BIND_ADDR=127.0.0.1"
                        )
        except (OSError, subprocess.TimeoutExpired) as exc:
            errors.append(f"smoke start: cmd/main start error: {exc}")
        finally:
            with contextlib.suppress(OSError, subprocess.TimeoutExpired):
                run_main("stop")
            pid_file = var_dir / "app.pid"
            if pid_file.is_file():
                try:
                    pid = int(pid_file.read_text(encoding="utf-8").strip())
                except ValueError:
                    pid = 0
                if pid > 0:
                    with contextlib.suppress(OSError):
                        os.kill(pid, 9)
        if initial_started and not errors:
            notes.append(
                "smoke start: cmd/main start/status/stop succeeded against the packaged ELF payload"
            )


def verify(
    repo: Path,
    arch: str,
    target: str,
    fpk: Path,
    binary: Path,
    smoke_start: bool,
) -> tuple[list[str], list[str]]:
    errors: list[str] = []
    notes: list[str] = []
    contract = ARCH_CONTRACT.get(arch)
    if contract is None:
        return [f"unknown arch {arch!r} (expected x86_64 or arm)"], notes
    if target != contract["target"]:
        errors.append(
            f"target mismatch: arch {arch} requires {contract['target']}, got {target}"
        )

    legacy_manifest_path = repo / "manifest"
    if not legacy_manifest_path.is_file():
        return [f"legacy repo manifest not found: {legacy_manifest_path}"], notes
    legacy_fields = _parse_manifest(
        legacy_manifest_path.read_text(encoding="utf-8")
    )
    rust_manifest_path = repo / RUST_MANIFEST_REL
    if not rust_manifest_path.is_file():
        return [f"rust manifest not found: {rust_manifest_path}"], notes
    repo_fields = _parse_manifest(
        rust_manifest_path.read_text(encoding="utf-8")
    )
    repo_required = [
        key
        for key in MANIFEST_ORDER
        if key not in ("arch", "platform", "changelog")
    ]
    missing_repo_fields = [
        key for key in repo_required if key not in repo_fields
    ]
    if missing_repo_fields:
        return [
            f"rust manifest missing fields: {', '.join(missing_repo_fields)}"
        ], notes
    version = repo_fields["version"]
    if not version:
        return ["rust manifest version is empty"], notes
    _check_manifest_identity(repo_fields, legacy_fields, errors)
    _check_repo_package_sources(repo, repo_fields, errors)
    expected_fpk_name = f"guangyapan-{version}-{arch}.fpk"
    if fpk.name != expected_fpk_name:
        errors.append(
            f"FPK filename mismatch: expected {expected_fpk_name}, got {fpk.name}"
        )
    if not fpk.is_file():
        errors.append(f"FPK not found: {fpk}")
        return errors, notes

    if not binary.is_file():
        errors.append(f"built binary not found: {binary}")
        return errors, notes
    binary_bytes = binary.read_bytes()
    _check_elf(
        binary_bytes, contract["elf_machine"], f"built binary {binary.name}", errors
    )

    outer = _read_tar(fpk, "FPK", errors)
    if not outer:
        return errors, notes

    config_names = _repo_config_files(repo, errors)
    expected_outer: dict[str, tuple[str, int]] = {
        "cmd": ("dir", 0o755),
        "config": ("dir", 0o755),
        "app.tgz": ("file", 0o644),
        "manifest": ("file", 0o644),
        "ICON.PNG": ("file", 0o644),
        "ICON_256.PNG": ("file", 0o644),
        "icon.png": ("file", 0o644),
    }
    for name in REQUIRED_CMD_FILES:
        expected_outer[f"cmd/{name}"] = ("file", 0o755)
    for name in config_names:
        expected_outer[f"config/{name}"] = ("file", 0o644)

    for name in sorted(set(expected_outer) - set(outer)):
        errors.append(f"outer: missing entry: {name}")
    for name in sorted(set(outer) - set(expected_outer)):
        errors.append(f"outer: unexpected entry: {name}")

    for name, entry in sorted(outer.items()):
        if not _is_root(entry):
            errors.append(
                f"outer {name}: owner expected 0:0 root:root, got "
                f"{entry.uid}:{entry.gid} {entry.uname}:{entry.gname}"
            )
        expected = expected_outer.get(name)
        if expected is None:
            continue
        expected_kind, expected_mode = expected
        if entry.kind != expected_kind:
            errors.append(
                f"outer {name}: type expected {expected_kind}, got {entry.kind}"
            )
        if entry.mode != expected_mode:
            errors.append(
                f"outer {name}: mode expected {oct(expected_mode)}, got {oct(entry.mode)}"
            )

    expected_manifest = _expected_manifest_bytes(repo_fields, contract)
    manifest_entry = outer.get("manifest")
    if manifest_entry is not None:
        _diff_manifest(expected_manifest, manifest_entry.data, errors)
        try:
            actual_manifest_text = manifest_entry.data.decode("utf-8")
        except UnicodeDecodeError:
            actual_manifest_text = ""
        if actual_manifest_text:
            _check_manifest_identity(
                _parse_manifest(actual_manifest_text), legacy_fields, errors
            )
    else:
        errors.append("outer: missing manifest")

    icon_bytes = (repo / "icon.png").read_bytes()
    for icon_name in ICON_ENTRIES:
        entry = outer.get(icon_name)
        if entry is not None and entry.data != icon_bytes:
            errors.append(f"outer {icon_name}: bytes differ from repo icon.png")

    cmd_blobs: dict[str, bytes] = {}
    for name in REQUIRED_CMD_FILES:
        entry = outer.get(f"cmd/{name}")
        if entry is None:
            continue
        data = _check_text_entry(entry, f"outer cmd/{name}", errors)
        cmd_blobs[name] = data
        first_line = data.split(b"\n", 1)[0]
        if not first_line.startswith(b"#!") or b"bash" not in first_line:
            errors.append(f"outer cmd/{name}: missing bash shebang")
        hits = _python_tool_commands(data)
        if hits:
            errors.append(
                f"outer cmd/{name}: invokes Python tooling: {hits}"
            )
        source = repo / "packaging" / "rust" / "cmd" / name
        if source.is_file():
            expected_src = _normalise_lf(source.read_bytes())
            if data != expected_src:
                errors.append(
                    f"outer cmd/{name}: content differs from LF-normalised {source}"
                )
        else:
            errors.append(f"repo missing lifecycle script source: {source}")
    if "main" in cmd_blobs and b"guangyapan-rs" not in cmd_blobs["main"]:
        errors.append("outer cmd/main: does not reference guangyapan-rs entrypoint")
    if "main" in cmd_blobs and b"nohup" not in cmd_blobs["main"]:
        errors.append("outer cmd/main: missing nohup launch entry")
    if "main" in cmd_blobs:
        main_text = cmd_blobs["main"].decode("utf-8", errors="replace")
        manifest_port = repo_fields.get("service_port", "")
        default_port_patterns = [
            f'APP_PORT="${{APP_PORT:-{manifest_port}}}"',
            f"APP_PORT={manifest_port}",
        ]
        if not any(pattern in main_text for pattern in default_port_patterns):
            errors.append(
                "outer cmd/main: default APP_PORT does not match manifest "
                f"service_port {manifest_port}"
            )
        if "export PORT=" not in main_text:
            errors.append("outer cmd/main: does not export PORT to the binary")
    _check_bash_syntax(cmd_blobs, errors)

    for name in config_names:
        entry = outer.get(f"config/{name}")
        if entry is None:
            continue
        data = _check_text_entry(entry, f"outer config/{name}", errors)
        source = repo / "config" / name
        expected_src = _normalise_lf(source.read_bytes())
        if data != expected_src:
            errors.append(
                f"outer config/{name}: content differs from LF-normalised {source}"
            )

    app_entry = outer.get("app.tgz")
    app_entries: dict[str, TarEntry] = {}
    if app_entry is None:
        errors.append("outer: missing app.tgz")
    else:
        app_entries = _read_tar(app_entry.data, "app.tgz", errors)

    expected_app = _expected_app_entries()
    for name in sorted(set(expected_app) - set(app_entries)):
        errors.append(f"app.tgz: missing entry: {name}")
    for name in sorted(set(app_entries) - set(expected_app)):
        errors.append(f"app.tgz: unexpected entry: {name}")
    for name, entry in sorted(app_entries.items()):
        if not _is_root(entry):
            errors.append(
                f"app.tgz {name}: owner expected 0:0 root:root, got "
                f"{entry.uid}:{entry.gid} {entry.uname}:{entry.gname}"
            )
        if entry.kind != "file":
            errors.append(f"app.tgz {name}: expected regular file, got {entry.kind}")
        expected_mode = expected_app.get(name, 0o644)
        if entry.mode != expected_mode:
            errors.append(
                f"app.tgz {name}: mode expected {oct(expected_mode)}, got {oct(entry.mode)}"
            )
        base = name.rsplit("/", 1)[-1]
        if name.endswith((".py", ".sh")) or base == "main.py":
            errors.append(f"app.tgz: unexpected Python payload file: {name}")
        if base == "config.json":
            errors.append(f"app.tgz: runtime config.json must never be bundled: {name}")

    payload_binary = app_entries.get("guangyapan-rs")
    if payload_binary is None:
        errors.append("app.tgz: missing guangyapan-rs executable")
    else:
        if payload_binary.data != binary_bytes:
            errors.append(
                "app.tgz guangyapan-rs: payload bytes differ from --binary input"
            )
        _check_elf(
            payload_binary.data,
            contract["elf_machine"],
            "app.tgz guangyapan-rs",
            errors,
        )

    config_example = app_entries.get("config.example.json")
    if config_example is not None:
        data = _check_text_entry(
            config_example, "app.tgz config.example.json", errors
        )
        if not data.endswith(b"\n"):
            errors.append("app.tgz config.example.json: missing trailing newline")
        try:
            parsed = json.loads(data.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            errors.append(f"app.tgz config.example.json: invalid JSON: {exc}")
        else:
            if not isinstance(parsed, dict):
                errors.append("app.tgz config.example.json: top-level is not an object")
            else:
                for key in SECRET_KEYS:
                    if key in parsed and parsed[key] != "":
                        errors.append(
                            "app.tgz config.example.json: leaks non-empty secret field: "
                            f"{key}"
                        )

    rust_entry = repo_fields.get("desktop_applaunchname", "")
    rust_port = repo_fields.get("service_port", "")
    ui_config = app_entries.get("ui/config")
    if ui_config is not None:
        data = _check_text_entry(ui_config, "app.tgz ui/config", errors)
        try:
            parsed_ui = json.loads(data.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            errors.append(f"app.tgz ui/config: invalid JSON: {exc}")
        else:
            apps = parsed_ui.get(".url") if isinstance(parsed_ui, dict) else None
            if not isinstance(apps, dict) or rust_entry not in apps:
                errors.append(
                    f"app.tgz ui/config: missing {rust_entry} entrypoint"
                )
            elif LEGACY_DESKTOP_ENTRY in apps:
                errors.append(
                    "app.tgz ui/config: must not carry legacy guangyapan.Application entrypoint"
                )
            else:
                entry_cfg = apps.get(rust_entry)
                if not isinstance(entry_cfg, dict):
                    errors.append(
                        f"app.tgz ui/config: {rust_entry} entry is not an object"
                    )
                elif str(entry_cfg.get("port")) != rust_port:
                    errors.append(
                        "app.tgz ui/config: port mismatch with rust manifest "
                        f"service_port {rust_port!r} (got {entry_cfg.get('port')!r})"
                    )

    payload_icon = app_entries.get("icon.png")
    if payload_icon is not None and payload_icon.data != icon_bytes:
        errors.append("app.tgz icon.png: bytes differ from repo icon.png")
    favicon_path = repo / "favicon.ico"
    payload_favicon = app_entries.get("favicon.ico")
    if (
        favicon_path.is_file()
        and payload_favicon is not None
        and payload_favicon.data != favicon_path.read_bytes()
    ):
        errors.append("app.tgz favicon.ico: bytes differ from repo favicon.ico")
    ui_image_entries = [
        name for name in app_entries if name.startswith("ui/images/")
    ]
    if len(ui_image_entries) != len(UI_IMAGE_NAMES):
        errors.append(
            "app.tgz ui/images: entry count expected "
            f"{len(UI_IMAGE_NAMES)}, got {len(ui_image_entries)}"
        )
    # D28: the Rust payload must ship the same multi-resolution icons as the
    # installed Python package (16/32/48/64/128/256/512), not a flattened copy
    # of the 256px icon.png. Special `{0}` aliases stay the official icon.png.
    for size in (16, 32, 48, 64, 128, 256, 512):
        expected_sized = icon_bytes
        for candidate in (
            repo / f"icon-{size}.png",
            repo / "guangyapan" / f"icon-{size}.png",
            repo / "ui" / "images" / f"icon_{size}.png",
            repo / "ui" / "images" / f"{size}.png",
        ):
            if candidate.is_file():
                expected_sized = candidate.read_bytes()
                break
        for image_name in (f"{size}.png", f"icon_{size}.png", f"icon-{size}.png"):
            entry = app_entries.get(f"ui/images/{image_name}")
            if entry is not None and entry.data != expected_sized:
                errors.append(
                    f"app.tgz ui/images/{image_name}: bytes differ from canonical "
                    f"{size}px icon"
                )
    for special in (
        "icon_{0}.png",
        "{0}.png",
        "icon-{0}.png",
        "0.png",
        "icon_0.png",
        "icon.png",
    ):
        entry = app_entries.get(f"ui/images/{special}")
        if entry is not None and entry.data != icon_bytes:
            errors.append(
                f"app.tgz ui/images/{special}: bytes differ from repo icon.png"
            )

    if smoke_start:
        try:
            service_port = int(rust_port)
        except ValueError:
            errors.append(f"rust manifest service_port is not numeric: {rust_port!r}")
        else:
            _smoke_start(
                outer,
                app_entries,
                target,
                contract,
                service_port,
                version,
                errors,
                notes,
            )

    return errors, notes


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", required=True, help="repository root")
    parser.add_argument("--arch", required=True, choices=["x86_64", "arm"])
    parser.add_argument(
        "--target",
        required=True,
        choices=["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"],
    )
    parser.add_argument("--fpk", required=True, help="path to the built FPK")
    parser.add_argument(
        "--binary", required=True, help="path to the rust binary packaged in the FPK"
    )
    parser.add_argument(
        "--smoke-start",
        action="store_true",
        help="run cmd/main start/status/stop when host matches target architecture",
    )
    args = parser.parse_args(argv)

    errors, notes = verify(
        repo=Path(args.repo).resolve(),
        arch=args.arch,
        target=args.target,
        fpk=Path(args.fpk).resolve(),
        binary=Path(args.binary).resolve(),
        smoke_start=args.smoke_start,
    )
    for note in notes:
        print(f"NOTE: {note}")
    if errors:
        print(f"FAIL: {len(errors)} packaging verification error(s):", file=sys.stderr)
        for error in errors:
            print(f"  - {error}", file=sys.stderr)
        return 1
    print(
        f"PASS: FPK verified (arch={args.arch}, target={args.target}, "
        f"file={Path(args.fpk).name})"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
