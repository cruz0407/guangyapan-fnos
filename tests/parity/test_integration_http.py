"""Integration write-operation public HTTP contract checks (behavior group INT-*).

All cloud traffic is served by the local TLS fake cloud (`mock_cloud.FakeCloud`)
via HTTPS_PROXY + a throwaway CA; no real cloud, NAS or external workspace is
contacted.  Jobs/landings live in per-test temp directories.
"""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, S105

import json
import os
import sys
import time
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from harness import (  # noqa: E402
    StartupError,
    TargetServer,
    base_config,
    make_temp_dir,
    pair_integration_client,
)
from mock_cloud import FakeCloud  # noqa: E402

LEGACY_TOKEN = "parity-int-http-token-501"
MAGNET = "magnet:?xt=urn:btih:0123456789ABCDEF0123456789ABCDEF01234567"
TASK_DONE = {
    "taskId": "ct-1",
    "status": 2,
    "fileId": "f1",
    "fileName": "ABC-123.mp4",
    "fileSize": 10,
}


class IntegrationHttpParityTest(unittest.TestCase):
    def setUp(self):
        self.tmp = make_temp_dir(self)
        self.cloud = FakeCloud()
        self.addCleanup(self.cloud.stop)
        self.out_dir = os.path.join(self.tmp, "downloads", "out").replace("\\", "/")
        os.makedirs(self.out_dir, exist_ok=True)
        self.client_id = ""
        self.credential = ""
        self.approved_dir = ""

    def config(self, **integration):
        base = {
            "enabled": True,
            "stability_seconds": 0,
            "max_attempts": 3,
            "reconcile_interval_seconds": 60,
        }
        base.update(integration)
        return base_config(self.tmp, integration=base)

    def _pair(self, server):
        payload = pair_integration_client(server, self.out_dir)
        self.client_id = str(payload.get("client_id") or "")
        self.credential = str(payload.get("credential") or "")
        self.approved_dir = str(payload.get("approved_dir") or "")
        if not self.client_id or not self.credential or not self.approved_dir:
            self.fail(f"pairing did not return client_id/credential/approved_dir: {payload}")
        self.out_dir = self.approved_dir
        return payload

    def start(self, pair=True, **kwargs):
        kwargs.setdefault("cloud", self.cloud)
        server = TargetServer(self.tmp, **kwargs)
        try:
            server.start()
        except StartupError:
            server.cleanup()
            raise
        self.addCleanup(server.cleanup)
        if pair:
            self._pair(server)
        return server

    def _headers(self):
        return {"X-Integration-Token": self.credential}

    def _body(self, **overrides):
        body = {
            "magnet": MAGNET,
            "target_dir": self.out_dir,
            "name": "ABC-123",
            "auto_download": False,
        }
        body.update(overrides)
        return body

    def _jobs_file(self):
        return os.path.join(self.tmp, "data", "integration_jobs.json")

    def _write_job(self, job):
        path = self._jobs_file()
        os.makedirs(os.path.dirname(path), exist_ok=True)
        try:
            with open(path, encoding="utf-8") as handle:
                data = json.load(handle)
        except Exception:
            data = {"version": 1, "updated_at": time.time(), "jobs": []}
        jobs = data.setdefault("jobs", [])
        jobs[:] = [item for item in jobs if item.get("job_id") != job["job_id"]]
        jobs.append(job)
        with open(path, "w", encoding="utf-8") as handle:
            json.dump(data, handle, ensure_ascii=False)

    def _job(self, job_id, status="downloading", **extra):
        landing = os.path.join(self.out_dir, job_id).replace("\\", "/")
        now = time.time() - 3600
        job = {
            "job_id": job_id,
            "client_id": self.client_id,
            "idempotency_key": f"idem-{job_id}",
            "name": "Parity Movie",
            "btih": "0123456789ABCDEF0123456789ABCDEF01234567",
            "magnet": MAGNET,
            "magnet_hash": "0" * 64,
            "selection": {"file_indexes": [], "file_names": []},
            "target_dir": self.out_dir,
            "base_dir": self.out_dir,
            "landing_dir": landing,
            "cloud_parent_id": "",
            "cloud_task_id": "ct-1",
            "cloud_status": 2,
            "cloud_done": True,
            "delivered_files": [
                {"file_id": "f1", "file_name": "movie.mp4", "size": 10, "res_type": 1}
            ],
            "expected_files": [
                {"file_index": 0, "file_name": "movie.mp4", "size": 10}
            ],
            "auto_download": False,
            "status": status,
            "files": [
                {
                    "file_id": "f1",
                    "file_name": "movie.mp4",
                    "safe_name": "movie.mp4",
                    "size": 10,
                    "path": None,
                    "state": "pending",
                    "transfer_task_id": "",
                    "requeues": 0,
                    "verified_size": 0,
                    "error": "",
                }
            ],
            "attempts": 0,
            "last_error": "",
            "can_retry": status == "failed",
            "quarantine_dir": "",
            "created_at": now,
            "updated_at": now,
        }
        job.update(extra)
        return job

    def test_INT_01_create_idempotent_cloud_not_local_done(self):
        """INT-01: create calls fake cloud once, duplicate dedups, cloud_done is not local_done."""
        self.cloud.tasks = [dict(TASK_DONE)]
        server = self.start(config=self.config())
        self.assertEqual(self.cloud.snapshot(), [],
                         "INT-01: startup must not call cloud before any job")
        created = server.request("POST", "/api/integration/jobs",
                                 body=self._body(), headers=self._headers())
        self.assertEqual(created.status, 201,
                         "INT-01: first creation must return 201")
        payload = created.json or {}
        self.assertFalse(payload.get("deduplicated"),
                         "INT-01: first creation deduplicated must be false")
        job = payload.get("job") or {}
        job_id = str(job.get("job_id") or "")
        self.assertNotEqual(job_id, "", "INT-01: created job must have job_id")
        self.assertEqual(job.get("status"), "cloud_done",
                         "INT-01: cloud completion must be reported as cloud_done, not local_done")
        self.assertNotEqual(job.get("status"), "local_done",
                            "INT-01: cloud completion must never be local_done")
        self.assertEqual(job.get("progress", {}).get("verified_files"), 0,
                         "INT-01: cloud_done must not verify files")
        self.assertFalse(os.path.exists(job.get("landing_dir", "")),
                         "INT-01: auto_download=false must not create landing directory")
        self.assertEqual(job.get("files"), [],
                         "INT-01: auto_download=false must not expose delivered files")
        self.assertEqual(self.cloud.count("/cloudcollection/v1/resolve_res"), 1,
                         "INT-01: create must resolve the magnet exactly once")
        self.assertEqual(self.cloud.count("/cloudcollection/v1/create_task"), 1,
                         "INT-01: create must submit the cloud task exactly once")
        self.assertEqual(self.cloud.count("/cloudcollection/v1/list_task"), 1,
                         "INT-01: reconcile must query the fake cloud list once")
        blob = created.text
        self.assertNotIn("magnet:", blob, "INT-01: public job response must not expose magnet")
        self.assertNotIn(self.credential, blob,
                         "INT-01: public job response must not expose credential")
        self.assertNotIn(self.credential, server.output(),
                         "INT-01: logs must not expose credential")

        dup = server.request("POST", "/api/integration/jobs",
                             body=self._body(), headers=self._headers())
        self.assertEqual(dup.status, 200,
                         "INT-01: duplicate idempotency key must return 200 deduplicated")
        dup_payload = dup.json or {}
        self.assertTrue(dup_payload.get("deduplicated"),
                        "INT-01: duplicate submission must be deduplicated")
        self.assertEqual((dup_payload.get("job") or {}).get("job_id"), job_id,
                         "INT-01: duplicate submission must reuse the same job_id")
        self.assertEqual(self.cloud.count("/cloudcollection/v1/resolve_res"), 1,
                         "INT-01: duplicate must not resolve cloud again")
        self.assertEqual(self.cloud.count("/cloudcollection/v1/create_task"), 1,
                         "INT-01: duplicate must not submit cloud task again")
        self.assertEqual(self.cloud.count("/cloudcollection/v1/list_task"), 1,
                         "INT-01: duplicate must not query cloud list again")
        listing = server.request("GET", "/api/integration/jobs", headers=self._headers())
        self.assertEqual(listing.status, 200, "INT-01: job list must return 200")
        self.assertIsInstance(listing.json, dict, "INT-01: job list must be a JSON object")
        self.assertEqual(len(listing.json.get("jobs") or []), 1,
                         "INT-01: duplicate must not create a second job")

    def test_INT_02_target_dir_protection_zero_cloud_calls(self):
        """INT-02: forbidden target_dir returns 403/400 before any cloud request or dir creation."""
        server = self.start(config=self.config())
        outside = os.path.join(self.tmp, "outside").replace("\\", "/")
        cases = [
            (outside, 403, "forbidden"),
            (self.out_dir + "/../escape", 403, "forbidden"),
            (self.out_dir + "/.guangyapan-incomplete/x", 403, "forbidden"),
            ("relative/path", 400, "bad_request"),
        ]
        for target, expected_status, expected_code in cases:
            resp = server.request("POST", "/api/integration/jobs",
                                  body=self._body(target_dir=target),
                                  headers=self._headers())
            self.assertEqual(resp.status, expected_status,
                             f"INT-02: target_dir {target!r} must return {expected_status}")
            self.assertEqual((resp.json or {}).get("code"), expected_code,
                             f"INT-02: target_dir {target!r} code must be {expected_code}")
        self.assertFalse(os.path.exists(outside),
                         "INT-02: rejected outside target_dir must not be created")
        self.assertFalse(os.path.exists(os.path.join(self.out_dir, "escape")),
                         "INT-02: traversal target must not create directory")
        self.assertEqual(self.cloud.snapshot(), [],
                         "INT-02: rejected target_dir must make zero cloud requests")
        listing = server.request("GET", "/api/integration/jobs", headers=self._headers())
        self.assertEqual(listing.json.get("jobs"), [],
                         "INT-02: rejected creations must not persist jobs")

    def test_INT_03_cloud_submit_failure_persists_and_retry_resubmits(self):
        """INT-03: cloud submit failure persists failed/can_retry; retry resubmits and recovers."""
        self.cloud.create_error = "quota exceeded"
        server = self.start(config=self.config())
        resp = server.request("POST", "/api/integration/jobs",
                              body=self._body(), headers=self._headers())
        self.assertEqual(resp.status, 502,
                         "INT-03: cloud submit failure must return 502")
        self.assertEqual((resp.json or {}).get("code"), "upstream",
                         "INT-03: cloud submit failure code must be upstream")
        listing = server.request("GET", "/api/integration/jobs", headers=self._headers())
        jobs = listing.json.get("jobs") or []
        self.assertEqual(len(jobs), 1, "INT-03: failed submission must persist one job")
        job = jobs[0]
        job_id = job.get("job_id")
        self.assertEqual(job.get("status"), "failed",
                         "INT-03: persisted job must be failed")
        self.assertTrue(job.get("can_retry"),
                        "INT-03: failed submission must be retryable")
        self.assertIn("quota exceeded", str(job.get("last_error")),
                      "INT-03: failed job must retain upstream error")
        self.assertEqual(self.cloud.count("/cloudcollection/v1/resolve_res"), 1,
                         "INT-03: failed submit resolves once")
        self.assertEqual(self.cloud.count("/cloudcollection/v1/create_task"), 1,
                         "INT-03: failed submit calls create_task once")
        with open(self._jobs_file(), encoding="utf-8") as handle:
            persisted = json.load(handle)
        self.assertEqual(persisted["jobs"][0]["status"], "failed",
                         "INT-03: failed job must be persisted to disk before retry")

        self.cloud.create_error = None
        self.cloud.tasks = [dict(TASK_DONE)]
        retried = server.request("POST", f"/api/integration/jobs/{job_id}/retry",
                                 body={}, headers=self._headers())
        self.assertEqual(retried.status, 200, "INT-03: retry must return 200")
        retried_job = (retried.json or {}).get("job") or {}
        self.assertEqual(retried_job.get("attempts"), 1,
                         "INT-03: retry must increment attempts to 1")
        self.assertNotEqual(retried_job.get("status"), "failed",
                            "INT-03: retry must clear failed status")
        self.assertEqual(retried_job.get("status"), "cloud_done",
                         "INT-03: successful resubmit must reconcile to cloud_done")
        self.assertEqual(self.cloud.count("/cloudcollection/v1/create_task"), 2,
                         "INT-03: retry must resubmit cloud create_task")
        self.assertEqual(self.cloud.count("/cloudcollection/v1/resolve_res"), 1,
                         "INT-03: retry must not re-resolve when magnet already known")
        listing2 = server.request("GET", "/api/integration/jobs", headers=self._headers())
        self.assertEqual(len(listing2.json.get("jobs") or []), 1,
                         "INT-03: retry must not create a second job")

    def test_INT_04_cancel_quarantines_idempotent_and_local_done_409(self):
        """INT-04: cancel quarantines partial landing, is idempotent, and rejects local_done."""
        pair_server = self.start(config=self.config())
        landing = os.path.join(self.out_dir, "gy-parity-cancel")
        os.makedirs(landing, exist_ok=True)
        with open(os.path.join(landing, "movie.mp4"), "wb") as handle:
            handle.write(b"0123")
        with open(os.path.join(landing, "movie.mp4.aria2"), "wb") as handle:
            handle.write(b"ctrl")
        self._write_job(self._job("gy-parity-cancel", status="downloading",
                                  auto_download=False))
        done_landing = os.path.join(self.out_dir, "gy-parity-done")
        os.makedirs(done_landing, exist_ok=True)
        done_file = os.path.join(done_landing, "movie.mp4")
        with open(done_file, "wb") as handle:
            handle.write(b"0123456789")
        done_job = self._job(
            "gy-parity-done", status="local_done", auto_download=True,
            files=[{
                "file_id": "f1", "file_name": "movie.mp4", "safe_name": "movie.mp4",
                "size": 10, "path": done_file.replace("\\", "/"), "state": "verified",
                "transfer_task_id": "", "requeues": 0, "verified_size": 10, "error": "",
            }],
        )
        self._write_job(done_job)
        pair_server.signal_terminate()
        pair_server.wait_exit(timeout=8)
        server = self.start(config=self.config(), prepare_config=False, pair=False)
        self.assertEqual(self.cloud.snapshot(), [],
                         "INT-04: seeded cancellation checks must not call cloud")

        cancelled = server.request("POST", "/api/integration/jobs/gy-parity-cancel/cancel",
                                   body={}, headers=self._headers())
        self.assertEqual(cancelled.status, 200, "INT-04: cancel must return 200")
        job = (cancelled.json or {}).get("job") or {}
        self.assertEqual(job.get("status"), "cancelled",
                         "INT-04: cancel must set status=cancelled")
        self.assertFalse(job.get("can_retry"), "INT-04: cancelled job can_retry=false")
        quarantine = str(job.get("quarantine_dir") or "")
        self.assertIn(".guangyapan-incomplete", quarantine,
                      "INT-04: cancel must quarantine the landing directory")
        self.assertTrue(os.path.isdir(quarantine),
                        "INT-04: quarantine directory must exist on disk")
        self.assertFalse(os.path.exists(landing),
                         "INT-04: cancelled landing directory must be moved away")
        files = job.get("files") or []
        self.assertTrue(files, "INT-04: cancelled job must retain file manifest entries")
        self.assertEqual(files[0].get("state"), "quarantined",
                         "INT-04: cancelled file state must be quarantined")
        self.assertIsNone(files[0].get("path"),
                          "INT-04: cancelled half-finished file must not expose a delivered path")

        again = server.request("POST", "/api/integration/jobs/gy-parity-cancel/cancel",
                               body={}, headers=self._headers())
        self.assertEqual(again.status, 200, "INT-04: repeated cancel must be idempotent 200")
        again_job = (again.json or {}).get("job") or {}
        self.assertEqual(again_job.get("status"), "cancelled",
                         "INT-04: repeated cancel must stay cancelled")
        self.assertEqual(again_job.get("quarantine_dir"), quarantine,
                         "INT-04: repeated cancel must not re-quarantine")

        done_cancel = server.request("POST", "/api/integration/jobs/gy-parity-done/cancel",
                                     body={}, headers=self._headers())
        self.assertEqual(done_cancel.status, 409,
                         "INT-04: cancelling local_done job must return 409")
        self.assertEqual((done_cancel.json or {}).get("code"), "conflict",
                         "INT-04: local_done cancel code must be conflict")
        self.assertTrue(os.path.isfile(done_file),
                        "INT-04: local_done cancel must not remove delivered file")
        done_view = server.request("GET", "/api/integration/jobs/gy-parity-done",
                                   headers=self._headers())
        self.assertEqual((done_view.json or {}).get("job", {}).get("status"), "local_done",
                         "INT-04: local_done job must stay local_done")
        self.assertEqual(self.cloud.snapshot(), [],
                         "INT-04: cancel flow must not call cloud")

    def test_INT_05_retry_verifies_complete_and_limits(self):
        """INT-05: retry re-verifies complete file, increments attempts, rejects non-failed/maxed."""
        pair_server = self.start(config=self.config())
        landing = os.path.join(self.out_dir, "gy-parity-retry")
        os.makedirs(landing, exist_ok=True)
        file_path = os.path.join(landing, "movie.mp4")
        with open(file_path, "wb") as handle:
            handle.write(b"0123456789")
        past = time.time() - 3600
        os.utime(file_path, (past, past))
        self._write_job(self._job("gy-parity-retry", status="failed",
                                  auto_download=True,
                                  landing_dir=landing.replace("\\", "/"),
                                  files=[], attempts=0, can_retry=True))
        self._write_job(self._job("gy-parity-maxed", status="failed",
                                  files=[], attempts=3, can_retry=True))
        self._write_job(self._job("gy-parity-pending", status="cloud_pending",
                                  files=[], attempts=0, can_retry=False))
        pair_server.signal_terminate()
        pair_server.wait_exit(timeout=8)
        server = self.start(config=self.config(), prepare_config=False, pair=False)
        self.assertEqual(self.cloud.snapshot(), [],
                         "INT-05: local retry checks must not call cloud")

        retried = server.request("POST", "/api/integration/jobs/gy-parity-retry/retry",
                                 body={}, headers=self._headers())
        self.assertEqual(retried.status, 200, "INT-05: retry failed job must return 200")
        job = (retried.json or {}).get("job") or {}
        self.assertEqual(job.get("attempts"), 1,
                         "INT-05: retry must increment attempts")
        self.assertEqual(job.get("status"), "local_done",
                         "INT-05: retry must verify complete existing file to local_done")
        files = job.get("files") or []
        self.assertEqual(files[0].get("state"), "verified",
                         "INT-05: retried complete file must be verified")
        self.assertEqual(
            os.path.normcase(os.path.realpath(files[0].get("path") or "")),
            os.path.normcase(os.path.realpath(file_path)),
            "INT-05: retried file path must point to the complete landing file",
        )
        self.assertFalse(job.get("can_retry"),
                         "INT-05: successful retry must clear can_retry")

        maxed = server.request("POST", "/api/integration/jobs/gy-parity-maxed/retry",
                               body={}, headers=self._headers())
        self.assertEqual(maxed.status, 409,
                         "INT-05: retry at max_attempts must return 409")
        self.assertEqual((maxed.json or {}).get("code"), "conflict",
                         "INT-05: max_attempts conflict code must be conflict")
        pending = server.request("POST", "/api/integration/jobs/gy-parity-pending/retry",
                                 body={}, headers=self._headers())
        self.assertEqual(pending.status, 409,
                         "INT-05: retry non-failed job must return 409")
        self.assertEqual(self.cloud.snapshot(), [],
                         "INT-05: retry verification must make zero cloud requests")

    def _get_job(self, server, job_id):
        resp = server.request("GET", f"/api/integration/jobs/{job_id}",
                              headers=self._headers())
        self.assertEqual(resp.status, 200, "INT: job query must return 200")
        return (resp.json or {}).get("job") or {}

    def _wait_job(self, server, job_id, predicate, timeout=20.0, label="INT"):
        deadline = time.time() + timeout
        last = {}
        while time.time() < deadline:
            last = self._get_job(server, job_id)
            if predicate(last):
                return last
            time.sleep(0.05)
        self.fail(
            f"{label}: job state did not satisfy condition within {timeout}s: "
            + json.dumps(last, ensure_ascii=False)[:800]
        )

    def _wait_transfer_completed(self, server, timeout=20.0):
        deadline = time.time() + timeout
        last = {}
        while time.time() < deadline:
            resp = server.request("GET", "/api/transfers")
            self.assertEqual(resp.status, 200, "INT: /api/transfers must return 200")
            self.assertIsInstance(resp.json, dict, "INT: /api/transfers must be a JSON object")
            last = resp.json
            if any(str(task.get("status")) == "completed" for task in last.values()):
                return last
            time.sleep(0.05)
        self.fail(f"INT: no completed transfer within {timeout}s: {last}")

    def test_INT_06_multi_file_manifest_and_name_selection(self):
        """INT-06: folder expansion yields full manifest; file_names selection sends fileIndexes."""
        self.cloud.resolve_data = {
            "btResInfo": {
                "fileName": "Pack",
                "subfilesNum": 2,
                "subfiles": [
                    {"fileIndex": 0, "fileName": "A-001.mp4", "fileSize": 5},
                    {"fileIndex": 1, "fileName": "B-002.mp4", "fileSize": 7},
                ],
            }
        }
        self.cloud.tasks = [
            {"taskId": "ct-1", "status": 2, "resType": 2,
             "fileId": "folder-1", "fileName": "Pack"},
            {"taskId": "ct-2", "status": 2, "resType": 2,
             "fileId": "folder-1", "fileName": "Pack"},
        ]
        self.cloud.folders = {
            "folder-1": [
                {"fileId": "fa", "fileName": "A-001.mp4", "resType": 1, "fileSize": 5},
                {"fileId": "fb", "fileName": "B-002.mp4", "resType": 1, "fileSize": 7},
            ]
        }
        self.cloud.download_files = {"fa": b"AAAAA", "fb": b"BBBBBBB"}
        server = self.start(config=self.config())

        created = server.request("POST", "/api/integration/jobs",
                                 body=self._body(auto_download=True, name="Pack"),
                                 headers=self._headers())
        self.assertEqual(created.status, 201, "INT-06: multi-file job creation must return 201")
        job_id = str(((created.json or {}).get("job") or {}).get("job_id") or "")
        done = self._wait_job(
            server, job_id, lambda j: j.get("status") in ("local_done", "failed"),
            label="INT-06",
        )
        self.assertEqual(done.get("status"), "local_done",
                         "INT-06: multi-file job must reach local_done after synthetic downloads")
        files = done.get("files") or []
        self.assertEqual([f.get("file_name") for f in files], ["A-001.mp4", "B-002.mp4"],
                         "INT-06: folder expansion must preserve manifest names/order")
        self.assertEqual([f.get("verified_size") for f in files], [5, 7],
                         "INT-06: verified sizes must match expanded folder children")
        for item in files:
            self.assertEqual(item.get("state"), "verified",
                             "INT-06: every expanded child must be verified")
            path = str(item.get("path") or "")
            self.assertTrue(os.path.isfile(path), "INT-06: verified file must exist on disk")
            expected = b"AAAAA" if item.get("file_name") == "A-001.mp4" else b"BBBBBBB"
            with open(path, "rb") as handle:
                self.assertEqual(handle.read(), expected,
                                 "INT-06: landing bytes must match synthetic download")

        create_calls = [r for r in self.cloud.snapshot()
                        if r["path"].endswith("/cloudcollection/v1/create_task")]
        self.assertEqual(len(create_calls), 1, "INT-06: one create_task call for first job")
        self.assertEqual(create_calls[0]["body"].get("fileIndexes"), [0, 1],
                         "INT-06/D77: omitted selection must default to resolve selected indexes")
        paths = self.cloud.paths()
        idx = {name: [i for i, p in enumerate(paths) if p.endswith(name)]
               for name in ("/cloudcollection/v1/resolve_res",
                            "/cloudcollection/v1/create_task",
                            "/cloudcollection/v1/list_task",
                            "/userres/v1/file/get_file_list",
                            "/userres/v1/get_res_download_url")}
        self.assertLess(idx["/cloudcollection/v1/resolve_res"][0],
                        idx["/cloudcollection/v1/create_task"][0],
                        "INT-06: resolve_res must precede create_task")
        self.assertLess(idx["/cloudcollection/v1/create_task"][0],
                        idx["/cloudcollection/v1/list_task"][0],
                        "INT-06: create_task must precede list_task reconcile")
        # D267: integration jobs may list the cloud root (`get_file_list`) to
        # resolve/create the default parent folder before create_task; folder
        # expansion still happens after list_task completes.
        folder_list_calls = [i for i, p in enumerate(paths)
                             if p.endswith("/userres/v1/file/get_file_list")
                             and i > idx["/cloudcollection/v1/list_task"][0]]
        self.assertTrue(folder_list_calls,
                        "INT-06: list_task completion must precede folder expansion")
        url_calls = [r for r in self.cloud.snapshot()
                     if r["path"].endswith("/userres/v1/get_res_download_url")]
        self.assertEqual({r["body"].get("fileId") for r in url_calls}, {"fa", "fb"},
                         "INT-06: download URL must be requested once per expanded child")

        created2 = server.request(
            "POST", "/api/integration/jobs",
            body=self._body(
                auto_download=True,
                name="Pack",
                magnet="magnet:?xt=urn:btih:FEDCBA9876543210FEDCBA9876543210FEDCBA98",
                selection={"file_names": ["B-002.mp4"]},
            ),
            headers=self._headers(),
        )
        self.assertEqual(created2.status, 201,
                         "INT-06: selection job creation must return 201")
        job2_id = str(((created2.json or {}).get("job") or {}).get("job_id") or "")
        done2 = self._wait_job(
            server, job2_id, lambda j: j.get("status") in ("local_done", "failed"),
            label="INT-06-selection",
        )
        self.assertEqual(done2.get("status"), "local_done",
                         "INT-06: selected-file job must reach local_done")
        files2 = done2.get("files") or []
        self.assertEqual([f.get("file_name") for f in files2], ["B-002.mp4"],
                         "INT-06: file_names selection must restrict manifest to B-002.mp4")
        self.assertEqual(files2[0].get("verified_size"), 7,
                         "INT-06: selected file verified size must match child")
        create_calls = [r for r in self.cloud.snapshot()
                        if r["path"].endswith("/cloudcollection/v1/create_task")]
        self.assertEqual(len(create_calls), 2, "INT-06: second job must call create_task once")
        self.assertEqual(create_calls[1]["body"].get("fileIndexes"), [1],
                         "INT-06: selection by file_names must send fileIndexes=[1]")

    def test_INT_07_cloud_disconnected_keeps_job_retryable_by_poll(self):
        """INT-07: list_task failure keeps cloud_pending; later poll recovers to cloud_done."""
        self.cloud.tasks = [dict(TASK_DONE)]
        self.cloud.list_error = "network unreachable"
        server = self.start(config=self.config())
        created = server.request("POST", "/api/integration/jobs",
                                 body=self._body(), headers=self._headers())
        self.assertEqual(created.status, 201,
                         "INT-07: create must still return 201 when reconcile list fails")
        job = (created.json or {}).get("job") or {}
        job_id = str(job.get("job_id") or "")
        self.assertEqual(job.get("status"), "cloud_pending",
                         "INT-07: cloud disconnect must keep job cloud_pending retryable")
        self.assertEqual(job.get("last_error"), "",
                         "INT-07: transient list failure must not set terminal last_error")
        self.assertFalse(os.path.exists(job.get("landing_dir", "")),
                         "INT-07: disconnected cloud must not create landing directory")
        self.assertEqual(self.cloud.count("/cloudcollection/v1/resolve_res"), 1,
                         "INT-07: one resolve before disconnect")
        self.assertEqual(self.cloud.count("/cloudcollection/v1/create_task"), 1,
                         "INT-07: one create_task before disconnect")
        self.assertEqual(self.cloud.count("/cloudcollection/v1/list_task"), 1,
                         "INT-07: one failed list_task during create reconcile")

        self.cloud.list_error = None
        recovered = self._get_job(server, job_id)
        self.assertEqual(recovered.get("status"), "cloud_done",
                         "INT-07: later poll must recover to cloud_done")
        self.assertEqual(recovered.get("progress", {}).get("verified_files"), 0,
                         "INT-07: cloud_done recovery must not verify files")
        self.assertEqual(recovered.get("files"), [],
                         "INT-07: auto_download=false must not expose files after recovery")
        self.assertEqual(self.cloud.count("/cloudcollection/v1/resolve_res"), 1,
                         "INT-07: recovery poll must not resolve again")
        self.assertEqual(self.cloud.count("/cloudcollection/v1/create_task"), 1,
                         "INT-07: recovery poll must not submit again")
        self.assertEqual(self.cloud.count("/cloudcollection/v1/list_task"), 2,
                         "INT-07: recovery poll must query list_task once")
        self._get_job(server, job_id)
        self.assertEqual(self.cloud.count("/cloudcollection/v1/list_task"), 2,
                         "INT-07: terminal cloud_done must not keep polling list_task")

    def test_INT_08_half_finished_quarantine_then_retry_succeeds(self):
        """INT-08: failed download quarantines landing; retry with fixed synthetic file succeeds."""
        self.cloud.tasks = [dict(TASK_DONE)]
        self.cloud.download_files = {}
        server = self.start(config=self.config(max_attempts=3))
        created = server.request("POST", "/api/integration/jobs",
                                 body=self._body(auto_download=True),
                                 headers=self._headers())
        self.assertEqual(created.status, 201,
                         "INT-08: job creation with auto_download must return 201")
        job_id = str(((created.json or {}).get("job") or {}).get("job_id") or "")
        failed = self._wait_job(server, job_id, lambda j: j.get("status") == "failed",
                                label="INT-08")
        self.assertTrue(failed.get("can_retry"),
                        "INT-08: failed synthetic download must be retryable")
        quarantine = str(failed.get("quarantine_dir") or "")
        self.assertIn(".guangyapan-incomplete", quarantine,
                      "INT-08: failed half-finished job must quarantine landing")
        self.assertTrue(os.path.isdir(quarantine),
                        "INT-08: quarantine directory must exist on disk")
        self.assertFalse(os.path.exists(failed.get("landing_dir", "")),
                         "INT-08: failed landing directory must be moved away")
        failed_files = failed.get("files") or []
        if failed_files:
            self.assertNotEqual(failed_files[0].get("state"), "verified",
                                "INT-08: failed half-finished file must not be verified")
            self.assertIsNone(failed_files[0].get("path"),
                              "INT-08: failed half-finished file must not expose path")
        self.assertEqual(self.cloud.count("/userres/v1/get_res_download_url"), 1,
                         "INT-08: first failing attempt requests URL once")
        self.assertEqual(self.cloud.count("/cloudcollection/v1/create_task"), 1,
                         "INT-08: failed local download must not resubmit cloud task")

        self.cloud.download_files = {"f1": b"0123456789"}
        retried = server.request("POST", f"/api/integration/jobs/{job_id}/retry",
                                 body={}, headers=self._headers())
        self.assertEqual(retried.status, 200, "INT-08: retry must return 200")
        retried_job = (retried.json or {}).get("job") or {}
        self.assertEqual(retried_job.get("attempts"), 1,
                         "INT-08: retry must increment attempts")
        done = self._wait_job(server, job_id, lambda j: j.get("status") == "local_done",
                              label="INT-08-retry")
        self.assertEqual(done.get("quarantine_dir"), "",
                         "INT-08: successful retry must clear quarantine_dir field")
        files = done.get("files") or []
        self.assertEqual(len(files), 1, "INT-08: retried manifest must contain one file")
        self.assertEqual(files[0].get("state"), "verified",
                         "INT-08: retried complete file must be verified")
        path = str(files[0].get("path") or "")
        with open(path, "rb") as handle:
            self.assertEqual(handle.read(), b"0123456789",
                             "INT-08: retried file bytes must match synthetic cloud")
        self.assertEqual(self.cloud.count("/userres/v1/get_res_download_url"), 2,
                         "INT-08: retry must request download URL a second time")
        self.assertEqual(self.cloud.count("/cloudcollection/v1/create_task"), 1,
                         "INT-08: local retry with cloud_done must not resubmit cloud task")
        self.assertEqual(self.cloud.count("/cloudcollection/v1/resolve_res"), 1,
                         "INT-08: local retry must not resolve again")

    def test_INT_09_stability_window_blocks_local_done(self):
        """INT-09: fresh mtime blocks local_done until mtime is older than stability window."""
        self.cloud.tasks = [dict(TASK_DONE)]
        self.cloud.download_files = {"f1": b"0123456789"}
        server = self.start(config=self.config(stability_seconds=3600))
        created = server.request("POST", "/api/integration/jobs",
                                 body=self._body(auto_download=True),
                                 headers=self._headers())
        self.assertEqual(created.status, 201, "INT-09: job creation must return 201")
        job_id = str(((created.json or {}).get("job") or {}).get("job_id") or "")
        self._wait_transfer_completed(server)
        inside = self._get_job(server, job_id)
        self.assertEqual(inside.get("status"), "downloading",
                         "INT-09: file inside stability window must keep status downloading")
        self.assertNotEqual(inside.get("status"), "local_done",
                            "INT-09: file inside stability window must not be local_done")
        self.assertEqual(inside.get("progress", {}).get("verified_files"), 0,
                         "INT-09: file inside stability window must not be verified")
        files = inside.get("files") or []
        self.assertEqual(len(files), 1, "INT-09: manifest must contain one file")
        self.assertEqual(files[0].get("state"), "downloading",
                         "INT-09: file inside stability window must stay downloading")
        self.assertIsNone(files[0].get("path"),
                          "INT-09: file inside stability window must not expose a path")
        self.assertEqual(self.cloud.count("/userres/v1/get_res_download_url"), 1,
                         "INT-09: completed task must not trigger another URL request")
        transfers = server.request("GET", "/api/transfers")
        self.assertEqual(len(transfers.json or {}), 1,
                         "INT-09: stability check must not enqueue extra transfer")

        landing = str(inside.get("landing_dir") or "")
        file_path = os.path.join(landing, str(files[0].get("file_name") or ""))
        self.assertTrue(os.path.isfile(file_path),
                        "INT-09: synthetic download must have produced the landing file")
        past = time.time() - 7200
        os.utime(file_path, (past, past))
        done = self._get_job(server, job_id)
        self.assertEqual(done.get("status"), "local_done",
                         "INT-09: file older than stability window must become local_done")
        self.assertEqual(done.get("progress", {}).get("percent"), 100,
                         "INT-09: stable file job must reach 100%")
        done_files = done.get("files") or []
        self.assertEqual(done_files[0].get("state"), "verified",
                         "INT-09: stable file must be verified after window")
        expected_name = str(done_files[0].get("file_name") or "")
        self.assertTrue(str(done_files[0].get("path") or "").endswith(expected_name),
                        "INT-09: stable file must expose its landing path")
        self.assertEqual(self.cloud.count("/userres/v1/get_res_download_url"), 1,
                         "INT-09: becoming stable must not trigger another download URL")
        transfers_after = server.request("GET", "/api/transfers")
        self.assertEqual(len(transfers_after.json or {}), 1,
                         "INT-09: stability release must not enqueue extra transfer")

    def test_INT_10_local_transfer_failure_and_retry_limit(self):
        """INT-10: repeated local failures hit max_attempts and further retry returns 409."""
        self.cloud.tasks = [dict(TASK_DONE)]
        self.cloud.download_files = {}
        server = self.start(config=self.config(max_attempts=1))
        created = server.request("POST", "/api/integration/jobs",
                                 body=self._body(auto_download=True),
                                 headers=self._headers())
        self.assertEqual(created.status, 201, "INT-10: job creation must return 201")
        job_id = str(((created.json or {}).get("job") or {}).get("job_id") or "")
        failed = self._wait_job(server, job_id, lambda j: j.get("status") == "failed",
                                label="INT-10-first-failure")
        self.assertEqual(failed.get("attempts"), 0,
                         "INT-10: first failure must keep attempts at 0")
        self.assertTrue(failed.get("can_retry"),
                        "INT-10: first failure must be retryable")
        self.assertIn(".guangyapan-incomplete", str(failed.get("quarantine_dir") or ""),
                      "INT-10: first local failure must quarantine landing")
        self.assertEqual(self.cloud.count("/userres/v1/get_res_download_url"), 1,
                         "INT-10: first failure requests URL once")

        retried = server.request("POST", f"/api/integration/jobs/{job_id}/retry",
                                 body={}, headers=self._headers())
        self.assertEqual(retried.status, 200, "INT-10: retry within max_attempts must return 200")
        self.assertEqual(((retried.json or {}).get("job") or {}).get("attempts"), 1,
                         "INT-10: retry must set attempts to 1")
        failed2 = self._wait_job(server, job_id, lambda j: j.get("status") == "failed",
                                 label="INT-10-second-failure")
        self.assertEqual(failed2.get("attempts"), 1,
                         "INT-10: second failure must keep attempts at max_attempts=1")
        self.assertTrue(failed2.get("can_retry"),
                        "INT-10: maxed failure still exposes can_retry until retry attempt")
        self.assertEqual(self.cloud.count("/userres/v1/get_res_download_url"), 2,
                         "INT-10: retry must attempt download URL again")

        denied = server.request("POST", f"/api/integration/jobs/{job_id}/retry",
                                body={}, headers=self._headers())
        self.assertEqual(denied.status, 409,
                         "INT-10: retry beyond max_attempts must return 409")
        self.assertEqual((denied.json or {}).get("code"), "conflict",
                         "INT-10: maxed retry code must be conflict")
        self.assertEqual(self.cloud.count("/userres/v1/get_res_download_url"), 2,
                         "INT-10: rejected retry must not request another download URL")
        final = self._get_job(server, job_id)
        self.assertEqual(final.get("status"), "failed",
                         "INT-10: rejected retry must leave job failed")
        for item in final.get("files") or []:
            self.assertIsNone(item.get("path"),
                              "INT-10: failed local transfer must not expose a delivered path")

    def _account_config(self, **overrides):
        config = self.config(**overrides)
        config["access_token"] = "d75-access-token"
        config["refresh_token"] = "d75-refresh-token"
        config["expires_at"] = 4102444800
        return config

    def _cloud_d75(self, prefix):
        return [r for r in self.cloud.snapshot() if r["path"].startswith(prefix)]

    def test_D75_01_account_create_uses_shared_cloudcollection_and_lists_in_cloud_add(self):
        """D75: logged-in account submits via official cloudcollection, visible in cloud-add tasks."""
        self.cloud.tasks = [dict(TASK_DONE)]
        server = self.start(
            config=self._account_config(),
            env_extra={"GUANGYAPAN_CURL": os.path.join(self.tmp, "no-such-curl")},
        )
        created = server.request("POST", "/api/integration/jobs",
                                 body=self._body(auto_download=False),
                                 headers=self._headers())
        self.assertEqual(created.status, 201, created.text)
        job = (created.json or {}).get("job") or {}
        self.assertEqual(job.get("status"), "cloud_done",
                         "D75: account-backed integration job must reach cloud_done")
        calls = self._cloud_d75("/cloudcollection/")
        self.assertEqual([r["path"] for r in calls], [
            "/cloudcollection/v1/resolve_res",
            "/cloudcollection/v1/create_task",
            "/cloudcollection/v1/list_task",
        ], "D75: account path must use the normal cloudcollection endpoints")
        for call in calls:
            headers = call.get("headers") or {}
            self.assertEqual(headers.get("authorization"), "Bearer d75-access-token",
                             "D75: integration cloud calls must use the logged-in account client")
            self.assertEqual(call.get("connect"), "api.guangyapan.com:443",
                             "D75: integration cloud calls must target the official API host")
            self.assertTrue(headers.get("did"), "D75: official device headers must be sent")
            self.assertTrue(headers.get("smid"), "D75: official device fingerprint must be sent")
        self.assertEqual(calls[1].get("body", {}).get("url"), MAGNET,
                         "D75: create_task body must keep the magnet url")
        self.assertEqual(calls[1].get("body", {}).get("newName"), "ABC-123",
                         "D75: create_task body must keep newName")

        before = len(self.cloud.snapshot())
        tasks = server.request("GET", "/api/cloud-add/tasks")
        self.assertEqual(tasks.status, 200, tasks.text)
        listed = tasks.json or {}
        self.assertEqual(listed.get("total"), 1, "D75: cloud-add tasks must list cloud total")
        self.assertEqual([t.get("taskId") for t in listed.get("list") or []], ["ct-1"],
                         "D75: integration-created cloud task must appear in cloud-add list")
        cloud_add_calls = self.cloud.snapshot()[before:]
        list_calls = [r for r in cloud_add_calls if r["path"].endswith("/cloudcollection/v1/list_task")]
        self.assertEqual(len(list_calls), 1, "D75: cloud-add list must use list_task")
        self.assertEqual(list_calls[0].get("body"), {"page": 0, "pageSize": 100, "type": 0},
                         "D75: cloud-add list_task body must match cloud list contract")
        self.assertEqual((list_calls[0].get("headers") or {}).get("authorization"),
                         "Bearer d75-access-token",
                         "D75: cloud-add and integration must share the same account client identity")

    def test_D75_02_account_retry_and_refresh_use_same_account_channel(self):
        """D75: retry and job refresh poll cloud on the logged-in account client."""
        self.cloud.create_error = "quota exceeded"
        server = self.start(
            config=self._account_config(),
            env_extra={"GUANGYAPAN_CURL": os.path.join(self.tmp, "no-such-curl")},
        )
        failed = server.request("POST", "/api/integration/jobs",
                                body=self._body(), headers=self._headers())
        self.assertEqual(failed.status, 502, failed.text)
        listing = server.request("GET", "/api/integration/jobs", headers=self._headers())
        job_id = (listing.json.get("jobs") or [{}])[0].get("job_id")
        self.assertTrue(job_id, "D75: failed account job must be persisted")

        self.cloud.create_error = None
        self.cloud.tasks = [dict(TASK_DONE)]
        self.cloud.list_error = "network unreachable"
        retried = server.request("POST", f"/api/integration/jobs/{job_id}/retry",
                                 body={}, headers=self._headers())
        self.assertEqual(retried.status, 200, retried.text)
        pending = (retried.json or {}).get("job") or {}
        self.assertEqual(pending.get("status"), "cloud_pending",
                         "D75: retry with list disconnect stays cloud_pending retryable")
        self.cloud.list_error = None
        recovered = self._get_job(server, job_id)
        self.assertEqual(recovered.get("status"), "cloud_done",
                         "D75: refresh poll must recover via the account channel")
        calls = self._cloud_d75("/cloudcollection/")
        retry_calls = [r for r in calls if r["path"].endswith("/cloudcollection/v1/create_task")]
        self.assertEqual(len(retry_calls), 2, "D75: initial failure and retry call create_task")
        list_calls = [r for r in calls if r["path"].endswith("/cloudcollection/v1/list_task")]
        self.assertGreaterEqual(len(list_calls), 2,
                                "D75: retry and refresh poll list_task on the account channel")
        for call in calls:
            self.assertEqual((call.get("headers") or {}).get("authorization"),
                             "Bearer d75-access-token",
                             "D75: retry/refresh must never bypass the logged-in account client")

    def test_D75_03_logged_out_without_isolation_returns_clear_login_prompt(self):
        """D75: no account and no explicit isolation proxy returns login prompt, zero cloud calls."""
        server = self.start(
            config=self.config(),
            env_extra={
                "HTTPS_PROXY": "",
                "https_proxy": "",
                "SSL_CERT_FILE": "",
            },
        )
        resp = server.request("POST", "/api/integration/jobs",
                              body=self._body(), headers=self._headers())
        self.assertEqual(resp.status, 502, resp.text)
        payload = resp.json or {}
        self.assertEqual(payload.get("code"), "upstream",
                         "D75: missing login must map to upstream 502")
        self.assertEqual(payload.get("error"),
                         "光鸭账号未登录，请先在光鸭登录账号后再提交联动作业",
                         "D75: missing login must return the clear login prompt")
        self.assertNotIn("未配置隔离代理", resp.text,
                         "D75: real deployment must no longer report isolation proxy wording")
        self.assertEqual(self.cloud.snapshot(), [],
                         "D75: logged-out create must not contact any cloud or proxy endpoint")
        listing = server.request("GET", "/api/integration/jobs", headers=self._headers())
        self.assertEqual(listing.json.get("jobs"), [],
                         "D75: rejected logged-out create must not persist a job")

    def _read_saved_jobs(self):
        with open(self._jobs_file(), encoding="utf-8") as handle:
            return json.load(handle).get("jobs") or []

    def test_D77_01_resolve_matches_cloud_add_payload_and_selected_flags(self):
        """D77: paired resolve returns the exact cloud-add resolve payload (bt selected + URL)."""
        self.cloud.resolve_data = {
            "btResInfo": {
                "fileName": "Pack",
                "subfilesNum": 3,
                "excludeIndices": [1],
                "subfiles": [
                    {"fileIndex": 0, "fileName": "A-001.mp4", "fileSize": 10},
                    {"fileIndex": 1, "fileName": "B-002.mp4", "fileSize": 20},
                    {"fileIndex": 2, "fileName": "C-003.mp4", "fileSize": 30},
                ],
            }
        }
        server = self.start(
            config=self._account_config(),
            env_extra={"GUANGYAPAN_CURL": os.path.join(self.tmp, "no-such-curl")},
        )
        unauth = server.request("POST", "/api/integration/resolve", body={"url": MAGNET})
        self.assertEqual(unauth.status, 401, "D77: resolve must require X-Integration-Token")
        wrong = server.request("POST", "/api/integration/resolve", body={"url": MAGNET},
                               headers={"X-Integration-Token": "wrong"})
        self.assertEqual(wrong.status, 401, "D77: wrong credential must return 401")

        integ = server.request("POST", "/api/integration/resolve",
                               body={"url": MAGNET}, headers=self._headers())
        web = server.request("POST", "/api/cloud-add/resolve", body={"url": MAGNET})
        self.assertEqual(integ.status, 200, integ.text)
        self.assertEqual(web.status, 200, web.text)
        payload = integ.json or {}
        self.assertEqual(payload, web.json,
                         "D77: paired resolve payload must match /api/cloud-add/resolve exactly")
        self.assertTrue(payload.get("success"))
        self.assertEqual(payload.get("type"), "bt")
        self.assertEqual(payload.get("title"), "Pack")
        self.assertEqual(payload.get("totalSize"), 60)
        self.assertEqual(payload.get("formattedTotalSize"), "60 B")
        self.assertEqual(payload.get("url"), MAGNET)
        self.assertTrue(payload.get("hasSubfiles"))
        files = payload.get("files") or []
        self.assertEqual([f.get("fileIndex") for f in files], [0, 1, 2])
        self.assertEqual([f.get("selected") for f in files], [True, False, True],
                         "D77: selected must come from excludeIndices")
        self.assertEqual([f.get("formattedSize") for f in files], ["10 B", "20 B", "30 B"])
        calls = [r for r in self.cloud.snapshot()
                 if r["path"].endswith("/cloudcollection/v1/resolve_res")]
        self.assertTrue(calls, "D77: resolve must use the account cloudchannel")
        self.assertEqual((calls[-1].get("headers") or {}).get("authorization"),
                         "Bearer d75-access-token",
                         "D77: logged-in account client must be used")

        self.cloud.resolve_data = {"urlResInfo": {"fileName": "direct.bin", "fileSize": 2048}}
        url = "http://example.invalid/direct.bin"
        integ_url = server.request("POST", "/api/integration/resolve",
                                   body={"url": url}, headers=self._headers())
        web_url = server.request("POST", "/api/cloud-add/resolve", body={"url": url})
        self.assertEqual(integ_url.status, 200, integ_url.text)
        self.assertEqual(integ_url.json, web_url.json,
                         "D77: URL resource resolve payload must match cloud-add exactly")
        url_payload = integ_url.json or {}
        self.assertEqual(url_payload.get("type"), "url")
        self.assertFalse(url_payload.get("hasSubfiles"))
        self.assertEqual(url_payload.get("formattedTotalSize"), "2.0 KB")
        self.assertEqual(url_payload.get("files", [{}])[0].get("selected"), True)
        self.assertEqual(url_payload.get("url"), url)

    def test_D77_02_resolve_errors_are_safe_and_validated(self):
        """D77: resolve validates input and maps upstream failures to safe 502."""
        self.cloud.resolve_error = "magnet:?xt=urn:btih:SECRET token=SECRET"
        server = self.start(
            config=self._account_config(),
            env_extra={"GUANGYAPAN_CURL": os.path.join(self.tmp, "no-such-curl")},
        )
        sensitive = server.request("POST", "/api/integration/resolve",
                                   body={"url": MAGNET}, headers=self._headers())
        self.assertEqual(sensitive.status, 502, sensitive.text)
        self.assertEqual((sensitive.json or {}).get("code"), "upstream")
        self.assertNotIn("SECRET", sensitive.text, "D77: upstream error must be sanitized")
        self.assertEqual((sensitive.json or {}).get("error"), "云端请求失败")

        self.cloud.resolve_error = "quota exceeded"
        upstream = server.request("POST", "/api/integration/resolve",
                                  body={"url": MAGNET}, headers=self._headers())
        self.assertEqual(upstream.status, 502, upstream.text)
        self.assertIn("quota exceeded", str((upstream.json or {}).get("error")))

        empty = server.request("POST", "/api/integration/resolve",
                               body={"url": "  "}, headers=self._headers())
        self.assertEqual(empty.status, 400, empty.text)
        self.assertEqual((empty.json or {}).get("code"), "bad_request")
        self.assertEqual((empty.json or {}).get("error"), "URL 不能为空")

    def test_D77_03_resolve_disabled_gate_returns_404(self):
        """D77: resolve is gated by integration enabled before auth."""
        config = self.config()
        config["integration"]["enabled"] = False
        server = self.start(config=config, pair=False)
        disabled = server.request("POST", "/api/integration/resolve", body={"url": MAGNET})
        self.assertEqual(disabled.status, 404, disabled.text)
        self.assertEqual((disabled.json or {}).get("code"), "disabled")
        self.assertEqual(self.cloud.snapshot(), [])

    def test_D77_04_job_selection_defaults_explicit_and_wrap_folder(self):
        """D77: job create applies resolve selected defaults, explicit selection and wrap folder."""
        self.cloud.resolve_data = {
            "btResInfo": {
                "fileName": "Pack",
                "subfilesNum": 3,
                "excludeIndices": [1],
                "subfiles": [
                    {"fileIndex": 0, "fileName": "A-001.mp4", "fileSize": 5},
                    {"fileIndex": 1, "fileName": "B-002.mp4", "fileSize": 7},
                    {"fileIndex": 2, "fileName": "C-003.mp4", "fileSize": 9},
                ],
            }
        }
        server = self.start(
            config=self._account_config(),
            env_extra={"GUANGYAPAN_CURL": os.path.join(self.tmp, "no-such-curl")},
        )
        default_job = server.request("POST", "/api/integration/jobs",
                                     body=self._body(auto_download=False),
                                     headers=self._headers())
        self.assertEqual(default_job.status, 201, default_job.text)
        create_calls = [r for r in self.cloud.snapshot()
                        if r["path"].endswith("/cloudcollection/v1/create_task")]
        self.assertEqual(create_calls[-1]["body"].get("fileIndexes"), [0, 2],
                         "D77: omitted selection must send resolved selected indexes")
        saved = self._read_saved_jobs()
        default_saved = saved[-1]
        self.assertEqual([f["file_name"] for f in default_saved["expected_files"]],
                         ["A-001.mp4", "C-003.mp4"],
                         "D77: expected_files must only contain selected files")
        self.assertEqual(default_saved.get("wrap_folder_name"), "")

        explicit = server.request(
            "POST", "/api/integration/jobs",
            body=self._body(
                auto_download=False,
                magnet="magnet:?xt=urn:btih:FEDCBA9876543210FEDCBA9876543210FEDCBA98",
                selection={"file_names": ["B-002.mp4"]},
            ),
            headers=self._headers(),
        )
        self.assertEqual(explicit.status, 201, explicit.text)
        create_calls = [r for r in self.cloud.snapshot()
                        if r["path"].endswith("/cloudcollection/v1/create_task")]
        self.assertEqual(create_calls[-1]["body"].get("fileIndexes"), [1],
                         "D77: explicit selection must override resolved defaults")
        explicit_saved = self._read_saved_jobs()[-1]
        self.assertEqual([f["file_name"] for f in explicit_saved["expected_files"]],
                         ["B-002.mp4"])

        single_wrap = server.request(
            "POST", "/api/integration/jobs",
            body=self._body(
                auto_download=False,
                name="Wrapped",
                magnet="magnet:?xt=urn:btih:1111111111111111111111111111111111111111",
                selection={"file_indexes": [0]},
                cloud_parent_id="parent-root",
                wrap_folder_name=' a:b*?"<>| ',
            ),
            headers=self._headers(),
        )
        self.assertEqual(single_wrap.status, 201, single_wrap.text)
        dir_calls = [r for r in self.cloud.snapshot()
                     if r["path"].endswith("/userres/v1/file/create_dir")
                     and (r.get("body") or {}).get("parentId") == "parent-root"]
        self.assertEqual(len(dir_calls), 1, "D77: wrap folder must create a folder once")
        self.assertEqual(dir_calls[0]["body"].get("parentId"), "parent-root")
        self.assertEqual(dir_calls[0]["body"].get("name"), "a_b_",
                         "D77/D86: wrap folder name must use the shared sanitizer")
        create_calls = [r for r in self.cloud.snapshot()
                        if r["path"].endswith("/cloudcollection/v1/create_task")]
        wrapped_body = create_calls[-1]["body"]
        self.assertTrue(wrapped_body.get("parentId", "").startswith("dir-"),
                        "D77: create_task parent must point at the wrap folder")
        self.assertEqual(wrapped_body.get("fileIndexes"), [0])
        wrapped_saved = self._read_saved_jobs()[-1]
        self.assertEqual(wrapped_saved.get("wrap_folder_name"), "a_b_")
        self.assertTrue(str(wrapped_saved.get("cloud_wrap_folder_id", "")).startswith("dir-"))
        self.assertTrue(str(wrapped_saved.get("landing_dir", "")).replace(chr(92), "/").endswith("/a_b_"),
                        "D86: local landing must use <target>/<wrap_folder_name>")
        self.assertEqual(wrapped_saved.get("target_dir"),
                         os.path.dirname(str(wrapped_saved.get("landing_dir", ""))).replace(chr(92), "/"))

        # D86: another job must not share the same local visible wrap folder.
        before_create = len([r for r in self.cloud.snapshot()
                             if r["path"].endswith("/cloudcollection/v1/create_task")])
        reuse = server.request(
            "POST", "/api/integration/jobs",
            body=self._body(
                auto_download=False,
                name="Wrapped2",
                magnet="magnet:?xt=urn:btih:2222222222222222222222222222222222222222",
                selection={"file_indexes": [2]},
                cloud_parent_id="parent-root",
                wrap_folder_name="a_b_",
            ),
            headers=self._headers(),
        )
        self.assertEqual(reuse.status, 409, reuse.text)
        self.assertEqual((reuse.json or {}).get("code"), "conflict")
        self.assertIn("占用", str((reuse.json or {}).get("error")))
        after_create = len([r for r in self.cloud.snapshot()
                            if r["path"].endswith("/cloudcollection/v1/create_task")])
        self.assertEqual(after_create, before_create,
                         "D86: conflicting local wrap folder must reject before cloud create")

        # A different wrap name remains independent and gets its own local and
        # cloud same-named folder.
        different = server.request(
            "POST", "/api/integration/jobs",
            body=self._body(
                auto_download=False,
                name="Wrapped3",
                magnet="magnet:?xt=urn:btih:2222222222222222222222222222222222222223",
                selection={"file_indexes": [2]},
                cloud_parent_id="parent-root",
                wrap_folder_name="OtherWrap",
            ),
            headers=self._headers(),
        )
        self.assertEqual(different.status, 201, different.text)
        other_saved = self._read_saved_jobs()[-1]
        self.assertEqual(other_saved.get("wrap_folder_name"), "OtherWrap")
        self.assertTrue(str(other_saved.get("landing_dir", "")).replace(chr(92), "/").endswith("/OtherWrap"))
        dir_calls = [r for r in self.cloud.snapshot()
                     if r["path"].endswith("/userres/v1/file/create_dir")
                     and (r.get("body") or {}).get("parentId") == "parent-root"]
        self.assertEqual(len(dir_calls), 2, "D86: different wrap name creates its own cloud folder")
        self.assertEqual(dir_calls[-1]["body"].get("name"), "OtherWrap")

        # Multi-select with wrap folder is a clear 400 before any cloud create.
        before = len([r for r in self.cloud.snapshot()
                      if r["path"].endswith("/cloudcollection/v1/create_task")])
        multi = server.request(
            "POST", "/api/integration/jobs",
            body=self._body(
                auto_download=False,
                name="Multi",
                magnet="magnet:?xt=urn:btih:3333333333333333333333333333333333333333",
                wrap_folder_name="MultiWrap",
            ),
            headers=self._headers(),
        )
        self.assertEqual(multi.status, 400, multi.text)
        self.assertEqual((multi.json or {}).get("code"), "bad_request")
        self.assertIn("同名文件夹", str((multi.json or {}).get("error")))
        after = len([r for r in self.cloud.snapshot()
                     if r["path"].endswith("/cloudcollection/v1/create_task")])
        self.assertEqual(after, before, "D77: rejected multi-select wrap must not submit cloud task")

        # No-subfile resource with wrap folder is allowed and sends no fileIndexes.
        self.cloud.resolve_data = {"btResInfo": {"fileName": "Single", "subfiles": []}}
        no_sub = server.request(
            "POST", "/api/integration/jobs",
            body=self._body(
                auto_download=False,
                name="NoSub",
                magnet="magnet:?xt=urn:btih:4444444444444444444444444444444444444444",
                cloud_parent_id="parent-root",
                wrap_folder_name="SingleWrap",
            ),
            headers=self._headers(),
        )
        self.assertEqual(no_sub.status, 201, no_sub.text)
        create_calls = [r for r in self.cloud.snapshot()
                        if r["path"].endswith("/cloudcollection/v1/create_task")]
        self.assertNotIn("fileIndexes", create_calls[-1]["body"],
                         "D77: no-subfile wrap job must omit fileIndexes")
        self.assertTrue(create_calls[-1]["body"].get("parentId", "").startswith("dir-"))
        no_sub_saved = self._read_saved_jobs()[-1]
        self.assertEqual(no_sub_saved.get("wrap_folder_name"), "SingleWrap")
        self.assertTrue(str(no_sub_saved.get("landing_dir", "")).replace(chr(92), "/").endswith("/SingleWrap"))

        # Folder creation failure is a safe 502 and leaves the job retryable.
        self.cloud.resolve_data = {
            "btResInfo": {
                "fileName": "Pack",
                "subfilesNum": 2,
                "subfiles": [
                    {"fileIndex": 0, "fileName": "A-001.mp4", "fileSize": 5},
                    {"fileIndex": 1, "fileName": "B-002.mp4", "fileSize": 7},
                ],
            }
        }
        self.cloud.create_dir_error = "token SECRET"
        failed_wrap = server.request(
            "POST", "/api/integration/jobs",
            body=self._body(
                auto_download=False,
                name="FailWrap",
                magnet="magnet:?xt=urn:btih:5555555555555555555555555555555555555555",
                selection={"file_indexes": [0]},
                cloud_parent_id="parent-root",
                wrap_folder_name="FailWrap",
            ),
            headers=self._headers(),
        )
        self.assertEqual(failed_wrap.status, 502, failed_wrap.text)
        self.assertEqual((failed_wrap.json or {}).get("code"), "upstream")
        self.assertIn("创建同名文件夹失败", str((failed_wrap.json or {}).get("error")))
        self.assertNotIn("SECRET", failed_wrap.text)
        failed_saved = self._read_saved_jobs()[-1]
        self.assertEqual(failed_saved.get("status"), "failed")
        self.assertTrue(failed_saved.get("can_retry"))
        self.assertEqual(failed_saved.get("cloud_wrap_folder_id"), "")
        self.assertTrue(str(failed_saved.get("landing_dir", "")).replace(chr(92), "/").endswith("/FailWrap"))

        self.cloud.create_dir_error = None
        task_id = str(failed_saved.get("job_id") or "")
        retried = server.request(
            "POST", f"/api/integration/jobs/{task_id}/retry",
            body={}, headers=self._headers(),
        )
        self.assertEqual(retried.status, 200, retried.text)
        retried_saved = self._read_saved_jobs()[-1]
        self.assertTrue(str(retried_saved.get("cloud_wrap_folder_id", "")).startswith("dir-"))
        self.assertTrue(str(retried_saved.get("landing_dir", "")).replace(chr(92), "/").endswith("/FailWrap"))
        create_calls = [r for r in self.cloud.snapshot()
                        if r["path"].endswith("/cloudcollection/v1/create_task")]
        self.assertEqual(create_calls[-1]["body"].get("parentId"),
                         retried_saved.get("cloud_wrap_folder_id"))

    def test_D267_01_default_parent_reuses_manual_folder_creates_when_missing_and_wraps(self):
        """D267: empty cloud_parent_id reuses/creates 来自：云添加 like manual cloud-add."""
        self.cloud.folders = {
            "": [
                {"fileId": "file-same-name", "fileName": "来自：云添加", "resType": 1},
                {"fileId": "manual-default", "fileName": "来自: 云添加", "resType": 2},
                {"fileId": "other-folder", "fileName": "Other", "resType": 2},
            ]
        }
        server = self.start(
            config=self._account_config(),
            env_extra={"GUANGYAPAN_CURL": os.path.join(self.tmp, "no-such-curl")},
        )
        first = server.request(
            "POST", "/api/integration/jobs",
            body=self._body(auto_download=False), headers=self._headers(),
        )
        self.assertEqual(first.status, 201, first.text)
        create_calls = [r for r in self.cloud.snapshot()
                        if r["path"].endswith("/cloudcollection/v1/create_task")]
        self.assertEqual(create_calls[-1]["body"].get("parentId"), "manual-default",
                         "D267: existing manual default folder must be reused")
        self.assertEqual(
            [r for r in self.cloud.snapshot()
             if r["path"].endswith("/userres/v1/file/create_dir")],
            [],
            "D267: reusing an existing default folder must not create another",
        )
        self.assertIn("", self.cloud.file_list_requests,
                      "D267: default discovery must list the account root")
        first_saved = self._read_saved_jobs()[-1]
        self.assertEqual(first_saved.get("cloud_parent_id"), "manual-default")

        # Missing default folder: create canonical 来自：云添加 under the root.
        self.cloud.folders = {}
        second = server.request(
            "POST", "/api/integration/jobs",
            body=self._body(
                auto_download=False,
                magnet="magnet:?xt=urn:btih:ABABABABABABABABABABABABABABABABABABABAB",
            ),
            headers=self._headers(),
        )
        self.assertEqual(second.status, 201, second.text)
        dir_calls = [r for r in self.cloud.snapshot()
                     if r["path"].endswith("/userres/v1/file/create_dir")]
        self.assertEqual(len(dir_calls), 1, "D267: missing default folder must be created once")
        self.assertEqual(dir_calls[0]["body"].get("name"), "来自：云添加")
        self.assertEqual(dir_calls[0]["body"].get("parentId"), "")
        create_calls = [r for r in self.cloud.snapshot()
                        if r["path"].endswith("/cloudcollection/v1/create_task")]
        created_parent = str(create_calls[-1]["body"].get("parentId") or "")
        self.assertTrue(created_parent.startswith("dir-"), created_parent)
        second_saved = self._read_saved_jobs()[-1]
        self.assertEqual(second_saved.get("cloud_parent_id"), created_parent,
                         "D267: resolved default parent id must be persisted")

        # The created default folder is reused by the next job (no duplicate).
        third = server.request(
            "POST", "/api/integration/jobs",
            body=self._body(
                auto_download=False,
                magnet="magnet:?xt=urn:btih:CDCDCDCDCDCDCDCDCDCDCDCDCDCDCDCDCDCDCDCD",
            ),
            headers=self._headers(),
        )
        self.assertEqual(third.status, 201, third.text)
        self.assertEqual(
            len([r for r in self.cloud.snapshot()
                 if r["path"].endswith("/userres/v1/file/create_dir")]),
            1,
            "D267: later jobs must reuse the created default folder",
        )
        create_calls = [r for r in self.cloud.snapshot()
                        if r["path"].endswith("/cloudcollection/v1/create_task")]
        self.assertEqual(create_calls[-1]["body"].get("parentId"), created_parent)

        # wrap_folder_name creates its wrapper folder under the default parent.
        wrapped = server.request(
            "POST", "/api/integration/jobs",
            body=self._body(
                auto_download=False,
                selection={"file_indexes": [0]},
                magnet="magnet:?xt=urn:btih:EFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEFEF",
                wrap_folder_name="WrapD267",
            ),
            headers=self._headers(),
        )
        self.assertEqual(wrapped.status, 201, wrapped.text)
        dir_calls = [r for r in self.cloud.snapshot()
                     if r["path"].endswith("/userres/v1/file/create_dir")]
        self.assertEqual(len(dir_calls), 2)
        self.assertEqual(dir_calls[-1]["body"].get("name"), "WrapD267")
        self.assertEqual(dir_calls[-1]["body"].get("parentId"), created_parent)
        create_calls = [r for r in self.cloud.snapshot()
                        if r["path"].endswith("/cloudcollection/v1/create_task")]
        wrap_id = str(create_calls[-1]["body"].get("parentId") or "")
        self.assertTrue(wrap_id.startswith("dir-") and wrap_id != created_parent, wrap_id)
        wrapped_saved = self._read_saved_jobs()[-1]
        self.assertEqual(wrapped_saved.get("cloud_parent_id"), created_parent)
        self.assertEqual(wrapped_saved.get("cloud_wrap_folder_id"), wrap_id)
        self.assertTrue(str(wrapped_saved.get("landing_dir", "")).replace(chr(92), "/").endswith("/WrapD267"))

        # Explicit cloud_parent_id wins and never lists the root for defaults.
        root_lists_before = self.cloud.file_list_requests.count("")
        explicit = server.request(
            "POST", "/api/integration/jobs",
            body=self._body(
                auto_download=False,
                magnet="magnet:?xt=urn:btih:1212121212121212121212121212121212121212",
                cloud_parent_id="parent-explicit",
            ),
            headers=self._headers(),
        )
        self.assertEqual(explicit.status, 201, explicit.text)
        self.assertEqual(self.cloud.file_list_requests.count(""), root_lists_before,
                         "D267: explicit parent must skip default root discovery")
        create_calls = [r for r in self.cloud.snapshot()
                        if r["path"].endswith("/cloudcollection/v1/create_task")]
        self.assertEqual(create_calls[-1]["body"].get("parentId"), "parent-explicit")
        self.assertEqual(self._read_saved_jobs()[-1].get("cloud_parent_id"), "parent-explicit")

    def test_D267_02_default_parent_failures_are_safe_and_retryable(self):
        """D267: lookup/create failures return sanitized 502 and never root-fallback."""
        server = self.start(
            config=self._account_config(),
            env_extra={"GUANGYAPAN_CURL": os.path.join(self.tmp, "no-such-curl")},
        )
        self.cloud.create_dir_error = "token SECRET"
        failed = server.request(
            "POST", "/api/integration/jobs",
            body=self._body(auto_download=False), headers=self._headers(),
        )
        self.assertEqual(failed.status, 502, failed.text)
        self.assertEqual((failed.json or {}).get("code"), "upstream")
        self.assertIn("创建默认云文件夹失败", str((failed.json or {}).get("error")))
        self.assertNotIn("SECRET", failed.text)
        self.assertEqual(self.cloud.count("/cloudcollection/v1/create_task"), 0,
                         "D267: default folder failure must not submit a root task")
        saved = self._read_saved_jobs()[-1]
        self.assertEqual(saved.get("status"), "failed")
        self.assertTrue(saved.get("can_retry"))
        self.assertEqual(saved.get("cloud_parent_id"), "")

        self.cloud.create_dir_error = None
        retried = server.request(
            "POST", f"/api/integration/jobs/{saved.get('job_id')}/retry",
            body={}, headers=self._headers(),
        )
        self.assertEqual(retried.status, 200, retried.text)
        retried_saved = self._read_saved_jobs()[-1]
        parent = str(retried_saved.get("cloud_parent_id") or "")
        self.assertTrue(parent.startswith("dir-"), parent)
        create_calls = [r for r in self.cloud.snapshot()
                        if r["path"].endswith("/cloudcollection/v1/create_task")]
        self.assertEqual(create_calls[-1]["body"].get("parentId"), parent)

        # Root listing failure is also a sanitized 502 before create_task.
        self.cloud.file_list_error = "token SECRET"
        before_create = self.cloud.count("/cloudcollection/v1/create_task")
        failed_list = server.request(
            "POST", "/api/integration/jobs",
            body=self._body(
                auto_download=False,
                magnet="magnet:?xt=urn:btih:5656565656565656565656565656565656565656",
            ),
            headers=self._headers(),
        )
        self.assertEqual(failed_list.status, 502, failed_list.text)
        self.assertEqual((failed_list.json or {}).get("code"), "upstream")
        self.assertIn("解析默认云文件夹失败", str((failed_list.json or {}).get("error")))
        self.assertNotIn("SECRET", failed_list.text)
        self.assertEqual(self.cloud.count("/cloudcollection/v1/create_task"), before_create,
                         "D267: lookup failure must not submit a root task")
        failed_list_saved = self._read_saved_jobs()[-1]
        self.assertEqual(failed_list_saved.get("status"), "failed")
        self.assertTrue(failed_list_saved.get("can_retry"))
        self.assertEqual(failed_list_saved.get("cloud_parent_id"), "")

    def test_INT_11_legacy_manual_token_rejected_and_client_self_revoke(self):
        """INT-11: legacy manual tokens stay invalid; paired client can self-revoke."""
        server = self.start(config=self.config())
        for headers in (None,
                        {"X-Integration-Token": LEGACY_TOKEN},
                        {"X-Integration-Token": "wrong"}):
            denied = server.request("GET", "/api/integration/health", headers=headers)
            self.assertEqual(denied.status, 401,
                             "INT-11: missing/legacy/wrong credential must return 401")
        health = server.request("GET", "/api/integration/health", headers=self._headers())
        self.assertEqual(health.status, 200, "INT-11: paired credential health must return 200")
        self.assertEqual(health.json.get("clients_count"), 1,
                         "INT-11: health reports the connected client count")
        self.assertNotIn("allowed_roots_count", health.json or {},
                         "INT-11: health no longer reports manual allowed_roots_count")

        revoked = server.request(
            "POST", "/api/integration/clients/self/revoke", headers=self._headers()
        )
        self.assertEqual(revoked.status, 200,
                         "INT-11: client self-revoke must return 200")
        self.assertEqual((revoked.json or {}).get("client_id"), self.client_id,
                         "INT-11: self-revoke only targets the authenticated client")
        self.assertNotIn(self.credential, revoked.text,
                         "INT-11: self-revoke response must not echo credentials")
        after = server.request("GET", "/api/integration/health", headers=self._headers())
        self.assertEqual(after.status, 401,
                         "INT-11: revoked credential must immediately return 401")
        jobs_after = server.request("GET", "/api/integration/jobs", headers=self._headers())
        self.assertEqual(jobs_after.status, 401,
                         "INT-11: revoked credential must not access jobs")
        self_revoke_after = server.request(
            "POST", "/api/integration/clients/self/revoke", headers=self._headers()
        )
        self.assertEqual(self_revoke_after.status, 401,
                         "INT-11: revoked credential cannot call self-revoke again")
        clients = server.request("GET", "/api/integration/clients")
        self.assertEqual(clients.status, 200,
                         "INT-11: admin client list must still answer")
        self.assertEqual(clients.json.get("clients"), [],
                         "INT-11: revoked client disappears from connected list")
        self.assertNotIn(self.credential, clients.text,
                         "INT-11: client list must not expose credentials")


if __name__ == "__main__":
    unittest.main()
