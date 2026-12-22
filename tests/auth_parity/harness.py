"""Black-box harness for the AUTH-01..04 parity suite.

Every test talks HTTP to a replaceable entry and all upstream traffic goes
through the loopback TLS fake cloud. Select the target with:

    AUTH_TARGET_EXE=/path/to/guangyapan-rs AUTH_TARGET_ARGS=
    AUTH_TARGET_CWD=/optional/cwd

Without AUTH_TARGET_* the sealed legacy entry runs with the current Python
interpreter (``python main.py``). ``REMAINING_TARGET_EXE`` / ``PARITY_TARGET_EXE``
are honoured for compatibility.
"""

# ruff: noqa: S104, S110, S603

import os
import shlex
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
if str(REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(REPO_ROOT))

from tests.parity.harness import (  # noqa: E402
    MockNetworkGuard,
    StartupError,
    TargetServer,
    base_config,
    free_port,
    make_temp_dir,
    pbkdf2_hash,
)

__all__ = [
    "MockNetworkGuard",
    "REPO_ROOT",
    "StartupError",
    "base_config",
    "free_port",
    "make_temp_dir",
    "pbkdf2_hash",
    "start_server",
    "target_kwargs",
]


def target_kwargs():
    exe = os.environ.get("AUTH_TARGET_EXE")
    args = os.environ.get("AUTH_TARGET_ARGS")
    cwd = os.environ.get("AUTH_TARGET_CWD")
    if exe is None:
        exe = os.environ.get("REMAINING_TARGET_EXE") or os.environ.get("PARITY_TARGET_EXE")
        if exe is not None and args is None:
            args = os.environ.get("REMAINING_TARGET_ARGS")
            if args is None:
                args = os.environ.get("PARITY_TARGET_ARGS")
    if exe is None:
        return {}
    if args is None:
        args = ""
    kwargs = {
        "target_exe": exe,
        "target_args": shlex.split(args) if args.strip() else [],
    }
    if cwd:
        kwargs["target_cwd"] = cwd
    return kwargs


def start_server(testcase, tmp_root, *, cloud=None, guard=None, config=None, **kwargs):
    if cloud is not None:
        # D26: the production transport never reads generic HTTPS_PROXY or
        # SSL_CERT_FILE. Isolated cloud fixtures opt in explicitly.
        env_extra = dict(kwargs.pop("env_extra", None) or {})
        env_extra.setdefault("GUANGYAPAN_TEST_CLOUD_PROXY", cloud.url)
        env_extra.setdefault("GUANGYAPAN_TEST_CLOUD_CA_FILE", cloud.ca_file)
        kwargs["env_extra"] = env_extra
    server = TargetServer(
        tmp_root,
        cloud=cloud,
        guard=guard,
        config=config,
        **target_kwargs(),
        **kwargs,
    )
    try:
        server.start()
    except StartupError:
        server.cleanup()
        raise
    testcase.addCleanup(server.cleanup)
    return server
