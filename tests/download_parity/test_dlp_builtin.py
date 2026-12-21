"""Group 1: native (builtin) download path — normal bytes, progress, temp files,
stream interruption, failures, cancel, pre-cancel and retry semantics.

Behavior IDs: DLP-01..DLP-09 (see README.md).
"""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, UP031

import os
import sys
import threading
import time
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from adapters import LegacyFileDownloaderTarget  # noqa: E402
from base import DownloadParityBase  # noqa: E402
from harness import DEFAULT_UA, closed_port_url, payload, wait_until  # noqa: E402

PROGRESS_KEYS = ("downloaded", "total", "percent", "speed", "speedBytes", "eta")


class BuiltinNormalTests(DownloadParityBase):
    """Normal completion, real bytes, progress fields and temp-file lifecycle."""

    def test_DLP_01_builtin_download_real_bytes_and_progress_contract(self):
        size = 1048576 + 12345
        data = payload(size, "dlp01")
        url = self.src.file_url(size, seed="dlp01")
        out = self.path("out", "file.bin")
        target = LegacyFileDownloaderTarget(use_aria2=False)
        self.assertFalse(target.uses_aria2, "use_aria2=False must force the builtin path")

        outcome = target.download(url, out, task_id="dlp-01")
        self.assertIsNone(outcome.raised, outcome.described())
        self.assertTrue(outcome.ok, outcome.described())
        self.assertEqual(self.file_bytes(out), data, "final file must contain the exact served bytes")
        self.assertEqual(self.dir_listing(os.path.dirname(out)), ["file.bin"])
        self.assertEqual(self.src.count(), 1)
        req = self.src.requests_for("/file")[0]
        self.assertEqual(req["headers"].get("user-agent"), DEFAULT_UA)

        events = [e for e in outcome.events if "percent" in e]
        self.assertTrue(events, f"expected progress events, got {outcome.events!r}")
        for ev in events:
            for key in PROGRESS_KEYS:
                self.assertIn(key, ev, f"progress event missing {key}: {ev!r}")
            self.assertIsInstance(ev["percent"], int)
            self.assertIsInstance(ev["speedBytes"], (int, float))
        percents = [e["percent"] for e in events]
        self.assertEqual(percents, sorted(percents), "percent must never go backwards")
        self.assertTrue(all(0 <= p <= 100 for p in percents))
        self.assertEqual(events[-1]["percent"], 100)
        self.assertEqual(events[-1]["downloaded"], "1.0 MB")
        self.assertEqual(events[-1]["total"], "1.0 MB")

    def test_DLP_02_builtin_progress_is_incremental_and_typed(self):
        size = 1536 * 1024
        url = self.src.file_url(size, seed="dlp02", chunks=6, delay=0.3)
        out = self.path("out", "inc.bin")
        target = LegacyFileDownloaderTarget(use_aria2=False)
        started = time.monotonic()
        outcome = target.download(url, out, task_id="dlp-02")
        elapsed = time.monotonic() - started
        self.assertTrue(outcome.ok, outcome.described())
        self.assertIsNone(outcome.raised)
        events = [e for e in outcome.events if "percent" in e]
        self.assertGreaterEqual(len(events), 2, f"expected incremental progress, got {events!r}")
        self.assertLess(events[0]["percent"], 100, "first of several events must be intermediate")
        self.assertEqual(events[-1]["percent"], 100)
        self.assertTrue(all(e["downloaded"].endswith(" KB") or e["downloaded"].endswith(" MB") for e in events))
        self.assertGreater(elapsed, 0.5)
        self.assertEqual(self.file_bytes(out), payload(size, "dlp02"))
        self.assertEqual(self.dir_listing(os.path.dirname(out)), ["inc.bin"])

    def test_DLP_03_builtin_writes_to_tmp_then_renames(self):
        size = 1536 * 1024
        url = self.src.file_url(size, seed="dlp03", chunks=6, delay=0.3)
        out = self.path("out", "life.bin")
        target = LegacyFileDownloaderTarget(use_aria2=False)
        snapshots = []
        original = target._on_progress

        def spy(update):
            snapshots.append(self.dir_listing(os.path.dirname(out)))
            original(update)

        target._on_progress = spy  # bound at call time inside download()
        outcome = target.download(url, out, task_id="dlp-03")
        self.assertTrue(outcome.ok, outcome.described())
        self.assertTrue(snapshots, "no progress snapshot captured mid-download")
        for listing in snapshots:
            self.assertIn("life.bin.tmp", listing, f"progress fired without .tmp in place: {listing}")
            self.assertNotIn("life.bin", listing, f"final path appeared before completion: {listing}")
        self.assertEqual(self.dir_listing(os.path.dirname(out)), ["life.bin"])
        self.assertEqual(self.file_bytes(out), payload(size, "dlp03"))

    def test_DLP_04_builtin_empty_file_nested_dir_and_overwrite(self):
        target = LegacyFileDownloaderTarget(use_aria2=False)

        # Empty body: completes with a real 0-byte file, no temp leftovers.
        empty_out = self.path("empty", "zero.bin")
        empty_outcome = target.download(self.src.file_url(0, seed="dlp04e"), empty_out, task_id="dlp-04e")
        self.assertTrue(empty_outcome.ok, empty_outcome.described())
        self.assertEqual(os.path.getsize(empty_out), 0)
        self.assertEqual(self.dir_listing(os.path.dirname(empty_out)), ["zero.bin"])

        # Nested destination directory is created automatically.
        nested_out = self.path("a", "b", "c", "nested.bin")
        nested_size = 200000
        nested_outcome = target.download(
            self.src.file_url(nested_size, seed="dlp04n"), nested_out, task_id="dlp-04n")
        self.assertTrue(nested_outcome.ok, nested_outcome.described())
        self.assertEqual(self.file_bytes(nested_out), payload(nested_size, "dlp04n"))

        # Pre-existing final file is replaced by the newly downloaded bytes.
        overwrite_out = self.path("over", "stale.bin")
        os.makedirs(os.path.dirname(overwrite_out), exist_ok=True)
        with open(overwrite_out, "wb") as f:
            f.write(b"stale-content")
        overwrite_size = 150000
        overwrite_outcome = target.download(
            self.src.file_url(overwrite_size, seed="dlp04o"), overwrite_out, task_id="dlp-04o")
        self.assertTrue(overwrite_outcome.ok, overwrite_outcome.described())
        self.assertEqual(self.file_bytes(overwrite_out), payload(overwrite_size, "dlp04o"))
        self.assertEqual(self.dir_listing(os.path.dirname(overwrite_out)), ["stale.bin"])


class BuiltinInterruptFailureTests(DownloadParityBase):
    """Interrupted streams, error statuses, connection failures and retries."""

    def test_DLP_05_no_content_length_downloads_exact_bytes_without_percent_claim(self):
        size = 3000
        url = self.src.nolen_url(size, seed="dlp05")
        out = self.path("out", "nolen.bin")
        target = LegacyFileDownloaderTarget(use_aria2=False)
        outcome = target.download(url, out, task_id="dlp-05")
        self.assertTrue(outcome.ok, outcome.described())
        self.assertIsNone(outcome.raised)
        self.assertEqual(self.file_bytes(out), payload(size, "dlp05"))
        percent_events = [e for e in outcome.events if "percent" in e]
        self.assertEqual(percent_events, [], f"unknown total must not fake a percent: {percent_events!r}")
        self.assertEqual(self.dir_listing(os.path.dirname(out)), ["nolen.bin"])

    def test_DLP_06_http_error_status_fails_and_leaves_no_partial_or_temp(self):
        for code in (404, 500):
            with self.subTest(code=code):
                out = self.path(f"err{code}", "fail.bin")
                target = LegacyFileDownloaderTarget(use_aria2=False)
                outcome = target.download(self.src.status_url(code), out, task_id=f"dlp-06-{code}")
                self.assertFalse(outcome.ok, outcome.described())
                self.assertIsNotNone(outcome.raised, "HTTP error must surface, never be reported as ok")
                self.assertIn(str(code), str(outcome.raised))
                self.assertFalse(os.path.exists(out))
                self.assertEqual(self.dir_listing(os.path.dirname(out)), [],
                                 "failed attempt must not leave .tmp or final files")

    def test_DLP_07_connection_refused_fails_cleanly(self):
        out = self.path("refused", "nope.bin")
        target = LegacyFileDownloaderTarget(use_aria2=False)
        outcome = target.download(closed_port_url(), out, task_id="dlp-07")
        self.assertFalse(outcome.ok, outcome.described())
        self.assertIsNotNone(outcome.raised, "connection failure must surface")
        self.assertFalse(os.path.exists(out))
        self.assertEqual(self.dir_listing(os.path.dirname(out)), [])

    def test_DLP_08_retry_after_transient_failure_serves_real_bytes(self):
        size = 250000
        url = self.src.flaky_url("dlp08", fail=1, size=size, seed="dlp08")
        out = self.path("retry", "flaky.bin")
        target = LegacyFileDownloaderTarget(use_aria2=False)
        first = target.download(url, out, task_id="dlp-08")
        self.assertFalse(first.ok, first.described())
        self.assertIsNotNone(first.raised)
        self.assertFalse(os.path.exists(out))
        self.assertEqual(self.dir_listing(os.path.dirname(out)), [])
        self.assertEqual(len(self.src.requests_for("/flaky")), 1)

        second = target.download(url, out, task_id="dlp-08")
        self.assertTrue(second.ok, second.described())
        self.assertIsNone(second.raised)
        self.assertEqual(self.file_bytes(out), payload(size, "dlp08"))
        self.assertEqual(self.dir_listing(os.path.dirname(out)), ["flaky.bin"])
        self.assertEqual(len(self.src.requests_for("/flaky")), 2)

    def test_DLP_09_cancel_active_builtin_download_stops_and_cleans_tmp(self):
        size = 1024 * 1024
        url = self.src.file_url(size, seed="dlp09", chunks=8, delay=0.25)
        out = self.path("cancel", "slow.bin")
        target = LegacyFileDownloaderTarget(use_aria2=False)
        holder = {}

        def run():
            holder["outcome"] = target.download(url, out, task_id="dlp-09-cancel")

        worker = threading.Thread(target=run, daemon=True)
        worker.start()
        wait_until(lambda: self.src.count() >= 1, timeout=5.0, message="server to receive the download request")
        time.sleep(0.2)
        self.assertTrue(worker.is_alive(), "download finished before it could be cancelled")
        target.cancel("dlp-09-cancel")
        worker.join(timeout=8.0)
        self.assertFalse(worker.is_alive(), "cancelled download did not stop within 8s")
        outcome = holder["outcome"]
        self.assertFalse(outcome.ok, outcome.described())
        self.assertIsNone(outcome.raised, "cancel must return False, not raise")
        self.assertFalse(os.path.exists(out), "cancelled download must not deliver a final file")
        self.assertEqual(self.dir_listing(os.path.dirname(out)), [], "cancelled download must delete its .tmp")
        self.assertEqual(self.src.count(), 1)
        self.assertFalse(target.is_cancelled("dlp-09-cancel"),
                         "cancelled flag must be released when the attempt ends")

    def test_DLP_10_pre_cancelled_task_skips_network_and_can_be_rerun(self):
        size = 128000
        url = self.src.file_url(size, seed="dlp10")
        out = self.path("pre", "task.bin")
        target = LegacyFileDownloaderTarget(use_aria2=False)
        target.mark_cancelled("dlp-10")

        blocked = target.download(url, out, task_id="dlp-10")
        self.assertFalse(blocked.ok, blocked.described())
        self.assertIsNone(blocked.raised)
        self.assertEqual(self.src.count(), 0, "pre-cancelled task must not touch the network")
        self.assertFalse(os.path.exists(os.path.dirname(out)),
                         "pre-cancelled task must not create the destination directory")
        self.assertFalse(target.is_cancelled("dlp-10"))

        rerun = target.download(url, out, task_id="dlp-10")
        self.assertTrue(rerun.ok, rerun.described())
        self.assertEqual(self.file_bytes(out), payload(size, "dlp10"))
        self.assertEqual(self.src.count(), 1)
        self.assertEqual(self.dir_listing(os.path.dirname(out)), ["task.bin"])


if __name__ == "__main__":
    unittest.main()
