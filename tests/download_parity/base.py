"""Shared unittest base for download-chain parity tests."""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, UP031

import os
import shutil
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from harness import MockFileSource, NetworkGuard, wait_until  # noqa: E402


class DownloadParityBase(unittest.TestCase):
    """Per-test isolated temp dir + loopback mock file source + network guard."""

    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="dlp_")
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.src = MockFileSource()
        self.addCleanup(self.src.close)
        self.guard = NetworkGuard()
        self.guard.__enter__()
        self.addCleanup(self.guard.__exit__, None, None, None)

    def tearDown(self):
        # Every test must prove it never tried to leave the loopback range.
        self.assertEqual(self.guard.attempted, [], "outbound network attempts observed")

    def path(self, *parts):
        return os.path.join(self.tmp, *parts)

    def file_bytes(self, path):
        with open(path, "rb") as f:
            return f.read()

    def dir_listing(self, path):
        return sorted(os.listdir(path)) if os.path.isdir(path) else []

    def wait_task(self, app, task_id, statuses=("completed", "failed", "cancelled"), timeout=15.0):
        """Bounded wait until the queue task reaches one of ``statuses``."""

        def ready():
            task = app.get_downloads_snapshot().get(task_id)
            return task if task and task.get("status") in statuses else None

        return wait_until(ready, timeout=timeout, interval=0.01,
                          message="queue task %s to reach %r" % (task_id, statuses))
