"""D10 security/isolation audit: CA pinning, proxy refusal, credential redaction."""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, S105, S603

import json
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from harness import (  # noqa: E402
    AuditFakeCloud,
    ProxyGuard,
    cloud_env,
    make_temp_dir,
    run_cli,
    target_kind,
)

SESSION_TOKEN = "SECRET-CLI-ACCESS-TOKEN-XYZ"
REFRESH_TOKEN = "SECRET-CLI-REFRESH-TOKEN-XYZ"


class SecurityAuditTest(unittest.TestCase):
    def setUp(self):
        self.tmp = make_temp_dir(self)
        self.config_path = os.path.join(self.tmp, "config.json")
        cfg = {
            "access_token": SESSION_TOKEN,
            "refresh_token": REFRESH_TOKEN,
            "sub": "user-1",
            "expires_at": 4102444800,
        }
        with open(self.config_path, "w", encoding="utf-8") as handle:
            json.dump(cfg, handle)

    def assert_sanitized(self, result, label):
        for secret in (SESSION_TOKEN, REFRESH_TOKEN):
            self.assertNotIn(secret, result.stdout, f"{label}: stdout leaked secret")
            self.assertNotIn(secret, result.stderr, f"{label}: stderr leaked secret")

    def test_AUDIT_SEC_01_no_ca_refuses_safely(self):
        guard = ProxyGuard().start()
        self.addCleanup(guard.stop)
        result = run_cli(
            ["list"], self.tmp, guard, extra_env={"CONFIG_PATH": self.config_path}
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")
        self.assert_sanitized(result, "AUDIT-SEC-01")
        requests = guard.snapshot()
        if target_kind() == "rust":
            self.assertEqual(requests, [], "AUDIT-SEC-01: Rust must refuse before CONNECT")
            self.assertIn("Error:", result.stderr)
        else:
            self.assertTrue(requests, "AUDIT-SEC-01: legacy attempts proxy CONNECT without CA")
            for item in requests:
                self.assertIn("api.guangyapan.com", item.get("host", ""))
        self.assertTrue(os.path.isfile(self.config_path))

    def test_AUDIT_SEC_02_wrong_ca_denied_matching_ca_works(self):
        cloud = AuditFakeCloud()
        self.addCleanup(cloud.stop)
        other = AuditFakeCloud()
        self.addCleanup(other.stop)
        cloud.folders = {
            "": [{"fileId": "f1", "fileName": "Movie.mp4", "resType": 1, "fileSize": 1}]
        }
        env = cloud_env(cloud)
        env["SSL_CERT_FILE"] = other.ca_file
        env["CONFIG_PATH"] = self.config_path
        wrong = run_cli(["list"], self.tmp, guard=None, extra_env=env)
        self.assertNotEqual(wrong.returncode, 0)
        self.assertEqual(wrong.stdout, "")
        self.assertEqual(cloud.snapshot(), [], "AUDIT-SEC-02: wrong CA must not reach app API")
        self.assert_sanitized(wrong, "AUDIT-SEC-02-wrong")

        env_ok = cloud_env(cloud)
        env_ok["CONFIG_PATH"] = self.config_path
        ok = run_cli(["list"], self.tmp, guard=None, extra_env=env_ok)
        self.assertEqual(ok.returncode, 0)
        self.assertIn("Movie.mp4", ok.stdout)
        self.assertEqual(len(cloud.snapshot()), 1)
        self.assertIn("api.guangyapan.com", cloud.snapshot()[0]["connect"])
        self.assert_sanitized(ok, "AUDIT-SEC-02-ok")


if __name__ == "__main__":
    unittest.main()
