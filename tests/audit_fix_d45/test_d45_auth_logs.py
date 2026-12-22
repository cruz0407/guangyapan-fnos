"""D45 account log-center coverage checks against the loopback auth fake cloud."""

# ruff: noqa

import sys
import unittest
from pathlib import Path

_HERE = Path(__file__).resolve().parent
_REPO = _HERE.parents[1]
for entry in (str(_REPO), str(_REPO / "tests" / "auth_parity")):
    if entry not in sys.path:
        sys.path.insert(0, entry)

from fake_cloud_auth import AuthFakeCloud  # noqa: E402  # type: ignore
from harness import base_config, make_temp_dir, start_server  # noqa: E402  # type: ignore

PASSWORD = "d45-old-pass-123"


class D45AuthLogTest(unittest.TestCase):
    def setUp(self):
        self.tmp = make_temp_dir(self, prefix="gyp-d45-auth-")
        self.cloud = AuthFakeCloud()
        self.addCleanup(self.cloud.stop)

    def start(self, **overrides):
        cfg = base_config(self.tmp, **overrides)
        return start_server(self, self.tmp, cloud=self.cloud, config=cfg)

    def _logs(self, server, category):
        resp = server.request("GET", f"/api/logs?category={category}&limit=500")
        self.assertEqual(resp.status, 200)
        return [item["message"] for item in resp.json["logs"]]

    def test_account_events_logged_without_secrets(self):
        self.cloud.accept_tokens = {"access-poll-synth-1", "access-sms-synth-1"}
        server = self.start()

        # device-code + poll success (scan login)
        device = server.request("POST", "/api/auth/device-code", body={})
        self.assertEqual(device.status, 200)
        poll = server.request(
            "POST", "/api/auth/poll-login", body={"device_code": "dev-code-synth-1"}
        )
        self.assertEqual(poll.status, 200)
        self.assertEqual(poll.json.get("status"), "success")

        # SMS send + sms login success
        sms = server.request(
            "POST",
            "/api/auth/send-sms",
            body={"phone": "13800138000", "phone_prefix": "+86"},
        )
        self.assertEqual(sms.status, 200, sms.text)
        sms_login = server.request(
            "POST",
            "/api/auth/sms-login",
            body={
                "phone": "13800138000",
                "verification_code": "424242",
                "verification_id": "vid-synth-1",
                "is_user": True,
                "phone_prefix": "+86",
            },
        )
        self.assertEqual(sms_login.status, 200, sms_login.text)
        self.assertEqual(sms_login.json.get("status"), "success")

        # token login + logout
        token = server.request(
            "POST",
            "/api/auth/token-login",
            body={"access_token": "access-poll-synth-1", "refresh_token": "refresh-poll-synth-1"},
        )
        self.assertEqual(token.status, 200, token.text)
        self.assertEqual(token.json.get("status"), "success")
        logout = server.request("POST", "/api/auth/logout", body={})
        self.assertEqual(logout.status, 200)

        messages = self._logs(server, "system")
        joined = "\n".join(messages)
        for expected in (
            "已创建设备扫码登录授权",
            "用户扫码授权成功登录网盘",
            "发送登录短信验证码",
            "短信验证码成功登录网盘",
            "用户使用 Token 成功登录网盘",
            "用户退出网盘账号登录",
        ):
            self.assertIn(expected, joined)
        self.assertIn("138****8000", joined)
        for secret in (
            "13800138000",
            "424242",
            "access-poll-synth-1",
            "refresh-poll-synth-1",
            "access-sms-synth-1",
            "vid-synth-1",
            "dev-code-synth-1",
        ):
            self.assertNotIn(secret, joined, f"secret {secret} leaked into logs")


if __name__ == "__main__":
    unittest.main()
