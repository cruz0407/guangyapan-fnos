"""Restart recovery and half-finished delivery checks (behavior group RC-*).

Run from repository root:

    python -m unittest discover -s tests/parity -p "test_*.py" -v
"""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, S105

import json
import os
import sys
import time
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from harness import (  # noqa: E402
    IS_POSIX,
    MockNetworkGuard,
    StartupError,
    TargetServer,
    base_config,
    cookie_from_response,
    make_temp_dir,
    pair_integration_client,
    pbkdf2_hash,
)

LEGACY_INTEGRATION_TOKEN = "parity-int-token-rc"
JOB_ID = "gy-parity-job-0001"


class RecoveryParityTest(unittest.TestCase):
    def setUp(self):
        self.tmp = make_temp_dir(self)
        self.guard = MockNetworkGuard().start()
        self.addCleanup(self.guard.stop)

    def start(self, **kwargs):
        server = TargetServer(self.tmp, guard=self.guard, **kwargs)
        try:
            server.start()
        except StartupError:
            server.cleanup()
            raise
        self.addCleanup(server.cleanup)
        return server

    def _out_dir(self):
        out_dir = os.path.join(self.tmp, "downloads", "out").replace("\\", "/")
        os.makedirs(out_dir, exist_ok=True)
        return out_dir

    def _integration_config(self, stability_seconds=0):
        return base_config(
            self.tmp,
            integration={
                "enabled": True,
                "stability_seconds": stability_seconds,
                "max_attempts": 3,
                "reconcile_interval_seconds": 60,
            },
        )

    def _pair(self, server):
        payload = pair_integration_client(server, self._out_dir())
        self.client_id = str(payload.get("client_id") or "")
        self.credential = str(payload.get("credential") or "")
        self.approved_dir = str(payload.get("approved_dir") or "")
        if not self.client_id or not self.credential or not self.approved_dir:
            self.fail(f"pairing did not issue client_id/credential/approved_dir: {payload}")
        return payload

    def _seed_job(self, *, complete=False, size=100):
        out_dir = getattr(self, "approved_dir", "") or self._out_dir()
        landing = os.path.join(out_dir, JOB_ID).replace("\\", "/")
        os.makedirs(landing, exist_ok=True)
        file_path = os.path.join(landing, "movie.mp4")
        content = b"x" * (size if complete else size // 2)
        with open(file_path, "wb") as handle:
            handle.write(content)
        past = time.time() - 3600
        os.utime(file_path, (past, past))
        if not complete:
            aria2 = file_path + ".aria2"
            with open(aria2, "wb") as handle:
                handle.write(b"aria2-state")
            os.utime(aria2, (past, past))
        now = time.time() - 3600
        job = {
            "job_id": JOB_ID,
            "client_id": getattr(self, "client_id", ""),
            "idempotency_key": "parity-idem-1",
            "name": "Parity Movie",
            "btih": "0123456789ABCDEF0123456789ABCDEF01234567",
            "magnet": "magnet:?xt=urn:btih:0123456789ABCDEF0123456789ABCDEF01234567",
            "magnet_hash": "0" * 64,
            "selection": {"file_indexes": [], "file_names": []},
            "target_dir": out_dir,
            "base_dir": out_dir,
            "landing_dir": landing,
            "cloud_parent_id": "",
            "cloud_task_id": "ct-parity-1",
            "cloud_status": 2,
            "cloud_done": True,
            "delivered_files": [
                {"file_id": "f1", "file_name": "movie.mp4", "size": size, "res_type": 1}
            ],
            "expected_files": [
                {"file_index": 0, "file_name": "movie.mp4", "size": size}
            ],
            "auto_download": True,
            "status": "downloading",
            "files": [
                {
                    "file_id": "f1",
                    "file_name": "movie.mp4",
                    "safe_name": "movie.mp4",
                    "size": size,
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
            "can_retry": False,
            "quarantine_dir": "",
            "created_at": now,
            "updated_at": now,
        }
        data_dir = os.path.join(self.tmp, "data")
        os.makedirs(data_dir, exist_ok=True)
        jobs_path = os.path.join(data_dir, "integration_jobs.json")
        with open(jobs_path, "w", encoding="utf-8") as handle:
            json.dump({"version": 1, "updated_at": now, "jobs": [job]}, handle)
        return file_path, jobs_path

    def _get_job(self, server, credential=None):
        credential = credential or getattr(self, "credential", "")
        resp = server.request(
            "GET",
            f"/api/integration/jobs/{JOB_ID}",
            headers={"X-Integration-Token": credential},
        )
        self.assertEqual(resp.status, 200, "RC: job query must return 200")
        return resp.json.get("job") or {}

    def test_RC_01_restart_preserves_auth_config_and_session(self):
        """RC-01: restart keeps password, session secret, settings and old session."""
        import hashlib

        password = "parity-restart-pass"
        salt = "00112233445566778899aabbccddeeff"
        digest = hashlib.pbkdf2_hmac(
            "sha256", password.encode("utf-8"), bytes.fromhex(salt), 120000
        ).hex()
        cfg = base_config(
            self.tmp,
            web_password_hash=f"pbkdf2_sha256${salt}${digest}",
            web_session_secret="s" * 64,
        )
        cfg["download_dir"] = os.path.join(self.tmp, "downloads").replace("\\", "/")
        original_hash = cfg["web_password_hash"]
        original_secret = cfg["web_session_secret"]
        server = self.start(config=cfg)
        login = server.request("POST", "/api/web-auth/login", body={"password": password})
        self.assertEqual(login.status, 200, "RC-01: login must succeed before restart")
        cookie = cookie_from_response(login)
        new_dir = os.path.join(self.tmp, "downloads2").replace("\\", "/")
        os.makedirs(new_dir, exist_ok=True)
        updated = server.request(
            "POST", "/api/settings", body={"download_dir": new_dir},
            headers={"Cookie": cookie},
        )
        self.assertEqual(updated.status, 200, "RC-01: settings update must succeed")
        server.signal_terminate()
        server.wait_exit(timeout=8)

        saved = server.read_config()
        self.assertEqual(saved.get("web_password_hash"), original_hash,
                         "RC-01: password hash must be persisted")
        self.assertEqual(saved.get("web_session_secret"), original_secret,
                         "RC-01: session secret must be persisted")
        self.assertEqual(saved.get("download_dir"), new_dir.replace("\\", "/"),
                         "RC-01: download_dir update must be written back to config")
        if IS_POSIX:
            mode = os.stat(server.config_path).st_mode & 0o777
            self.assertEqual(mode, 0o600,
                             f"RC-01: config must remain 0600 after write-back, got {oct(mode)}")

        restarted = self.start(prepare_config=False)
        again = restarted.read_config()
        self.assertEqual(again.get("web_password_hash"), original_hash,
                         "RC-01: password hash must survive restart unchanged")
        self.assertEqual(again.get("web_session_secret"), original_secret,
                         "RC-01: session secret must survive restart unchanged")
        self.assertEqual(again.get("download_dir"), new_dir.replace("\\", "/"),
                         "RC-01: download_dir must survive restart")
        old_session = restarted.request("GET", "/api/settings", headers={"Cookie": cookie})
        self.assertEqual(old_session.status, 200,
                         "RC-01: existing session cookie must remain valid after restart")
        self.assertEqual(old_session.json.get("download_dir"),
                         new_dir.replace("\\", "/"),
                         "RC-01: settings must report persisted download_dir")
        denied = restarted.request("GET", "/api/settings")
        self.assertEqual(denied.status, 401,
                         "RC-01: restart must still require authentication")
        relogin = restarted.request("POST", "/api/web-auth/login", body={"password": password})
        self.assertEqual(relogin.status, 200,
                         "RC-01: password login must still work after restart")
        leftovers = list(server.config_path.parent.glob("config.json.tmp.*"))
        self.assertEqual(leftovers, [], "RC-01: no config temp leftovers after restarts")

    def test_RC_02_stale_upload_tmp_cleanup_on_startup(self):
        """RC-02: startup removes old .upload_tmp_* files but keeps fresh/other files."""
        cfg = base_config(self.tmp)
        download_dir = os.path.join(self.tmp, "downloads")
        os.makedirs(download_dir, exist_ok=True)
        stale = os.path.join(download_dir, ".upload_tmp_stale")
        fresh = os.path.join(download_dir, ".upload_tmp_fresh")
        normal = os.path.join(download_dir, "movie.mp4.part")
        for path, age in ((stale, 7200), (fresh, 5), (normal, 7200)):
            with open(path, "wb") as handle:
                handle.write(b"partial")
            past = time.time() - age
            os.utime(path, (past, past))
        self.start(config=cfg)
        self.assertFalse(os.path.exists(stale),
                         "RC-02: stale .upload_tmp_* must be cleaned on startup")
        self.assertTrue(os.path.exists(fresh),
                        "RC-02: fresh .upload_tmp_* must not be deleted")
        self.assertTrue(os.path.exists(normal),
                        "RC-02: unrelated partial files must not be deleted")

    def test_RC_03_half_finished_file_not_delivered_after_restart(self):
        """RC-03: a partial file with .aria2 after restart is never local_done/verified."""
        cfg = self._integration_config()
        pair_server = self.start(config=cfg)
        self._pair(pair_server)
        pair_server.signal_terminate()
        pair_server.wait_exit(timeout=8)
        self._seed_job(complete=False, size=100)
        server = self.start(prepare_config=False)
        job = self._get_job(server)
        deadline = time.time() + 3.0
        while time.time() < deadline:
            job = self._get_job(server)
            self.assertNotEqual(
                job.get("status"), "local_done",
                "RC-03: half-finished file must never be reported local_done",
            )
            files = job.get("files") or []
            self.assertEqual(
                (job.get("progress") or {}).get("verified_files"), 0,
                "RC-03: half-finished file must not count as verified",
            )
            for item in files:
                self.assertNotEqual(
                    item.get("state"), "verified",
                    "RC-03: half-finished file state must not become verified",
                )
                self.assertIsNone(
                    item.get("path"),
                    "RC-03: half-finished file must not expose a delivered path",
                )
            time.sleep(0.25)
        self.assertGreater(
            (job.get("progress") or {}).get("percent", 100), -1,
            "RC-03: progress field must be present",
        )
        self.assertLess(
            (job.get("progress") or {}).get("percent", 0), 100,
            "RC-03: half-finished job progress must be below 100%",
        )
        for req in self.guard.snapshot():
            self.assertIn(
                "api.guangyapan.com", req.get("host", ""),
                f"RC-03: unexpected outbound host blocked by mock guard: {req}",
            )

    def test_RC_04_complete_file_after_restart_delivered_once(self):
        """RC-04: a complete stable file becomes local_done once with verified path."""
        cfg = self._integration_config()
        pair_server = self.start(config=cfg)
        self._pair(pair_server)
        pair_server.signal_terminate()
        pair_server.wait_exit(timeout=8)
        file_path, _jobs_path = self._seed_job(complete=True, size=100)
        server = self.start(prepare_config=False)
        # The legacy manual token must stay invalid after restart.
        legacy = server.request(
            "GET",
            f"/api/integration/jobs/{JOB_ID}",
            headers={"X-Integration-Token": LEGACY_INTEGRATION_TOKEN},
        )
        self.assertEqual(legacy.status, 401,
                         "RC-04: legacy manual token must be rejected after pairing")
        job = self._get_job(server)
        self.assertEqual(job.get("status"), "local_done",
                         "RC-04: complete verified file must reach local_done")
        progress = job.get("progress") or {}
        self.assertEqual(progress.get("verified_files"), 1,
                         "RC-04: exactly one file must be verified")
        self.assertEqual(progress.get("total_files"), 1,
                         "RC-04: total files must be 1")
        self.assertEqual(progress.get("percent"), 100,
                         "RC-04: verified complete job must be 100%")
        files = job.get("files") or []
        self.assertEqual(len(files), 1, "RC-04: manifest must contain one file")
        self.assertEqual(files[0].get("state"), "verified",
                         "RC-04: complete file must be verified")
        self.assertEqual(
            os.path.normcase(os.path.realpath(files[0].get("path") or "")),
            os.path.normcase(os.path.realpath(file_path)),
            "RC-04: delivered path must point at the complete file",
        )
        self.assertEqual(self.guard.snapshot(), [],
                         "RC-04: verified local file must not trigger cloud calls")
        transfers = server.request("GET", "/api/transfers")
        self.assertEqual(transfers.status, 200, "RC-04: transfers endpoint must answer 200")
        self.assertIsInstance(transfers.json, dict,
                              "RC-04: /api/transfers must return a task map object")
        self.assertEqual(transfers.json, {},
                         "RC-04: complete file must not create a new download task")
        again = self._get_job(server)
        self.assertEqual(again.get("status"), "local_done",
                         "RC-04: repeated query must stay local_done")
        self.assertEqual((again.get("progress") or {}).get("verified_files"), 1,
                         "RC-04: repeated query must not duplicate delivery")
        transfers_again = server.request("GET", "/api/transfers")
        self.assertEqual(transfers_again.json, {},
                         "RC-04: repeated recovery must still have an empty transfer queue")

        target_dir = os.path.join(self.tmp, "downloads").replace("\\", "/")
        created = server.request(
            "POST", "/api/download-task",
            body={"fileId": "f-parity-synthetic", "fileName": "synthetic.mp4",
                  "targetDir": target_dir, "fileSize": 12},
        )
        self.assertEqual(created.status, 200,
                         "RC-04: synthetic download task creation must return 200")
        synthetic_id = str(created.json.get("taskId") or "")
        self.assertNotEqual(synthetic_id, "",
                            "RC-04: synthetic download task must return a taskId")
        live = server.request("GET", "/api/transfers")
        self.assertEqual(live.status, 200, "RC-04: transfers endpoint must answer 200")
        self.assertIsInstance(live.json, dict,
                              "RC-04: /api/transfers must return a task map object")
        self.assertIn(synthetic_id, live.json,
                      "RC-04: /api/transfers must not be an always-empty implementation")
        self.assertEqual(len(live.json), 1,
                         "RC-04: repeated recovery must not add extra transfers")
        again2 = self._get_job(server)
        self.assertEqual(again2.get("status"), "local_done",
                         "RC-04: second repeated query must stay local_done")
        live2 = server.request("GET", "/api/transfers")
        self.assertIn(synthetic_id, live2.json,
                      "RC-04: transfer endpoint must still expose the synthetic task")
        self.assertEqual(len(live2.json), 1,
                         "RC-04: repeated job queries must not enqueue transfers")
        for req in self.guard.snapshot():
            self.assertIn("api.guangyapan.com", req.get("host", ""),
                          f"RC-04: unexpected outbound host blocked by mock guard: {req}")

    @unittest.skipUnless(IS_POSIX, "POSIX permission bits are not observable on Windows")
    def test_RC_01P_restart_config_and_backup_remain_0600(self):
        """RC-01P: config write-back and restart keep config.json/.bak at 0600."""
        cfg = base_config(self.tmp, web_password_hash=pbkdf2_hash("parity-mode-pass"))
        server = self.start(config=cfg)
        login = server.request("POST", "/api/web-auth/login",
                               body={"password": "parity-mode-pass"})
        self.assertEqual(login.status, 200, "RC-01P: login must succeed")
        cookie = cookie_from_response(login)
        new_dir = os.path.join(self.tmp, "downloads3").replace("\\", "/")
        os.makedirs(new_dir, exist_ok=True)
        updated = server.request("POST", "/api/settings", body={"download_dir": new_dir},
                                 headers={"Cookie": cookie})
        self.assertEqual(updated.status, 200, "RC-01P: settings update must succeed")
        server.signal_terminate()
        server.wait_exit(timeout=8)
        restarted = self.start(prepare_config=False)
        for path in (restarted.config_path,
                     restarted.config_path.parent / "config.json.bak"):
            mode = os.stat(path).st_mode & 0o777
            self.assertEqual(mode, 0o600,
                             f"RC-01P: {path.name} must be 0600 after restart, got {oct(mode)}")


if __name__ == "__main__":
    unittest.main()
