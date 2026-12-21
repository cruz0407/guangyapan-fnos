"""Real transfer-queue endpoint contract checks (behavior group TR-*).

`GET /api/transfers` on the legacy app returns a JSON object mapping in-memory
download taskId -> task snapshot.  It is protected by web auth when a web
password is enabled.  These tests prove the endpoint is empty when no transfer
exists, is non-empty when a real synthetic transfer is queued, requires auth,
and is not an always-empty stub.
"""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, S105

import json
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from harness import (  # noqa: E402
    MockNetworkGuard,
    StartupError,
    TargetServer,
    base_config,
    cookie_from_response,
    make_temp_dir,
    pbkdf2_hash,
)

PASSWORD = "parity-transfer-pass"


class TransferParityTest(unittest.TestCase):
    def setUp(self):
        self.tmp = make_temp_dir(self)
        self.guard = MockNetworkGuard().start()
        self.addCleanup(self.guard.stop)

    def start(self, **kwargs):
        server = TargetServer(self.tmp, guard=self.guard, **kwargs)
        try:
            server.start()
        except StartupError:
            server.cleanup()
            raise
        self.addCleanup(server.cleanup)
        return server

    def _login(self, server, password=PASSWORD):
        login = server.request("POST", "/api/web-auth/login",
                               body={"password": password})
        self.assertEqual(login.status, 200, "TR: login must succeed")
        token = str(login.json.get("session_token") or "")
        cookie = cookie_from_response(login)
        self.assertNotEqual(cookie, "", "TR: login must set a session cookie")
        self.assertNotEqual(token, "", "TR: login must return session_token")
        return cookie, token

    def test_TR_01_empty_queue_and_auth_contract(self):
        """TR-01: /api/transfers is empty when idle, requires auth, and rejects unauth writes."""
        target_dir = os.path.join(self.tmp, "downloads").replace("\\", "/")
        cfg = base_config(self.tmp, web_password_hash=pbkdf2_hash(PASSWORD))
        cfg["download_dir"] = target_dir
        server = self.start(config=cfg)

        denied = server.request("GET", "/api/transfers")
        self.assertEqual(denied.status, 401,
                         "TR-01: /api/transfers must require auth when password enabled")
        self.assertTrue(denied.json.get("web_auth_required"),
                        "TR-01: 401 body must carry web_auth_required")
        for headers in ({"Cookie": "gyp_web_session=invalid"},
                        {"X-Web-Session": "invalid"}):
            bad = server.request("GET", "/api/transfers", headers=headers)
            self.assertEqual(bad.status, 401,
                             "TR-01: invalid credentials must return 401 on transfers")

        denied_write = server.request(
            "POST", "/api/download-task",
            body={"fileId": "f-denied", "fileName": "denied.mp4",
                  "targetDir": target_dir, "fileSize": 5},
        )
        self.assertEqual(denied_write.status, 401,
                         "TR-01: unauthenticated download-task creation must return 401")
        self.assertTrue(denied_write.json.get("web_auth_required"),
                        "TR-01: denied write must carry web_auth_required")

        cookie, token = self._login(server)
        empty = server.request("GET", "/api/transfers", headers={"Cookie": cookie})
        self.assertEqual(empty.status, 200,
                         "TR-01: authenticated /api/transfers must return 200")
        self.assertIsInstance(empty.json, dict,
                              "TR-01: /api/transfers must return a JSON object")
        self.assertEqual(empty.json, {},
                         "TR-01: idle queue must be an empty object (and denied write created nothing)")
        by_header = server.request("GET", "/api/transfers",
                                   headers={"X-Web-Session": token})
        self.assertEqual(by_header.status, 200,
                         "TR-01: X-Web-Session header must authenticate /api/transfers")
        self.assertEqual(by_header.json, {},
                         "TR-01: queue must remain empty via header auth")
        self.assertEqual(self.guard.snapshot(), [],
                         "TR-01: read-only transfer checks must not call external network")

    def test_TR_02_nonempty_queue_exposed_and_not_always_empty(self):
        """TR-02: /api/transfers exposes a real queued transfer with task fields (non-empty)."""
        target_dir = os.path.join(self.tmp, "downloads").replace("\\", "/")
        cfg = base_config(self.tmp, web_password_hash=pbkdf2_hash(PASSWORD))
        cfg["download_dir"] = target_dir
        server = self.start(config=cfg)
        cookie, _token = self._login(server)

        created = server.request(
            "POST", "/api/download-task",
            body={"fileId": "f-parity-transfer", "fileName": "parity-transfer.mp4",
                  "targetDir": target_dir, "fileSize": 42},
            headers={"Cookie": cookie},
        )
        self.assertEqual(created.status, 200,
                         "TR-02: authenticated download-task creation must return 200")
        task_id = str(created.json.get("taskId") or "")
        self.assertNotEqual(task_id, "", "TR-02: download-task must return taskId")

        transfers = server.request("GET", "/api/transfers", headers={"Cookie": cookie})
        self.assertEqual(transfers.status, 200,
                         "TR-02: /api/transfers must return 200 after queueing")
        self.assertIsInstance(transfers.json, dict,
                              "TR-02: /api/transfers must return a task map object")
        self.assertTrue(transfers.json,
                        "TR-02: /api/transfers must expose the queued transfer")
        self.assertIn(task_id, transfers.json,
                      "TR-02: queued taskId must be a key in /api/transfers")
        entry = transfers.json[task_id]
        self.assertEqual(entry.get("taskId"), task_id,
                         "TR-02: snapshot taskId must match the map key")
        self.assertEqual(entry.get("fileId"), "f-parity-transfer",
                         "TR-02: snapshot must expose the requested fileId")
        self.assertEqual(entry.get("fileName"), "parity-transfer.mp4",
                         "TR-02: snapshot must expose the sanitized fileName")
        self.assertEqual(entry.get("targetDir"), target_dir,
                         "TR-02: snapshot must expose the target directory")
        self.assertEqual(entry.get("fileSize"), 42,
                         "TR-02: snapshot must expose the declared fileSize")
        self.assertIn(str(entry.get("status")),
                      {"pending", "getting_url", "downloading", "failed",
                       "cancelled", "completed"},
                      "TR-02: snapshot status must be a known transfer state")
        self.assertTrue(str(entry.get("path", "")).endswith("parity-transfer.mp4"),
                        "TR-02: snapshot must expose the target file path")

        again = server.request("GET", "/api/transfers", headers={"Cookie": cookie})
        self.assertEqual(again.status, 200, "TR-02: repeated query must return 200")
        self.assertEqual(len(again.json or {}), 1,
                         "TR-02: repeated query must not duplicate the transfer")
        self.assertIn(task_id, again.json or {},
                      "TR-02: repeated query must keep the same taskId")
        denied = server.request("GET", "/api/transfers")
        self.assertEqual(denied.status, 401,
                         "TR-02: transfer listing must stay protected when non-empty")
        for req in self.guard.snapshot():
            self.assertIn("api.guangyapan.com", req.get("host", ""),
                          f"TR-02: unexpected outbound host blocked by mock guard: {req}")
        self.assertTrue(json.dumps(transfers.json, ensure_ascii=False))


if __name__ == "__main__":
    unittest.main()
