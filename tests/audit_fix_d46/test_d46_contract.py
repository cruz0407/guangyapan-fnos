"""D46 HTTP contract smoke test against the built Rust Web host (loopback only)."""

import json
import os
import re
import socket
import subprocess
import tempfile
import time
import unittest
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def target_exe():
    env = os.environ.get("D46_TARGET_EXE")
    if env:
        return Path(env)
    for name in ("guangyapan-rs.exe", "guangyapan-rs"):
        candidate = ROOT / "target" / "debug" / name
        if candidate.exists():
            return candidate
    return None


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


class Server:
    def __init__(self, exe, port, config_path):
        self.port = port
        self.config_path = config_path
        self.tmp = tempfile.TemporaryDirectory(prefix="d46-smoke-")
        self.download_dir = Path(self.tmp.name) / "downloads"
        cfg = {
            "download_dir": str(self.download_dir),
            "web_password_hash": "",
            "web_session_secret": "s" * 64,
            "integration": {"enabled": False},
        }
        Path(self.config_path).write_text(json.dumps(cfg), encoding="utf-8")
        env = os.environ.copy()
        env.update({
            "PORT": str(port),
            "BIND_ADDR": "127.0.0.1",
            "CONFIG_PATH": str(self.config_path),
        })
        env.pop("HTTPS_PROXY", None)
        self.proc = subprocess.Popen(
            [str(exe)],
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        deadline = time.time() + 15
        while time.time() < deadline:
            try:
                status, _, _ = self.get("/api/web-auth/status")
                if status == 200:
                    return
            except OSError:
                time.sleep(0.1)
        self.close()
        raise RuntimeError("server did not start")

    def request(self, method, path, body=None, headers=None):
        data = None
        req_headers = dict(headers or {})
        if body is not None:
            data = json.dumps(body).encode("utf-8")
            req_headers["Content-Type"] = "application/json"
        req = urllib.request.Request(
            f"http://127.0.0.1:{self.port}{path}",
            data=data,
            headers=req_headers,
            method=method,
        )
        try:
            # noqa: the port is always 127.0.0.1 (never user supplied).
            with urllib.request.urlopen(req, timeout=10) as resp:  # noqa: S310
                raw = resp.read()
                return resp.status, dict(resp.headers), raw
        except urllib.error.HTTPError as err:
            return err.code, dict(err.headers), err.read()

    def get(self, path):
        status, headers, raw = self.request("GET", path)
        return status, headers, raw

    def json(self, method, path, body=None):
        status, headers, raw = self.request(method, path, body)
        try:
            payload = json.loads(raw.decode("utf-8"))
        except Exception:
            payload = {}
        if not isinstance(payload, dict):
            payload = {}
        return status, headers, payload

    def close(self):
        if self.proc and self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
        self.tmp.cleanup()


@unittest.skipUnless(target_exe(), "D46_TARGET_EXE / built binary not available")
class D46Contract(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.exe = target_exe()
        cls.port = free_port()
        cls.cfg_dir = tempfile.TemporaryDirectory(prefix="d46-cfg-")
        cls.config_path = Path(cls.cfg_dir.name) / "config.json"
        cls.server = Server(cls.exe, cls.port, cls.config_path)

    @classmethod
    def tearDownClass(cls):
        cls.server.close()
        cls.cfg_dir.cleanup()

    def test_d44_p3_g01_g17_settings_contract(self):
        status, _, data = self.server.json("GET", "/api/settings")
        self.assertEqual(status, 200)
        self.assertEqual(data["version"], "1.2.19", "legacy version contract stays")
        self.assertIsInstance(data["use_aria2"], bool)
        self.assertTrue(
            data["download_dir"].endswith("光鸭网盘"),
            data["download_dir"],
        )
        self.assertEqual(
            data["config_path"].replace("\\", "/"),
            str(self.config_path).replace("\\", "/"),
        )

    def test_g12_logs_and_export_local_time_layout(self):
        status, _, data = self.server.json("GET", "/api/logs?limit=100")
        self.assertEqual(status, 200)
        self.assertGreaterEqual(data["total"], 2)
        for item in data["logs"]:
            self.assertRegex(item["time"], r"^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$")
        status, headers, raw = self.server.request("GET", "/api/logs/export")
        self.assertEqual(status, 200)
        disposition = headers.get("Content-Disposition") or headers.get("content-disposition")
        self.assertRegex(disposition or "", r'^attachment; filename="guangyapan_logs_\d{8}_\d{6}\.txt"$')
        text = raw.decode("utf-8")
        self.assertTrue(text.startswith("# 光鸭网盘 fnOS 原生客户端系统运行日志"))
        self.assertIn("# 导出时间: ", text)

    def test_g02_strm_detected_ip_and_base_url_not_hardcoded_loopback(self):
        status, _, data = self.server.json("GET", "/api/strm/status")
        self.assertEqual(status, 200)
        self.assertIsInstance(data["detected_ip"], str)
        self.assertTrue(data["detected_ip"])
        base = data["config"]["base_url"]
        self.assertTrue(base.startswith("http://"), base)
        self.assertRegex(base, r"^http://.+:\d+$")
        if not data["detected_ip"].startswith("127."):
            self.assertEqual(base, f"http://{data['detected_ip']}:{self.port}")

    def test_g15_fs_browse_capacity_integers(self):
        target = Path(self.server.tmp.name)
        target.mkdir(parents=True, exist_ok=True)
        status, _, _ = self.server.json(
            "POST", "/api/fs/mkdir", {"path": str(target).replace("\\", "/")}
        )
        self.assertEqual(status, 200)
        status, _, data = self.server.json(
            "GET", "/api/fs/browse?path=" + str(target).replace("\\", "/")
        )
        self.assertEqual(status, 200)
        self.assertIsInstance(data["freeBytes"], int)
        self.assertIsInstance(data["totalBytes"], int)

    def test_g03r_g04_g07_g08_transfer_controls(self):
        status, _, data = self.server.json(
            "POST", "/api/batch-download-task", {"items": [], "targetDir": str(self.server.download_dir)}
        )
        self.assertEqual(status, 200)
        self.assertEqual(data["success"], True)
        self.assertEqual(data["queuedCount"], 0)
        self.assertEqual(data["skippedCount"], 0)
        self.assertEqual(data["taskIds"], [])
        self.assertEqual(data["expandingFolders"], False)

        status, _, data = self.server.json("POST", "/api/batch-download-task", {"items": [{"fileId": "f"}]})
        self.assertEqual(status, 200)
        self.assertEqual(data["queuedCount"], 0)

        status, _, data = self.server.json("POST", "/api/transfers/cancel", {"taskId": "missing"})
        self.assertEqual(status, 200)
        self.assertEqual(data, {"success": True})

        status, _, data = self.server.json("POST", "/api/transfers/retry", {"taskId": "missing"})
        self.assertEqual(status, 200)
        self.assertEqual(data, {"success": False})

        status, _, data = self.server.json("POST", "/api/transfers/delete", {"taskId": "missing"})
        self.assertEqual(status, 200)
        self.assertEqual(data["deleted"], False)

        status, _, data = self.server.json("POST", "/api/transfers/clear-completed", {})
        self.assertEqual(status, 200)
        self.assertEqual(data["cleared"], 0)

    def test_g14_non_string_password_is_400(self):
        status, _, data = self.server.json(
            "POST", "/api/web-auth/password", {"new_password": 1234}
        )
        self.assertEqual(status, 400)
        self.assertEqual(data["success"], False)
        self.assertEqual(data["code"], 400)
        status, _, data = self.server.json(
            "POST", "/api/web-auth/password", {"new_password": "abcd", "current_password": True}
        )
        self.assertEqual(status, 400)
        self.assertEqual(data["code"], 400)

    def test_g27_integration_disabled_precedes_body_parsing(self):
        status, _, data = self.server.json("POST", "/api/integration/jobs", None)
        raw = self.server.request("POST", "/api/integration/jobs", headers={"Content-Type": "application/json"})[2]
        self.assertEqual(status, 404)
        self.assertEqual(data["code"], "disabled")
        self.assertIn(b"disabled", raw)

    def test_g12_export_filename_uses_local_clock(self):
        status, headers, _ = self.server.request("GET", "/api/logs/export")
        self.assertEqual(status, 200)
        disposition = headers.get("Content-Disposition") or headers.get("content-disposition") or ""
        stamp = re.search(r"guangyapan_logs_(\d{8})_(\d{6})\.txt", disposition)
        self.assertIsNotNone(stamp, disposition)
        if stamp is not None:
            self.assertRegex(stamp.group(0), r"^guangyapan_logs_\d{8}_\d{6}\.txt$")


if __name__ == "__main__":
    unittest.main()
