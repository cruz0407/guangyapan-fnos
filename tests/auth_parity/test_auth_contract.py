"""AUTH-01..04 public-route contract checks (device code, poll login, SMS).

All upstream traffic goes through the throwaway-CA loopback fake cloud in
``fake_cloud_auth.py``. Tests are black-box HTTP assertions that the sealed
legacy target and the Rust target are expected to satisfy identically; Rust
hardening improvements live in ``test_auth_hardening.py``.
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
from harness import base_config, make_temp_dir, pbkdf2_hash, start_server  # noqa: E402

ACCESS_POLL = "access-poll-synth-1"
REFRESH_POLL = "refresh-poll-synth-1"
ACCESS_SMS = "access-sms-synth-1"
REFRESH_SMS = "refresh-sms-synth-1"
ACCESS_SIGNUP = "access-signup-synth-1"
REFRESH_SIGNUP = "refresh-signup-synth-1"
ACCESS_LOGIN = "access-login-synth-1"
REFRESH_LOGIN = "refresh-login-synth-1"
VT = "vt-synth-1"
VID = "vid-synth-1"
PASSWORD = "parity-old-pass-123"


class AuthContractTest(unittest.TestCase):
    def setUp(self):
        self.tmp = make_temp_dir(self, prefix="gyp-auth-parity-")
        self.cloud = AuthFakeCloud()
        self.addCleanup(self.cloud.stop)

    def start(self, **overrides):
        cfg = base_config(self.tmp, **overrides)
        return start_server(self, self.tmp, cloud=self.cloud, config=cfg)

    def _call(self, server, path, body=None, timeout=8):
        return server.request("POST", path, body=body, timeout=timeout)

    # ------------------------------------------------------------------
    # AUTH-01 device code
    # ------------------------------------------------------------------
    def test_AUTH_01_device_code_success_and_error_contract(self):
        server = self.start()
        ok = self._call(server, "/api/auth/device-code", body={})
        self.assertEqual(ok.status, 200, "AUTH-01: device-code must return 200")
        self.assertEqual(ok.json, self.cloud.device_payload,
                         "AUTH-01: device authorization payload must pass through")
        reqs = self.cloud.requests_for("/v1/auth/device/code")
        self.assertEqual(len(reqs), 1, "AUTH-01: exactly one device code request")
        self.assertTrue(str(reqs[0]["connect"]).startswith("account.guangyapan.com"),
                        "AUTH-01: device code must target account host")
        self.assertEqual(reqs[0]["method"], "POST", "AUTH-01: device code must be POST")
        self.assertTrue(str((reqs[0]["body"] or {}).get("client_id")),
                        "AUTH-01: device code body must include client_id")
        self.assertIn("application/json",
                      reqs[0]["headers"].get("content-type", ""),
                      "AUTH-01: device code must send JSON content-type")

        self.cloud.device_status = 400
        self.cloud.device_payload = {
            "error": "invalid_client",
            "error_description": "mock device failure",
        }
        err = self._call(server, "/api/auth/device-code", body={})
        self.assertEqual(err.status, 200, "AUTH-01: device error keeps legacy HTTP 200")
        self.assertEqual(err.json, {"error": "mock device failure"},
                         "AUTH-01: device error_description must surface as error")
        self.assertNotIn("invalid_client", err.text,
                         "AUTH-01: raw OAuth error code must not leak")

        self.cloud.device_status = 502
        self.cloud.device_payload = b"upstream-gateway-down"
        raw_err = self._call(server, "/api/auth/device-code", body={})
        self.assertEqual(raw_err.status, 200,
                         "AUTH-01: non-JSON device error keeps legacy HTTP 200")
        self.assertEqual(raw_err.json, {"error": "HTTP 502"},
                         "AUTH-01: non-JSON upstream error maps to HTTP code")
        saved = server.read_config()
        self.assertEqual(str(saved.get("access_token") or ""), "",
                         "AUTH-01: device code failures must not store tokens")

    # ------------------------------------------------------------------
    # AUTH-02 poll login statuses
    # ------------------------------------------------------------------
    def test_AUTH_02_poll_login_status_mapping(self):
        server = self.start()
        cases = [
            (400, {"error": "authorization_pending"}, {"status": "pending"}),
            (400, {"error": "slow_down"}, {"status": "slow_down"}),
            (400, {"error": "expired_token"},
             {"status": "expired", "error": "二维码已过期，请点击刷新"}),
            (400, {"error": "access_denied"},
             {"status": "denied", "error": "用户已取消或拒绝授权"}),
            (400, {"error": "invalid_grant", "error_description": "mock poll failure"},
             {"status": "failed", "error": "mock poll failure"}),
            (500, b"upstream-broken", {"status": "failed", "error": "HTTP 500"}),
        ]
        for status, payload, expected in cases:
            self.cloud.poll_status = status
            self.cloud.poll_payload = payload
            resp = self._call(server, "/api/auth/poll-login",
                              body={"device_code": "dev-code-synth-1"})
            self.assertEqual(resp.status, 200,
                             f"AUTH-02: poll {payload!r} must return HTTP 200")
            self.assertEqual(resp.json, expected,
                             f"AUTH-02: poll {payload!r} mapping mismatch")
        poll_reqs = self.cloud.requests_for("/v1/auth/token")
        self.assertTrue(poll_reqs, "AUTH-02: poll must call token endpoint")
        body = poll_reqs[0]["body"] or {}
        self.assertEqual(body.get("grant_type"),
                         "urn:ietf:params:oauth:grant-type:device_code",
                         "AUTH-02: poll grant_type mismatch")
        self.assertEqual(body.get("device_code"), "dev-code-synth-1",
                         "AUTH-02: poll must forward device_code")
        self.assertTrue(body.get("client_id"),
                        "AUTH-02: poll must include client_id")
        saved = server.read_config()
        for key in ("access_token", "refresh_token", "sub"):
            self.assertEqual(str(saved.get(key) or ""), "",
                             f"AUTH-02: failed polls must not persist {key}")

    def test_AUTH_02_poll_login_success_persists_validated_session(self):
        self.cloud.poll_status = 200
        self.cloud.poll_payload = {
            "access_token": ACCESS_POLL,
            "refresh_token": REFRESH_POLL,
            "sub": "u-poll-1",
            "expires_in": 3600,
        }
        self.cloud.accept_tokens = {ACCESS_POLL}
        server = self.start()
        before = int(time.time())
        resp = self._call(server, "/api/auth/poll-login",
                          body={"device_code": "dev-code-synth-1"})
        self.assertEqual(resp.status, 200, "AUTH-02: poll success HTTP 200")
        self.assertEqual(resp.json.get("status"), "success",
                         "AUTH-02: poll success status mismatch")
        user = resp.json.get("user") or {}
        self.assertTrue(user.get("is_logged_in"),
                        "AUTH-02: poll success must return logged-in profile")
        self.assertEqual(user.get("name"), "Synthetic User",
                         "AUTH-02: poll success profile name mismatch")
        for secret in (ACCESS_POLL, REFRESH_POLL):
            self.assertNotIn(secret, resp.text,
                             "AUTH-02: poll success must not echo tokens")
        saved = server.read_config()
        self.assertEqual(saved.get("access_token"), ACCESS_POLL,
                         "AUTH-02: poll must persist access_token")
        self.assertEqual(saved.get("refresh_token"), REFRESH_POLL,
                         "AUTH-02: poll must persist refresh_token")
        self.assertEqual(saved.get("sub"), "u-poll-1",
                         "AUTH-02: poll must persist sub")
        expires = float(saved.get("expires_at") or 0)
        self.assertGreater(expires, before + 3000,
                           "AUTH-02: expires_at must honor expires_in")
        me = self.cloud.requests_for("/v1/user/me")
        self.assertEqual(len(me), 1,
                         "AUTH-02: poll success must validate profile once")
        self.assertEqual(me[0]["authorization"], f"Bearer {ACCESS_POLL}",
                         "AUTH-02: profile validation must use new bearer token")

    # ------------------------------------------------------------------
    # AUTH-03 send SMS
    # ------------------------------------------------------------------
    def test_AUTH_03_send_sms_validation_and_slider_captcha(self):
        server = self.start()
        for phone in ("", "12345", "23800138000", "1380013800", "not-a-phone"):
            resp = self._call(server, "/api/auth/send-sms", body={"phone": phone})
            self.assertEqual(resp.status, 200,
                             f"AUTH-03: invalid phone {phone!r} HTTP 200")
            self.assertEqual(resp.json,
                             {"status": "failed", "error": "请输入正确的 11 位手机号码"},
                             f"AUTH-03: invalid phone {phone!r} error mismatch")
        self.assertEqual(self.cloud.auth_paths(), [],
                         "AUTH-03: invalid phones must not call cloud")

        self.cloud.captcha_payload = {
            "url": "https://account.guangyapan.com/shield/captcha"
        }
        slider = self._call(server, "/api/auth/send-sms",
                            body={"phone": "138-0013-8000", "phone_prefix": "+86"})
        self.assertEqual(slider.status, 200, "AUTH-03: slider response HTTP 200")
        self.assertEqual(
            slider.json,
            {"status": "failed",
             "error": "当前网络环境触发滑块安全验证，请使用扫码登录或稍后再试"},
            "AUTH-03: slider captcha must fail with legacy message",
        )
        captcha = self.cloud.requests_for("/v1/shield/captcha/init")
        self.assertEqual(len(captcha), 1,
                         "AUTH-03: slider must stop after captcha init")
        body = captcha[0]["body"] or {}
        self.assertEqual(body.get("action"), "POST:/v1/auth/verification",
                         "AUTH-03: captcha action mismatch")
        self.assertEqual((body.get("meta") or {}).get("phone_number"),
                         "+86 13800138000",
                         "AUTH-03: captcha meta must carry normalized phone")
        self.assertGreaterEqual(len(str(body.get("device_id") or "")), 16,
                                "AUTH-03: captcha body needs a device id")
        headers = captcha[0]["headers"]
        self.assertGreaterEqual(len(headers.get("x-device-id", "")), 16,
                                "AUTH-03: account headers need x-device-id")
        self.assertEqual(headers.get("x-device-name"), "fnOS-NAS",
                         "AUTH-03: account headers must set x-device-name")
        self.assertEqual(headers.get("x-device-model"), "PC",
                         "AUTH-03: account headers must set x-device-model")
        self.assertEqual(headers.get("accept-language"), "zh-CN",
                         "AUTH-03: account headers must set accept-language")
        self.assertEqual(headers.get("x-sdk-version"), "0.2.1",
                         "AUTH-03: account headers must set x-sdk-version")
        self.assertEqual(headers.get("x-protocol-version"), "301",
                         "AUTH-03: account headers must set x-protocol-version")
        self.assertTrue(headers.get("x-client-id"),
                        "AUTH-03: account headers must set x-client-id")
        self.assertEqual(self.cloud.requests_for("/v1/auth/verification"), [],
                         "AUTH-03: slider must not send the SMS request")

    def test_AUTH_03_send_sms_success_and_error_mapping(self):
        server = self.start()
        resp = self._call(server, "/api/auth/send-sms",
                          body={"phone": "13800138000", "phone_prefix": "86"})
        self.assertEqual(resp.status, 200, "AUTH-03: send-sms success HTTP 200")
        self.assertEqual(resp.json,
                         {"status": "success",
                          "verification_id": VID,
                          "is_user": True},
                         "AUTH-03: send-sms success payload mismatch")
        captcha = self.cloud.requests_for("/v1/shield/captcha/init")[-1]
        device_id = captcha["headers"].get("x-device-id", "")
        self.assertGreaterEqual(len(device_id), 16,
                                "AUTH-03: generated device id must be >=16 chars")
        self.assertEqual(server.read_config().get("device_id"), device_id,
                         "AUTH-03: device id must persist to config")
        verification = self.cloud.requests_for("/v1/auth/verification")
        self.assertEqual(len(verification), 1,
                         "AUTH-03: send-sms must call verification once")
        body = verification[0]["body"] or {}
        self.assertEqual(body.get("phone_number"), "+86 13800138000",
                         "AUTH-03: prefix normalization mismatch")
        self.assertEqual(body.get("target"), "ANY",
                         "AUTH-03: verification target mismatch")
        self.assertEqual(body.get("usage"), "SIGN_IN",
                         "AUTH-03: verification usage mismatch")
        self.assertEqual(body.get("selected_channel"), "VERIFICATION_PHONE",
                         "AUTH-03: verification channel mismatch")
        self.assertTrue(body.get("client_id"),
                        "AUTH-03: verification body needs client_id")
        self.assertEqual(verification[0]["headers"].get("x-captcha-token"),
                         "cap-synth-1",
                         "AUTH-03: captcha token must be forwarded")

        self.cloud.verification_payload = {"verification_id": "vid-2", "is_user": False}
        false_user = self._call(server, "/api/auth/send-sms",
                                body={"phone": "13800138000"})
        self.assertEqual(false_user.json,
                         {"status": "success",
                          "verification_id": "vid-2",
                          "is_user": False},
                         "AUTH-03: is_user=false must be preserved")

        self.cloud.verification_payload = {"is_user": True}
        missing = self._call(server, "/api/auth/send-sms",
                             body={"phone": "13800138000"})
        self.assertEqual(missing.json,
                         {"status": "failed", "error": "未获取到验证码会话 ID，请稍后重试"},
                         "AUTH-03: missing verification_id must fail safely")

        self.cloud.verification_payload = {"verification_id": VID, "is_user": True}

        self.cloud.verification_status = 429
        self.cloud.verification_payload = {"error_description": "too frequent"}
        frequent = self._call(server, "/api/auth/send-sms",
                              body={"phone": "13800138000"})
        self.assertEqual(frequent.json,
                         {"status": "failed", "error": "操作过于频繁，请稍后再试"},
                         "AUTH-03: rate-limit mapping mismatch")

        self.cloud.verification_status = 400
        self.cloud.verification_payload = {
            "details": [{"message": "too frequent in details"}]
        }
        details = self._call(server, "/api/auth/send-sms",
                             body={"phone": "13800138000"})
        self.assertEqual(details.json,
                         {"status": "failed", "error": "操作过于频繁，请稍后再试"},
                         "AUTH-03: details rate-limit mapping mismatch")

        self.cloud.verification_payload = {
            "error_description": "verification_code expired"
        }
        bad_code = self._call(server, "/api/auth/send-sms",
                              body={"phone": "13800138000"})
        self.assertEqual(bad_code.json,
                         {"status": "failed", "error": "短信验证码错误或已过期"},
                         "AUTH-03: verification_code mapping mismatch")

        self.cloud.captcha_status = 403
        self.cloud.captcha_payload = {"error": "captcha_required"}
        self.cloud.verification_status = 200
        captcha_fail = self._call(server, "/api/auth/send-sms",
                                  body={"phone": "13800138000"})
        self.assertEqual(captcha_fail.json,
                         {"status": "failed",
                          "error": "触发安全验证，请稍后重试或使用扫码登录"},
                         "AUTH-03: captcha_required mapping mismatch")

    # ------------------------------------------------------------------
    # AUTH-04 SMS login / signup
    # ------------------------------------------------------------------
    def test_AUTH_04_sms_login_validation_and_verify_errors(self):
        server = self.start()
        invalid_phone = self._call(server, "/api/auth/sms-login", body={
            "phone": "12345", "verification_code": "123456",
            "verification_id": VID,
        })
        self.assertEqual(invalid_phone.json,
                         {"status": "failed", "error": "请输入正确的 11 位手机号码"},
                         "AUTH-04: invalid phone error mismatch")
        no_id = self._call(server, "/api/auth/sms-login", body={
            "phone": "13800138000", "verification_code": "123456",
            "verification_id": "",
        })
        self.assertEqual(no_id.json,
                         {"status": "failed", "error": "请先获取短信验证码"},
                         "AUTH-04: missing verification_id error mismatch")
        no_code = self._call(server, "/api/auth/sms-login", body={
            "phone": "13800138000", "verification_code": "abc",
            "verification_id": VID,
        })
        self.assertEqual(no_code.json,
                         {"status": "failed", "error": "请输入短信验证码"},
                         "AUTH-04: missing verification_code error mismatch")
        self.assertEqual(self.cloud.auth_paths(), [],
                         "AUTH-04: validation failures must not call cloud")

        self.cloud.verify_payload = {}
        missing_token = self._call(server, "/api/auth/sms-login", body={
            "phone": "13800138000", "verification_code": "12-34 56",
            "verification_id": VID,
        })
        self.assertEqual(missing_token.json,
                         {"status": "failed",
                          "error": "验证码校验失败，请重新获取验证码"},
                         "AUTH-04: missing verification_token error mismatch")
        verify_req = self.cloud.requests_for("/v1/auth/verification/verify")[-1]
        body = verify_req["body"] or {}
        self.assertEqual(body.get("verification_code"), "123456",
                         "AUTH-04: verification code must be digits-only")
        self.assertEqual(body.get("verification_id"), VID,
                         "AUTH-04: verification_id must be forwarded")
        self.assertTrue(body.get("client_id"),
                        "AUTH-04: verify body needs client_id")

        self.cloud.verify_status = 400
        self.cloud.verify_payload = {"error": "invalid_verification_code"}
        bad = self._call(server, "/api/auth/sms-login", body={
            "phone": "13800138000", "verification_code": "123456",
            "verification_id": VID,
        })
        self.assertEqual(bad.json,
                         {"status": "failed", "error": "短信验证码错误或已过期"},
                         "AUTH-04: verify error mapping mismatch")

    def test_AUTH_04_sms_login_success_persists_validated_session(self):
        self.cloud.accept_tokens = {ACCESS_SMS}
        server = self.start()
        before = len(self.cloud.snapshot())
        resp = self._call(server, "/api/auth/sms-login", body={
            "phone": "13800138000",
            "phone_prefix": "+86",
            "verification_code": "123456",
            "verification_id": VID,
            "is_user": True,
        })
        self.assertEqual(resp.status, 200, "AUTH-04: sms-login success HTTP 200")
        self.assertEqual(resp.json.get("status"), "success",
                         "AUTH-04: sms-login success status mismatch")
        user = resp.json.get("user") or {}
        self.assertTrue(user.get("is_logged_in"),
                        "AUTH-04: sms-login must return logged-in profile")
        self.assertEqual(user.get("name"), "Synthetic User",
                         "AUTH-04: sms-login profile name mismatch")
        for secret in (ACCESS_SMS, REFRESH_SMS, VT, "123456"):
            self.assertNotIn(secret, resp.text,
                             f"AUTH-04: sms-login response leaked {secret!r}")
        saved = server.read_config()
        self.assertEqual(saved.get("access_token"), ACCESS_SMS,
                         "AUTH-04: sms-login must persist access_token")
        self.assertEqual(saved.get("refresh_token"), REFRESH_SMS,
                         "AUTH-04: sms-login must persist refresh_token")
        self.assertEqual(saved.get("sub"), "u-sms-1",
                         "AUTH-04: sms-login must persist sub")
        self.assertGreater(float(saved.get("expires_at") or 0), time.time(),
                           "AUTH-04: sms-login expires_at must be future")
        config_text = server.config_path.read_text(encoding="utf-8")
        for secret in (VT, "123456", "cap-synth-1"):
            self.assertNotIn(secret, config_text,
                             f"AUTH-04: config must not persist {secret!r}")

        recent = [item["path"] for item in self.cloud.snapshot()[before:]]
        self.assertEqual(recent, [
            "/v1/auth/verification/verify",
            "/v1/shield/captcha/init",
            "/v1/auth/signin",
            "/v1/user/me",
        ], "AUTH-04: signin flow must verify -> captcha -> signin -> profile")
        verify, captcha, signin, me = self.cloud.snapshot()[before:]
        self.assertEqual(verify["headers"].get("x-device-id"),
                         captcha["headers"].get("x-device-id"),
                         "AUTH-04: device id must be stable across flow")
        self.assertEqual((captcha["body"] or {}).get("action"),
                         "POST:/v1/auth/signin",
                         "AUTH-04: signin captcha action mismatch")
        self.assertEqual(((captcha["body"] or {}).get("meta") or {}).get("phone_number"),
                         "+86 13800138000",
                         "AUTH-04: signin captcha meta phone mismatch")
        signin_body = signin["body"] or {}
        self.assertEqual(signin_body.get("username"), "+86 13800138000",
                         "AUTH-04: signin username mismatch")
        self.assertEqual(signin_body.get("verification_code"), "123456",
                         "AUTH-04: signin verification_code mismatch")
        self.assertEqual(signin_body.get("verification_token"), VT,
                         "AUTH-04: signin verification_token mismatch")
        self.assertEqual(signin["headers"].get("x-captcha-token"),
                         "cap-synth-1",
                         "AUTH-04: signin must send captcha token")
        self.assertEqual(me["authorization"], f"Bearer {ACCESS_SMS}",
                         "AUTH-04: profile validation must use new bearer token")

    def test_AUTH_04_sms_signup_flow_without_captcha(self):
        self.cloud.accept_tokens = {ACCESS_SIGNUP}
        server = self.start()
        before = len(self.cloud.snapshot())
        resp = self._call(server, "/api/auth/sms-login", body={
            "phone": "13800138000",
            "phone_prefix": "86",
            "verification_code": "654321",
            "verification_id": VID,
            "is_user": False,
        })
        self.assertEqual(resp.status, 200, "AUTH-04: signup flow HTTP 200")
        self.assertEqual(resp.json.get("status"), "success",
                         "AUTH-04: signup flow status mismatch")
        saved = server.read_config()
        self.assertEqual(saved.get("access_token"), ACCESS_SIGNUP,
                         "AUTH-04: signup must persist access_token")
        self.assertEqual(saved.get("refresh_token"), REFRESH_SIGNUP,
                         "AUTH-04: signup must persist refresh_token")
        self.assertEqual(saved.get("sub"), "u-signup-1",
                         "AUTH-04: signup must persist sub")
        recent = self.cloud.snapshot()[before:]
        self.assertEqual([item["path"] for item in recent], [
            "/v1/auth/verification/verify",
            "/v1/auth/signup",
            "/v1/user/me",
        ], "AUTH-04: signup must skip captcha init")
        signup = recent[1]
        body = signup["body"] or {}
        self.assertEqual(body.get("phone_number"), "+86 13800138000",
                         "AUTH-04: signup phone_number mismatch")
        self.assertEqual(body.get("verification_code"), "654321",
                         "AUTH-04: signup verification_code mismatch")
        self.assertEqual(body.get("verification_token"), VT,
                         "AUTH-04: signup verification_token mismatch")
        self.assertTrue(body.get("client_id"),
                        "AUTH-04: signup body needs client_id")
        self.assertTrue(body.get("client_secret"),
                        "AUTH-04: signup body needs client_secret")
        self.assertNotIn("x-captcha-token", signup["headers"],
                         "AUTH-04: signup must not send a captcha token")

    # ------------------------------------------------------------------
    # Web auth gate, malformed JSON, token login/logout
    # ------------------------------------------------------------------
    def test_AUTH_ROUTES_require_web_password(self):
        server = self.start(web_password_hash=pbkdf2_hash(PASSWORD))
        protected = [
            ("/api/auth/device-code", {}),
            ("/api/auth/poll-login", {"device_code": "dev-code-synth-1"}),
            ("/api/auth/send-sms", {"phone": "13800138000"}),
            ("/api/auth/sms-login", {
                "phone": "13800138000", "verification_code": "123456",
                "verification_id": VID,
            }),
            ("/api/auth/token-login", {"access_token": ACCESS_LOGIN}),
            ("/api/auth/logout", {}),
        ]
        for path, body in protected:
            resp = self._call(server, path, body=body)
            self.assertEqual(resp.status, 401,
                             f"AUTH-GATE: {path} must require Web password")
            self.assertTrue(resp.json.get("web_auth_required"),
                            f"AUTH-GATE: {path} must mark web_auth_required")
            self.assertEqual(resp.json.get("error"), "需要验证 Web 访问密码",
                             f"AUTH-GATE: {path} error message mismatch")
        self.assertEqual(self.cloud.snapshot(), [],
                         "AUTH-GATE: unauthorized auth calls must not reach cloud")
        login = server.request("POST", "/api/web-auth/login",
                               body={"password": PASSWORD})
        cookie = (login.header("Set-Cookie") or "").split(";", 1)[0]
        self.assertTrue(cookie, "AUTH-GATE: password login must issue cookie")
        allowed = server.request("POST", "/api/auth/device-code", body={},
                                 headers={"Cookie": cookie})
        self.assertEqual(allowed.status, 200,
                         "AUTH-GATE: authenticated auth route must succeed")
        self.assertEqual(allowed.json.get("device_code"),
                         "dev-code-synth-1",
                         "AUTH-GATE: authenticated device-code payload mismatch")

    def test_AUTH_ROUTES_malformed_json_returns_400_without_cloud(self):
        server = self.start()
        for path in (
            "/api/auth/poll-login",
            "/api/auth/send-sms",
            "/api/auth/sms-login",
            "/api/auth/token-login",
        ):
            resp = server.request("POST", path, body=b"{not-json",
                                  headers={"Content-Type": "application/json"})
            self.assertEqual(resp.status, 400,
                             f"AUTH-JSON: {path} malformed JSON must be 400")
            self.assertIn("请求格式无效", str((resp.json or {}).get("error", "")),
                          f"AUTH-JSON: {path} error must mention 请求格式无效")
        self.assertEqual(self.cloud.snapshot(), [],
                         "AUTH-JSON: malformed JSON must not call cloud")

    def test_TOKEN_login_and_logout_routes(self):
        self.cloud.accept_tokens = {ACCESS_LOGIN}
        server = self.start()
        login = self._call(server, "/api/auth/token-login", body={
            "access_token": ACCESS_LOGIN,
            "refresh_token": REFRESH_LOGIN,
        })
        self.assertEqual(login.status, 200, "AUTH-TOKEN: token-login HTTP 200")
        self.assertEqual(login.json.get("status"), "success",
                         "AUTH-TOKEN: token-login status mismatch")
        self.assertTrue((login.json.get("user") or {}).get("is_logged_in"),
                        "AUTH-TOKEN: token-login must validate profile")
        for secret in (ACCESS_LOGIN, REFRESH_LOGIN):
            self.assertNotIn(secret, login.text,
                             "AUTH-TOKEN: token-login must not echo tokens")
        saved = server.read_config()
        self.assertEqual(saved.get("access_token"), ACCESS_LOGIN,
                         "AUTH-TOKEN: token-login must persist access token")
        self.assertEqual(saved.get("refresh_token"), REFRESH_LOGIN,
                         "AUTH-TOKEN: token-login must persist refresh token")

        logout = self._call(server, "/api/auth/logout", body={})
        self.assertEqual(logout.status, 200, "AUTH-TOKEN: logout HTTP 200")
        self.assertEqual(logout.json, {"code": 0, "msg": "已退出登录"},
                         "AUTH-TOKEN: logout payload mismatch")
        cleared = server.read_config()
        for key in ("access_token", "refresh_token", "sub"):
            self.assertEqual(str(cleared.get(key) or ""), "",
                             f"AUTH-TOKEN: logout must clear {key}")
        self.assertEqual(cleared.get("expires_at"), 0,
                         "AUTH-TOKEN: logout must clear expires_at")


if __name__ == "__main__":
    unittest.main()
