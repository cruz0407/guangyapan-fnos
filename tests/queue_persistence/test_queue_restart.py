"""D15 self-test: transfer queue survives a real Web-host restart (QC08 shape).

Everything runs on loopback with the throwaway CA from ``tests/parity/mock_cloud``:
the ``CloudClient`` is pointed at the fake cloud through the explicit D26
test-only pair ``GUANGYAPAN_TEST_CLOUD_PROXY`` + ``GUANGYAPAN_TEST_CLOUD_CA_FILE``
(the generic proxy/CA variables are retained only for legacy compatibility),
and the download bytes come from the fake cloud's local download server.
No real cloud, NAS or external network is used.

Run explicitly (not a judge file, no skip/expectedFailure):

    PYTHONDONTWRITEBYTECODE=1 python -m unittest tests.queue_persistence.test_queue_restart -v

The binary is taken from ``QUEUE_RESTART_BIN`` or ``target/debug/guangyapan-rs[.exe]``.
"""

# ruff: noqa: S104, S108, S110, SIM105, SIM117, BLE001, S603, S105
# pyright: reportAttributeAccessIssue=false, reportOptionalMemberAccess=false, reportArgumentType=false, reportCallIssue=false, reportOptionalSubscript=false, reportGeneralTypeIssues=false, reportMissingImports=false, reportIndexIssue=false, reportMissingParameterType=false

import http.client
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import unittest

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, os.path.join(REPO_ROOT, "tests", "parity"))

from mock_cloud import FakeCloud  # noqa: E402

PAYLOAD = bytes((i * 7 + 3) & 0xFF for i in range(200_000))
TERMINAL = ("completed", "failed", "cancelled")


def free_port():
    sock = socket.socket()
    sock.bind(("127.0.0.1", 0))
    port = sock.getsockname()[1]
    sock.close()
    return port


def binary_path():
    override = os.environ.get("QUEUE_RESTART_BIN", "").strip()
    if override:
        if not os.path.isfile(override):
            raise RuntimeError(f"QUEUE_RESTART_BIN missing: {override}")
        return override
    name = "guangyapan-rs.exe" if os.name == "nt" else "guangyapan-rs"
    path = os.path.join(REPO_ROOT, "target", "debug", name)
    if not os.path.isfile(path):
        raise RuntimeError(f"Rust binary missing: {path}; run cargo build --locked")
    return path


class Server:
    def __init__(self, tmp, cloud, port):
        self.tmp = tmp
        self.cloud = cloud
        self.port = port
        self.config_path = os.path.join(tmp, "data", "config.json")
        self.download_dir = os.path.join(tmp, "downloads")
        self.log_path = os.path.join(tmp, "server.log")
        self.proc = None

    def write_config(self, *, password_hash="", integration=None):
        os.makedirs(os.path.dirname(self.config_path), exist_ok=True)
        os.makedirs(self.download_dir, exist_ok=True)
        cfg = {
            "access_token": "synthetic-access-token-for-restart-test",
            "refresh_token": "synthetic-refresh-token-for-restart-test",
            "sub": "loopback-restart-sub",
            "expires_at": time.time() + 86400 * 365,
            "download_dir": self.download_dir.replace("\\", "/"),
            "port": self.port,
            "use_aria2": False,
            "max_concurrent_downloads": 2,
            "max_concurrent_uploads": 2,
            "web_password_hash": password_hash,
            "web_session_secret": "s" * 64,
        }
        if integration is not None:
            cfg["integration"] = integration
        with open(self.config_path, "w", encoding="utf-8") as handle:
            json.dump(cfg, handle)
        return cfg

    def env(self):
        env = dict(os.environ)
        env.update({
            "PORT": str(self.port),
            "CONFIG_PATH": self.config_path,
            "HOME": self.tmp,
            "USERPROFILE": self.tmp,
            "TRIM_PKGVAR": os.path.join(self.tmp, "appdata"),
            "HTTP_PROXY": self.cloud.url,
            "HTTPS_PROXY": self.cloud.url,
            "http_proxy": self.cloud.url,
            "https_proxy": self.cloud.url,
            "NO_PROXY": "127.0.0.1,localhost,::1",
            "no_proxy": "127.0.0.1,localhost,::1",
            "SSL_CERT_FILE": self.cloud.ca_file,
            "GUANGYAPAN_TEST_CLOUD_PROXY": self.cloud.url,
            "GUANGYAPAN_TEST_CLOUD_CA_FILE": self.cloud.ca_file,
            "PYTHONDONTWRITEBYTECODE": "1",
            # D61: restart test server is loopback-only (no LAN/firewall prompt).
            "BIND_ADDR": "127.0.0.1",
        })
        return env

    def start(self):
        with open(self.log_path, "ab") as log:
            self.proc = subprocess.Popen(
                [binary_path()],
                cwd=self.tmp,
                env=self.env(),
                stdout=log,
                stderr=subprocess.STDOUT,
            )
        deadline = time.monotonic() + 20.0
        while time.monotonic() < deadline:
            if self.proc.poll() is not None:
                raise RuntimeError("server exited early: " + self.log())
            status, _ = self.get("/api/web-auth/status")
            if status == 200:
                return self
            time.sleep(0.05)
        raise RuntimeError("server did not become ready: " + self.log())

    def stop(self):
        if self.proc is not None and self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=5)

    def restart(self):
        self.stop()
        self.port = free_port()
        return self.start()

    def log(self):
        try:
            with open(self.log_path, encoding="utf-8", errors="replace") as handle:
                return handle.read()
        except OSError:
            return ""

    def request(self, method, path, body=None, headers=None):
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
        try:
            payload = None
            head = dict(headers or {})
            if body is not None:
                payload = json.dumps(body).encode("utf-8")
                head["Content-Type"] = "application/json"
            conn.request(method, path, body=payload, headers=head)
            response = conn.getresponse()
            raw = response.read()
        finally:
            conn.close()
        try:
            parsed = json.loads(raw.decode("utf-8")) if raw else None
        except ValueError:
            parsed = raw.decode("utf-8", "replace")
        return response.status, parsed

    def get(self, path, headers=None):
        return self.request("GET", path, headers=headers)


class QueueRestartTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="gyp-d15-")
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.cloud = FakeCloud()
        self.addCleanup(self.cloud.stop)
        self.cloud.download_files["f1"] = PAYLOAD
        self.out_dir = os.path.join(self.tmp, "out").replace("\\", "/")
        os.makedirs(self.out_dir, exist_ok=True)
        self.server = Server(self.tmp, self.cloud, free_port())
        self.addCleanup(self.server.stop)
        self.server.write_config()

    def enqueue(self, file_id, name, size):
        status, body = self.server.request(
            "POST",
            "/api/download-task",
            {
                "fileId": file_id,
                "fileName": name,
                "targetDir": self.out_dir,
                "fileSize": size,
            },
        )
        self.assertEqual(status, 200, body)
        task_id = (body or {}).get("taskId")
        self.assertTrue(task_id, body)
        return task_id

    def wait_terminal(self, task_id, timeout=15.0):
        deadline = time.monotonic() + timeout
        last = {}
        while time.monotonic() < deadline:
            status, snapshot = self.server.get("/api/transfers")
            self.assertEqual(status, 200)
            last = (snapshot or {}).get(task_id, {})
            if last.get("status") in TERMINAL:
                return last
            time.sleep(0.02)
        self.fail(f"task {task_id} never became terminal: {last}")

    def store_path(self):
        return os.path.join(os.path.dirname(self.server.config_path), "transfer_queue.json")

    def download_requests(self):
        return len(self.cloud.download_requests)

    def listing(self):
        return sorted(os.listdir(self.out_dir))

    def test_qc08_restart_keeps_completed_task_and_does_not_redownload(self):
        self.server.start()
        self.assertEqual(self.server.get("/api/transfers"), (200, {}))
        task_id = self.enqueue("f1", "keep.bin", len(PAYLOAD))
        done = self.wait_terminal(task_id)
        self.assertEqual(done.get("status"), "completed", done)
        self.assertEqual(done.get("percent"), 100, done)
        with open(os.path.join(self.out_dir, "keep.bin"), "rb") as handle:
            self.assertEqual(handle.read(), PAYLOAD)
        self.assertTrue(os.path.isfile(self.store_path()), "queue store must be written")
        requests_before = self.download_requests()
        self.assertEqual(requests_before, 1)
        self.server.restart()

        status, snapshot = self.server.get("/api/transfers")
        self.assertEqual(status, 200)
        self.assertIn(task_id, snapshot or {}, f"completed task lost on restart: {snapshot}")
        self.assertEqual(snapshot[task_id].get("status"), "completed", snapshot[task_id])
        self.assertEqual(snapshot[task_id].get("percent"), 100, snapshot[task_id])

        again = self.enqueue("f1", "keep.bin", len(PAYLOAD))
        second = self.wait_terminal(again)
        self.assertEqual(second.get("status"), "completed", second)
        self.assertEqual(
            self.download_requests(), requests_before,
            "re-enqueue after restart must reuse the delivered task, not download again",
        )
        self.assertEqual(self.listing(), ["keep.bin"])
        with open(os.path.join(self.out_dir, "keep.bin"), "rb") as handle:
            self.assertEqual(handle.read(), PAYLOAD)

    def test_interrupted_and_damaged_records_are_never_reported_completed(self):
        self.server.start()
        task_id = self.enqueue("f1", "keep.bin", len(PAYLOAD))
        self.assertEqual(self.wait_terminal(task_id)["status"], "completed")
        requests_before = self.download_requests()
        self.server.stop()

        with open(self.store_path(), encoding="utf-8") as handle:
            store = json.load(handle)
        half = dict(store["tasks"][task_id])
        half.update({
            "taskId": "t_interrupted",
            "seq": store["seq"] + 1,
            "fileId": "f-missing",
            "fileName": "partial.bin",
            "path": f"{self.out_dir}/partial.bin",
            "status": "downloading",
            "percent": 42,
            "downloaded": "--",
            "total": "1.0 KB",
            "finishTime": None,
            "hasError": False,
        })
        gone = dict(store["tasks"][task_id])
        gone.update({
            "taskId": "t_vanished",
            "seq": store["seq"] + 2,
            "fileId": "f-gone",
            "fileName": "keep.bin",
            "status": "completed",
        })
        # t_vanished keeps its receipt but we point it at a file that is gone.
        store["tasks"]["t_interrupted"] = half
        store["tasks"]["t_vanished"] = gone
        store["seq"] += 2
        with open(self.store_path(), "w", encoding="utf-8") as handle:
            json.dump(store, handle)
        # Move the delivered file away so the restored receipt cannot verify.
        os.rename(os.path.join(self.out_dir, "keep.bin"), os.path.join(self.tmp, "moved-away.bin"))

        self.server.start()
        status, snapshot = self.server.get("/api/transfers")
        self.assertEqual(status, 200)
        self.assertEqual(snapshot["t_interrupted"]["status"], "failed", snapshot["t_interrupted"])
        self.assertTrue(snapshot["t_interrupted"].get("error"))
        self.assertNotEqual(snapshot["t_interrupted"].get("percent"), 100)
        self.assertEqual(snapshot["t_vanished"]["status"], "failed", snapshot["t_vanished"])
        self.assertNotEqual(snapshot["t_vanished"].get("percent"), 100)
        # Restored completed task whose file was moved away must also stop claiming completion.
        self.assertNotEqual(snapshot[task_id]["status"], "completed", snapshot[task_id])
        time.sleep(0.3)
        self.assertEqual(
            self.download_requests(), requests_before,
            "recovery must never replay a download without an explicit retry",
        )
        self.assertEqual(self.listing(), [])

    def test_corrupt_store_is_preserved_and_server_stays_healthy(self):
        self.server.start()
        task_id = self.enqueue("f1", "keep.bin", len(PAYLOAD))
        self.assertEqual(self.wait_terminal(task_id)["status"], "completed")
        self.server.stop()
        damaged = b"{broken-queue-store"
        with open(self.store_path(), "wb") as handle:
            handle.write(damaged)
        self.server.start()
        status, snapshot = self.server.get("/api/transfers")
        self.assertEqual(status, 200)
        self.assertEqual(snapshot, {}, "a damaged store must not be trusted as state")
        fresh = self.enqueue("f1", "other.bin", 0)
        self.assertTrue(fresh)
        time.sleep(0.2)
        with open(self.store_path(), "rb") as handle:
            self.assertEqual(handle.read(), damaged, "damaged evidence must stay untouched")


if __name__ == "__main__":
    unittest.main()
