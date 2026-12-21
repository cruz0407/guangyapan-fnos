"""Replaceable-target harness for the D9 local Web / STRM parity judge.

The judge is black-box over HTTP.  By default it launches the sealed legacy
entry with the current interpreter (``python main.py``), exactly like the D5
harness, so the legacy baseline is the source of truth.  Point the same tests
at another implementation (for example the real Rust binary) with:

    LOCAL_WEB_TARGET_EXE=/path/to/guangyapan-rs
    LOCAL_WEB_TARGET_ARGS=
    LOCAL_WEB_TARGET_CWD=/optional/cwd

``PARITY_TARGET_*`` and ``REMAINING_TARGET_*`` are accepted as fallbacks.
No real cloud, OSS, CDN, NAS or system service is contacted: every test uses
the frozen loopback/guard helpers from ``tests/parity/harness.py``.
"""

# ruff: noqa: S104, S110, S603

import os
import shlex
import sys
import time
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parents[2]
if str(REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(REPO_ROOT))

from tests.parity.harness import (  # noqa: E402
    IS_POSIX,
    MockNetworkGuard,
    Response,
    StartupError,
    TargetServer,
    base_config,
    cookie_from_response,
    free_port,
    make_temp_dir,
    pbkdf2_hash,
    port_is_free,
)

__all__ = [
    "IS_POSIX",
    "MockNetworkGuard",
    "REPO_ROOT",
    "LocalWebTargetServer",
    "Response",
    "StartupError",
    "base_config",
    "cookie_from_response",
    "free_port",
    "make_temp_dir",
    "pbkdf2_hash",
    "port_is_free",
    "resolve_target",
    "start_server",
    "wait_until",
]


def resolve_target():
    """Return (exe, args, cwd) for the replaceable target.

    Precedence: LOCAL_WEB_TARGET_* -> REMAINING_TARGET_* -> PARITY_TARGET_*.
    Default: current interpreter running ``main.py`` from the repo root.
    """
    for prefix in ("LOCAL_WEB_TARGET", "REMAINING_TARGET", "PARITY_TARGET"):
        exe = os.environ.get(f"{prefix}_EXE")
        args = os.environ.get(f"{prefix}_ARGS")
        cwd = os.environ.get(f"{prefix}_CWD")
        if exe is not None:
            if args is None:
                name = os.path.basename(exe).lower()
                args = "main.py" if "python" in name else ""
            return (
                exe,
                shlex.split(args) if args.strip() else [],
                cwd or str(REPO_ROOT),
            )
        if cwd is not None:
            return (sys.executable, ["main.py"], cwd)
    return (sys.executable, ["main.py"], str(REPO_ROOT))


class LocalWebTargetServer(TargetServer):
    """TargetServer bound to the D9 replaceable target adapter."""

    def __init__(self, *args: Any, **kwargs: Any) -> None:
        target_exe, target_args, target_cwd = resolve_target()
        kwargs.setdefault("target_exe", target_exe)
        kwargs.setdefault("target_args", target_args)
        kwargs.setdefault("target_cwd", target_cwd)
        super().__init__(*args, **kwargs)


def start_server(testcase, tmp_root, *, config=None, guard=None, **kwargs):
    server = LocalWebTargetServer(tmp_root, config=config, guard=guard, **kwargs)
    try:
        server.start()
    except StartupError:
        server.cleanup()
        raise
    testcase.addCleanup(server.cleanup)
    return server


def wait_until(predicate, timeout=8.0, interval=0.1):
    deadline = time.time() + timeout
    last = None
    while time.time() < deadline:
        last = predicate()
        if last:
            return last
        time.sleep(interval)
    return last


def make_link(link_path, target_path):
    """Create a directory symlink (POSIX) or junction (Windows).

    Returns True on success.  Junction creation needs no administrator rights
    on Windows, so the symlink traversal case is exercised on both platforms.
    """
    if os.name == "nt":
        import subprocess

        link_path = str(link_path)
        target_path = str(target_path)
        proc = subprocess.run(
            ["cmd", "/c", "mklink", "/J", link_path, target_path],
            capture_output=True,
            text=True,
        )
        return proc.returncode == 0 and os.path.exists(link_path)
    try:
        os.symlink(target_path, link_path)
    except OSError:
        return False
    return True
