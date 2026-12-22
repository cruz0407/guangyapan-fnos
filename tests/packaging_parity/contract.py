"""Reusable packaging contract checks shared by unittest and the parity runner."""

from __future__ import annotations

import json
import re
import secrets
from pathlib import Path
from typing import Any

from . import harness, reference

ARCH_EXPECT = {
    "x86_64": {"platform": "x86", "arch": "x86_64", "upper": "X86_64"},
    "arm": {"platform": "arm", "arch": "arm64 aarch64 arm", "upper": "ARM"},
}

LEGACY_MANIFEST_ORDER = [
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

ICON_ENTRIES = ["ICON.PNG", "ICON_256.PNG", "icon.png"]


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


def is_root_owner(entry: reference.Entry) -> bool:
    return (entry.uid, entry.gid, entry.uname, entry.gname) == (
        0,
        0,
        "root",
        "root",
    )


def check_lf(data: bytes, label: str, errors: list[str]) -> None:
    if b"\r" in data:
        errors.append(f"CR byte leaked into {label}")


def check_config_example(data: bytes, errors: list[str]) -> None:
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError as exc:
        errors.append(f"config.example.json is not valid UTF-8: {exc}")
        return
    check_lf(data, "config.example.json", errors)
    if not data.endswith(b"\n"):
        errors.append("config.example.json missing trailing newline")
    try:
        cfg = json.loads(text)
    except json.JSONDecodeError as exc:
        errors.append(f"config.example.json is not valid JSON: {exc}")
        return
    if not isinstance(cfg, dict):
        errors.append("config.example.json top-level is not an object")
        return
    for key in SECRET_KEYS:
        if key in cfg and cfg[key] != "":
            errors.append(f"config.example.json leaks non-empty secret field: {key}")


def check_legacy_arch(
    fixture: str | Path, arch: str, work: str | Path
) -> dict[str, Any]:
    fixture = Path(fixture)
    work = Path(work)
    work.mkdir(parents=True, exist_ok=True)
    errors: list[str] = []
    version = harness.read_manifest_version(fixture)

    legacy_fpk = harness.run_legacy(fixture, arch)
    out_dir = work / f"new_{arch}"
    app_tgz_out = work / f"new_{arch}.app.tgz"
    harness.build_new(fixture, arch, out_dir, app_tgz_out=app_tgz_out)
    new_fpk = harness.fpk_path(out_dir, version, arch)
    if not new_fpk.is_file():
        errors.append(f"new packager did not write expected path: {new_fpk.name}")
        return {"ok": False, "errors": errors, "diffs": errors}
    if legacy_fpk.name != new_fpk.name:
        errors.append(
            f"output filename mismatch: legacy={legacy_fpk.name}, new={new_fpk.name}"
        )

    legacy = reference.read_fpk(legacy_fpk)
    new = reference.read_fpk(new_fpk)
    diffs = reference.diff_fpk(legacy, new)
    errors.extend(diffs)

    app = new.app or {}
    app_blobs = new.app_blobs or {}
    if not app:
        errors.append("new app.tgz has no entries")
    for name, entry in app.items():
        if not is_root_owner(entry):
            errors.append(
                f"app.tgz entry {name} owner is not 0:0 root:root "
                f"({entry.uid}:{entry.gid} {entry.uname}:{entry.gname})"
            )
        if entry.kind != "file":
            errors.append(f"app.tgz legacy payload unexpectedly has {entry.kind} entry: {name}")
        base = name.rsplit("/", 1)[-1]
        expected_mode = (
            0o755
            if (name.endswith((".py", ".sh")) or base == "main.py")
            else 0o644
        )
        if entry.mode != expected_mode:
            errors.append(
                f"app.tgz {name} mode expected {oct(expected_mode)}, got {oct(entry.mode)}"
            )
        if base == "config.json":
            errors.append(f"runtime config.json must never be bundled: {name}")
        if name.endswith((".py", ".sh")) or base == "main.py" or name == "ui/config":
            check_lf(app_blobs.get(name, b""), f"app.tgz:{name}", errors)
    if "config.example.json" not in app:
        errors.append("app.tgz missing config.example.json")
    else:
        check_config_example(app_blobs["config.example.json"], errors)

    for name, entry in new.outer.items():
        if not is_root_owner(entry):
            errors.append(
                f"outer entry {name} owner is not 0:0 root:root "
                f"({entry.uid}:{entry.gid} {entry.uname}:{entry.gname})"
            )
        if entry.kind == "dir":
            if entry.mode != 0o755:
                errors.append(f"outer dir {name} mode expected 0o755, got {oct(entry.mode)}")
        elif name.startswith("cmd/"):
            if entry.mode != 0o755:
                errors.append(f"outer {name} mode expected 0o755, got {oct(entry.mode)}")
            check_lf(new.outer_blobs.get(name, b""), f"outer:{name}", errors)
        elif entry.mode != 0o644:
            errors.append(f"outer {name} mode expected 0o644, got {oct(entry.mode)}")

    for cmd_name in harness.LEGACY_CMD_FILES:
        if f"cmd/{cmd_name}" not in new.outer:
            errors.append(f"outer package missing cmd/{cmd_name}")

    icon_bytes = (fixture / "icon.png").read_bytes()
    for icon_name in ICON_ENTRIES:
        if new.outer_blobs.get(icon_name) != icon_bytes:
            errors.append(f"outer {icon_name} bytes differ from repo icon.png")

    expected_config = sorted(
        path.name for path in (fixture / "config").iterdir() if path.is_file()
    )
    actual_config = sorted(
        name.split("/", 1)[1] for name in new.outer if name.startswith("config/")
    )
    if expected_config != actual_config:
        errors.append(
            f"outer config entries mismatch: expected {expected_config}, got {actual_config}"
        )

    emitted_app_bytes = app_tgz_out.read_bytes()
    if emitted_app_bytes != new.app_tgz_bytes:
        errors.append("emitted app.tgz bytes differ from app.tgz embedded in FPK")
    emitted_entries, _ = reference.read_tgz_file(app_tgz_out)
    errors.extend(
        f"emitted app.tgz: {item}"
        for item in reference.diff_entries(legacy.app or {}, emitted_entries)
    )

    fields = reference.parse_manifest_fields(new.manifest)
    if list(fields.keys()) != LEGACY_MANIFEST_ORDER:
        errors.append(
            f"manifest field order mismatch: {list(fields.keys())}"
        )
    repo_fields = reference.parse_manifest_fields(
        (fixture / "manifest").read_bytes()
    )
    for key in LEGACY_MANIFEST_ORDER:
        if key in ("arch", "platform", "changelog"):
            continue
        if fields.get(key) != repo_fields.get(key):
            errors.append(
                f"manifest {key} expected repo value {repo_fields.get(key)!r}, got {fields.get(key)!r}"
            )
    expected_arch = ARCH_EXPECT[arch]
    if fields.get("platform") != expected_arch["platform"]:
        errors.append(
            f"manifest platform expected {expected_arch['platform']!r}, got {fields.get('platform')!r}"
        )
    if fields.get("arch") != expected_arch["arch"]:
        errors.append(
            f"manifest arch expected {expected_arch['arch']!r}, got {fields.get('arch')!r}"
        )
    changelog = fields.get("changelog", "")
    if not changelog.startswith(f"[{expected_arch['upper']} 架构] "):
        errors.append(f"manifest changelog missing arch prefix: {changelog[:40]!r}")
    if fields.get("version") != version:
        errors.append(
            f"manifest version expected {version!r}, got {fields.get('version')!r}"
        )
    for key, expected in {
        "appname": "guangyapan",
        "service_port": "8998",
        "install_type": "root",
        "micro_app": "true",
        "disable_authorization_path": "true",
    }.items():
        if fields.get(key) != expected:
            errors.append(
                f"manifest {key} expected {expected!r}, got {fields.get(key)!r}"
            )
    check_lf(new.manifest, "manifest", errors)

    return {
        "ok": not errors,
        "errors": errors,
        "diffs": diffs,
        "version": version,
        "arch": arch,
        "outer_entries": len(new.outer),
        "app_entries": len(app),
        "manifest_fields": fields,
        "new_fpk": str(new_fpk),
        "legacy_fpk": str(legacy_fpk),
    }


def check_crlf_parity(
    base_fixture: str | Path, work: str | Path
) -> dict[str, Any]:
    base_fixture = Path(base_fixture)
    work = Path(work)
    work.mkdir(parents=True, exist_ok=True)
    errors: list[str] = []
    crlf_fixture = harness.copy_fixture(base_fixture, work / "crlf_fixture")
    targets = [
        "cmd/main",
        "cmd/install_callback",
        "ui/config",
        "guangyapan/ratelimit.py",
        "config.example.json",
        "manifest",
    ]
    for rel in targets:
        harness.convert_to_crlf(crlf_fixture / rel)

    version = harness.read_manifest_version(crlf_fixture)
    legacy_fpk = harness.run_legacy(crlf_fixture, "x86_64")
    out_dir = work / "new_crlf"
    app_tgz_out = work / "new_crlf.app.tgz"
    harness.build_new(crlf_fixture, "x86_64", out_dir, app_tgz_out=app_tgz_out)
    new_fpk = harness.fpk_path(out_dir, version, "x86_64")
    legacy = reference.read_fpk(legacy_fpk)
    new = reference.read_fpk(new_fpk)
    diffs = reference.diff_fpk(legacy, new)
    errors.extend(diffs)

    app_blobs = new.app_blobs or {}
    for name, data in app_blobs.items():
        base = name.rsplit("/", 1)[-1]
        if name.endswith((".py", ".sh")) or base == "main.py" or name == "ui/config":
            check_lf(data, f"CRLF fixture app.tgz:{name}", errors)
    for name, data in new.outer_blobs.items():
        if name == "manifest" or name.startswith(("cmd/", "config/")):
            check_lf(data, f"CRLF fixture outer:{name}", errors)

    def expected_lf(rel: str) -> bytes:
        raw = (base_fixture / rel).read_bytes()
        return raw.replace(b"\r\n", b"\n").replace(b"\r", b"\n")

    if app_blobs.get("ui/config") != expected_lf("ui/config"):
        errors.append("ui/config did not normalise to LF source bytes")
    if new.outer_blobs.get("cmd/main") != expected_lf("cmd/main"):
        errors.append("cmd/main did not normalise to LF source bytes")
    if app_blobs.get("config.example.json") != expected_lf("config.example.json"):
        errors.append("config.example.json did not normalise to LF canonical bytes")
    if app_blobs.get("guangyapan/ratelimit.py") != expected_lf("guangyapan/ratelimit.py"):
        errors.append("guangyapan/ratelimit.py did not normalise to LF source bytes")

    return {
        "ok": not errors,
        "errors": errors,
        "diffs": diffs,
        "inputs": targets,
    }


def check_rust_profile(
    fixture: str | Path,
    arch: str,
    work: str | Path,
    binary: str | Path | None = None,
) -> dict[str, Any]:
    fixture = Path(fixture)
    work = Path(work)
    work.mkdir(parents=True, exist_ok=True)
    errors: list[str] = []
    legacy_version = harness.read_manifest_version(fixture)
    version = harness.read_manifest_version(fixture, "rust")
    binary_path = (
        Path(binary)
        if binary is not None
        else harness.make_fake_binary(work / "fake" / "guangyapan-rs")
    )
    binary_bytes = binary_path.read_bytes()

    out_dir = work / f"rust_{arch}"
    app_tgz_out = work / f"rust_{arch}.app.tgz"
    harness.build_new(
        fixture,
        arch,
        out_dir,
        profile="rust",
        app_tgz_out=app_tgz_out,
        binary=binary_path,
        scripts=harness.RUST_CMD_DIR,
    )
    new_fpk = harness.fpk_path(out_dir, version, arch)
    new = reference.read_fpk(new_fpk)
    legacy_fpk = harness.run_legacy(fixture, arch)
    legacy = reference.read_fpk(legacy_fpk)

    # D25: Rust test package must carry its own independent package identity.
    rust_source_fields = reference.parse_manifest_fields(
        (fixture / "packaging" / "rust" / "manifest").read_bytes()
    )
    manifest_fields = reference.parse_manifest_fields(new.manifest)
    if list(manifest_fields.keys()) != LEGACY_MANIFEST_ORDER:
        errors.append(
            f"rust manifest field order mismatch: {list(manifest_fields.keys())}"
        )
    for key in LEGACY_MANIFEST_ORDER:
        if key in ("arch", "platform", "changelog"):
            continue
        if manifest_fields.get(key) != rust_source_fields.get(key):
            errors.append(
                f"rust manifest {key} expected packaging/rust/manifest value "
                f"{rust_source_fields.get(key)!r}, got {manifest_fields.get(key)!r}"
            )
    expected_arch = ARCH_EXPECT[arch]
    if manifest_fields.get("platform") != expected_arch["platform"]:
        errors.append("rust manifest platform mismatch")
    if manifest_fields.get("arch") != expected_arch["arch"]:
        errors.append("rust manifest arch mismatch")
    changelog = manifest_fields.get("changelog", "")
    if not changelog.startswith(f"[{expected_arch['upper']} 架构] "):
        errors.append("rust manifest changelog missing arch prefix")
    legacy_fields = reference.parse_manifest_fields(legacy.manifest)
    if legacy_fields.get("appname") != "guangyapan":
        errors.append("legacy manifest appname changed from guangyapan")
    if legacy_fields.get("version") != legacy_version:
        errors.append("legacy manifest version changed")
    if legacy_fields.get("service_port") != "8998":
        errors.append("legacy manifest service_port changed from 8998")
    if manifest_fields.get("appname") == legacy_fields.get("appname"):
        errors.append("rust manifest reuses legacy appname")
    if manifest_fields.get("version") == legacy_fields.get("version"):
        errors.append("rust manifest reuses legacy version")
    if manifest_fields.get("service_port") == legacy_fields.get("service_port"):
        errors.append("rust manifest reuses legacy service_port")
    if new.manifest == legacy.manifest:
        errors.append("rust manifest must differ from legacy manifest")
    if legacy_fpk.name != f"guangyapan-{legacy_version}-{arch}.fpk":
        errors.append("legacy FPK filename changed")

    app = new.app or {}
    app_blobs = new.app_blobs or {}
    binary_entry = app.get("guangyapan-rs")
    if binary_entry is None:
        errors.append("rust payload missing guangyapan-rs")
    else:
        if binary_entry.mode != 0o755:
            errors.append(
                f"guangyapan-rs mode expected 0o755, got {oct(binary_entry.mode)}"
            )
        if app_blobs.get("guangyapan-rs") != binary_bytes:
            errors.append("guangyapan-rs payload bytes differ from --binary input")
    for name, entry in app.items():
        if not is_root_owner(entry):
            errors.append(f"rust app.tgz entry {name} owner is not 0:0 root:root")
        if entry.kind != "file":
            errors.append(f"rust app.tgz has non-file entry: {name}")
        base = name.rsplit("/", 1)[-1]
        if base == "config.json":
            errors.append(f"rust payload must never bundle config.json: {name}")
        if name.endswith((".py", ".sh")) or base == "main.py":
            errors.append(f"rust payload unexpectedly contains Python file: {name}")
        expected_mode = 0o755 if base == "guangyapan-rs" else 0o644
        if entry.mode != expected_mode:
            errors.append(
                f"rust app.tgz {name} mode expected {oct(expected_mode)}, got {oct(entry.mode)}"
            )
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
        check_config_example(app_blobs["config.example.json"], errors)
    if "ui/config" in app:
        check_lf(app_blobs["ui/config"], "rust ui/config", errors)
        try:
            ui_cfg = json.loads(app_blobs["ui/config"].decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            errors.append(f"rust ui/config invalid JSON: {exc}")
        else:
            apps = ui_cfg.get(".url") if isinstance(ui_cfg, dict) else None
            entry = manifest_fields.get("desktop_applaunchname", "")
            port = manifest_fields.get("service_port", "")
            if not isinstance(apps, dict) or entry not in apps:
                errors.append(f"rust ui/config missing entrypoint {entry!r}")
            else:
                if str(apps[entry].get("port")) != port:
                    errors.append("rust ui/config port mismatches manifest service_port")
            if "guangyapan.Application" in (apps or {}):
                errors.append("rust ui/config leaks legacy guangyapan.Application entry")
        rust_ui_source = (
            (fixture / "packaging" / "rust" / "ui" / "config")
            .read_bytes()
            .replace(b"\r\n", b"\n")
            .replace(b"\r", b"\n")
        )
        if app_blobs["ui/config"] != rust_ui_source:
            errors.append("rust ui/config differs from packaging/rust/ui/config source")
    ui_images = [name for name in app if name.startswith("ui/images/")]
    if len(ui_images) != 27:
        errors.append(f"rust ui/images entry count expected 27, got {len(ui_images)}")
    # D28: match the installed Python package's multi-resolution ui/images
    # icons (16/32/48/64/128/256/512); `{0}` aliases stay the official icon.png.
    fixture_icon = (fixture / "icon.png").read_bytes()
    for size in (16, 32, 48, 64, 128, 256, 512):
        expected_sized = fixture_icon
        for candidate in (
            fixture / f"icon-{size}.png",
            fixture / "guangyapan" / f"icon-{size}.png",
            fixture / "ui" / "images" / f"icon_{size}.png",
            fixture / "ui" / "images" / f"{size}.png",
        ):
            if candidate.is_file():
                expected_sized = candidate.read_bytes()
                break
        for image_name in (f"{size}.png", f"icon_{size}.png", f"icon-{size}.png"):
            key = f"ui/images/{image_name}"
            if app_blobs.get(key) != expected_sized:
                errors.append(
                    f"rust {key} bytes do not match canonical {size}px repo icon"
                )
    for special in (
        "icon_{0}.png",
        "{0}.png",
        "icon-{0}.png",
        "0.png",
        "icon_0.png",
        "icon.png",
    ):
        key = f"ui/images/{special}"
        if app_blobs.get(key) != fixture_icon:
            errors.append(f"rust {key} bytes do not match repo icon.png")

    expected_cmd = sorted(
        path.name for path in harness.RUST_CMD_DIR.iterdir() if path.is_file()
    )
    actual_cmd = sorted(
        name.split("/", 1)[1] for name in new.outer if name.startswith("cmd/")
    )
    if expected_cmd != actual_cmd:
        errors.append(
            f"rust outer cmd entries mismatch: expected {expected_cmd}, got {actual_cmd}"
        )
    for cmd_name in expected_cmd:
        name = f"cmd/{cmd_name}"
        entry = new.outer.get(name)
        if entry is None:
            errors.append(f"rust outer missing {name}")
            continue
        if entry.mode != 0o755:
            errors.append(f"rust outer {name} mode expected 0o755, got {oct(entry.mode)}")
        data = new.outer_blobs.get(name, b"")
        check_lf(data, f"rust outer:{name}", errors)
        tool_hits = _python_tool_commands(data)
        if tool_hits:
            errors.append(
                f"rust lifecycle script invokes Python tooling in {name}: {tool_hits}"
            )
        expected_data = (
            (harness.RUST_CMD_DIR / cmd_name)
            .read_bytes()
            .replace(b"\r\n", b"\n")
            .replace(b"\r", b"\n")
        )
        if data != expected_data:
            errors.append(
                f"rust outer {name} does not match LF-normalised packaging/rust/cmd/{cmd_name}"
            )

    expected_config = sorted(
        path.name for path in (fixture / "config").iterdir() if path.is_file()
    )
    actual_config = sorted(
        name.split("/", 1)[1] for name in new.outer if name.startswith("config/")
    )
    if expected_config != actual_config:
        errors.append(
            f"rust outer config entries mismatch: expected {expected_config}, got {actual_config}"
        )
    icon_bytes = (fixture / "icon.png").read_bytes()
    for icon_name in ICON_ENTRIES:
        if new.outer_blobs.get(icon_name) != icon_bytes:
            errors.append(f"rust outer {icon_name} bytes differ from repo icon.png")
    for name, entry in new.outer.items():
        if not is_root_owner(entry):
            errors.append(f"rust outer entry {name} owner is not 0:0 root:root")
        if entry.kind == "dir" and entry.mode != 0o755:
            errors.append(f"rust outer dir {name} mode expected 0o755")
        if entry.kind == "file" and entry.mode not in (0o644, 0o755):
            errors.append(f"rust outer {name} unexpected mode {oct(entry.mode)}")
    if app_tgz_out.read_bytes() != new.app_tgz_bytes:
        errors.append("rust emitted app.tgz differs from embedded app.tgz")

    return {
        "ok": not errors,
        "errors": errors,
        "arch": arch,
        "version": version,
        "outer_entries": len(new.outer),
        "app_entries": len(app),
        "cmd_entries": expected_cmd,
        "binary_size": len(binary_bytes),
        "new_fpk": str(new_fpk),
    }


def check_determinism(
    fixture: str | Path, arch: str, work: str | Path
) -> dict[str, Any]:
    fixture = Path(fixture)
    work = Path(work)
    work.mkdir(parents=True, exist_ok=True)
    errors: list[str] = []
    version = harness.read_manifest_version(fixture)
    rust_version = harness.read_manifest_version(fixture, "rust")
    hashes: dict[str, Any] = {}

    legacy_hashes = []
    for index in (1, 2):
        out_dir = work / f"det_legacy_{index}"
        app_out = work / f"det_legacy_{index}.app.tgz"
        harness.build_new(fixture, arch, out_dir, app_tgz_out=app_out)
        fpk = harness.fpk_path(out_dir, version, arch)
        legacy_hashes.append((harness.sha256_file(fpk), harness.sha256_file(app_out)))
    if legacy_hashes[0] != legacy_hashes[1]:
        errors.append(f"legacy-python profile output is not deterministic: {legacy_hashes}")
    hashes["legacy_profile"] = legacy_hashes[0]

    fake_binary = harness.make_fake_binary(work / "fake" / "guangyapan-rs")
    rust_hashes = []
    for index in (1, 2):
        out_dir = work / f"det_rust_{index}"
        app_out = work / f"det_rust_{index}.app.tgz"
        harness.build_new(
            fixture,
            arch,
            out_dir,
            profile="rust",
            app_tgz_out=app_out,
            binary=fake_binary,
            scripts=harness.RUST_CMD_DIR,
        )
        fpk = harness.fpk_path(out_dir, rust_version, arch)
        rust_hashes.append((harness.sha256_file(fpk), harness.sha256_file(app_out)))
    if rust_hashes[0] != rust_hashes[1]:
        errors.append(f"rust profile output is not deterministic: {rust_hashes}")
    hashes["rust_profile"] = rust_hashes[0]

    return {"ok": not errors, "errors": errors, "hashes": hashes}


def check_config_json_absent(
    base_fixture: str | Path, work: str | Path
) -> dict[str, Any]:
    base_fixture = Path(base_fixture)
    work = Path(work)
    work.mkdir(parents=True, exist_ok=True)
    errors: list[str] = []
    fixture = harness.copy_fixture(base_fixture, work / "secret_fixture")
    token = "SECRET_TOKEN_MUST_NOT_BE_BUNDLED_" + secrets.token_hex(8)
    secret_payload = json.dumps(
        {"access_token": token, "web_password_hash": token}, ensure_ascii=False
    )
    (fixture / "config.json").write_text(secret_payload, encoding="utf-8")
    (fixture / "guangyapan" / "config.json").write_text(
        secret_payload, encoding="utf-8"
    )
    version = harness.read_manifest_version(fixture)
    rust_version = harness.read_manifest_version(fixture, "rust")
    token_bytes = token.encode("utf-8")

    legacy_fpk = harness.run_legacy(fixture, "x86_64")
    legacy = reference.read_fpk(legacy_fpk)

    out_dir = work / "legacy_out"
    app_out = work / "legacy.app.tgz"
    harness.build_new(fixture, "x86_64", out_dir, app_tgz_out=app_out)
    new_legacy = reference.read_fpk(harness.fpk_path(out_dir, version, "x86_64"))
    errors.extend(reference.diff_fpk(legacy, new_legacy))

    fake_binary = harness.make_fake_binary(work / "fake" / "guangyapan-rs")
    out_rust = work / "rust_out"
    app_rust = work / "rust.app.tgz"
    harness.build_new(
        fixture,
        "x86_64",
        out_rust,
        profile="rust",
        app_tgz_out=app_rust,
        binary=fake_binary,
        scripts=harness.RUST_CMD_DIR,
    )
    new_rust = reference.read_fpk(harness.fpk_path(out_rust, rust_version, "x86_64"))

    for label, view in (("legacy", new_legacy), ("rust", new_rust)):
        for name, data in (view.app_blobs or {}).items():
            if name.rsplit("/", 1)[-1] == "config.json":
                errors.append(f"{label} app.tgz bundled config.json: {name}")
            if token_bytes in data:
                errors.append(f"{label} app.tgz leaked secret token in {name}")
        for name, data in view.outer_blobs.items():
            if name.rsplit("/", 1)[-1] == "config.json":
                errors.append(f"{label} outer bundled config.json: {name}")
            if token_bytes in data:
                errors.append(f"{label} outer leaked secret token in {name}")
        example = (view.app_blobs or {}).get("config.example.json", b"")
        check_config_example(example, errors)

    return {"ok": not errors, "errors": errors}


def check_arch_all(fixture: str | Path, work: str | Path) -> dict[str, Any]:
    fixture = Path(fixture)
    work = Path(work)
    work.mkdir(parents=True, exist_ok=True)
    errors: list[str] = []
    version = harness.read_manifest_version(fixture)
    all_out = work / "all_out"
    harness.run_packager(
        [
            "build",
            "--repo",
            str(fixture),
            "--profile",
            "legacy-python",
            "--arch",
            "all",
            "--out-dir",
            str(all_out),
        ]
    )
    hashes: dict[str, str] = {}
    for arch in ("x86_64", "arm"):
        all_fpk = harness.fpk_path(all_out, version, arch)
        if not all_fpk.is_file():
            errors.append(f"--arch all did not produce {all_fpk.name}")
            continue
        single_out = work / f"single_{arch}"
        harness.build_new(fixture, arch, single_out)
        single_fpk = harness.fpk_path(single_out, version, arch)
        all_hash = harness.sha256_file(all_fpk)
        single_hash = harness.sha256_file(single_fpk)
        hashes[arch] = all_hash
        if all_hash != single_hash:
            errors.append(f"--arch all output differs from single-{arch} build")
    return {"ok": not errors, "errors": errors, "hashes": hashes}
