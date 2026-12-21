"""LEGACY-DEFECT-01 · truncated-stream safety contract (approved Rust fix).

Coordinator ruling (msg_1019d6bef7ba): when the response declares a known
expected length and the body ends short, the target must NOT publish the
partial file, must NOT report completion or trigger downstream completion, must
leave an existing good file untouched, and must end as failed once retries are
exhausted.  This is a non-equivalent safety fix: the sealed legacy build
``a422a06`` still contains the old behavior, whose observation is captured
separately by ``probe_truncation.py``.

These tests are hard assertions for the target (Rust) implementation.  They
are NOT ``expectedFailure``/skip: on the sealed legacy build they fail, and
that failure is recorded as the legacy-defect baseline, never as a pass.
Unknown length without an external expectation is a separate normal-EOF case
(``DLP-T05`` and ``DLP-05``) and is not asserted to be "complete" by size.

This module is intentionally not named ``test_*.py``: the default unittest
``discover`` run covers the legacy-parity group (green on sealed legacy), while
this safety contract is run explicitly by its command and by
``run_negative_controls.py``; on the sealed legacy build it fails (known defect
baseline, never a pass).
"""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, UP031

import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from adapters import LegacyFileDownloaderTarget, make_legacy_app  # noqa: E402
from base import DownloadParityBase  # noqa: E402
from harness import payload, wait_until  # noqa: E402


def wait_terminal(app, task_id, timeout=15.0):
    def finished():
        snap = app.get_downloads_snapshot()
        task = snap.get(task_id)
        return task if task and task.get("status") in ("completed", "failed", "cancelled") else None

    return wait_until(finished, timeout=timeout, interval=0.02,
                      message="queue task %s to reach a terminal status" % task_id)


class TruncatedStreamSafetyContractTests(DownloadParityBase):
    """LEGACY-DEFECT-01 hard contract for known Content-Length short bodies."""

    def test_DLP_T01_short_body_must_not_report_success_or_publish_partial(self):
        size = 1024 * 1024
        cut = size // 2
        out = self.path("t01", "movie.bin")
        target = LegacyFileDownloaderTarget(use_aria2=False)
        outcome = target.download(self.src.trunc_url(size, cut, "dlpt01"), out, task_id="dlp-t01")

        self.assertFalse(
            outcome.ok,
            "short body (Content-Length=%d, delivered %d) must not be reported as success" % (size, cut),
        )
        self.assertFalse(
            os.path.exists(out),
            "a truncated attempt must not publish a partial file at the final path",
        )
        self.assertEqual(
            self.dir_listing(os.path.dirname(out)), [],
            "a truncated attempt must not leave .tmp/.aria2/download artifacts behind",
        )
        premature = [e for e in outcome.events if "percent" in e and e.get("percent", 0) >= 100]
        self.assertEqual(premature, [], "no progress event may claim 100%% for a short body: %r" % (premature,))

    def test_DLP_T02_short_body_leaves_existing_good_file_untouched(self):
        old_bytes = payload(200000, "existing-good")
        out = self.path("t02", "existing.bin")
        os.makedirs(os.path.dirname(out), exist_ok=True)
        with open(out, "wb") as f:
            f.write(old_bytes)

        target = LegacyFileDownloaderTarget(use_aria2=False)
        outcome = target.download(self.src.trunc_url(400000, 200000, "dlpt02"), out, task_id="dlp-t02")

        self.assertFalse(outcome.ok, "short body must not be reported as success")
        self.assertEqual(self.file_bytes(out), old_bytes,
                         "an existing good file must stay byte-identical after a failed truncated attempt")
        self.assertEqual(self.dir_listing(os.path.dirname(out)), ["existing.bin"],
                         "no temp/control leftovers may remain beside the good file")

    def test_DLP_T03_queue_must_not_mark_truncated_download_completed(self):
        size = 400000
        cut = 200000
        app, cloud = make_legacy_app(self.tmp, {"f1": self.src.trunc_url(size, cut, "dlpt03")})
        target_dir = self.path("t03", "downloads")
        task_id = app.start_download_task("f1", "movie.bin", target_dir=target_dir)
        task = wait_terminal(app, task_id)

        self.assertEqual(task.get("status"), "failed",
                         "truncated download must end failed, got %r (percent=%r, error=%r)"
                         % (task.get("status"), task.get("percent"), task.get("error")))
        self.assertNotEqual(task.get("percent"), 100, "truncated download must not report 100%")
        self.assertTrue(task.get("error"), "failed truncated task must expose an error reason")
        self.assertEqual(self.dir_listing(target_dir), [],
                         "no partial/temp files may be published for a failed truncated task")
        self.assertEqual(cloud.calls, ["f1"])
        self.assertEqual(len(self.src.requests_for("/trunc")), 1)

    def test_DLP_T04_exhausted_retries_fail_without_publishing_or_touching_good_file(self):
        good_bytes = payload(100000, "queue-good")
        target_dir = self.path("t04", "downloads")
        os.makedirs(target_dir, exist_ok=True)
        out_path = os.path.join(target_dir, "existing.bin")
        with open(out_path, "wb") as f:
            f.write(good_bytes)

        size = 200000
        cut = 100000
        app, cloud = make_legacy_app(self.tmp, {"f1": self.src.trunc_url(size, cut, "dlpt04")})
        task_id = app.start_download_task("f1", "existing.bin", target_dir=target_dir)
        last_task: dict = {}
        for attempt in range(3):
            if attempt:
                self.assertTrue(app.retry_download_task(task_id), "retry %d must be accepted" % attempt)
            task = wait_terminal(app, task_id)
            last_task = task
            self.assertEqual(task.get("status"), "failed",
                             "attempt %d on a truncating source must be failed, got %r"
                             % (attempt, task.get("status")))
            self.assertNotEqual(task.get("percent"), 100)
            self.assertEqual(self.file_bytes(out_path), good_bytes,
                             "existing good file changed on attempt %d" % attempt)
            self.assertEqual(self.dir_listing(target_dir), ["existing.bin"],
                             "attempt %d left temp artifacts: %r" % (attempt, self.dir_listing(target_dir)))
        self.assertEqual(cloud.calls, ["f1", "f1", "f1"])
        self.assertEqual(len(self.src.requests_for("/trunc")), 3)
        self.assertTrue(last_task.get("error"), "exhausted retries must leave an error reason")

    def test_DLP_T05_unknown_length_normal_eof_is_a_valid_completion(self):
        size = 3000
        out = self.path("t05", "nolen.bin")
        target = LegacyFileDownloaderTarget(use_aria2=False)
        outcome = target.download(self.src.nolen_url(size, seed="dlpt05"), out, task_id="dlp-t05")
        self.assertTrue(outcome.ok, outcome.described())
        self.assertEqual(self.file_bytes(out), payload(size, "dlpt05"))
        self.assertEqual(self.dir_listing(os.path.dirname(out)), ["nolen.bin"])
        percent_events = [e for e in outcome.events if "percent" in e]
        self.assertEqual(percent_events, [],
                         "no length expectation => no percent/completeness claim may be fabricated: %r"
                         % (percent_events,))


if __name__ == "__main__":
    unittest.main()
