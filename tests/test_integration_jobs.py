import json
import os
import secrets
import shutil
import tempfile
import threading
import time
import unittest
import urllib.error
import urllib.request
from http.server import ThreadingHTTPServer

from guangyapan.integration import IntegrationError, IntegrationManager, hash_token, verify_token_hash
from guangyapan.web_server import RequestHandler

TOKEN = "test-" + secrets.token_hex(12)
TOKEN_HASH = None


def token_hash():
    global TOKEN_HASH
    if TOKEN_HASH is None:
        TOKEN_HASH = hash_token(TOKEN)
    return TOKEN_HASH


class FakeClient:
    def __init__(self, config_path, allowed_roots, stability_seconds=0, max_attempts=3, enabled=True):
        self.config_path = config_path
        self.config = {
            "integration": {
                "enabled": enabled,
                "token_hash": token_hash(),
                "allowed_roots": allowed_roots,
                "stability_seconds": stability_seconds,
                "max_attempts": max_attempts,
                "reconcile_interval_seconds": 60,
            }
        }
        self.resolve_result = {"btResInfo": {"fileName": "ABC-123.mp4", "subfiles": [
            {"fileIndex": 0, "fileName": "ABC-123.mp4", "fileSize": 10},
        ]}}
        self.cloud_tasks = []
        self.cloud_add_calls = []
        self.cloud_retry_calls = []
        self.file_children = {}
        self.cloud_add_error = None
        self.list_error = None
        self._cloud_seq = 0

    def resolve_res(self, url):
        return self.resolve_result

    def cloud_add_magnet(self, magnet, parent_id="", file_indexes=None, new_name=None):
        self.cloud_add_calls.append({
            "magnet": magnet, "parent_id": parent_id,
            "file_indexes": file_indexes, "new_name": new_name,
        })
        if self.cloud_add_error:
            raise RuntimeError(self.cloud_add_error)
        self._cloud_seq += 1
        task_id = f"ct-{self._cloud_seq}"
        return {"code": 0, "data": {"taskId": task_id}}

    def list_cloud_tasks(self, page=0, page_size=100):
        if self.list_error:
            raise RuntimeError(self.list_error)
        items = self.cloud_tasks[page * page_size:(page + 1) * page_size]
        return {"list": items, "total": len(self.cloud_tasks)}

    def retry_cloud_task(self, task_id):
        self.cloud_retry_calls.append(task_id)
        for task in self.cloud_tasks:
            if task.get("taskId") == task_id:
                task["status"] = 1
                task.pop("errCode", None)
        return {"code": 0}

    def list_all_files(self, parent_id=""):
        return list(self.file_children.get(parent_id, []))

    def set_cloud_task(self, task_id, **fields):
        for task in self.cloud_tasks:
            if task.get("taskId") == task_id:
                task.update(fields)
                return task
        task = {"taskId": task_id}
        task.update(fields)
        self.cloud_tasks.append(task)
        return task


class FakeApp:
    def __init__(self, tmpdir, **kwargs):
        self.client = FakeClient(os.path.join(tmpdir, "config.json"), [tmpdir], **kwargs)
        self.downloads = {}
        self.cancelled = []
        self.logs = []
        self._seq = 0

    def get_downloads_snapshot(self):
        return {k: dict(v) for k, v in self.downloads.items()}

    def start_download_task(self, file_id, file_name, target_dir=None, file_size=0):
        self._seq += 1
        task_id = f"t{self._seq}"
        self.downloads[task_id] = {
            "taskId": task_id, "fileId": file_id, "fileName": file_name,
            "status": "pending", "path": os.path.join(target_dir or "", file_name),
            "targetDir": target_dir, "fileSize": file_size, "percent": 0, "error": None,
        }
        return task_id

    def cancel_download_task(self, task_id):
        self.cancelled.append(task_id)
        task = self.downloads.get(task_id)
        if task is not None:
            task["status"] = "cancelled"
        return True

    def log(self, level, category, message, details=None):
        self.logs.append(f"{level} {category} {message} {details or ''}".strip())


def norm(path):
    return os.path.abspath(path).replace("\\", "/")


class IntegrationJobTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="gyp-int-")
        self.addCleanup(shutil.rmtree, self.tmp, True)

    def make_manager(self, app=None, **kwargs):
        app = app or FakeApp(self.tmp, **kwargs)
        mgr = IntegrationManager(app, version="1.2.19")
        return app, mgr

    def create_single(self, app, mgr, **extra):
        body = {
            "magnet": "magnet:?xt=urn:btih:0123456789ABCDEF0123456789ABCDEF01234567",
            "target_dir": norm(self.tmp),
            "name": "ABC-123",
        }
        body.update(extra)
        status, payload = mgr.create_job(body)
        return status, payload

    def write_file(self, job, name, content, old=True):
        landing = job["landing_dir"]
        os.makedirs(landing, exist_ok=True)
        path = os.path.join(landing, name)
        with open(path, "wb") as handle:
            handle.write(content)
        if old:
            past = time.time() - 3600
            os.utime(path, (past, past))
        return path

    def finish_download(self, app, task_id, status="completed"):
        app.downloads[task_id]["status"] = status

    # ------------------------------------------------------------------
    def test_token_hash_roundtrip(self):
        stored = hash_token("abc")
        self.assertTrue(stored.startswith("pbkdf2_sha256$"))
        self.assertTrue(verify_token_hash("abc", stored))
        self.assertFalse(verify_token_hash("wrong", stored))
        self.assertFalse(verify_token_hash("abc", ""))

    def test_create_single_dedup_and_cloud_done_is_not_local_done(self):
        app, mgr = self.make_manager()
        status, payload = self.create_single(app, mgr)
        self.assertEqual(status, 201)
        job = payload["job"]
        self.assertFalse(payload["deduplicated"])
        self.assertEqual(len(app.client.cloud_add_calls), 1)
        self.assertEqual(job["status"], "cloud_pending")
        self.assertNotIn("magnet", job)

        status2, payload2 = self.create_single(app, mgr)
        self.assertEqual(status2, 200)
        self.assertTrue(payload2["deduplicated"])
        self.assertEqual(payload2["job"]["job_id"], job["job_id"])
        self.assertEqual(len(app.client.cloud_add_calls), 1)

        cloud_task_id = job["cloud_task_id"]
        app.client.set_cloud_task(cloud_task_id, status=2, fileId="f1", fileName="ABC-123.mp4", fileSize=10)
        refreshed = mgr.get_job(job["job_id"])
        self.assertEqual(refreshed["status"], "downloading")
        self.assertEqual(len(app.downloads), 1)
        public = mgr.public_job(refreshed)
        self.assertEqual(public["files"][0]["path"], None)
        self.assertNotEqual(public["status"], "local_done")

        transfer_id = refreshed["files"][0]["transfer_task_id"]
        self.write_file(refreshed, "ABC-123.mp4", b"0123456789")
        self.finish_download(app, transfer_id)
        done = mgr.get_job(job["job_id"])
        self.assertEqual(done["status"], "local_done")
        done_public = mgr.public_job(done)
        self.assertEqual(done_public["progress"]["percent"], 100)
        self.assertEqual(done_public["files"][0]["state"], "verified")
        self.assertTrue(done_public["files"][0]["path"].endswith("ABC-123.mp4"))
        self.assertEqual(done_public["files"][0]["verified_size"], 10)
        self.assertFalse(done_public["can_retry"])

    def test_multi_file_manifest_and_name_selection(self):
        app, mgr = self.make_manager()
        app.client.resolve_result = {"btResInfo": {"fileName": "Pack", "subfiles": [
            {"fileIndex": 0, "fileName": "A-001.mp4", "fileSize": 5},
            {"fileIndex": 1, "fileName": "B-002.mp4", "fileSize": 7},
        ]}}
        status, payload = self.create_single(app, mgr)
        self.assertEqual(status, 201)
        job = payload["job"]
        app.client.set_cloud_task(job["cloud_task_id"], status=2, resType=2, fileId="folder-1", fileName="Pack")
        app.client.file_children["folder-1"] = [
            {"fileId": "fa", "fileName": "A-001.mp4", "resType": 1, "fileSize": 5},
            {"fileId": "fb", "fileName": "B-002.mp4", "resType": 1, "fileSize": 7},
        ]
        refreshed = mgr.get_job(job["job_id"])
        self.assertEqual(refreshed["status"], "downloading")
        self.assertEqual(len(refreshed["files"]), 2)
        for item in refreshed["files"]:
            self.write_file(refreshed, item["safe_name"], b"x" * item["size"])
            self.finish_download(app, item["transfer_task_id"])
        done = mgr.public_job(mgr.get_job(job["job_id"]))
        self.assertEqual(done["status"], "local_done")
        self.assertEqual(len(done["files"]), 2)
        self.assertTrue(all(f["state"] == "verified" for f in done["files"]))

        # selection by file name restricts cloud indexes and delivered files
        body = {
            "magnet": "magnet:?xt=urn:btih:FEDCBA9876543210FEDCBA9876543210FEDCBA98",
            "target_dir": norm(self.tmp),
            "selection": {"file_names": ["B-002.mp4"]},
        }
        status2, payload2 = mgr.create_job(body)
        self.assertEqual(status2, 201)
        self.assertEqual(app.client.cloud_add_calls[-1]["file_indexes"], [1])
        job2 = payload2["job"]
        app.client.set_cloud_task(job2["cloud_task_id"], status=2, resType=2, fileId="folder-1", fileName="Pack")
        refreshed2 = mgr.get_job(job2["job_id"])
        self.assertEqual([f["file_name"] for f in refreshed2["files"]], ["B-002.mp4"])

    def test_path_whitelist_traversal_and_incomplete_rejection(self):
        app, mgr = self.make_manager()
        outside = tempfile.mkdtemp(prefix="gyp-outside-")
        self.addCleanup(shutil.rmtree, outside, True)
        cases = [
            (norm(outside), 403),
            (norm(self.tmp) + "/../escape", 403),
            (norm(self.tmp) + "/.guangyapan-incomplete/x", 403),
            ("relative/path", 400),
        ]
        for target, expected in cases:
            with self.assertRaises(IntegrationError) as ctx:
                mgr.create_job({
                    "magnet": "magnet:?xt=urn:btih:0123456789ABCDEF0123456789ABCDEF01234567",
                    "target_dir": target,
                })
            self.assertEqual(ctx.exception.status, expected, target)
        # symlink escape inside the allowed root
        link = os.path.join(self.tmp, "escape-link")
        try:
            os.symlink(outside, link)
        except (OSError, NotImplementedError):
            return
        with self.assertRaises(IntegrationError) as ctx:
            mgr.create_job({
                "magnet": "magnet:?xt=urn:btih:0123456789ABCDEF0123456789ABCDEF01234567",
                "target_dir": norm(link),
            })
        self.assertEqual(ctx.exception.status, 403)
        self.assertEqual(len(app.client.cloud_add_calls), 0)
        self.assertEqual(mgr.jobs, {})

    def test_cloud_disconnected_keeps_job_retryable_by_poll(self):
        app, mgr = self.make_manager()
        _, payload = self.create_single(app, mgr)
        job_id = payload["job"]["job_id"]
        app.client.list_error = "network unreachable"
        job = mgr.get_job(job_id)
        self.assertEqual(job["status"], "cloud_pending")
        self.assertEqual(job["last_error"], "")
        app.client.list_error = None
        app.client.set_cloud_task(job["cloud_task_id"], status=2, fileId="f1", fileName="ABC-123.mp4", fileSize=10)
        job = mgr.get_job(job_id)
        self.assertEqual(job["status"], "downloading")

    def test_half_finished_is_quarantined_then_retry_succeeds(self):
        app, mgr = self.make_manager()
        _, payload = self.create_single(app, mgr)
        job_id = payload["job"]["job_id"]
        app.client.set_cloud_task(payload["job"]["cloud_task_id"], status=2, fileId="f1", fileName="ABC-123.mp4", fileSize=10)
        job = mgr.get_job(job_id)
        landing = job["landing_dir"]
        transfer_id = job["files"][0]["transfer_task_id"]
        # completed transfer but truncated file + leftover .aria2
        self.write_file(job, "ABC-123.mp4", b"0123")
        with open(os.path.join(landing, "ABC-123.mp4.aria2"), "wb") as handle:
            handle.write(b"ctrl")
        self.finish_download(app, transfer_id)
        failed = mgr.public_job(mgr.get_job(job_id))
        self.assertEqual(failed["status"], "failed")
        self.assertTrue(failed["can_retry"])
        self.assertFalse(os.path.exists(landing))
        self.assertTrue(os.path.isdir(failed["quarantine_dir"]))
        self.assertIn(".guangyapan-incomplete", failed["quarantine_dir"])
        self.assertEqual(failed["files"][0]["state"], "quarantined")
        self.assertIsNone(failed["files"][0]["path"])

        status, retried = mgr.retry_job(job_id)
        self.assertEqual(status, 200)
        self.assertEqual(retried["job"]["status"], "downloading")
        self.assertEqual(retried["job"]["attempts"], 1)
        job_after = mgr.jobs[job_id]
        new_transfer = job_after["files"][0]["transfer_task_id"]
        self.assertNotEqual(new_transfer, transfer_id)
        self.write_file(job_after, "ABC-123.mp4", b"0123456789")
        self.finish_download(app, new_transfer)
        done = mgr.public_job(mgr.get_job(job_id))
        self.assertEqual(done["status"], "local_done")
        self.assertEqual(done["files"][0]["state"], "verified")

        with self.assertRaises(IntegrationError) as ctx:
            mgr.retry_job(job_id)
        self.assertEqual(ctx.exception.status, 409)

    def test_local_transfer_failure_then_retry_limit(self):
        app, mgr = self.make_manager(max_attempts=1)
        _, payload = self.create_single(app, mgr)
        job_id = payload["job"]["job_id"]
        app.client.set_cloud_task(payload["job"]["cloud_task_id"], status=2, fileId="f1", fileName="ABC-123.mp4", fileSize=10)
        job = mgr.get_job(job_id)
        self.finish_download(app, job["files"][0]["transfer_task_id"], status="failed")
        failed = mgr.public_job(mgr.get_job(job_id))
        self.assertEqual(failed["status"], "failed")
        self.assertTrue(failed["can_retry"])
        status, retried = mgr.retry_job(job_id)
        self.assertEqual(status, 200)
        self.assertEqual(retried["job"]["attempts"], 1)
        # fail again; max_attempts=1 blocks further retries
        job2 = mgr.jobs[job_id]
        self.finish_download(app, job2["files"][0]["transfer_task_id"], status="failed")
        failed2 = mgr.get_job(job_id)
        self.assertEqual(failed2["status"], "failed")
        with self.assertRaises(IntegrationError) as ctx:
            mgr.retry_job(job_id)
        self.assertEqual(ctx.exception.status, 409)

    def test_restart_recovery_verifies_or_requeues(self):
        app, mgr = self.make_manager()
        _, payload = self.create_single(app, mgr)
        job_id = payload["job"]["job_id"]
        app.client.set_cloud_task(payload["job"]["cloud_task_id"], status=2, fileId="f1", fileName="ABC-123.mp4", fileSize=10)
        job = mgr.get_job(job_id)
        # simulate service restart: jobs persisted, in-memory downloads lost
        app2 = FakeApp(self.tmp)
        app2.client.cloud_tasks = app.client.cloud_tasks
        mgr2 = IntegrationManager(app2, version="1.2.19")
        self.assertIn(job_id, mgr2.jobs)
        restored = mgr2.jobs[job_id]
        self.write_file(restored, "ABC-123.mp4", b"0123456789")
        mgr2.reconcile_all()
        done = mgr2.public_job(mgr2.jobs[job_id])
        self.assertEqual(done["status"], "local_done")
        self.assertEqual(len(app2.downloads), 0)

        # second job: partial file with .aria2 after restart -> re-enqueued
        _, payload2 = mgr2.create_job({
            "magnet": "magnet:?xt=urn:btih:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            "target_dir": norm(self.tmp),
        })
        job2_id = payload2["job"]["job_id"]
        app2.client.set_cloud_task(payload2["job"]["cloud_task_id"], status=2, fileId="f2", fileName="ABC-123.mp4", fileSize=10)
        job2 = mgr2.get_job(job2_id)
        app3 = FakeApp(self.tmp)
        app3.client.cloud_tasks = app2.client.cloud_tasks
        mgr3 = IntegrationManager(app3, version="1.2.19")
        restored2 = mgr3.jobs[job2_id]
        self.write_file(restored2, "ABC-123.mp4", b"0123")
        with open(os.path.join(restored2["landing_dir"], "ABC-123.mp4.aria2"), "wb") as handle:
            handle.write(b"ctrl")
        mgr3.reconcile_all()
        self.assertEqual(len(app3.downloads), 1)
        self.assertEqual(mgr3.public_job(mgr3.jobs[job2_id])["status"], "downloading")

    def test_stability_window_blocks_local_done(self):
        app, mgr = self.make_manager(stability_seconds=30)
        _, payload = self.create_single(app, mgr)
        job_id = payload["job"]["job_id"]
        app.client.set_cloud_task(payload["job"]["cloud_task_id"], status=2, fileId="f1", fileName="ABC-123.mp4", fileSize=10)
        job = mgr.get_job(job_id)
        self.write_file(job, "ABC-123.mp4", b"0123456789", old=False)
        self.finish_download(app, job["files"][0]["transfer_task_id"])
        still = mgr.get_job(job_id)
        self.assertEqual(still["status"], "downloading")
        path = os.path.join(still["landing_dir"], "ABC-123.mp4")
        past = time.time() - 3600
        os.utime(path, (past, past))
        done = mgr.get_job(job_id)
        self.assertEqual(done["status"], "local_done")

    def test_cancel_quarantines_and_is_idempotent(self):
        app, mgr = self.make_manager()
        _, payload = self.create_single(app, mgr)
        job_id = payload["job"]["job_id"]
        app.client.set_cloud_task(payload["job"]["cloud_task_id"], status=2, fileId="f1", fileName="ABC-123.mp4", fileSize=10)
        job = mgr.get_job(job_id)
        self.write_file(job, "ABC-123.mp4", b"0123")
        status, cancelled = mgr.cancel_job(job_id)
        self.assertEqual(status, 200)
        self.assertEqual(cancelled["job"]["status"], "cancelled")
        self.assertFalse(cancelled["job"]["can_retry"])
        self.assertEqual(len(app.cancelled), 1)
        self.assertFalse(os.path.exists(job["landing_dir"]))
        self.assertIn(".guangyapan-incomplete", cancelled["job"]["quarantine_dir"])
        status2, again = mgr.cancel_job(job_id)
        self.assertEqual(status2, 200)
        self.assertEqual(again["job"]["status"], "cancelled")

    def test_cloud_submit_failure_persists_failed_job_and_retry_resubmits(self):
        app, mgr = self.make_manager()
        app.client.cloud_add_error = "quota exceeded"
        with self.assertRaises(IntegrationError) as ctx:
            self.create_single(app, mgr)
        self.assertEqual(ctx.exception.status, 502)
        jobs = mgr.list_jobs()
        self.assertEqual(len(jobs), 1)
        job_id = jobs[0]["job_id"]
        self.assertEqual(jobs[0]["status"], "failed")
        self.assertTrue(jobs[0]["can_retry"])
        app.client.cloud_add_error = None
        status, retried = mgr.retry_job(job_id)
        self.assertEqual(status, 200)
        self.assertEqual(retried["job"]["status"], "cloud_pending")
        self.assertEqual(len(app.client.cloud_add_calls), 2)
        self.assertEqual(mgr.list_jobs()[0]["idempotency_key"], jobs[0]["idempotency_key"])

    def test_secrets_not_exposed_in_public_job_or_logs(self):
        app, mgr = self.make_manager()
        _, payload = self.create_single(app, mgr)
        blob = json.dumps(payload, ensure_ascii=False)
        self.assertNotIn("magnet:", blob)
        self.assertNotIn(TOKEN, blob)
        self.assertNotIn(TOKEN, "\n".join(app.logs))

    # ------------------------------------------------------------------
    # HTTP handler auth / availability
    # ------------------------------------------------------------------
    def serve(self, app):
        class QuietHandler(RequestHandler):
            def log_message(self, *args, **kwargs):
                pass
        QuietHandler.app = app
        server = ThreadingHTTPServer(("127.0.0.1", 0), QuietHandler)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        return f"http://127.0.0.1:{server.server_address[1]}"

    def request_json(self, method, url, token=None, body=None):
        headers = {}
        data = None
        if token:
            headers["X-Integration-Token"] = token
        if body is not None:
            data = json.dumps(body).encode("utf-8")
            headers["Content-Type"] = "application/json"
        req = urllib.request.Request(url, data=data, headers=headers, method=method)
        try:
            with urllib.request.urlopen(req, timeout=10) as resp:
                return resp.status, json.loads(resp.read().decode("utf-8"))
        except urllib.error.HTTPError as exc:
            return exc.code, json.loads(exc.read().decode("utf-8"))

    def test_http_disabled_and_token_auth(self):
        app, mgr = self.make_manager()
        app.integration = mgr
        base = self.serve(app)
        status, body = self.request_json("GET", base + "/api/integration/health")
        self.assertEqual(status, 401)
        self.assertEqual(body["code"], "unauthorized")

        status, body = self.request_json("GET", base + "/api/integration/health", token="wrong")
        self.assertEqual(status, 401)

        status, body = self.request_json("GET", base + "/api/integration/health", token=TOKEN)
        self.assertEqual(status, 200)
        self.assertTrue(body["enabled"])
        self.assertEqual(body["version"], "1.2.19")

        status, body = self.request_json("POST", base + "/api/integration/jobs", token=TOKEN, body={
            "magnet": "magnet:?xt=urn:btih:0123456789ABCDEF0123456789ABCDEF01234567",
            "target_dir": norm(self.tmp),
        })
        self.assertEqual(status, 201)
        job_id = body["job"]["job_id"]
        status, detail = self.request_json("GET", base + f"/api/integration/jobs/{job_id}", token=TOKEN)
        self.assertEqual(status, 200)
        self.assertEqual(detail["job"]["job_id"], job_id)
        status, listing = self.request_json("GET", base + "/api/integration/jobs", token=TOKEN)
        self.assertEqual(status, 200)
        self.assertEqual(len(listing["jobs"]), 1)
        # web session token is not accepted by the integration prefix
        req = urllib.request.Request(base + "/api/integration/health", headers={"X-Web-Session": "x"})
        with self.assertRaises(urllib.error.HTTPError) as ctx:
            urllib.request.urlopen(req, timeout=10)
        self.assertEqual(ctx.exception.code, 401)

        # disabling returns 404
        app.client.config["integration"]["enabled"] = False
        status, body = self.request_json("GET", base + "/api/integration/health", token=TOKEN)
        self.assertEqual(status, 404)
        self.assertEqual(body["code"], "disabled")

    def test_http_bad_target_returns_403(self):
        app, mgr = self.make_manager()
        app.integration = mgr
        base = self.serve(app)
        status, body = self.request_json("POST", base + "/api/integration/jobs", token=TOKEN, body={
            "magnet": "magnet:?xt=urn:btih:0123456789ABCDEF0123456789ABCDEF01234567",
            "target_dir": "/etc/passwd",
        })
        self.assertEqual(status, 403)
        self.assertEqual(body["code"], "forbidden")


if __name__ == "__main__":
    unittest.main()