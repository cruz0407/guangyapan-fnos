"""Advanced authentication black-box checks (behavior group AU-*).

Covers login rate limiting, password-change rules/rotation, unauthorized
settings writes, and cross-version session validity/invalidation.

Cross-version test AU-04 requires a second executable via:

    PARITY_OTHER_EXE=/path/to/guangyapan-rs PARITY_OTHER_ARGS=

Without it AU-04 is skipped (reported as unverified, never counted as pass).
"""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, S105

import json
import os
import shlex
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from harness import (  # noqa: E402
    REPO_ROOT,
    MockNetworkGuard,
    StartupError,
    TargetServer,
    base_config,
    cookie_from_response,
    make_temp_dir,
    pbkdf2_hash,
)

LEGACY_PASSWORD = "parity-old-pass-123"
NEW_PASSWORD = "parity-new-pass-123"


class AuthAdvancedParityTest(unittest.TestCase):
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

    def _other_target(self):
        exe = os.environ.get("PARITY_OTHER_EXE")
        if not exe:
            return None
        raw = os.environ.get("PARITY_OTHER_ARGS", "")
        args = shlex.split(raw) if raw.strip() else []
        cwd = os.environ.get("PARITY_OTHER_CWD") or os.path.join(self.tmp, "other-cwd")
        os.makedirs(cwd, exist_ok=True)
        return exe, args, cwd

    def test_AU_01_login_rate_limit_429_and_clear_on_success(self):
        """AU-01: 5 failed logins trigger 429; a success clears failures; cooldown blocks correct password."""
        cfg = base_config(self.tmp, web_password_hash=pbkdf2_hash(LEGACY_PASSWORD))
        server = self.start(config=cfg)
        original_hash = cfg["web_password_hash"]
        for attempt in range(1, 5):
            resp = server.request("POST", "/api/web-auth/login",
                                  body={"password": f"wrong-{attempt}"})
            self.assertEqual(resp.status, 401,
                             f"AU-01: failure #{attempt} must be 401")
        success = server.request("POST", "/api/web-auth/login",
                                 body={"password": LEGACY_PASSWORD})
        self.assertEqual(success.status, 200,
                         "AU-01: correct password after 4 failures must succeed")
        self.assertTrue(success.json.get("success"), "AU-01: success must be true")
        cookie = cookie_from_response(success)
        self.assertNotEqual(cookie, "", "AU-01: successful login must set a cookie")

        for attempt in range(1, 6):
            resp = server.request("POST", "/api/web-auth/login",
                                  body={"password": f"after-clear-{attempt}"})
            self.assertEqual(resp.status, 401,
                             f"AU-01: post-clear failure #{attempt} must be 401 (failures cleared)")
        limited = server.request("POST", "/api/web-auth/login",
                                 body={"password": LEGACY_PASSWORD})
        self.assertEqual(limited.status, 429,
                         "AU-01: 6th failed login within 60s must return 429")
        self.assertFalse(limited.json.get("success"), "AU-01: 429 success must be false")
        self.assertEqual(limited.json.get("code"), 429,
                         "AU-01: 429 body code must be 429")
        self.assertIn("密码尝试次数过多", str(limited.json.get("error", "")),
                      "AU-01: 429 error must report the cooldown message")
        self.assertIsNone(limited.header("Set-Cookie"),
                          "AU-01: 429 must not issue a session cookie")
        saved = server.read_config()
        self.assertEqual(saved.get("web_password_hash"), original_hash,
                         "AU-01: failed logins must not change the password hash")
        self.assertEqual(self.guard.snapshot(), [],
                         "AU-01: auth attempts must not call external network")

    def test_AU_02_password_change_rules_rotation_and_restart(self):
        """AU-02: password change enforces rules, rotates hash/secret, invalidates old sessions."""
        cfg = base_config(self.tmp, web_password_hash=pbkdf2_hash(LEGACY_PASSWORD))
        cfg["download_dir"] = os.path.join(self.tmp, "downloads").replace("\\", "/")
        old_hash = cfg["web_password_hash"]
        server = self.start(config=cfg)
        login = server.request("POST", "/api/web-auth/login",
                               body={"password": LEGACY_PASSWORD})
        self.assertEqual(login.status, 200, "AU-02: initial login must succeed")
        old_cookie = cookie_from_response(login)
        old_secret = str(server.read_config().get("web_session_secret") or "")
        self.assertGreaterEqual(len(old_secret), 32,
                                "AU-02: initial session secret must be >=32")

        wrong_current = server.request(
            "POST", "/api/web-auth/password",
            body={"current_password": "wrong-current", "new_password": NEW_PASSWORD},
            headers={"Cookie": old_cookie},
        )
        self.assertEqual(wrong_current.status, 403,
                         "AU-02: wrong current_password must return 403")
        self.assertFalse(wrong_current.json.get("success"),
                         "AU-02: wrong current_password success=false")

        missing_current = server.request(
            "POST", "/api/web-auth/password",
            body={"new_password": NEW_PASSWORD},
            headers={"Cookie": old_cookie},
        )
        self.assertEqual(missing_current.status, 400,
                         "AU-02: missing current_password must return 400")

        short_new = server.request(
            "POST", "/api/web-auth/password",
            body={"current_password": LEGACY_PASSWORD, "new_password": "abc"},
            headers={"Cookie": old_cookie},
        )
        self.assertEqual(short_new.status, 400,
                         "AU-02: new password shorter than 4 chars must return 400")
        self.assertEqual(server.read_config().get("web_password_hash"), old_hash,
                         "AU-02: rejected password changes must not modify config")

        changed = server.request(
            "POST", "/api/web-auth/password",
            body={"current_password": LEGACY_PASSWORD, "new_password": NEW_PASSWORD},
            headers={"Cookie": old_cookie},
        )
        self.assertEqual(changed.status, 200, "AU-02: valid password change must return 200")
        self.assertTrue(changed.json.get("success"), "AU-02: change success=true")
        self.assertTrue(changed.json.get("enabled"), "AU-02: change enabled=true")
        new_cookie = cookie_from_response(changed)
        self.assertNotEqual(new_cookie, "", "AU-02: change must issue a fresh cookie")
        self.assertNotEqual(new_cookie, old_cookie,
                            "AU-02: fresh cookie must differ from old cookie")
        saved = server.read_config()
        new_hash = saved.get("web_password_hash")
        new_secret = str(saved.get("web_session_secret") or "")
        self.assertTrue(str(new_hash).startswith("pbkdf2_sha256$"),
                        "AU-02: new password hash must be PBKDF2")
        self.assertNotEqual(new_hash, old_hash, "AU-02: password hash must rotate")
        self.assertGreaterEqual(len(new_secret), 32,
                                "AU-02: session secret must stay >=32")
        self.assertNotEqual(new_secret, old_secret, "AU-02: session secret must rotate")
        self.assertNotIn(NEW_PASSWORD, server.config_path.read_text(encoding="utf-8"),
                         "AU-02: plaintext new password must never be persisted")

        old_session = server.request("GET", "/api/settings",
                                     headers={"Cookie": old_cookie})
        self.assertEqual(old_session.status, 401,
                         "AU-02: old session cookie must be invalid after password change")
        new_session = server.request("GET", "/api/settings",
                                     headers={"Cookie": new_cookie})
        self.assertEqual(new_session.status, 200,
                         "AU-02: new session cookie must grant access")
        old_login = server.request("POST", "/api/web-auth/login",
                                   body={"password": LEGACY_PASSWORD})
        self.assertEqual(old_login.status, 401,
                         "AU-02: old password must be rejected after change")
        new_login = server.request("POST", "/api/web-auth/login",
                                   body={"password": NEW_PASSWORD})
        self.assertEqual(new_login.status, 200,
                         "AU-02: new password must work after change")

        server.signal_terminate()
        server.wait_exit(timeout=8)
        restarted = self.start(prepare_config=False)
        after = restarted.read_config()
        self.assertEqual(after.get("web_password_hash"), new_hash,
                         "AU-02: new hash must survive restart")
        self.assertEqual(after.get("web_session_secret"), new_secret,
                         "AU-02: new secret must survive restart")
        persisted = restarted.request("GET", "/api/settings",
                                      headers={"Cookie": new_cookie})
        self.assertEqual(persisted.status, 200,
                         "AU-02: session issued before restart must remain valid after restart")
        stale = restarted.request("GET", "/api/settings",
                                  headers={"Cookie": old_cookie})
        self.assertEqual(stale.status, 401,
                         "AU-02: old session must remain invalid after restart")
        login_after = restarted.request("POST", "/api/web-auth/login",
                                        body={"password": NEW_PASSWORD})
        self.assertEqual(login_after.status, 200,
                         "AU-02: new password must work after restart")
        old_after = restarted.request("POST", "/api/web-auth/login",
                                      body={"password": LEGACY_PASSWORD})
        self.assertEqual(old_after.status, 401,
                         "AU-02: old password must stay rejected after restart")

    def test_AU_03_unauthorized_settings_write_has_no_side_effects(self):
        """AU-03: unauthorized settings writes return 401 and do not mutate config/fs."""
        original_dir = os.path.join(self.tmp, "original-downloads").replace("\\", "/")
        os.makedirs(original_dir, exist_ok=True)
        forbidden_dir = os.path.join(self.tmp, "forbidden-downloads").replace("\\", "/")
        cfg = base_config(self.tmp, web_password_hash=pbkdf2_hash(LEGACY_PASSWORD))
        cfg["download_dir"] = original_dir
        server = self.start(config=cfg)
        body = {"download_dir": forbidden_dir, "max_concurrent_downloads": 9,
                "file_page_size": 77}
        for headers in (None, {"Cookie": "gyp_web_session=invalid"},
                        {"X-Web-Session": "invalid"}):
            resp = server.request("POST", "/api/settings", body=body, headers=headers)
            self.assertEqual(resp.status, 401,
                             "AU-03: unauthenticated settings write must return 401")
            self.assertTrue(resp.json.get("web_auth_required"),
                            "AU-03: 401 must include web_auth_required")
        self.assertFalse(os.path.exists(forbidden_dir),
                         "AU-03: unauthorized write must not create target directory")
        saved = server.read_config()
        self.assertEqual(saved.get("download_dir"), original_dir,
                         "AU-03: unauthorized write must not change download_dir")
        self.assertNotEqual(saved.get("max_concurrent_downloads"), 9,
                             "AU-03: unauthorized write must not change concurrency")
        self.assertNotEqual(saved.get("file_page_size"), 77,
                             "AU-03: unauthorized write must not change page size")

        login = server.request("POST", "/api/web-auth/login",
                               body={"password": LEGACY_PASSWORD})
        self.assertEqual(login.status, 200, "AU-03: login must succeed")
        cookie = cookie_from_response(login)
        allowed = server.request("POST", "/api/settings", body=body,
                                 headers={"Cookie": cookie})
        self.assertEqual(allowed.status, 200,
                         "AU-03: authenticated settings write must succeed")
        after = server.read_config()
        self.assertEqual(after.get("download_dir"), forbidden_dir,
                         "AU-03: authenticated write must persist download_dir")
        self.assertEqual(after.get("max_concurrent_downloads"), 9,
                         "AU-03: authenticated write must persist concurrency")
        self.assertTrue(os.path.isdir(forbidden_dir),
                        "AU-03: authenticated write must create download_dir")

    @unittest.skipUnless(os.environ.get("PARITY_OTHER_EXE"),
                         "set PARITY_OTHER_EXE to run cross-version session checks")
    def test_AU_04_cross_version_session_valid_and_invalidated(self):
        """AU-04: sessions work across legacy/other versions and die on logout/password change."""
        other = self._other_target()
        assert other is not None
        other_exe, other_args, other_cwd = other
        cfg = base_config(
            self.tmp,
            web_password_hash=pbkdf2_hash(LEGACY_PASSWORD),
            web_session_secret="c" * 64,
        )
        cfg["download_dir"] = os.path.join(self.tmp, "downloads").replace("\\", "/")

        legacy = self.start(target_exe=sys.executable, target_args=["main.py"],
                            target_cwd=str(REPO_ROOT), config=cfg)
        login = legacy.request("POST", "/api/web-auth/login",
                               body={"password": LEGACY_PASSWORD})
        self.assertEqual(login.status, 200, "AU-04: legacy login must succeed")
        cookie_legacy = cookie_from_response(login)
        legacy.signal_terminate()
        legacy.wait_exit(timeout=8)

        cross = self.start(prepare_config=False, target_exe=other_exe,
                           target_args=other_args, target_cwd=other_cwd)
        status = cross.request("GET", "/api/web-auth/status",
                               headers={"Cookie": cookie_legacy})
        self.assertEqual(status.status, 200, "AU-04: status must answer 200")
        self.assertTrue(status.json.get("enabled"), "AU-04: password must stay enabled")
        self.assertTrue(status.json.get("authenticated"),
                        "AU-04: legacy-issued session must authenticate on cross target")
        views = cross.request("GET", "/api/settings", headers={"Cookie": cookie_legacy})
        self.assertEqual(views.status, 200,
                         "AU-04: legacy-issued session must be valid on cross target")
        logout = cross.request("POST", "/api/web-auth/logout",
                               headers={"Cookie": cookie_legacy})
        self.assertEqual(logout.status, 200, "AU-04: logout on cross target must return 200")
        revoked = cross.request("GET", "/api/settings", headers={"Cookie": cookie_legacy})
        self.assertEqual(revoked.status, 401,
                         "AU-04: logged-out legacy session must be rejected on cross target")
        relogin = cross.request("POST", "/api/web-auth/login",
                                body={"password": LEGACY_PASSWORD})
        self.assertEqual(relogin.status, 200, "AU-04: cross-target login must succeed")
        cookie_other = cookie_from_response(relogin)
        self.assertNotEqual(cookie_other, "", "AU-04: cross-target login must set a cookie")
        cross.signal_terminate()
        cross.wait_exit(timeout=8)

        legacy2 = self.start(prepare_config=False)
        reverse = legacy2.request("GET", "/api/settings", headers={"Cookie": cookie_other})
        self.assertEqual(reverse.status, 200,
                         "AU-04: cross-target-issued session must be valid on legacy")
        changed = legacy2.request(
            "POST", "/api/web-auth/password",
            body={"current_password": LEGACY_PASSWORD, "new_password": NEW_PASSWORD},
            headers={"Cookie": cookie_other},
        )
        self.assertEqual(changed.status, 200,
                         "AU-04: password change using cross-target session must succeed")
        cookie_new_legacy = cookie_from_response(changed)
        invalidated = legacy2.request("GET", "/api/settings",
                                      headers={"Cookie": cookie_other})
        self.assertEqual(invalidated.status, 401,
                         "AU-04: password change must invalidate cross-target session")
        old_login = legacy2.request("POST", "/api/web-auth/login",
                                    body={"password": LEGACY_PASSWORD})
        self.assertEqual(old_login.status, 401,
                         "AU-04: old password must fail after cross-version change")
        new_login = legacy2.request("POST", "/api/web-auth/login",
                                    body={"password": NEW_PASSWORD})
        self.assertEqual(new_login.status, 200,
                         "AU-04: new password must work on legacy after change")
        legacy2.signal_terminate()
        legacy2.wait_exit(timeout=8)

        cross2 = self.start(prepare_config=False, target_exe=other_exe,
                            target_args=other_args, target_cwd=other_cwd)
        stale_cross = cross2.request("GET", "/api/settings",
                                     headers={"Cookie": cookie_other})
        self.assertEqual(stale_cross.status, 401,
                         "AU-04: session invalidated by password change must fail on cross target")
        fresh_cross = cross2.request("GET", "/api/settings",
                                     headers={"Cookie": cookie_new_legacy})
        self.assertEqual(fresh_cross.status, 200,
                         "AU-04: legacy-issued post-change session must work on cross target")
        cross_login = cross2.request("POST", "/api/web-auth/login",
                                     body={"password": NEW_PASSWORD})
        self.assertEqual(cross_login.status, 200,
                         "AU-04: new password must work on cross target")
        saved = json.loads(cross2.config_path.read_text(encoding="utf-8"))
        self.assertTrue(str(saved.get("web_password_hash", "")).startswith("pbkdf2_sha256$"),
                        "AU-04: cross-version password hash must stay PBKDF2 format")


if __name__ == "__main__":
    unittest.main()
