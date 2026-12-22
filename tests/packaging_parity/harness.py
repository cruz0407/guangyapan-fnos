"""Isolated fixture and process harness for packaging parity tests."""

from __future__ import annotations

import contextlib
import hashlib
import importlib.util
import io
import os
import shutil
import subprocess
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
PACKAGER_CRATE = REPO_ROOT / "packaging" / "fpk-packager"
RUST_CMD_DIR = REPO_ROOT / "packaging" / "rust" / "cmd"
RUST_MANIFEST = REPO_ROOT / "packaging" / "rust" / "manifest"
RUST_UI_CONFIG = REPO_ROOT / "packaging" / "rust" / "ui" / "config"

LEGACY_REPO_FILES = [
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

# D28: canonical multi-resolution icons used by the Rust profile's ui/images.
RUST_SIZED_ICON_FILES = [
    f"guangyapan/icon-{size}.png" for size in (16, 32, 48, 64, 128, 256, 512)
]

LEGACY_CMD_FILES = [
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

_PACKAGER_BINARY: Path | None = None


class PackagerUnavailable(unittest.TestCase):
    """Marker for skip conditions."""


def make_fixture(dest: str | Path) -> Path:
    """Create an isolated repository copy with every input legacy build_fpk.py reads."""
    dest = Path(dest)
    dest.mkdir(parents=True, exist_ok=True)
    rel_files = (
        LEGACY_REPO_FILES
        + RUST_SIZED_ICON_FILES
        + [f"cmd/{name}" for name in LEGACY_CMD_FILES]
    )
    for rel in rel_files:
        source = REPO_ROOT / rel
        target = dest / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(source, target)
    (dest / "ui" / "images").mkdir(parents=True, exist_ok=True)
    # Rust profile now has independent package metadata; keep it in fixtures so
    # legacy parity tests can still exercise the rust profile on the same tree.
    for source, rel in (
        (RUST_MANIFEST, Path("packaging") / "rust" / "manifest"),
        (RUST_UI_CONFIG, Path("packaging") / "rust" / "ui" / "config"),
    ):
        if source.is_file():
            target = dest / rel
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(source, target)
    return dest


def copy_fixture(source: str | Path, dest: str | Path) -> Path:
    shutil.copytree(source, dest)
    return Path(dest)


def convert_to_crlf(path: str | Path) -> None:
    """Rewrite a fixture text file with CRLF line endings (parity input mutation)."""
    target = Path(path)
    text = target.read_bytes().replace(b"\r\n", b"\n").replace(b"\r", b"\n")
    target.write_bytes(text.replace(b"\n", b"\r\n"))


def read_manifest_version(repo: str | Path, profile: str = "legacy-python") -> str:
    if profile == "rust":
        manifest_path = Path(repo) / "packaging" / "rust" / "manifest"
    else:
        manifest_path = Path(repo) / "manifest"
    manifest = manifest_path.read_text(encoding="utf-8")
    for line in manifest.splitlines():
        if line.startswith("version="):
            value = line.split("=", 1)[1].strip()
            if len(value) >= 2 and value.startswith('"') and value.endswith('"'):
                return value[1:-1]
            return value
    raise AssertionError("fixture manifest has no version field")


def fpk_path(out_dir: str | Path, version: str, arch: str) -> Path:
    return Path(out_dir) / f"guangyapan-{version}-{arch}.fpk"


def sha256_file(path: str | Path) -> str:
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def make_fake_binary(path: str | Path) -> Path:
    """Deterministic stand-in for a compiled guangyapan-rs artifact."""
    target = Path(path)
    target.parent.mkdir(parents=True, exist_ok=True)
    payload = b"\x7fELF\x02\x01\x01\x00" + bytes(range(256)) * 16
    target.write_bytes(payload)
    return target


def run_legacy(fixture_repo: str | Path, arch: str) -> Path:
    """Invoke the legacy Python build_fpk.build_package() inside the fixture.

    The node-based verify_frontend_javascript() gate lives in __main__ only, so
    importing build_package() exercises the packaging contract without node.
    """
    fixture_repo = Path(fixture_repo)
    script = fixture_repo / "build_fpk.py"
    spec = importlib.util.spec_from_file_location(
        f"legacy_build_fpk_{abs(hash(str(fixture_repo))) & 0xFFFFFFFF}", script
    )
    if spec is None or spec.loader is None:
        raise AssertionError(f"cannot load legacy build_fpk.py from {script}")
    module = importlib.util.module_from_spec(spec)
    with contextlib.redirect_stdout(io.StringIO()):
        spec.loader.exec_module(module)
        output = module.build_package(arch)
    return Path(output)


def ensure_packager_binary() -> Path:
    global _PACKAGER_BINARY
    if _PACKAGER_BINARY is not None and _PACKAGER_BINARY.is_file():
        return _PACKAGER_BINARY
    override = os.environ.get("FPK_PACKAGER_BIN")
    if override:
        candidate = Path(override)
        if candidate.is_file():
            _PACKAGER_BINARY = candidate
            return candidate
        raise AssertionError(f"FPK_PACKAGER_BIN does not exist: {candidate}")
    if shutil.which("cargo") is None:
        raise unittest.SkipTest("cargo is required to build packaging/fpk-packager")
    cargo = subprocess.run(
        [
            "cargo",
            "build",
            "--release",
            "--offline",
            "--manifest-path",
            str(PACKAGER_CRATE / "Cargo.toml"),
        ],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    if cargo.returncode != 0:
        raise AssertionError(f"cargo build failed:\n{cargo.stdout}\n{cargo.stderr}")
    name = "fpk-packager.exe" if os.name == "nt" else "fpk-packager"
    binary = PACKAGER_CRATE / "target" / "release" / name
    if not binary.is_file():
        raise AssertionError(f"packager binary not found after cargo build: {binary}")
    _PACKAGER_BINARY = binary
    return binary


def run_packager(args: list[str], *, check: bool = True) -> subprocess.CompletedProcess[str]:
    binary = ensure_packager_binary()
    result = subprocess.run(
        [str(binary), *args],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    if check and result.returncode != 0:
        raise AssertionError(
            f"fpk-packager failed (exit {result.returncode}): {args}\n"
            f"stdout:\n{result.stdout}\nstderr:\n{result.stderr}"
        )
    return result


def build_new(
    repo: str | Path,
    arch: str,
    out_dir: str | Path,
    *,
    profile: str = "legacy-python",
    app_tgz_out: str | Path | None = None,
    binary: str | Path | None = None,
    scripts: str | Path | None = None,
    work_dir: str | Path | None = None,
    config_dir: str | Path | None = None,
    check: bool = True,
) -> subprocess.CompletedProcess[str]:
    args = [
        "build",
        "--repo",
        str(repo),
        "--profile",
        profile,
        "--arch",
        arch,
        "--out-dir",
        str(out_dir),
    ]
    if app_tgz_out is not None:
        args += ["--app-tgz-out", str(app_tgz_out)]
    if binary is not None:
        args += ["--binary", str(binary)]
    if scripts is not None:
        args += ["--scripts", str(scripts)]
    if work_dir is not None:
        args += ["--work-dir", str(work_dir)]
    if config_dir is not None:
        args += ["--config-dir", str(config_dir)]
    return run_packager(args, check=check)


def sanitize_report(text: str, temp_root: str | Path | None = None) -> str:
    replacements: list[tuple[str, str]] = []
    if temp_root is not None:
        replacements.append((str(temp_root), "<TMP>"))
    replacements.extend(
        [
            (str(REPO_ROOT), "<REPO>"),
            (str(Path.home()), "<HOME>"),
        ]
    )
    cleaned = text
    for old, new in replacements:
        cleaned = cleaned.replace(old, new)
        cleaned = cleaned.replace(old.replace("\\", "/"), new)
    return cleaned
