"""Rust-target auth hardening checks (fail-closed isolation, rollback, masking,
payload sanitization and timeout/transport failure). Run against the Rust
binary; the sealed legacy target is known to leak errors / commit unvalidated
tokens and is covered by the shared contract suite instead.
"""

# ruff: noqa: S105, S106

import os
import sys
import time
import unittest

_HERE = os.path.dirname(os.path.abspath(__file__))
if _HERE not in sys.path:
    sys.path.insert(0, _HERE)

from fake_cloud_auth import AuthFakeCloud  # noqa: E402
from harness import MockNetworkGuard, base_config, make_temp_dir, start_server  # noqa: E402

HIDDEN = "请求失败，已隐藏敏感信息"
OLD_ACCESS = "OLD-ACCESS-SECRET-123"
OLD_REFRESH = "OLD-REFRESH-SECRET-456"
NEW_ACCESS = "NEW-ACCESS-SECRET-789"
NEW_REFRESH = "NEW-REFRESH-SECRET-000"


class AuthHardeningTest(unittest.TestCase):
    def setUp(self):
        self.tmp = make_temp_dir(self, prefix="gyp-auth-hard-")
        self.cloud = AuthFakeCloud()
        self.addCleanup(self.cloud.stop)

    def start(self, **overrides):
        cfg = base_config(self.tmp, **overrides)
        return start_server(self, self.tmp, cloud=self.cloud, config=cfg)

    def _call(self, server, path, body=None, timeout=8):
        return server.request("POST", path, body=body, timeout=timeout)

    def test_HARD_01_explicit_test_transport_without_ca_fails_closed(self):
        guard = MockNetworkGuard().start()
        self.addCleanup(guard.stop)
        cfg = base_config(self.tmp)
        server = start_server(
            self,
            self.tmp,
            guard=guard,
            config=cfg,
            env_extra={
                "GUANGYAPAN_TEST_CLOUD_PROXY": guard.url,
                "GUANGYAPAN_TEST_CLOUD_CA_FILE": "",
                "SSL_CERT_FILE": "",
            },
        )
        calls = [
            ("/api/auth/device-code", {}),
            ("/api/auth/poll-login", {"device_code": "dev-code-synth-1"}),
            ("/api/auth/send-sms", {"phone": "13800138000"}),
            ("/api/auth/sms-login", {
                "phone": "13800138000", "verification_code": "123456",
                "verification_id": "vid-synth-1",
            }),
            ("/api/auth/token-login", {"access_token": "synthetic"}),
            ("/api/auth/logout", {}),
        ]
        for path, body in calls:
            resp = self._call(server, path, body=body)
            self.assertEqual(resp.status, 500,
                             f"HARD-01: {path} must explicitly fail on incomplete test transport")
            self.assertEqual(resp.json,
                             {"error": "云端请求失败"},
                             f"HARD-01: {path} must not expose test transport wording")
            for leaked in ("回环", "TLS", "Isolation", "证书"):
                self.assertNotIn(leaked, resp.text,
                                 f"HARD-01: {path} leaked test wording {leaked!r}")
            self.assertNotIn("synthetic", resp.text,
                             f"HARD-01: {path} must not echo credentials")
        self.assertEqual(guard.snapshot(), [],
                         "HARD-01: incomplete explicit test transport must fail before CONNECT")
        saved = server.read_config()
        self.assertEqual(str(saved.get("access_token") or ""), "",
                         "HARD-01: failed client setup must not mutate tokens")

    def test_HARD_02_unvalidated_profile_rolls_back_old_session(self):
        cfg = base_config(
            self.tmp,
            access_token=OLD_ACCESS,
            refresh_token=OLD_REFRESH,
            sub="u-old",
            expires_at=4102444800,
        )
        self.cloud.poll_payload = {
            "access_token": NEW_ACCESS,
            "sub": "u-new",
            "expires_in": 3600,
        }
        self.cloud.accept_tokens = set()
        server = start_server(self, self.tmp, cloud=self.cloud, config=cfg)
        failed = self._call(server, "/api/auth/poll-login",
                            body={"device_code": "dev-code-synth-1"})
        self.assertEqual(failed.status, 200,
                         "HARD-02: validation failure keeps legacy HTTP 200")
        self.assertEqual(failed.json,
                         {"status": "failed", "error": "Token 验证失败"},
                         "HARD-02: unvalidated token must not report success")
        self.assertNotIn(NEW_ACCESS, failed.text,
                         "HARD-02: rejected token must not leak in response")
        saved = server.read_config()
        self.assertEqual(saved.get("access_token"), OLD_ACCESS,
                         "HARD-02: failed validation must keep old access_token")
        self.assertEqual(saved.get("refresh_token"), OLD_REFRESH,
                         "HARD-02: failed validation must keep old refresh_token")
        self.assertEqual(saved.get("sub"), "u-old",
                         "HARD-02: failed validation must keep old sub")
        self.assertEqual(saved.get("expires_at"), 4102444800,
                         "HARD-02: failed validation must keep old expires_at")
        me_calls = len(self.cloud.requests_for("/v1/user/me"))
        self.assertEqual(me_calls, 1,
                         "HARD-02: candidate token must be validated once")

        self.cloud.poll_payload = {"expires_in": 3600}
        missing = self._call(server, "/api/auth/poll-login",
                             body={"device_code": "dev-code-synth-1"})
        self.assertEqual(missing.json,
                         {"status": "failed", "error": "云端未返回有效令牌"},
                         "HARD-02: 200 without access_token must fail")
        self.assertEqual(len(self.cloud.requests_for("/v1/user/me")), me_calls,
                         "HARD-02: missing token must not call profile")
        unchanged = server.read_config()
        self.assertEqual(unchanged.get("access_token"), OLD_ACCESS,
                         "HARD-02: missing token response must not clear session")

        self.cloud.accept_tokens = {OLD_ACCESS}
        still_valid = server.request("GET", "/api/user")
        self.assertTrue((still_valid.json or {}).get("is_logged_in"),
                        "HARD-02: old session must stay usable after rollback")

    def test_HARD_03_error_messages_never_echo_secrets_or_urls(self):
        cfg = base_config(
            self.tmp,
            access_token=OLD_ACCESS,
            refresh_token=OLD_REFRESH,
            sub="u-old",
            expires_at=4102444800,
        )
        self.cloud.accept_tokens = {OLD_ACCESS}
        server = start_server(self, self.tmp, cloud=self.cloud, config=cfg)

        self.cloud.device_status = 400
        self.cloud.device_payload = {
            "error_description": "GET https://evil.invalid/device?token=SECRET-DEVICE"
        }
        device = self._call(server, "/api/auth/device-code", body={})
        self.assertEqual(device.json, {"error": HIDDEN},
                         "HARD-03: device URL/secret error must be hidden")
        for leak in ("SECRET-DEVICE", "https://", "evil.invalid"):
            self.assertNotIn(leak, device.text,
                             f"HARD-03: device response leaked {leak!r}")

        self.cloud.verification_status = 400
        self.cloud.verification_payload = {
            "error_description": "phone 13800138000 refused by https://evil.invalid"
        }
        sms = self._call(server, "/api/auth/send-sms",
                         body={"phone": "13800138000"})
        self.assertEqual(sms.json, {"status": "failed", "error": HIDDEN},
                         "HARD-03: SMS error echoing phone/URL must be hidden")
        for leak in ("13800138000", "evil.invalid", "https://"):
            self.assertNotIn(leak, sms.text,
                             f"HARD-03: SMS response leaked {leak!r}")

        self.cloud.verify_status = 400
        self.cloud.verify_payload = {
            "error_description": "bad code 123456 id vid-synth-1"
        }
        login = self._call(server, "/api/auth/sms-login", body={
            "phone": "13800138000",
            "verification_code": "123456",
            "verification_id": "vid-synth-1",
        })
        self.assertEqual(login.json, {"status": "failed", "error": HIDDEN},
                         "HARD-03: SMS verify error echoing code must be hidden")
        for leak in ("123456", "vid-synth-1", "13800138000"):
            self.assertNotIn(leak, login.text,
                             f"HARD-03: SMS login response leaked {leak!r}")

        self.cloud.poll_status = 400
        self.cloud.poll_payload = {
            "error": "invalid_grant",
            "error_description": f"access {OLD_ACCESS} rejected",
        }
        poll = self._call(server, "/api/auth/poll-login",
                          body={"device_code": "dev-code-synth-1"})
        self.assertEqual(poll.json, {"status": "failed", "error": HIDDEN},
                         "HARD-03: poll error echoing active token must be hidden")
        self.assertNotIn(OLD_ACCESS, poll.text,
                         "HARD-03: poll response leaked the active access token")

    def test_HARD_04_device_code_strips_unexpected_secret_fields(self):
        self.cloud.device_payload = {
            "device_code": "dev-code-synth-1",
            "verification_uri_complete": "https://account.guangyapan.com/device?user_code=X",
            "access_token": "UNEXPECTED-DEVICE-TOKEN",
            "nested": {"client_secret": "NESTED-DEVICE-SECRET", "ok": "keep"},
        }
        server = self.start()
        resp = self._call(server, "/api/auth/device-code", body={})
        self.assertEqual(resp.status, 200, "HARD-04: sanitized device code HTTP 200")
        self.assertEqual(resp.json.get("device_code"), "dev-code-synth-1",
                         "HARD-04: device_code must be preserved")
        self.assertEqual(
            resp.json.get("verification_uri_complete"),
            "https://account.guangyapan.com/device?user_code=X",
            "HARD-04: verification URI must be preserved for QR rendering",
        )
        self.assertNotIn("access_token", resp.json,
                         "HARD-04: unexpected token field must be dropped")
        self.assertNotIn("client_secret", resp.json.get("nested") or {},
                         "HARD-04: nested secret field must be dropped")
        self.assertEqual((resp.json.get("nested") or {}).get("ok"), "keep",
                         "HARD-04: non-sensitive nested fields stay")
        for leak in ("UNEXPECTED-DEVICE-TOKEN", "NESTED-DEVICE-SECRET"):
            self.assertNotIn(leak, resp.text,
                             f"HARD-04: device payload leaked {leak!r}")

    def test_HARD_05_transport_drop_maps_to_safe_failure(self):
        cfg = base_config(
            self.tmp,
            access_token=OLD_ACCESS,
            refresh_token=OLD_REFRESH,
            sub="u-old",
            expires_at=4102444800,
        )
        server = start_server(self, self.tmp, cloud=self.cloud, config=cfg)
        self.cloud.drop_paths.add("/v1/auth/token")
        started = time.time()
        resp = self._call(server, "/api/auth/poll-login",
                          body={"device_code": "dev-code-synth-1"}, timeout=8)
        elapsed = time.time() - started
        self.assertEqual(resp.json,
                         {"status": "failed", "error": "云端请求失败"},
                         "HARD-05: dropped transport must fail safely")
        self.assertLess(elapsed, 6.0,
                        "HARD-05: dropped transport must not hang")
        saved = server.read_config()
        self.assertEqual(saved.get("access_token"), OLD_ACCESS,
                         "HARD-05: dropped transport must preserve session")
        self.assertNotIn(OLD_ACCESS, resp.text,
                         "HARD-05: transport failure must not echo tokens")

    def test_HARD_06_timeout_maps_to_safe_failure_and_preserves_state(self):
        cfg = base_config(
            self.tmp,
            access_token=OLD_ACCESS,
            refresh_token=OLD_REFRESH,
            sub="u-old",
            expires_at=4102444800,
        )
        self.cloud.accept_tokens = {NEW_ACCESS}
        self.cloud.poll_payload = {
            "access_token": NEW_ACCESS,
            "refresh_token": NEW_REFRESH,
            "sub": "u-new",
            "expires_in": 3600,
        }
        server = start_server(self, self.tmp, cloud=self.cloud, config=cfg)
        self.cloud.delay_paths["/v1/auth/token"] = 11.5
        started = time.time()
        resp = self._call(server, "/api/auth/poll-login",
                          body={"device_code": "dev-code-synth-1"}, timeout=20)
        elapsed = time.time() - started
        self.assertEqual(resp.json,
                         {"status": "failed", "error": "云端请求失败"},
                         "HARD-06: request timeout must map to safe failure")
        self.assertGreaterEqual(elapsed, 9.0,
                                "HARD-06: timeout must wait for the 10s budget")
        self.assertLess(elapsed, 16.0,
                        "HARD-06: timeout must end near the 10s budget")
        saved = server.read_config()
        self.assertEqual(saved.get("access_token"), OLD_ACCESS,
                         "HARD-06: timeout must preserve old access_token")
        self.assertEqual(saved.get("sub"), "u-old",
                         "HARD-06: timeout must preserve old sub")
        self.assertNotIn(NEW_ACCESS, resp.text,
                         "HARD-06: timeout response must not leak candidate token")

        self.cloud.delay_paths.clear()
        retry = self._call(server, "/api/auth/poll-login",
                           body={"device_code": "dev-code-synth-1"}, timeout=8)
        self.assertEqual(retry.json.get("status"), "success",
                         "HARD-06: retry after timeout must still succeed")
        after = server.read_config()
        self.assertEqual(after.get("access_token"), NEW_ACCESS,
                         "HARD-06: retry success must persist new access_token")
        self.assertEqual(after.get("sub"), "u-new",
                         "HARD-06: retry success must persist new sub")


if __name__ == "__main__":
    unittest.main()
