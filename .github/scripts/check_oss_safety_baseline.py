#!/usr/bin/env python3
"""Baseline lock for the explicit OSS safety contract on the sealed legacy target.

The sealed legacy Python upload chain (a422a06) is known to fail SAFE-OSS-01..03
and pass SAFE-OSS-04 (see tests/oss_parity/README.md and EVIDENCE.md).  Those
three failures are recorded legacy risks, not passing judge cases.

This script runs the unmodified ``tests.oss_parity.audit_safety_contract``
assertions, parses the verbose unittest outcome and exits 0 only when the exact
known-legacy classification is observed.  It never skips, relaxes or rewrites a
failure into a pass; it only reports the known failures explicitly so that a
change in the sealed baseline is caught instead of silently ignored.
"""

from __future__ import annotations

import os
import re
import subprocess
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]

# Exact known-legacy classification (unittest verbose status per test method).
EXPECTED_RESULTS = {
    "test_SAFE_OSS_01_156_without_fileid_must_not_report_success": "FAIL",
    "test_SAFE_OSS_02_flash_completed_event_must_wait_for_poll_confirmation": "FAIL",
    "test_SAFE_OSS_03_flash_poll_timeout_must_not_have_emitted_completed": "FAIL",
    "test_SAFE_OSS_04_physical_timeout_raises_without_completed_success_event": "ok",
}

VERBOSE_LINE = re.compile(
    r"^(test_SAFE_OSS_\d+_\S+)\s+\([^)]*\)\s+\.\.\.\s+(\S+)\s*$"
)


def main() -> int:
    env = dict(os.environ)
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    env["PYTHONIOENCODING"] = "utf-8"
    proc = subprocess.run(
        [
            sys.executable,
            "-m",
            "unittest",
            "tests.oss_parity.audit_safety_contract",
            "-v",
        ],
        cwd=str(REPO_ROOT),
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    output = (proc.stdout or "") + "\n" + (proc.stderr or "")

    observed: dict[str, str] = {}
    for raw_line in output.splitlines():
        match = VERBOSE_LINE.match(raw_line.strip())
        if match:
            observed[match.group(1)] = match.group(2)

    print("OSS safety contract on the sealed legacy target (unmodified assertions):")
    ok = set(observed) == set(EXPECTED_RESULTS)
    for name, expected in EXPECTED_RESULTS.items():
        actual = observed.get(name, "MISSING")
        state = "expected" if actual == expected else "UNEXPECTED"
        print(f"  {name}: {actual} (expected {expected}) -> {state}")
        if actual != expected:
            ok = False

    if not ok:
        print("\n--- unmodified unittest output ---")
        print(output)
        print(
            "FAILED: known-legacy safety baseline changed; refusing to report it as green"
        )
        return 1

    print(
        "Known legacy baseline locked: SAFE-OSS-01..03 FAIL (legacy risks), "
        "SAFE-OSS-04 ok; 0 of these failures are counted as passing."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
