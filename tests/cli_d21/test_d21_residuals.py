"""D21 isolated self-tests for D10 residual CLI parity fixes.

Only loopback TLS fake cloud + throwaway CA + temporary directories are used;
no real cloud, NAS, public network or system trust store is touched.
"""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, S105, S603

import json
import os
import shutil
import sys
import tempfile
import unittest

REPO_ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
sys.path.insert(0, REPO_ROOT)

from tests.cli_audit.harness import (  # noqa: E402
    AuditFakeCloud,
    ProxyGuard,
    ServerHandle,
    cloud_env,
    free_port,
    run_cli,
    target_kind,
)

ACCESS = "SECRET-CLI-ACCESS-TOKEN-XYZ"
REFRESH = "SECRET-CLI-REFRESH-TOKEN-XYZ"


class D21ResidualCliTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="gyp-d21-")
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.work = os.path.join(self.tmp, "work")
        os.makedirs(self.work)
        self.config_path = os.path.join(self.tmp, "config.json")
        with open(self.config_path, "w", encoding="utf-8") as handle:
            json.dump(
                {
                    "access_token": ACCESS,
                    "refresh_token": REFRESH,
                    "sub": "user-1",
                    "expires_at": 4102444800,
                    "download_dir": os.path.join(self.work, "downloads").replace("\\", "/"),
                },
                handle,
            )

    def run_rust(self, args, extra_env=None, timeout=40):
        env = {"CONFIG_PATH": self.config_path}
        if extra_env:
            env.update(extra_env)
        return run_cli(args, self.tmp, guard=None, extra_env=env, timeout=timeout, cwd=self.work)

    def assert_no_secret(self, result, label):
        for secret in (ACCESS, REFRESH):
            self.assertNotIn(secret, result.stdout, f"{label}: stdout leaked secret")
            self.assertNotIn(secret, result.stderr, f"{label}: stderr leaked secret")

    def test_float_json_numbers_render_like_legacy(self):
        cloud = AuditFakeCloud()
        self.addCleanup(cloud.stop)
        cloud.tasks = [
            {"taskId": "ct-float", "status": 2.0, "progress": 100.0, "fileName": "Done.mp4"}
        ]
        cloud.folders = {
            "": [{"fileId": "d-float", "fileName": "FloatDir", "resType": 2.0, "fileSize": 0}]
        }
        cloud.create_dir_response = {
            "code": 0.0,
            "msg": "success",
            "data": {"fileId": "dir-float"},
        }
        env = cloud_env(cloud)
        env["CONFIG_PATH"] = self.config_path

        tasks = self.run_rust(["tasks"], extra_env=env)
        self.assertEqual(tasks.returncode, 0, tasks.stderr)
        self.assertIn("已完成", tasks.stdout)
        listed = self.run_rust(["list"], extra_env=env)
        self.assertEqual(listed.returncode, 0, listed.stderr)
        self.assertIn("目录", listed.stdout)
        self.assertIn("--", listed.stdout)
        mkdir = self.run_rust(["mkdir", "FloatDir"], extra_env=env)
        self.assertEqual(mkdir.returncode, 0, mkdir.stderr)
        self.assertIn("✅ 文件夹创建成功: FloatDir", mkdir.stdout)
        self.assertIn("📁 文件夹 ID: dir-float", mkdir.stdout)
        self.assert_no_secret(tasks, "D21-NUM-tasks")
        self.assert_no_secret(listed, "D21-NUM-list")
        self.assert_no_secret(mkdir, "D21-NUM-mkdir")

    def test_top_level_errors_use_display_and_keep_redaction(self):
        if target_kind() != "rust":
            self.skipTest("D21 error-format fixes target Rust CLI")
        guard = ProxyGuard().start()
        self.addCleanup(guard.stop)
        # D26: Isolation is test-transport-only diagnostics. An incomplete
        # explicit test pair fails closed before CONNECT and still uses the
        # readable Display error line (never Rust Debug).
        refused = run_cli(
            ["list"],
            self.tmp,
            guard,
            extra_env={
                "CONFIG_PATH": self.config_path,
                "GUANGYAPAN_TEST_CLOUD_PROXY": guard.url,
                "GUANGYAPAN_TEST_CLOUD_CA_FILE": "",
            },
            cwd=self.work,
        )
        self.assertEqual(refused.returncode, 1)
        self.assertEqual(guard.snapshot(), [])
        self.assertIn("Error: Isolation", refused.stderr)
        self.assertIn("需要回环代理与独立 TLS 信任证书", refused.stderr)
        self.assertNotIn("Isolation\n", refused.stderr)
        self.assert_no_secret(refused, "D21-ERR-isolation")

        # D26 production default: with no test CA/proxy injection the client
        # builds with normal TLS verification and the auth UI must never show
        # the old isolation wording. Logout is local and performs no request.
        port = free_port()
        logout_config = os.path.join(self.tmp, "logout-config.json")
        shutil.copyfile(self.config_path, logout_config)
        handle = ServerHandle(
            self.tmp,
            ["server", "-p", str(port)],
            port,
            guard=None,
            extra_env={
                "CONFIG_PATH": logout_config,
                "HTTPS_PROXY": None,
                "https_proxy": None,
                "SSL_CERT_FILE": None,
                "GUANGYAPAN_TEST_CLOUD_PROXY": None,
                "GUANGYAPAN_TEST_CLOUD_CA_FILE": None,
            },
        )
        self.addCleanup(handle.cleanup)
        handle.start()
        status, _headers, body = handle.request("POST", "/api/auth/logout", body={})
        self.assertEqual(status, 200)
        text = body.decode("utf-8")
        self.assertEqual(json.loads(text), {"code": 0, "msg": "已退出登录"})
        for leaked in ("回环", "TLS", "Isolation", "证书"):
            self.assertNotIn(leaked, text, f"D21-ERR-production: logout leaked {leaked}")
        self.assertEqual(guard.snapshot(), [])
        handle.terminate()
        self.assertTrue(handle.wait_port_closed())

        cloud = AuditFakeCloud()
        self.addCleanup(cloud.stop)
        cloud.file_list_error = f"upstream echoed {ACCESS} and {REFRESH}"
        env = cloud_env(cloud)
        env["CONFIG_PATH"] = self.config_path
        echoed = self.run_rust(["list"], extra_env=env)
        self.assertEqual(echoed.returncode, 1)
        self.assertIn("云端请求失败: [redacted]", echoed.stderr)
        self.assertNotIn('Api("', echoed.stderr)
        self.assert_no_secret(echoed, "D21-ERR-redaction")

    def test_upload_string_error_is_not_debug_quoted(self):
        if target_kind() != "rust":
            self.skipTest("D21 error-format fixes target Rust CLI")
        cloud = AuditFakeCloud()
        self.addCleanup(cloud.stop)
        cloud.upload_token_code = 401
        cloud.upload_token_msg = "token denied"
        local = os.path.join(self.work, "f.bin")
        with open(local, "wb") as handle:
            handle.write(b"abc")
        env = cloud_env(cloud)
        env["CONFIG_PATH"] = self.config_path
        result = self.run_rust(["upload", local], extra_env=env)
        self.assertEqual(result.returncode, 1)
        self.assertIn("Failed to get upload token: code 401: token denied", result.stderr)
        self.assertNotIn('"Failed to get upload token', result.stderr)
        self.assert_no_secret(result, "D21-ERR-upload")

    def test_port_diagnostics_are_readable(self):
        if target_kind() != "rust":
            self.skipTest("D21 port diagnostics target Rust CLI")
        guard = ProxyGuard().start()
        self.addCleanup(guard.stop)
        bad_env = run_cli(
            [],
            self.tmp,
            guard,
            extra_env={"CONFIG_PATH": self.config_path, "PORT": "not-a-number"},
            timeout=8,
        )
        self.assertEqual(bad_env.returncode, 1)
        self.assertTrue(bad_env.stderr.startswith("Error: "))
        self.assertNotIn("ParseIntError", bad_env.stderr)
        self.assertNotIn("Debug", bad_env.stderr)

        out_of_range = run_cli(
            ["server", "-p", "65536"],
            self.tmp,
            guard,
            extra_env={"CONFIG_PATH": self.config_path},
            timeout=8,
        )
        self.assertEqual(out_of_range.returncode, 2)
        self.assertIn("invalid int value", out_of_range.stderr)
        self.assertNotIn("OverflowError", out_of_range.stderr)


if __name__ == "__main__":
    unittest.main()
