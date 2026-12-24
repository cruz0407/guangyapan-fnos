"""Startup/config/auth black-box contract checks (behavior group SC-*).

Run from repository root:

    python -m unittest discover -s tests/parity -p "test_*.py" -v

Swap executable under test:

    PARITY_TARGET_EXE=/path/to/guangyapan-rs PARITY_TARGET_ARGS= \
        python -m unittest discover -s tests/parity -p "test_*.py" -v
"""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, S105

import json
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from harness import (  # noqa: E402
    IS_POSIX,
    MockNetworkGuard,
    OccupiedPort,
    StartupError,
    TargetServer,
    base_config,
    cookie_from_response,
    make_temp_dir,
    pair_integration_client,
    pbkdf2_hash,
    port_is_free,
)

APP_VERSION = "1.2.19"
DEFAULT_PORT = 8998


class StartupConfigParityTest(unittest.TestCase):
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

    def test_SC_01_explicit_port_and_config_path_contract(self):
        """SC-01: PORT selects listen port; CONFIG_PATH is created and honoured."""
        server = self.start()
        resp = server.request("GET", "/api/web-auth/status")
        self.assertEqual(resp.status, 200, "SC-01: status endpoint must answer 200")
        self.assertEqual(resp.json, {"enabled": False, "authenticated": True},
                         "SC-01: default web auth status must be open")
        self.assertTrue(
            server.config_path.is_file(),
            "SC-01: explicit CONFIG_PATH file must be created",
        )
        settings = server.request("GET", "/api/settings")
        self.assertEqual(settings.status, 200, "SC-01: /api/settings must answer 200")
        expected_path = server.config_path.as_posix()
        self.assertEqual(
            settings.json.get("config_path"),
            expected_path,
            "SC-01: /api/settings must report the resolved CONFIG_PATH",
        )
        self.assertEqual(settings.json.get("version"), APP_VERSION,
                         "SC-01: version must stay 1.2.19")
        self.assertEqual(self.guard.snapshot(), [],
                         "SC-01: startup must not call external network")

    def test_SC_02_config_defaults_and_atomic_write(self):
        """SC-02: first start writes defaults, secret and backup without temp leftovers."""
        server = self.start()
        self.assertTrue(server.config_path.is_file(), "SC-02: config must exist")
        cfg = server.read_config()
        for key in ("access_token", "download_dir", "port", "web_session_secret",
                    "strm_config"):
            self.assertIn(key, cfg, f"SC-02: default config key missing: {key}")
        self.assertEqual(cfg.get("port"), DEFAULT_PORT,
                         "SC-02: persisted default port must be 8998")
        self.assertGreaterEqual(len(str(cfg.get("web_session_secret") or "")), 32,
                                "SC-02: web_session_secret must be generated >=32 chars")
        self.assertTrue((server.config_path.parent / "config.json.bak").is_file(),
                        "SC-02: config.json.bak must be written")
        leftovers = list(server.config_path.parent.glob("config.json.tmp.*"))
        self.assertEqual(leftovers, [], "SC-02: no atomic-write temp file may remain")

    @unittest.skipUnless(IS_POSIX, "POSIX permission bits are not observable on Windows")
    def test_SC_02P_config_and_backup_permissions_0600(self):
        """SC-02P: config.json and config.json.bak are mode 0600."""
        server = self.start()
        for path in (server.config_path, server.config_path.parent / "config.json.bak"):
            mode = os.stat(path).st_mode & 0o777
            self.assertEqual(mode, 0o600,
                             f"SC-02P: {path.name} must be mode 0600, got {oct(mode)}")

    def test_SC_03_default_config_path_uses_trim_pkgvar(self):
        """SC-03: with CONFIG_PATH unset, fnOS TRIM_PKGVAR directory is used."""
        server = TargetServer(self.tmp, guard=self.guard, set_config_path=False)
        server.start()
        self.addCleanup(server.cleanup)
        expected = server.appdata_dir / "config.json"
        self.assertTrue(expected.is_file(),
                        "SC-03: TRIM_PKGVAR/config.json must be created when CONFIG_PATH is unset")
        settings = server.request("GET", "/api/settings")
        self.assertEqual(settings.status, 200, "SC-03: settings must answer 200")
        self.assertEqual(settings.json.get("config_path"), expected.as_posix(),
                         "SC-03: resolved config path must be under TRIM_PKGVAR")

    def test_SC_04_start_serves_and_terminates_releasing_port(self):
        """SC-04: server serves UI after start, exits on stop and releases the port."""
        server = self.start()
        root = server.request("GET", "/")
        self.assertEqual(root.status, 200, "SC-04: GET / must serve the Web UI")
        self.assertIn("<!doctype html>", root.text.lower(),
                      "SC-04: GET / must return the HTML app shell")
        rc = server.signal_terminate()
        code = server.wait_exit(timeout=8)
        self.assertIsNotNone(code, f"SC-04: process must exit after termination request (rc={rc})")
        if IS_POSIX:
            self.assertEqual(code, 0, "SC-04: SIGTERM must exit with code 0")
        self.assertTrue(server.wait_port_closed(), "SC-04: port must be released after exit")
        # Same config path and port must be reusable immediately after exit.
        again = self.start(port=server.port, prepare_config=False)
        resp = again.request("GET", "/api/web-auth/status")
        self.assertEqual(resp.status, 200, "SC-04: restart on the same port must succeed")

    @unittest.skipUnless(IS_POSIX, "POSIX SIGTERM semantics are not verifiable on Windows")
    def test_SC_04P_sigterm_graceful_exit_code_zero(self):
        """SC-04P: SIGTERM exits gracefully with code 0 and releases the port."""
        server = self.start()
        server.signal_terminate()
        code = server.wait_exit(timeout=8)
        self.assertEqual(code, 0, "SC-04P: SIGTERM must exit with code 0")
        self.assertIn("Web", server.output(), "SC-04P: startup banner must be logged")

    def test_SC_05_web_auth_disabled_by_default(self):
        """SC-05: fresh config has no web password; management API is open."""
        server = self.start()
        status = server.request("GET", "/api/web-auth/status")
        self.assertEqual(status.status, 200, "SC-05: status must be 200")
        self.assertEqual(status.json, {"enabled": False, "authenticated": True},
                         "SC-05: web auth must be disabled by default")
        settings = server.request("GET", "/api/settings")
        self.assertEqual(settings.status, 200,
                         "SC-05: management API must be open without password")
        login = server.request("POST", "/api/web-auth/login", body={"password": ""})
        self.assertEqual(login.status, 200, "SC-05: login with no password enabled must be 200")
        self.assertTrue(login.json.get("success"), "SC-05: login success must be true")
        self.assertFalse(login.json.get("enabled"), "SC-05: login must report disabled auth")

    def test_SC_06_web_auth_password_login_cookie_and_logout(self):
        """SC-06: enabled password gates APIs; login cookie grants access; logout revokes it."""
        cfg = base_config(self.tmp, web_password_hash=pbkdf2_hash("parity-pass-123"))
        server = self.start(config=cfg)
        status = server.request("GET", "/api/web-auth/status")
        self.assertEqual(status.status, 200, "SC-06: status must be 200")
        self.assertTrue(status.json.get("enabled"), "SC-06: password must be reported enabled")
        self.assertFalse(status.json.get("authenticated"),
                         "SC-06: unauthenticated caller must be reported false")

        denied = server.request("GET", "/api/settings")
        self.assertEqual(denied.status, 401, "SC-06: /api/settings must require auth (401)")
        self.assertTrue(denied.json.get("web_auth_required"),
                        "SC-06: 401 body must carry web_auth_required")

        wrong = server.request("POST", "/api/web-auth/login",
                               body={"password": "wrong-password"})
        self.assertEqual(wrong.status, 401, "SC-06: wrong password must return 401")
        self.assertFalse(wrong.json.get("success"), "SC-06: wrong password success=false")
        self.assertNotIn("gyp_web_session=", wrong.header("Set-Cookie") or "",
                         "SC-06: failed login must not set a session cookie")

        good = server.request("POST", "/api/web-auth/login",
                              body={"password": "parity-pass-123"})
        self.assertEqual(good.status, 200, "SC-06: correct password must return 200")
        self.assertTrue(good.json.get("success"), "SC-06: correct password success=true")
        cookie_header = good.header("Set-Cookie") or ""
        for fragment in ("gyp_web_session=", "Path=/", "Max-Age=2592000",
                         "HttpOnly", "SameSite=Lax"):
            self.assertIn(fragment, cookie_header,
                          f"SC-06: Set-Cookie must contain {fragment!r}")
        cookie = cookie_from_response(good)
        self.assertTrue(len(cookie.split("=", 1)[1]) > 16,
                        "SC-06: session cookie value must be non-trivial")

        allowed = server.request("GET", "/api/settings", headers={"Cookie": cookie})
        self.assertEqual(allowed.status, 200,
                         "SC-06: valid session cookie must grant /api/settings")

        logout = server.request("POST", "/api/web-auth/logout", headers={"Cookie": cookie})
        self.assertEqual(logout.status, 200, "SC-06: logout must return 200")
        self.assertIn("gyp_web_session=", logout.header("Set-Cookie") or "",
                      "SC-06: logout must clear the cookie")
        after = server.request("GET", "/api/settings", headers={"Cookie": cookie})
        self.assertEqual(after.status, 401,
                         "SC-06: revoked session cookie must be rejected (401)")

    def test_SC_07_web_password_update_persists_across_restart(self):
        """SC-07: setting a password writes a hash (not plaintext) and survives restart."""
        server = self.start()
        update = server.request("POST", "/api/web-auth/password",
                                body={"new_password": "parity-new-pass"})
        self.assertEqual(update.status, 200, "SC-07: password update must return 200")
        self.assertTrue(update.json.get("success"), "SC-07: password update success=true")
        self.assertTrue(update.json.get("enabled"), "SC-07: password update enabled=true")
        saved = server.read_config()
        self.assertTrue(str(saved.get("web_password_hash", "")).startswith("pbkdf2_sha256$"),
                        "SC-07: stored web_password_hash must use pbkdf2_sha256 format")
        self.assertNotIn("parity-new-pass", server.config_path.read_text(encoding="utf-8"),
                         "SC-07: plaintext password must never be written to config")
        self.assertGreaterEqual(len(str(saved.get("web_session_secret") or "")), 32,
                                "SC-07: session secret must be persisted >=32 chars")
        old_hash = saved["web_password_hash"]
        old_secret = saved["web_session_secret"]

        server.signal_terminate()
        server.wait_exit(timeout=8)
        restarted = self.start(prepare_config=False)
        after = restarted.read_config()
        self.assertEqual(after.get("web_password_hash"), old_hash,
                         "SC-07: password hash must survive restart unchanged")
        self.assertEqual(after.get("web_session_secret"), old_secret,
                         "SC-07: session secret must survive restart unchanged")
        denied = restarted.request("GET", "/api/settings")
        self.assertEqual(denied.status, 401, "SC-07: restart must still require login")
        relogin = restarted.request("POST", "/api/web-auth/login",
                                    body={"password": "parity-new-pass"})
        self.assertEqual(relogin.status, 200,
                         "SC-07: new password must work after restart")

    def test_SC_08_integration_missing_section_disabled(self):
        """SC-08: a config with no integration section behaves as disabled."""
        cfg = base_config(self.tmp)
        cfg.pop("integration", None)
        server = self.start(config=cfg)
        for headers in (None, {"X-Integration-Token": "anything"}):
            resp = server.request("GET", "/api/integration/health", headers=headers)
            self.assertEqual(resp.status, 404,
                             "SC-08: missing integration section must return 404")
            self.assertEqual(resp.json.get("code"), "disabled",
                             "SC-08: missing integration section must return code=disabled")
        saved = server.read_config()
        integration = saved.get("integration") or {}
        self.assertFalse(integration.get("enabled", False),
                         "SC-08: missing section must behave as disabled")
        self.assertEqual(self.guard.snapshot(), [],
                         "SC-08: disabled integration must not call external network")

    def test_SC_09_integration_pairing_auth_contract(self):
        """SC-09: enabled integration requires a paired credential; health reports version."""
        cfg = base_config(
            self.tmp,
            integration={
                "enabled": True,
                "stability_seconds": 0,
                "max_attempts": 3,
                "reconcile_interval_seconds": 60,
            },
        )
        server = self.start(config=cfg)
        no_token = server.request("GET", "/api/integration/health")
        self.assertEqual(no_token.status, 401,
                         "SC-09: integration without credential must return 401")
        self.assertEqual(no_token.json.get("code"), "unauthorized",
                         "SC-09: unauthorized code must be stable")
        wrong = server.request("GET", "/api/integration/health",
                               headers={"X-Integration-Token": "wrong"})
        self.assertEqual(wrong.status, 401,
                         "SC-09: wrong integration credential must return 401")
        legacy = server.request(
            "GET",
            "/api/integration/health",
            headers={"X-Integration-Token": "parity-int-token-901"},
        )
        self.assertEqual(legacy.status, 401,
                         "SC-09: legacy manual token must be rejected")
        download_dir = os.path.join(self.tmp, "downloads").replace("\\", "/")
        paired = pair_integration_client(server, download_dir)
        good = server.request(
            "GET",
            "/api/integration/health",
            headers={"X-Integration-Token": paired["credential"]},
        )
        self.assertEqual(good.status, 200,
                         "SC-09: paired credential health must return 200")
        self.assertTrue(good.json.get("enabled"), "SC-09: health enabled=true")
        self.assertEqual(good.json.get("version"), APP_VERSION,
                         "SC-09: integration health must report version 1.2.19")
        self.assertEqual(good.json.get("api"), "guangyapan-download-integration/v1",
                         "SC-09: integration api identifier must stay stable")
        self.assertRegex(
            str(good.json.get("api")),
            r"^guangyapan-download-integration/v[0-9]+$",
            "SC-09: api must carry the API contract version independently",
        )
        self.assertNotEqual(
            good.json.get("api"), good.json.get("version"),
            "SC-09: API contract version must be distinct from application version",
        )
        self.assertEqual(
            good.json.get("clients_count"), 1,
            "SC-09: health must report the paired client count",
        )
        self.assertNotIn("allowed_roots_count", good.json or {},
                         "SC-09: health must not report removed manual allowed_roots")
        saved = server.read_config()
        self.assertNotIn("token_hash", saved.get("integration") or {},
                         "SC-09: legacy token_hash must not be present")
        self.assertNotIn("allowed_roots", saved.get("integration") or {},
                         "SC-09: legacy allowed_roots must not be present")
        self.assertEqual(self.guard.snapshot(), [],
                         "SC-09: health/pairing checks must not call external network")

    def test_SC_10_default_port_is_8998_when_port_env_unset(self):
        """SC-10: without PORT env the legacy entry listens on default port 8998."""
        self.assertTrue(
            port_is_free(DEFAULT_PORT),
            f"SC-10: port {DEFAULT_PORT} is occupied; cannot verify default port contract",
        )
        server = self.start(port=DEFAULT_PORT, set_port=False)
        resp = server.request("GET", "/api/web-auth/status")
        self.assertEqual(resp.status, 200,
                         "SC-10: default port 8998 must serve status endpoint")
        server.signal_terminate()
        server.wait_exit(timeout=8)

    def test_SC_11_corrupted_config_recovers_from_backup(self):
        """SC-11: corrupt config.json is repaired from valid config.json.bak."""
        password = "parity-backup-pass"
        cfg = base_config(self.tmp, web_password_hash=pbkdf2_hash(password))
        cfg["download_dir"] = os.path.join(self.tmp, "downloads").replace("\\", "/")
        server = TargetServer(self.tmp, guard=self.guard, prepare_config=False)
        backup_path = server.config_path.parent / "config.json.bak"
        server.config_path.write_text("{ not valid json", encoding="utf-8")
        backup_path.write_text(json.dumps(cfg, indent=2, ensure_ascii=False), encoding="utf-8")
        server.start()
        self.addCleanup(server.cleanup)
        repaired = server.read_config()
        self.assertEqual(repaired.get("web_password_hash"), cfg["web_password_hash"],
                         "SC-11: corrupted config must be recovered from .bak")
        self.assertEqual(repaired.get("download_dir"), cfg["download_dir"],
                         "SC-11: recovered config must keep download_dir")
        login = server.request("POST", "/api/web-auth/login", body={"password": password})
        self.assertEqual(login.status, 200,
                         "SC-11: recovered password hash must allow login")
        leftovers = list(server.config_path.parent.glob("config.json.tmp.*"))
        self.assertEqual(leftovers, [], "SC-11: no config temp leftovers after recovery")
        self.assertEqual(self.guard.snapshot(), [],
                         "SC-11: recovery must not call external network")

    def test_SC_12_explicit_config_path_beats_trim_pkgvar(self):
        """SC-12: CONFIG_PATH wins over TRIM_PKGVAR when both are set."""
        other_appdata = os.path.join(self.tmp, "other_appdata")
        os.makedirs(other_appdata, exist_ok=True)
        server = self.start(env_extra={"TRIM_PKGVAR": other_appdata})
        self.assertTrue(server.config_path.is_file(),
                        "SC-12: explicit CONFIG_PATH must win over TRIM_PKGVAR")
        self.assertFalse(os.path.exists(os.path.join(other_appdata, "config.json")),
                         "SC-12: TRIM_PKGVAR config must not be created when CONFIG_PATH is set")
        settings = server.request("GET", "/api/settings")
        self.assertEqual(settings.status, 200, "SC-12: /api/settings must answer 200")
        self.assertEqual(settings.json.get("config_path"), server.config_path.as_posix(),
                         "SC-12: settings must report explicit CONFIG_PATH")

    def test_SC_13_occupied_port_fails_nonzero_and_recovers(self):
        """SC-13: an occupied port must fail non-zero, keep config, then recover."""
        password = "parity-port-pass"
        cfg = base_config(self.tmp, web_password_hash=pbkdf2_hash(password))
        cfg["download_dir"] = os.path.join(self.tmp, "downloads").replace("\\", "/")
        original_hash = cfg["web_password_hash"]
        blocker = OccupiedPort()
        self.addCleanup(blocker.close)
        server = TargetServer(self.tmp, guard=self.guard, port=blocker.port, config=cfg)
        self.addCleanup(server.cleanup)
        server.spawn()
        code = server.wait_exit(timeout=10)
        self.assertIsNotNone(code, "SC-13: occupied port must not hang")
        self.assertNotEqual(code, 0, "SC-13: occupied port must fail with non-zero exit")
        self.assertNotIn("已启动", server.output(),
                         "SC-13: must not print a started banner when port is occupied")
        saved = server.read_config()
        self.assertEqual(saved.get("web_password_hash"), original_hash,
                         "SC-13: failed start must not lose persisted auth config")
        blocker.close()
        recovered = self.start(port=blocker.port, prepare_config=False)
        resp = recovered.request("GET", "/api/web-auth/status")
        self.assertEqual(resp.status, 200,
                         "SC-13: same port must work after blocker is released")

    def test_SC_14_explicit_disabled_integration_rejects_valid_token(self):
        """SC-14: explicit integration.enabled=false returns 404 and strips legacy fields."""
        token = "parity-disabled-token"
        legacy_hash = pbkdf2_hash(token)
        cfg = base_config(
            self.tmp,
            integration={
                "enabled": False,
                "token_hash": legacy_hash,
                "allowed_roots": [os.path.join(self.tmp, "downloads").replace("\\", "/")],
                "stability_seconds": 0,
                "max_attempts": 3,
                "reconcile_interval_seconds": 60,
            },
        )
        server = self.start(config=cfg)
        for headers in (None, {"X-Integration-Token": token},
                        {"X-Integration-Token": "wrong"}):
            resp = server.request("GET", "/api/integration/health", headers=headers)
            self.assertEqual(resp.status, 404,
                             "SC-14: explicitly disabled integration must return 404")
            self.assertEqual(resp.json.get("code"), "disabled",
                             "SC-14: explicitly disabled integration must return code=disabled")
        saved = server.read_config()
        self.assertFalse(saved["integration"]["enabled"],
                         "SC-14: explicit disabled flag must persist")
        self.assertNotIn("token_hash", saved["integration"],
                         "SC-14: legacy token_hash must be removed during migration")
        self.assertNotIn("allowed_roots", saved["integration"],
                         "SC-14: legacy allowed_roots must be removed during migration")
        self.assertEqual(self.guard.snapshot(), [],
                         "SC-14: disabled integration must not call external network")


if __name__ == "__main__":
    unittest.main()
