"""Group 2: transfer queue, file conflicts, cancellation and retry semantics.

Behavior IDs: Q-01..Q-08 (see README.md).  Runs against the isolated legacy
queue (``adapters.make_legacy_app``): a fake cloud client returns loopback mock
URLs and no config/STRM/integration threads are started.
"""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, UP031

import os
import sys
import time
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from adapters import make_legacy_app  # noqa: E402
from base import DownloadParityBase  # noqa: E402
from harness import payload, wait_until  # noqa: E402


class QueueChainTests(DownloadParityBase):
    def test_Q01_normal_queue_chain_transitions_fields_and_bytes(self):
        size = 1024 * 1024
        data = payload(size, "q01")
        url = self.src.file_url(size, seed="q01", chunks=4, delay=0.15)
        app, cloud = make_legacy_app(self.tmp, {"f1": url}, max_concurrent=2)
        target_dir = self.path("q01", "downloads")

        task_id = app.start_download_task("f1", "movie.bin", target_dir=target_dir)
        initial = app.get_downloads_snapshot()[task_id]
        self.assertIn(initial["status"], ("pending", "getting_url", "downloading"),
                      "task must not be reported terminal right after enqueue")
        self.assertFalse(os.path.exists(os.path.join(target_dir, "movie.bin")))

        task = self.wait_task(app, task_id)
        self.assertEqual(task["status"], "completed", task)
        self.assertEqual(task["fileId"], "f1")
        self.assertEqual(task["fileName"], "movie.bin")
        self.assertEqual(task["percent"], 100)
        self.assertEqual(task["speed"], "完成")
        self.assertEqual(task["speedBytes"], 0.0)
        self.assertEqual(task["eta"], "0s")
        self.assertIsNone(task["error"])
        self.assertIsInstance(task["finishTime"], float)
        self.assertEqual(task["downloaded"], "1.0 MB")
        self.assertEqual(task["total"], "1.0 MB")
        self.assertEqual(os.path.normpath(task["path"]), os.path.normpath(os.path.join(target_dir, "movie.bin")))
        self.assertEqual(self.file_bytes(task["path"]), data)
        self.assertEqual(self.dir_listing(target_dir), ["movie.bin"])
        self.assertEqual(cloud.calls, ["f1"])
        self.assertEqual(self.src.count(), 1)

        snapshot = app.get_downloads_snapshot()
        snapshot[task_id]["status"] = "tampered"
        self.assertEqual(app.get_downloads_snapshot()[task_id]["status"], "completed",
                         "snapshots must be defensive copies")

    def test_Q02_failure_then_retry_succeeds_with_real_bytes(self):
        size = 200000
        data = payload(size, "q02")
        url = self.src.flaky_url("q02", fail=1, size=size, seed="q02")
        app, cloud = make_legacy_app(self.tmp, {"f1": url}, max_concurrent=2)
        target_dir = self.path("q02", "downloads")

        task_id = app.start_download_task("f1", "retry.bin", target_dir=target_dir)
        failed = self.wait_task(app, task_id)
        self.assertEqual(failed["status"], "failed", failed)
        self.assertNotEqual(failed["percent"], 100)
        self.assertIn("500", str(failed["error"]))
        self.assertEqual(failed.get("speedBytes", 0.0), 0.0)
        self.assertIsNone(failed["finishTime"])
        self.assertFalse(os.path.exists(os.path.join(target_dir, "retry.bin")))
        self.assertEqual(self.dir_listing(target_dir), [])
        self.assertEqual(cloud.calls, ["f1"])
        seq_before = failed["seq"]

        self.assertFalse(app.retry_download_task("no-such-task"))
        self.assertTrue(app.retry_download_task(task_id))
        retried = app.get_downloads_snapshot()[task_id]
        self.assertIn(retried["status"], ("pending", "getting_url", "downloading", "completed"),
                      "retry must re-enter the queue rather than stay failed")
        self.assertGreater(retried["seq"], seq_before, "retry must bump queue sequence")
        self.assertIsNone(retried["error"])

        completed = self.wait_task(app, task_id)
        self.assertEqual(completed["status"], "completed", completed)
        self.assertEqual(completed["percent"], 100)
        self.assertIsNone(completed["error"])
        self.assertEqual(self.file_bytes(completed["path"]), data)
        self.assertEqual(self.dir_listing(target_dir), ["retry.bin"])
        self.assertEqual(cloud.calls, ["f1", "f1"])
        self.assertEqual(len(self.src.requests_for("/flaky")), 2)

    def test_Q03_cancel_active_and_pending_tasks_and_cancel_all(self):
        slow_one = self.src.file_url(1024 * 1024, seed="q03a", chunks=8, delay=0.2)
        slow_two = self.src.file_url(1024 * 1024, seed="q03b", chunks=8, delay=0.2)
        fast_three = self.src.file_url(120000, seed="q03c")
        app, cloud = make_legacy_app(
            self.tmp, {"f1": slow_one, "f2": slow_two, "f3": fast_three}, max_concurrent=1)
        target_dir = self.path("q03", "downloads")

        t1 = app.start_download_task("f1", "one.bin", target_dir=target_dir)
        self.wait_task(app, t1, statuses=("downloading",))
        t2 = app.start_download_task("f2", "two.bin", target_dir=target_dir)
        time.sleep(0.2)
        self.assertEqual(app.get_downloads_snapshot()[t2]["status"], "pending",
                         "second task must wait behind the concurrency limit")
        self.assertEqual(cloud.calls, ["f1"], "pending task must not fetch its download URL early")

        app.cancel_download_task(t2)
        time.sleep(0.2)
        self.assertEqual(app.get_downloads_snapshot()[t2]["status"], "cancelled")
        self.assertEqual(cloud.calls, ["f1"])
        self.assertFalse(os.path.exists(os.path.join(target_dir, "two.bin")))

        app.cancel_download_task(t1)
        self.assertEqual(app.get_downloads_snapshot()[t1]["status"], "cancelled")
        wait_until(lambda: not app.downloader.is_cancelled(t1), timeout=8.0,
                   message="cancelled worker to release its task flag")
        time.sleep(0.2)
        self.assertEqual(app.get_downloads_snapshot()[t1]["status"], "cancelled",
                         "worker must not overwrite the cancelled status after it returns")
        self.assertEqual(self.dir_listing(target_dir), [],
                         "cancelled tasks must not leave final/temp files")
        self.assertEqual(cloud.calls, ["f1"])

        t3 = app.start_download_task("f3", "three.bin", target_dir=target_dir)
        done = self.wait_task(app, t3)
        self.assertEqual(done["status"], "completed", done)
        self.assertEqual(self.file_bytes(os.path.join(target_dir, "three.bin")), payload(120000, "q03c"))

        # cancel-all only touches active/pending tasks, never already finished ones.
        t4 = app.start_download_task("f1", "four.bin", target_dir=target_dir)
        self.wait_task(app, t4, statuses=("downloading",))
        t5 = app.start_download_task("f2", "five.bin", target_dir=target_dir)
        time.sleep(0.1)
        cancelled_count = app.cancel_all_downloads()
        self.assertEqual(cancelled_count, 2, "cancel-all must count active+pending tasks")
        snap = app.get_downloads_snapshot()
        self.assertEqual(snap[t4]["status"], "cancelled")
        self.assertEqual(snap[t5]["status"], "cancelled")
        self.assertEqual(snap[t3]["status"], "completed", "completed task must not be cancelled")
        wait_until(lambda: not app.downloader.is_cancelled(t4), timeout=8.0,
                   message="cancel-all worker to stop")
        time.sleep(0.2)
        self.assertNotIn("four.bin", self.dir_listing(target_dir))
        self.assertIn("three.bin", self.dir_listing(target_dir))

    def test_Q04_conflict_policies_and_aria2_control_marker(self):
        app, cloud = make_legacy_app(self.tmp, {})
        cdir = self.path("q04", "conflict")
        os.makedirs(cdir, exist_ok=True)
        existing = os.path.join(cdir, "movie.mp4")
        with open(existing, "wb") as f:
            f.write(b"old")
        resolve = app._resolve_conflict_filename

        self.assertEqual(resolve(cdir, "movie.mp4", "overwrite"), "movie.mp4")
        self.assertEqual(resolve(cdir, "movie.mp4", "rename"), "movie (1).mp4")
        self.assertEqual(resolve(cdir, "movie.mp4", "skip"), "")
        with open(os.path.join(cdir, "movie (1).mp4"), "wb") as f:
            f.write(b"old1")
        self.assertEqual(resolve(cdir, "movie.mp4", "rename"), "movie (2).mp4")
        self.assertEqual(resolve(cdir, "brand-new.mp4", "skip"), "brand-new.mp4")

        # A .aria2 control file marks an in-progress download: resume keeps the name
        # regardless of conflict policy.
        with open(existing + ".aria2", "wb") as f:
            f.write(b"control")
        for policy in ("overwrite", "rename", "skip"):
            self.assertEqual(resolve(cdir, "movie.mp4", policy), "movie.mp4",
                             "existing .aria2 control file must force resume naming (%s)" % policy)
        os.remove(existing + ".aria2")

    def test_Q05_batch_conflict_policies_apply_real_bytes(self):
        size = 150000
        data = payload(size, "q05")
        for policy, expect_name, expect_old in (
            ("skip", "exists.bin", True),
            ("rename", "exists (1).bin", True),
            ("overwrite", "exists.bin", False),
        ):
            with self.subTest(policy=policy):
                case_dir = self.path("q05", policy)
                os.makedirs(case_dir, exist_ok=True)
                with open(os.path.join(case_dir, "exists.bin"), "wb") as f:
                    f.write(b"old-content")
                app, cloud = make_legacy_app(
                    self.tmp, {"f1": self.src.file_url(size, seed="q05")}, max_concurrent=2)
                result = app.start_batch_download_tasks(
                    [{"fileId": "f1", "fileName": "exists.bin", "resType": 1, "fileSize": size}],
                    target_dir=case_dir, conflict_policy=policy)
                self.assertTrue(result["success"])
                if policy == "skip":
                    self.assertEqual(result["queuedCount"], 0)
                    self.assertEqual(result["skippedCount"], 1)
                    self.assertEqual(result["taskIds"], [])
                    time.sleep(0.3)
                    self.assertEqual(self.file_bytes(os.path.join(case_dir, "exists.bin")), b"old-content")
                    self.assertEqual(cloud.calls, [])
                    continue
                self.assertEqual(result["queuedCount"], 1)
                self.assertEqual(result["skippedCount"], 0)
                task = self.wait_task(app, result["taskIds"][0])
                self.assertEqual(task["status"], "completed", task)
                if expect_old:
                    self.assertEqual(self.file_bytes(os.path.join(case_dir, "exists.bin")), b"old-content",
                                     "conflict policy must not touch the original file")
                    self.assertEqual(self.file_bytes(os.path.join(case_dir, expect_name)), data)
                else:
                    self.assertEqual(self.file_bytes(os.path.join(case_dir, "exists.bin")), data)

    def test_Q06_delete_and_clear_remove_local_files_only_when_requested(self):
        size = 90000
        app, cloud = make_legacy_app(
            self.tmp, {"f1": self.src.file_url(size, seed="q06a")}, max_concurrent=2)
        target_dir = self.path("q06", "downloads")
        task_id = app.start_download_task("f1", "del.bin", target_dir=target_dir)
        task = self.wait_task(app, task_id)
        self.assertEqual(task["status"], "completed")
        final = task["path"]
        for sibling in (final + ".aria2", final + ".tmp"):
            with open(sibling, "wb") as f:
                f.write(b"sibling")
        self.assertEqual(self.dir_listing(target_dir), ["del.bin", "del.bin.aria2", "del.bin.tmp"])

        result = app.delete_download_task(task_id, delete_file=True)
        self.assertEqual(result, {"deleted": True, "fileDeleted": True})
        self.assertEqual(self.dir_listing(target_dir), [],
                         "delete_file=True must remove the file and .aria2/.tmp siblings")
        self.assertNotIn(task_id, app.get_downloads_snapshot())

        # clear-completed: delete_file=False keeps files, removes terminal tasks only.
        t_done = app.start_download_task("f1", "keep.bin", target_dir=target_dir)
        self.wait_task(app, t_done)
        cleared = app.clear_completed_tasks(delete_file=False)
        self.assertEqual(cleared["cleared"], 1)
        self.assertEqual(cleared["filesDeleted"], 0)
        self.assertIn("keep.bin", self.dir_listing(target_dir))

        t_done2 = app.start_download_task("f1", "drop.bin", target_dir=target_dir)
        self.wait_task(app, t_done2)
        cleared = app.clear_completed_tasks(delete_file=True)
        self.assertEqual(cleared["cleared"], 1)
        self.assertEqual(cleared["filesDeleted"], 1)
        self.assertNotIn("drop.bin", self.dir_listing(target_dir))
        self.assertIn("keep.bin", self.dir_listing(target_dir))

    def test_Q07_never_reports_completed_without_full_file(self):
        size = 512 * 1024
        data = payload(size, "q07")
        old_bytes = b"old-good-content"
        app, cloud = make_legacy_app(
            self.tmp, {"f1": self.src.file_url(size, seed="q07", chunks=8, delay=0.1)}, max_concurrent=2)
        target_dir = self.path("q07", "downloads")
        os.makedirs(target_dir, exist_ok=True)
        out = os.path.join(target_dir, "guard.bin")
        with open(out, "wb") as f:
            f.write(old_bytes)
        # Initial state is verified once before the worker can replace it; the
        # poll loop below must not hold the final file open while the worker is
        # removing/renaming it (on Windows an open read handle makes that fail
        # with WinError 32), so it stats first and only reads once the size has
        # moved away from the old file.
        self.assertEqual(self.file_bytes(out), old_bytes)

        task_id = app.start_download_task("f1", "guard.bin", target_dir=target_dir)
        old_size = len(old_bytes)
        statuses = []
        while True:
            task = app.get_downloads_snapshot().get(task_id, {})
            status = task.get("status")
            if not statuses or statuses[-1] != status:
                statuses.append(status)
            try:
                size = os.path.getsize(out)
            except FileNotFoundError:
                size = None  # transient gap between remove(old) and rename(tmp)
            if size is not None and size != old_size:
                try:
                    content = self.file_bytes(out)
                except FileNotFoundError:
                    content = None
                if content is not None:
                    self.assertIn(content, (old_bytes, data),
                                  "queue exposed partial/mixed content at the final path during download")
            if status == "completed":
                self.assertEqual(self.file_bytes(out), data,
                                 "task reported completed before the full body was on disk")
                break
            self.assertNotEqual(status, "failed", task)
            time.sleep(0.01)
        self.assertIn("downloading", statuses, "slow download must expose a downloading state")
        self.assertEqual(self.file_bytes(out), data)
        self.assertEqual(self.dir_listing(target_dir), ["guard.bin"])

    def test_Q08_concurrency_limit_holds_and_all_tasks_finish(self):
        payloads = {}
        urls = {}
        for idx in range(4):
            fid = "f%d" % idx
            size = 60000 + idx * 1000
            payloads[fid] = payload(size, "q08-%s" % fid)
            urls[fid] = self.src.file_url(size, seed="q08-%s" % fid, chunks=4, delay=0.1)
        app, cloud = make_legacy_app(self.tmp, urls, max_concurrent=2)
        target_dir = self.path("q08", "downloads")
        task_ids = [
            app.start_download_task(fid, "%s.bin" % fid, target_dir=target_dir)
            for fid in ("f0", "f1", "f2", "f3")
        ]
        max_active = 0
        while True:
            snap = app.get_downloads_snapshot()
            active = [t for t in snap.values() if t.get("status") in ("getting_url", "downloading")]
            max_active = max(max_active, len(active))
            self.assertLessEqual(len(active), 2,
                                 "active downloads (%d) exceeded max_concurrent_downloads=2" % len(active))
            if all(snap[tid]["status"] in ("completed", "failed", "cancelled") for tid in task_ids):
                break
            time.sleep(0.01)
        self.assertLessEqual(max_active, 2)
        for fid in ("f0", "f1", "f2", "f3"):
            self.assertEqual(self.file_bytes(os.path.join(target_dir, "%s.bin" % fid)), payloads[fid])
        self.assertEqual(sorted(cloud.calls), ["f0", "f1", "f2", "f3"])


if __name__ == "__main__":
    unittest.main()
