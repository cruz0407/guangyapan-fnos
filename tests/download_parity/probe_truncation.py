"""Capture the sealed legacy build's observed behavior for LEGACY-DEFECT-01.

Run from the repository root:

    PYTHONIOENCODING=utf-8 python tests/download_parity/probe_truncation.py \
        > tests/download_parity/evidence/legacy_defect_01_observation.json

Prints one JSON document with what the legacy implementation actually does on a
response that declares ``Content-Length`` and then closes early.  This is
recorded evidence of the old wrong behavior (approved as a Rust safety fix), not
an acceptance expectation.
"""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, UP031

import json
import os
import shutil
import sys
import tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from adapters import LegacyFileDownloaderTarget, make_legacy_app  # noqa: E402
from harness import MockFileSource, NetworkGuard, payload, wait_until  # noqa: E402

DECLARED = 1048576
DELIVERED = 524288


def _builtin_observation():
    tmp = tempfile.mkdtemp(prefix="dlp_probe_")
    src = MockFileSource()
    guard = NetworkGuard().__enter__()
    try:
        out = os.path.join(tmp, "probe", "movie.bin")
        target = LegacyFileDownloaderTarget(use_aria2=False)
        outcome = target.download(src.trunc_url(DECLARED, DELIVERED, "probe01"), out, task_id="probe-01")
        listing = sorted(os.listdir(os.path.dirname(out))) if os.path.isdir(os.path.dirname(out)) else []
        obs = {
            "declared_content_length": DECLARED,
            "delivered_bytes": DELIVERED,
            "outcome_ok": bool(outcome.ok),
            "raised": None if outcome.raised is None else type(outcome.raised).__name__,
            "final_exists": os.path.exists(out),
            "final_size": os.path.getsize(out) if os.path.exists(out) else None,
            "dir_listing": listing,
            "percent_events": [e.get("percent") for e in outcome.events if "percent" in e],
        }
        # Existing good file overwrite observation.
        good = payload(200000, "probe-good")
        good_out = os.path.join(tmp, "good", "existing.bin")
        os.makedirs(os.path.dirname(good_out), exist_ok=True)
        with open(good_out, "wb") as f:
            f.write(good)
        target2 = LegacyFileDownloaderTarget(use_aria2=False)
        outcome2 = target2.download(
            src.trunc_url(400000, 200000, "probe02"), good_out, task_id="probe-02")
        with open(good_out, "rb") as f:
            after = f.read()
        obs["existing_good_file"] = {
            "outcome_ok": bool(outcome2.ok),
            "size_before": len(good),
            "size_after": len(after),
            "content_unchanged": after == good,
        }
        return obs
    finally:
        guard.__exit__(None, None, None)
        src.close()
        shutil.rmtree(tmp, ignore_errors=True)


def _queue_observation():
    tmp = tempfile.mkdtemp(prefix="dlp_probe_q_")
    src = MockFileSource()
    guard = NetworkGuard().__enter__()
    try:
        app, cloud = make_legacy_app(
            tmp, {"f1": src.trunc_url(DECLARED, DELIVERED, "probe03")})
        target_dir = os.path.join(tmp, "downloads")
        task_id = app.start_download_task("f1", "movie.bin", target_dir=target_dir)

        def terminal():
            task = app.get_downloads_snapshot().get(task_id)
            return task if task and task.get("status") in ("completed", "failed", "cancelled") else None

        task = wait_until(terminal, timeout=15.0, message="legacy queue task terminal state")
        out = task.get("path")
        return {
            "declared_content_length": DECLARED,
            "delivered_bytes": DELIVERED,
            "status": task.get("status"),
            "percent": task.get("percent"),
            "error": task.get("error"),
            "final_exists": bool(out and os.path.exists(out)),
            "final_size": os.path.getsize(out) if out and os.path.exists(out) else None,
            "dir_listing": sorted(os.listdir(target_dir)) if os.path.isdir(target_dir) else [],
            "cloud_calls": list(cloud.calls),
        }
    finally:
        guard.__exit__(None, None, None)
        src.close()
        shutil.rmtree(tmp, ignore_errors=True)


def main():
    from harness import module_root

    doc = {
        "defect_id": "LEGACY-DEFECT-01",
        "description": (
            "Sealed legacy build reports success and publishes the short body when a response "
            "declares a larger Content-Length than it delivers (builtin path, and aria2 fallback "
            "via the builtin path); the queue then marks the task completed at 100%."
        ),
        "module_root": str(module_root()),
        "builtin": _builtin_observation(),
        "queue": _queue_observation(),
    }
    print(json.dumps(doc, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
