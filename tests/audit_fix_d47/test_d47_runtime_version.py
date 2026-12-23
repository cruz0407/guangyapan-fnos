"""D47 runtime profile version contract against the built Rust Web host.

The Rust FPK manifest version (production 1.3.0) must be the single user-visible
runtime version in CLI --version, startup init log, /api/settings,
/api/version/check and integration health.  Legacy Python archive output stays
1.2.19.  All tests are loopback-only and use a closed localhost HTTPS proxy so
no real cloud/NAS/GitHub host is contacted.
"""

from __future__ import annotations

import json
import os
import secrets
import socket
import subprocess
import tempfile
import time
import unittest
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def manifest_version() -> str:
    manifest = ROOT / "packaging" / "rust" / "manifest"
    for line in manifest.read_text(encoding="utf-8").splitlines():
        if line.startswith("version="):
            value = line.split("=", 1)[1].strip()
            if len(value) >= 2 and value.startswith('"') and value.endswith('"'):
                return value[1:-1]
            return value
    raise RuntimeError("packaging/rust/manifest version missing")


INJECTED = manifest_version()
LEGACY = "1.2.19"
TOKEN = secrets.token_urlsafe(24)
INIT_MARKER = "光鸭网盘客户端核心引擎初始化"


def target_exe() -> Path | None:
    env = os.environ.get("D47_TARGET_EXE")
    if env:
        path = Path(env)
        return path if path.is_file() else None
    for name in ("guangyapan-rs.exe", "guangyapan-rs"):
        candidate = ROOT / "target" / "debug" / name
        if candidate.exists():
            return candidate
    return None


def free_port() -> int:
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def closed_proxy_url() -> str:
    port = free_port()
    return f"http://127.0.0.1:{port}"


class Server:
    def __init__(self, exe: Path, injected: bool = True):
        self.port = free_port()
        self.tmp = tempfile.TemporaryDirectory(prefix="d47-smoke-")
        self.download_dir = Path(self.tmp.name) / "downloads"
        self.download_dir.mkdir()
        self.config_path = Path(self.tmp.name) / "config.json"
        config = {
            "download_dir": str(self.download_dir),
            "web_password_hash": "",
            "web_session_secret": "s" * 64,
            "integration": {
                "enabled": True,
                "token_hash": "",
                "allowed_roots": [str(self.download_dir)],
                "reconcile_interval_seconds": 60,
            },
        }
        self.config_path.write_text(json.dumps(config), encoding="utf-8")
        env = os.environ.copy()
        env.update(
            {
                "PORT": str(self.port),
                "BIND_ADDR": "127.0.0.1",
                "CONFIG_PATH": str(self.config_path),
                "GUANGYAPAN_INTEGRATION_TOKEN": TOKEN,
                "HTTPS_PROXY": closed_proxy_url(),
                "https_proxy": closed_proxy_url(),
            }
        )
        env.pop("SSL_CERT_FILE", None)
        env.pop("GUANGYAPAN_TEST_CLOUD_PROXY", None)
        env.pop("GUANGYAPAN_TEST_CLOUD_CA_FILE", None)
        if injected:
            env["GYP_RUNTIME_VERSION"] = INJECTED
        else:
            env.pop("GYP_RUNTIME_VERSION", None)
        self.proc = subprocess.Popen(
            [str(exe)],
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        deadline = time.time() + 15
        while time.time() < deadline:
            try:
                status, _, raw = self.get("/api/web-auth/status")
                if status == 200:
                    return
            except OSError:
                time.sleep(0.1)
        self.close()
        stderr = ""
        if self.proc.stderr is not None:
            stderr = self.proc.stderr.read().decode("utf-8", "replace")[-2000:]
        raise RuntimeError(f"server did not start: {stderr}")

    def request(self, method: str, path: str, headers: dict[str, str] | None = None):
        req = urllib.request.Request(
            f"http://127.0.0.1:{self.port}{path}",
            headers=dict(headers or {}),
            method=method,
        )
        try:
            # noqa: loopback URL only, never user supplied.
            with urllib.request.urlopen(req, timeout=10) as resp:  # noqa: S310
                return resp.status, dict(resp.headers), resp.read()
        except urllib.error.HTTPError as err:
            return err.code, dict(err.headers), err.read()

    def get(self, path: str, headers: dict[str, str] | None = None):
        return self.request("GET", path, headers)

    def json(self, method: str, path: str, headers: dict[str, str] | None = None):
        status, heads, raw = self.request(method, path, headers)
        try:
            payload = json.loads(raw.decode("utf-8"))
        except Exception:
            payload = {}
        if not isinstance(payload, dict):
            payload = {}
        return status, heads, payload

    def close(self):
        if self.proc and self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=5)
        for pipe in (self.proc.stdout, self.proc.stderr):
            if pipe is not None:
                pipe.close()
        self.tmp.cleanup()


class D47RuntimeVersionTest(unittest.TestCase):
    exe: Path

    @classmethod
    def setUpClass(cls):
        found = target_exe()
        if found is None:
            raise unittest.SkipTest("D47_TARGET_EXE / built binary not available")
        cls.exe = found

    def run_version(self, injected: bool):
        env = os.environ.copy()
        env.pop("SSL_CERT_FILE", None)
        if injected:
            env["GYP_RUNTIME_VERSION"] = INJECTED
        else:
            env.pop("GYP_RUNTIME_VERSION", None)
        return subprocess.run(
            [str(self.exe), "--version"],
            env=env,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=20,
        )

    def test_runtime_profile_version_visible_everywhere(self):
        version = self.run_version(injected=True)
        self.assertEqual(version.returncode, 0, version.stderr)
        self.assertIn(INJECTED, version.stdout)
        self.assertNotIn(LEGACY, version.stdout, "CLI version must not show legacy 1.2.19")

        server = Server(self.exe, injected=True)
        self.addCleanup(server.close)

        status, _, settings = server.json("GET", "/api/settings")
        self.assertEqual(status, 200)
        self.assertEqual(settings.get("version"), INJECTED)

        status, _, logs = server.json("GET", "/api/logs?limit=200")
        self.assertEqual(status, 200)
        init_lines = [
            item.get("message", "")
            for item in logs.get("logs", [])
            if INIT_MARKER in item.get("message", "")
        ]
        self.assertTrue(init_lines, "startup init log line missing")
        self.assertEqual(len(init_lines), 1, init_lines)
        self.assertEqual(init_lines[0], f"🚀 {INIT_MARKER} (版本: {INJECTED})")
        self.assertNotIn(LEGACY, init_lines[0], "init line must not dual-display legacy 1.2.19")

        status, _, health = server.json(
            "GET", "/api/integration/health", {"X-Integration-Token": TOKEN}
        )
        self.assertEqual(status, 200)
        self.assertEqual(health.get("version"), INJECTED)
        self.assertEqual(health.get("api"), "guangyapan-download-integration/v1")

        status, _, check = server.json("GET", "/api/version/check?force=1")
        self.assertEqual(status, 200)
        self.assertEqual(check.get("current_version"), INJECTED)
        self.assertEqual(
            check.get("latest_version"),
            INJECTED,
            "offline fallback latest_version must equal the running Rust version",
        )
        self.assertIs(check.get("has_update"), False)
        self.assertTrue(check.get("error"))
        self.assertNotIn(LEGACY, json.dumps(check, ensure_ascii=False))

    def test_default_without_injection_keeps_legacy_1_2_19_contract(self):
        version = self.run_version(injected=False)
        self.assertEqual(version.returncode, 0, version.stderr)
        if INJECTED in version.stdout:
            self.skipTest("binary was compiled with compile-time GYP_RUNTIME_VERSION")
        self.assertIn(LEGACY, version.stdout)

        server = Server(self.exe, injected=False)
        self.addCleanup(server.close)
        status, _, settings = server.json("GET", "/api/settings")
        self.assertEqual(status, 200)
        self.assertEqual(settings.get("version"), LEGACY)

        status, _, logs = server.json("GET", "/api/logs?limit=200")
        self.assertEqual(status, 200)
        init_lines = [
            item.get("message", "")
            for item in logs.get("logs", [])
            if INIT_MARKER in item.get("message", "")
        ]
        self.assertEqual(init_lines, [f"🚀 {INIT_MARKER} (版本: {LEGACY})"])

        status, _, check = server.json("GET", "/api/version/check?force=1")
        self.assertEqual(status, 200)
        self.assertEqual(check.get("current_version"), LEGACY)
        self.assertEqual(check.get("latest_version"), LEGACY)
        self.assertIs(check.get("has_update"), False)


if __name__ == "__main__":
    unittest.main()
