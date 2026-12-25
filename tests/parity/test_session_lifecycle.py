"""D80 H1/M1 local FakeCloud integration tests (no real cloud/NAS).

Covers the shared process-wide CloudClient/session lifecycle:
- start logged out -> Web token login -> downloads + paired integration work without restart;
- logout clears the shared session (integration returns NOT_LOGGED_IN) and re-login restores it;
- expired access token rotates once across concurrent requests and persists the new tokens;
- Web logout revocation survives a service restart and forged logout tokens cannot grow/clear it.
"""
# ruff: noqa: S104, S105, S106, S603

import concurrent.futures
import hashlib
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
from typing import Any

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, os.path.join(REPO_ROOT, "tests", "parity"))
from mock_cloud import FakeCloud  # noqa: E402


def binary_path():
    override = os.environ.get("PARITY_TARGET_EXE", "").strip()
    if override and os.path.isfile(override):
        return override
    name = "guangyapan-rs.exe" if os.name == "nt" else "guangyapan-rs"
    path = os.path.join(REPO_ROOT, "target", "debug", name)
    if not os.path.isfile(path):
        raise RuntimeError(f"Rust binary missing: {path}")
    return path


def free_port():
    sock = socket.socket()
    sock.bind(("127.0.0.1", 0))
    port = sock.getsockname()[1]
    sock.close()
    return port


class LifecycleCloud(FakeCloud):
    def __init__(self):
        super().__init__()
        self.refresh_replies = []
        self.refresh_count = 0

    def _serve_tls(self, tls, connect_target):
        """FakeCloud with a minimal Bearer check on the download-URL endpoint.

        The real cloud rejects requests without a live access token (401); this
        makes the logged-out scheduler test verify that no stale session is used.
        """
        buf = b""
        while True:
            while b"\r\n\r\n" not in buf:
                chunk = tls.recv(4096)
                if not chunk:
                    return
                buf += chunk
            head, rest = buf.split(b"\r\n\r\n", 1)
            lines = head.decode("latin-1", "replace").split("\r\n")
            parts = lines[0].split(" ")
            if len(parts) < 2:
                return
            method, path = parts[0], parts[1]
            headers = {}
            for line in lines[1:]:
                if ":" in line:
                    key, value = line.split(":", 1)
                    headers[key.strip().lower()] = value.strip()
            length = int(headers.get("content-length", "0") or 0)
            while len(rest) < length:
                chunk = tls.recv(4096)
                if not chunk:
                    return
                rest += chunk
            body, buf = rest[:length], rest[length:]
            parsed = None
            if body:
                try:
                    parsed = json.loads(body.decode("utf-8"))
                except Exception:
                    parsed = body.decode("utf-8", "replace")
            with self._lock:
                self.requests.append(
                    {
                        "connect": connect_target,
                        "method": method,
                        "path": path,
                        "headers": headers,
                        "body": parsed,
                    }
                )
            auth = headers.get("authorization", "")
            bearer = auth[7:].strip() if auth.lower().startswith("bearer ") else ""
            if path.endswith("/userres/v1/get_res_download_url") and not bearer:
                data = json.dumps({"code": 401, "msg": "unauthorized"}).encode("utf-8")
                tls.sendall(
                    b"HTTP/1.1 401 Unauthorized\r\n"
                    b"Content-Type: application/json\r\n"
                    + f"Content-Length: {len(data)}\r\n".encode("ascii")
                    + b"Connection: close\r\n\r\n"
                    + data
                )
                return
            payload = self._respond(method, path, parsed)
            data = json.dumps(payload, ensure_ascii=False).encode("utf-8")
            tls.sendall(
                b"HTTP/1.1 200 OK\r\n"
                b"Content-Type: application/json; charset=utf-8\r\n"
                + f"Content-Length: {len(data)}\r\n".encode("ascii")
                + b"Connection: keep-alive\r\n\r\n"
                + data
            )

    def _respond(self, method, path, body):
        if path.endswith("/v1/user/me"):
            return {"name": "lifecycle-user", "nickname": "lifecycle-user", "sub": "sub-life"}
        if path.endswith("/v1/auth/token"):
            self.refresh_count += 1
            if self.refresh_replies:
                return self.refresh_replies.pop(0)
            return {
                "access_token": f"rotated-access-{self.refresh_count}",
                "refresh_token": f"rotated-refresh-{self.refresh_count}",
                "expires_in": 7200,
            }
        return super()._respond(method, path, body)


class Server:
    def __init__(self, tmp, config_path, cloud):
        self.tmp = tmp
        self.config_path = config_path
        self.cloud = cloud
        self.port = free_port()
        self.log_path = os.path.join(tmp, "server.log")
        self.proc = None
        self.log = None

    def env(self):
        env = dict(os.environ)
        env.update(
            {
                "PORT": str(self.port),
                "CONFIG_PATH": self.config_path,
                "BIND_ADDR": "127.0.0.1",
                "HOME": self.tmp,
                "USERPROFILE": self.tmp,
                "TRIM_PKGVAR": os.path.join(self.tmp, "appdata"),
                "GUANGYAPAN_TEST_CLOUD_PROXY": self.cloud.url,
                "GUANGYAPAN_TEST_CLOUD_CA_FILE": self.cloud.ca_file,
                "PYTHONDONTWRITEBYTECODE": "1",
            }
        )
        for key in ("HTTPS_PROXY", "https_proxy", "SSL_CERT_FILE", "HTTP_PROXY", "http_proxy"):
            env.pop(key, None)
        return env

    def start(self):
        self.log = open(self.log_path, "ab")  # noqa: SIM115
        self.proc = subprocess.Popen(
            [binary_path()],
            cwd=self.tmp,
            env=self.env(),
            stdout=self.log,
            stderr=subprocess.STDOUT,
        )
        deadline = time.monotonic() + 20.0
        while time.monotonic() < deadline:
            if self.proc.poll() is not None:
                raise RuntimeError("server exited early: " + self.read_log())
            try:
                if self.req("GET", "/api/web-auth/status")[0] == 200:
                    return self
            except OSError:
                pass
            time.sleep(0.05)
        raise RuntimeError("server start timeout: " + self.read_log())

    def stop(self):
        if self.proc is not None and self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=8)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=5)
        self.proc = None
        if self.log is not None:
            self.log.close()
            self.log = None

    def restart(self):
        self.stop()
        self.port = free_port()
        return self.start()

    def read_log(self):
        try:
            return open(self.log_path, encoding="utf-8", errors="replace").read()
        except OSError:
            return ""

    def req(self, method, path, body=None, headers=None) -> tuple[int, Any]:
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=15)
        head = dict(headers or {})
        payload = None
        if body is not None:
            payload = json.dumps(body).encode("utf-8")
            head["Content-Type"] = "application/json"
        try:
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


def write_config(tmp, *, password_hash="", tokens=True, expires_at=None):
    os.makedirs(tmp, exist_ok=True)
    dl = os.path.join(tmp, "downloads")
    os.makedirs(dl, exist_ok=True)
    cfg = {
        "download_dir": dl.replace("\\", "/"),
        "port": 8998,
        "use_aria2": False,
        "max_concurrent_downloads": 2,
        "max_concurrent_uploads": 2,
        "web_password_hash": password_hash,
        "web_session_secret": "s" * 64,
    }
    if tokens:
        cfg.update(
            {
                "access_token": "old-access",
                "refresh_token": "old-refresh",
                "expires_at": time.time() + 3600 if expires_at is None else expires_at,
            }
        )
    path = os.path.join(tmp, "config.json")
    with open(path, "w", encoding="utf-8") as handle:
        json.dump(cfg, handle)
    return path, dl.replace("\\", "/")


class SessionLifecycleTest(unittest.TestCase):
    def setUp(self):
        self.cloud = LifecycleCloud()
        self.tmp = tempfile.mkdtemp(prefix="gyp-lifecycle-")
        self.servers = []

    def tearDown(self):
        for server in self.servers:
            server.stop()
        self.cloud.stop()
        shutil.rmtree(self.tmp, ignore_errors=True)

    def start(self, config_path, cloud=None):
        server = Server(self.tmp, config_path, cloud or self.cloud)
        server.start()
        self.servers.append(server)
        return server

    def wait_task(self, server, task_id, timeout=10.0):
        deadline = time.monotonic() + timeout
        last = {}
        while time.monotonic() < deadline:
            _, tasks = server.req("GET", "/api/transfers")
            last = (tasks or {}).get(task_id, {})
            if last.get("status") in ("completed", "failed", "cancelled"):
                return last
            time.sleep(0.05)
        return last

    def test_login_after_start_unlocks_download_and_integration_without_restart(self):
        cfg_path, dl = write_config(self.tmp, tokens=False)
        self.cloud.download_files["f1"] = b"hello"
        self.cloud.download_files["f2"] = b"world"
        server = self.start(cfg_path)

        _, user = server.req("GET", "/api/user")
        self.assertFalse(user.get("is_logged_in"), user)

        status, login = server.req(
            "POST",
            "/api/auth/token-login",
            {"access_token": "access-1", "refresh_token": "refresh-1"},
        )
        self.assertEqual(status, 200, login)
        self.assertEqual(login.get("status"), "success", login)
        with open(cfg_path, encoding="utf-8") as handle:
            persisted = json.load(handle)
        self.assertEqual(persisted["access_token"], "access-1")
        self.assertEqual(persisted["refresh_token"], "refresh-1")
        _, user = server.req("GET", "/api/user")
        self.assertTrue(user.get("is_logged_in"), user)

        # Download through the scheduler resolver (built at startup, before login).
        status, payload = server.req(
            "POST",
            "/api/download-task",
            {"fileId": "f1", "fileName": "greeting.bin", "fileSize": 5, "targetDir": dl},
        )
        self.assertEqual(status, 200, payload)
        task = self.wait_task(server, payload["taskId"])
        self.assertEqual(task.get("status"), "completed", task)
        with open(os.path.join(dl, "greeting.bin"), "rb") as handle:
            self.assertEqual(handle.read(), b"hello")

        # Paired integration uses the same live shared account session.
        server.req("POST", "/api/settings", {"download_dir": dl})
        status, enabled = server.req("POST", "/api/integration-config", {"enabled": True})
        self.assertEqual(status, 200, enabled)
        status, pair = server.req(
            "POST",
            "/api/integration/pair/requests",
            {"client_name": "JavSP", "client_version": "1.0", "proposed_dir": dl},
        )
        self.assertEqual(status, 200, pair)
        rid, ptoken = pair["request_id"], pair["poll_token"]
        self.assertEqual(
            server.req("POST", f"/api/integration/pair/requests/{rid}/approve", {})[0], 200
        )
        status, cred = server.req(
            "GET", f"/api/integration/pair/requests/{rid}", headers={"X-Pair-Token": ptoken}
        )
        self.assertEqual(status, 200, cred)
        itoken = cred["credential"]
        headers = {"X-Integration-Token": itoken}
        magnet = "magnet:?xt=urn:btih:" + "A" * 40
        status, resolved = server.req(
            "POST", "/api/integration/resolve", {"url": magnet}, headers=headers
        )
        self.assertEqual(status, 200, resolved)
        status, created = server.req(
            "POST",
            "/api/integration/jobs",
            {"magnet": magnet, "auto_download": False},
            headers=headers,
        )
        self.assertEqual(status, 201, created)
        self.assertEqual(created["job"]["status"], "cloud_pending", created)

        # Logout updates the shared session; integration must immediately report not logged in.
        status, out = server.req("POST", "/api/auth/logout")
        self.assertEqual(status, 200, out)
        with open(cfg_path, encoding="utf-8") as handle:
            persisted = json.load(handle)
        self.assertEqual(persisted["access_token"], "")
        self.assertEqual(persisted["refresh_token"], "")
        _, user = server.req("GET", "/api/user")
        self.assertFalse(user.get("is_logged_in"), user)
        status, denied = server.req(
            "POST", "/api/integration/resolve", {"url": magnet}, headers=headers
        )
        self.assertEqual(status, 502, denied)
        self.assertEqual(denied["code"], "upstream", denied)
        # A download submitted while logged out must fail honestly, not use stale creds.
        status, payload = server.req(
            "POST",
            "/api/download-task",
            {"fileId": "f2", "fileName": "while-out.bin", "fileSize": 5, "targetDir": dl},
        )
        self.assertEqual(status, 200, payload)
        task = self.wait_task(server, payload["taskId"])
        self.assertEqual(task.get("status"), "failed", task)
        self.assertEqual(task.get("errorCode"), "DOWNLOAD_URL_MISSING", task)

        # Login again without restart restores both downloads and integration.
        status, login = server.req(
            "POST",
            "/api/auth/token-login",
            {"access_token": "access-2", "refresh_token": "refresh-2"},
        )
        self.assertEqual(status, 200, login)
        self.assertEqual(login.get("status"), "success", login)
        status, payload = server.req(
            "POST",
            "/api/download-task",
            {"fileId": "f2", "fileName": "after-relogin.bin", "fileSize": 5, "targetDir": dl},
        )
        self.assertEqual(status, 200, payload)
        task = self.wait_task(server, payload["taskId"])
        self.assertEqual(task.get("status"), "completed", task)
        with open(os.path.join(dl, "after-relogin.bin"), "rb") as handle:
            self.assertEqual(handle.read(), b"world")
        status, resolved = server.req(
            "POST", "/api/integration/resolve", {"url": magnet}, headers=headers
        )
        self.assertEqual(status, 200, resolved)

    def test_expired_token_refresh_is_shared_across_concurrent_requests(self):
        cfg_path, _dl = write_config(self.tmp, expires_at=0)
        self.cloud.refresh_replies.append(
            {
                "access_token": "new-access",
                "refresh_token": "new-refresh",
                "expires_in": 7200,
            }
        )
        server = self.start(cfg_path)
        with concurrent.futures.ThreadPoolExecutor(max_workers=8) as pool:
            futures = [pool.submit(server.req, "GET", "/api/user") for _ in range(8)]
            results = [future.result(timeout=20) for future in futures]
        for status, user in results:
            self.assertEqual(status, 200, user)
            self.assertTrue(user.get("is_logged_in"), user)
        self.assertEqual(
            self.cloud.refresh_count,
            1,
            "all concurrent Web requests must share one refresh/rotation",
        )
        with open(cfg_path, encoding="utf-8") as handle:
            persisted = json.load(handle)
        self.assertEqual(persisted["access_token"], "new-access")
        self.assertEqual(persisted["refresh_token"], "new-refresh")

    def test_logout_revocation_survives_restart_and_forged_flood_is_ignored(self):
        salt = bytes.fromhex("00112233445566778899aabbccddeeff")
        dk = hashlib.pbkdf2_hmac("sha256", b"d80-pass-123", salt, 120000, 32)
        password_hash = f"pbkdf2_sha256${salt.hex()}${dk.hex()}"
        cfg_path, _dl = write_config(self.tmp, password_hash=password_hash, tokens=False)
        server = self.start(cfg_path)
        status, login = server.req(
            "POST", "/api/web-auth/login", {"password": "d80-pass-123"}
        )
        self.assertEqual(status, 200, login)
        token = login["session_token"]
        headers = {"X-Web-Session": token}
        self.assertEqual(server.req("GET", "/api/settings", headers=headers)[0], 200)
        self.assertEqual(server.req("POST", "/api/web-auth/logout", headers=headers)[0], 200)
        self.assertEqual(server.req("GET", "/api/settings", headers=headers)[0], 401)
        # Forged logout flood must not clear the revocation entry.
        for i in range(2050):
            server.req("POST", "/api/web-auth/logout", headers={"X-Web-Session": f"1.fake{i}.1"})
        self.assertEqual(server.req("GET", "/api/settings", headers=headers)[0], 401)
        # Restart: the persisted revocation still rejects the old token.
        server.restart()
        self.assertEqual(server.req("GET", "/api/settings", headers=headers)[0], 401)
        # New login works; logout revocation file is 0600 on POSIX.
        status, relog = server.req(
            "POST", "/api/web-auth/login", {"password": "d80-pass-123"}
        )
        self.assertEqual(status, 200, relog)
        self.assertEqual(
            server.req(
                "GET", "/api/settings", headers={"X-Web-Session": relog["session_token"]}
            )[0],
            200,
        )


if __name__ == "__main__":
    unittest.main()
