"""Loopback TLS fake cloud for the AUTH-01..04 parity suite.

Extends the frozen read-only ``tests.parity.mock_cloud.FakeCloud`` (and its
remaining-parity subclass) with the account.guangyapan.com auth endpoints:
device authorization, device token polling, shield captcha, SMS verification,
SMS signin/signup and profile validation. It also records request headers
(captcha/device headers) and supports deterministic delay/drop modes for
timeout and transport-error assertions. No real cloud, credential or NAS
endpoint is ever contacted.
"""

# ruff: noqa

import contextlib
import json
import ssl
import time

from tests.remaining_parity.fake_cloud_remaining import RemainingFakeCloud


class AuthFakeCloud(RemainingFakeCloud):
    def __init__(self):
        super().__init__()
        # Empty by default: profile validation rejects tokens until a test
        # explicitly accepts the synthetic token it expects to succeed.
        self.accept_tokens = set()
        self.profile = {
            "sub": "u-synth-1",
            "name": "Synthetic User",
            "nickname": "Synth",
            "phone": "138****0000",
        }
        self.device_status = 200
        self.device_payload: object = {
            "device_code": "dev-code-synth-1",
            "user_code": "ABCD-1234",
            "verification_uri": "https://account.guangyapan.com/device",
            "verification_uri_complete": "https://account.guangyapan.com/device?user_code=ABCD-1234",
            "expires_in": 600,
            "interval": 2,
        }
        self.poll_status = 200
        self.poll_payload: object = {
            "access_token": "access-poll-synth-1",
            "refresh_token": "refresh-poll-synth-1",
            "sub": "u-poll-1",
            "expires_in": 3600,
        }
        self.captcha_status = 200
        self.captcha_payload: object = {"captcha_token": "cap-synth-1"}
        self.verification_status = 200
        self.verification_payload: object = {
            "verification_id": "vid-synth-1",
            "is_user": True,
        }
        self.verify_status = 200
        self.verify_payload: object = {"verification_token": "vt-synth-1"}
        self.signin_status = 200
        self.signin_payload: object = {
            "access_token": "access-sms-synth-1",
            "refresh_token": "refresh-sms-synth-1",
            "sub": "u-sms-1",
            "expires_in": 3600,
        }
        self.signup_status = 200
        self.signup_payload: object = {
            "access_token": "access-signup-synth-1",
            "refresh_token": "refresh-signup-synth-1",
            "sub": "u-signup-1",
            "expires_in": 3600,
        }
        self.delay_paths = {}
        self.drop_paths = set()
        self.requests = []

    # ------------------------------------------------------------------
    # TLS router
    # ------------------------------------------------------------------
    def _bearer(self, headers):
        auth = str(headers.get("authorization") or "")
        return auth[7:].strip() if auth.lower().startswith("bearer ") else ""

    def _respond_auth(self, method, path, headers, body):
        data = body if isinstance(body, dict) else {}
        if path.endswith("/v1/auth/device/code"):
            return self.device_status, self.device_payload
        if path.endswith("/v1/auth/token"):
            if data.get("grant_type") == "urn:ietf:params:oauth:grant-type:device_code":
                return self.poll_status, self.poll_payload
            return 400, {"error": "unsupported_grant_type"}
        if path.endswith("/v1/shield/captcha/init"):
            return self.captcha_status, self.captcha_payload
        if path.endswith("/v1/auth/verification/verify"):
            return self.verify_status, self.verify_payload
        if path.endswith("/v1/auth/verification"):
            return self.verification_status, self.verification_payload
        if path.endswith("/v1/auth/signin"):
            return self.signin_status, self.signin_payload
        if path.endswith("/v1/auth/signup"):
            return self.signup_status, self.signup_payload
        if path.endswith("/v1/user/me"):
            token = self._bearer(headers)
            if not token or token not in self.accept_tokens:
                return 401, {"error": "invalid_token"}
            return 200, dict(self.profile)
        return None

    def _serve_tls(self, tls, connect_target):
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
            try:
                length = int(headers.get("content-length", "0") or 0)
            except ValueError:
                length = 0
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
            entry = {
                "connect": connect_target,
                "method": method,
                "path": path,
                "body": parsed,
                "headers": dict(headers),
                "authorization": headers.get("authorization", ""),
                "status": 0,
            }
            if any(path.endswith(suffix) for suffix in self.drop_paths):
                with self._lock:
                    self.requests.append(entry)
                return
            auth_reply = self._respond_auth(method, path, headers, parsed)
            if auth_reply is not None:
                status, payload = auth_reply
            else:
                status, payload = 200, self._respond(method, path, parsed)
            entry["status"] = status
            for suffix, delay in self.delay_paths.items():
                if path.endswith(suffix):
                    time.sleep(float(delay))
                    break
            with self._lock:
                self.requests.append(entry)
            if isinstance(payload, bytes):
                data = payload
            else:
                data = json.dumps(payload, ensure_ascii=False).encode("utf-8")
            response = (
                f"HTTP/1.1 {status} Synthetic\r\n".encode("ascii")
                + b"Content-Type: application/json; charset=utf-8\r\n"
                + f"Content-Length: {len(data)}\r\n".encode("ascii")
                + b"Connection: keep-alive\r\n\r\n"
                + data
            )
            with contextlib.suppress(Exception):
                tls.sendall(response)

    # ------------------------------------------------------------------
    # inspection helpers
    # ------------------------------------------------------------------
    def snapshot(self):
        with self._lock:
            return list(self.requests)

    def requests_for(self, suffix):
        return [item for item in self.snapshot() if item["path"].endswith(suffix)]

    def auth_paths(self):
        prefix = "/v1/auth/"
        return [
            item["path"]
            for item in self.snapshot()
            if item["path"].startswith(prefix) or "shield/captcha" in item["path"]
        ]

    def stop(self):
        with contextlib.suppress(Exception):
            super().stop()