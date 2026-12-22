"""Adapter/harness for the remaining-interface parity judge (D5).

The judge is black-box: every check talks HTTP to a replaceable server target.
By default the sealed legacy entry is launched with the current interpreter:

    python main.py

Override for another implementation (for example the Rust server):

    REMAINING_TARGET_EXE=/path/to/gyp-server REMAINING_TARGET_ARGS=
    REMAINING_TARGET_CWD=/optional/working/dir

For compatibility with the frozen tests/parity harness, PARITY_TARGET_EXE,
PARITY_TARGET_ARGS and PARITY_TARGET_CWD are also honoured.

This module only reuses the frozen local-isolation helpers (ephemeral port,
temporary config/HOME, black-hole proxy, synthetic CA fake cloud); it adds no
business logic and never contacts a real cloud or NAS.
"""

# ruff: noqa: S104, S110, S603

import os
import shlex
import sys
import time
from pathlib import Path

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
    "RemainingTargetServer",
    "Response",
    "StartupError",
    "base_config",
    "cookie_from_response",
    "free_port",
    "make_temp_dir",
    "pbkdf2_hash",
    "port_is_free",
    "start_server",
    "wait_until",
]


def _target_kwargs():
    """Resolve the replaceable target adapter environment."""
    exe = os.environ.get("REMAINING_TARGET_EXE")
    args = os.environ.get("REMAINING_TARGET_ARGS")
    cwd = os.environ.get("REMAINING_TARGET_CWD")
    if exe is None:
        exe = os.environ.get("PARITY_TARGET_EXE")
        if exe is not None and args is None:
            args = os.environ.get("PARITY_TARGET_ARGS")
    if cwd is None:
        cwd = os.environ.get("PARITY_TARGET_CWD")
    if exe is not None:
        if args is None:
            args = "main.py"
        return {
            "target_exe": exe,
            "target_args": shlex.split(args) if args.strip() else [],
            "target_cwd": cwd or str(REPO_ROOT),
        }
    if cwd is not None:
        # Allows negative controls to point the legacy entry at a disposable
        # copy of the package without touching the repository.
        return {
            "target_exe": sys.executable,
            "target_args": ["main.py"],
            "target_cwd": cwd,
        }
    return {}


class RemainingTargetServer(TargetServer):
    """TargetServer with the remaining-parity adapter environment applied."""

    def __init__(self, *args, **kwargs):
        for key, value in _target_kwargs().items():
            kwargs.setdefault(key, value)
        super().__init__(*args, **kwargs)


def start_server(testcase, tmp_root, *, cloud=None, guard=None, config=None, **kwargs):
    """Start the replaceable target and register cleanup on the test case."""
    if cloud is not None:
        # D26: isolated fixtures must opt in to the loopback/private-CA
        # transport; production no longer infers it from HTTPS_PROXY.
        env_extra = dict(kwargs.pop("env_extra", None) or {})
        env_extra.setdefault("GUANGYAPAN_TEST_CLOUD_PROXY", cloud.url)
        env_extra.setdefault("GUANGYAPAN_TEST_CLOUD_CA_FILE", cloud.ca_file)
        kwargs["env_extra"] = env_extra
    server = RemainingTargetServer(
        tmp_root, cloud=cloud, guard=guard, config=config, **kwargs
    )
    try:
        server.start()
    except StartupError:
        server.cleanup()
        raise
    testcase.addCleanup(server.cleanup)
    return server


def wait_until(predicate, timeout=8.0, interval=0.1):
    """Poll a predicate until true; returns the last value."""
    deadline = time.time() + timeout
    last = None
    while time.time() < deadline:
        last = predicate()
        if last:
            return last
        time.sleep(interval)
    return last
