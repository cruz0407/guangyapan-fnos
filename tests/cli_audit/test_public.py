"""D10 public-entry audit: help, argument errors, config resolution, server lifecycle."""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, S105, S603

import json
import os
import sys
import unittest


def read_json(path):
    with open(path, encoding="utf-8") as handle:
        return json.load(handle)

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from harness import (  # noqa: E402
    ProxyGuard,
    ServerHandle,
    free_port,
    make_temp_dir,
    port_is_free,
    run_cli,
    target_kind,
)

SUBCOMMANDS = ["server", "list", "download", "magnet", "torrent", "tasks", "upload", "mkdir"]
HELP_OPTIONS = {
    "server": ["-p", "--port", "-c", "--config"],
    "list": ["parent_id"],
    "download": ["file_id", "-o", "--output"],
    "magnet": ["url", "-d", "--dir", "-n", "--name"],
    "torrent": ["torrent_path", "-d", "--dir"],
    "tasks": [],
    "upload": ["file_path", "-d", "--dir", "-n", "--name"],
    "mkdir": ["name", "-d", "--dir"],
}
REQUIRED_ARGS = [
    ("download", "file_id"),
    ("magnet", "url"),
    ("torrent", "torrent_path"),
    ("upload", "file_path"),
    ("mkdir", "name"),
]


class PublicEntryAuditTest(unittest.TestCase):
    def setUp(self):
        self.tmp = make_temp_dir(self)
        self.guard = ProxyGuard().start()
        self.addCleanup(self.guard.stop)

    def start_server(self, args, port, extra_env=None):
        handle = ServerHandle(self.tmp, args, port, guard=self.guard, extra_env=extra_env)
        self.addCleanup(handle.cleanup)
        handle.start()
        return handle

    def test_AUDIT_HELP_01_top_level(self):
        result = run_cli(["--help"], self.tmp, self.guard)
        self.assertEqual(result.returncode, 0, "AUDIT-HELP-01: --help must exit 0")
        self.assertEqual(result.stderr, "", "AUDIT-HELP-01: --help must not write stderr")
        self.assertIn("usage: cli.py", result.stdout)
        self.assertIn("-h, --help", result.stdout)
        for cmd in SUBCOMMANDS:
            self.assertIn(cmd, result.stdout, f"AUDIT-HELP-01: missing {cmd}")
        self.assertEqual(self.guard.snapshot(), [], "AUDIT-HELP-01: help must not call network")

    def test_AUDIT_HELP_02_all_subcommands(self):
        for cmd in SUBCOMMANDS:
            result = run_cli([cmd, "--help"], self.tmp, self.guard)
            self.assertEqual(result.returncode, 0, f"AUDIT-HELP-02: {cmd} --help must exit 0")
            self.assertEqual(result.stderr, "", f"AUDIT-HELP-02: {cmd} stderr must be empty")
            self.assertIn(f"usage: cli.py {cmd}", result.stdout)
            for token in HELP_OPTIONS[cmd]:
                self.assertIn(token, result.stdout, f"AUDIT-HELP-02: {cmd} missing {token}")
        self.assertEqual(self.guard.snapshot(), [], "AUDIT-HELP-02: help must not call network")

    def test_AUDIT_ARG_01_unknown_subcommand(self):
        result = run_cli(["definitely-not-a-command"], self.tmp, self.guard)
        self.assertEqual(result.returncode, 2, "AUDIT-ARG-01: must exit 2")
        self.assertEqual(result.stdout, "", "AUDIT-ARG-01: stdout must be empty")
        self.assertIn("invalid choice", result.stderr)
        self.assertIn("usage: cli.py", result.stderr)
        self.assertEqual(self.guard.snapshot(), [])

    def test_AUDIT_ARG_02_missing_required_arguments(self):
        config_path = os.path.join(self.tmp, "never", "config.json")
        for cmd, arg_name in REQUIRED_ARGS:
            result = run_cli(
                [cmd], self.tmp, self.guard, extra_env={"CONFIG_PATH": config_path}
            )
            self.assertEqual(result.returncode, 2, f"AUDIT-ARG-02: {cmd} must exit 2")
            self.assertEqual(result.stdout, "", f"AUDIT-ARG-02: {cmd} stdout must be empty")
            self.assertIn("the following arguments are required", result.stderr)
            self.assertIn(arg_name, result.stderr)
        self.assertFalse(os.path.exists(config_path), "AUDIT-ARG-02: must not create config")
        self.assertEqual(self.guard.snapshot(), [])

    def test_AUDIT_ARG_03_invalid_port_type(self):
        result = run_cli(["server", "-p", "not-a-number"], self.tmp, self.guard)
        self.assertEqual(result.returncode, 2, "AUDIT-ARG-03: must exit 2")
        self.assertEqual(result.stdout, "")
        self.assertIn("invalid int value", result.stderr)
        self.assertEqual(self.guard.snapshot(), [])

    def test_AUDIT_ARG_04_unknown_option(self):
        result = run_cli(["list", "--not-a-real-option"], self.tmp, self.guard)
        self.assertEqual(result.returncode, 2, "AUDIT-ARG-04: must exit 2")
        self.assertEqual(result.stdout, "")
        self.assertIn("unrecognized arguments", result.stderr)
        self.assertEqual(self.guard.snapshot(), [])

    def test_AUDIT_CFG_01_explicit_config_wins_over_env(self):
        port = free_port()
        explicit = os.path.join(self.tmp, "prio", "explicit.json")
        env_config = os.path.join(self.tmp, "prio", "env.json")
        handle = self.start_server(
            ["server", "-p", str(port), "-c", explicit],
            port,
            extra_env={"CONFIG_PATH": env_config},
        )
        status, _headers, body = handle.request("GET", "/api/settings")
        self.assertEqual(status, 200)
        settings = json.loads(body.decode("utf-8"))
        self.assertEqual(
            os.path.normcase(os.path.normpath(settings.get("config_path", ""))),
            os.path.normcase(os.path.normpath(explicit)),
            "AUDIT-CFG-01: explicit -c config path must win over CONFIG_PATH",
        )
        self.assertTrue(os.path.isfile(explicit))
        self.assertFalse(os.path.exists(env_config))
        saved = read_json(explicit)
        self.assertIn("web_session_secret", saved)
        self.assertEqual(len(saved["web_session_secret"]), 64)
        self.assertTrue(os.path.isfile(explicit + ".bak"))
        self.assertEqual(self.guard.snapshot(), [])
        handle.terminate()
        self.assertTrue(handle.wait_port_closed())

    def test_AUDIT_CFG_02_default_config_uses_config_path_env(self):
        port = free_port()
        env_config = os.path.join(self.tmp, "envcfg", "config.json")
        handle = self.start_server(
            ["server", "-p", str(port)], port, extra_env={"CONFIG_PATH": env_config}
        )
        status, _headers, body = handle.request("GET", "/api/settings")
        self.assertEqual(status, 200)
        settings = json.loads(body.decode("utf-8"))
        self.assertEqual(
            os.path.normcase(os.path.normpath(settings.get("config_path", ""))),
            os.path.normcase(os.path.normpath(env_config)),
        )
        self.assertTrue(os.path.isfile(env_config))
        self.assertEqual(self.guard.snapshot(), [])
        handle.terminate()
        self.assertTrue(handle.wait_port_closed())

    def test_AUDIT_CFG_03_config_sentinel_uses_env_and_trim_pkgvar(self):
        port = free_port()
        env_config = os.path.join(self.tmp, "sentinel", "env.json")
        handle = self.start_server(
            ["server", "-p", str(port), "-c", "config.json"],
            port,
            extra_env={"CONFIG_PATH": env_config},
        )
        status, _headers, body = handle.request("GET", "/api/settings")
        self.assertEqual(status, 200)
        settings = json.loads(body.decode("utf-8"))
        self.assertEqual(
            os.path.normcase(os.path.normpath(settings.get("config_path", ""))),
            os.path.normcase(os.path.normpath(env_config)),
        )
        self.assertTrue(os.path.isfile(env_config))
        handle.terminate()
        handle.wait_port_closed()

        # Non-server commands use the default resolver, including TRIM_PKGVAR.
        tmp2 = make_temp_dir(self)
        pkgvar = os.path.join(tmp2, "appdata")
        os.makedirs(pkgvar, exist_ok=True)
        result = run_cli(["list"], tmp2, self.guard, extra_env={"TRIM_PKGVAR": pkgvar})
        self.assertNotEqual(result.returncode, 0)
        auto = os.path.join(pkgvar, "config.json")
        self.assertTrue(os.path.isfile(auto), "AUDIT-CFG-03: list must create default config")
        saved = read_json(auto)
        self.assertIsInstance(saved, dict)

    def test_AUDIT_CFG_04_list_creates_config_before_cloud_failure(self):
        config_path = os.path.join(self.tmp, "ext", "config.json")
        result = run_cli(
            ["list"], self.tmp, self.guard, extra_env={"CONFIG_PATH": config_path}
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertTrue(os.path.isfile(config_path))
        requests = self.guard.snapshot()
        if target_kind() == "rust":
            self.assertEqual(
                requests,
                [],
                "AUDIT-CFG-04: Rust refuses before CONNECT when CA env is absent",
            )
            self.assertIn("Error: Isolation", result.stderr)
        else:
            self.assertTrue(requests, "AUDIT-CFG-04: legacy attempts external cloud API")
            for item in requests:
                self.assertIn("api.guangyapan.com", item.get("host", ""))
        saved = read_json(config_path)
        self.assertIsInstance(saved, dict)

    def test_AUDIT_SRV_01_explicit_port_config_lifecycle(self):
        port = free_port()
        explicit = os.path.join(self.tmp, "explicit", "config.json")
        handle = self.start_server(["server", "-p", str(port), "-c", explicit], port)
        status, _headers, body = handle.request("GET", "/api/web-auth/status")
        self.assertEqual(status, 200)
        self.assertIn(b'"enabled": false', body)
        root_status, _root_headers, root_body = handle.request("GET", "/")
        self.assertEqual(root_status, 200)
        self.assertIn(b"<!doctype html>", root_body.lower())
        settings_status, _sh, settings_body = handle.request("GET", "/api/settings")
        self.assertEqual(settings_status, 200)
        settings = json.loads(settings_body.decode("utf-8"))
        self.assertEqual(
            os.path.normcase(os.path.normpath(settings.get("config_path", ""))),
            os.path.normcase(os.path.normpath(explicit)),
        )
        self.assertTrue(os.path.isfile(explicit))
        self.assertEqual(self.guard.snapshot(), [])
        code = handle.terminate()
        self.assertIsNotNone(code, "AUDIT-SRV-01: process must exit on terminate")
        self.assertTrue(handle.wait_port_closed())

    def test_AUDIT_SRV_02_no_subcommand_default_port_8998(self):
        self.assertTrue(port_is_free(8998), "AUDIT-SRV-02: port 8998 is occupied")
        env_config = os.path.join(self.tmp, "noarg", "config.json")
        handle = self.start_server([], 8998, extra_env={"CONFIG_PATH": env_config})
        status, _headers, _body = handle.request("GET", "/api/web-auth/status")
        self.assertEqual(status, 200)
        settings_status, _sh, settings_body = handle.request("GET", "/api/settings")
        self.assertEqual(settings_status, 200)
        settings = json.loads(settings_body.decode("utf-8"))
        self.assertEqual(
            os.path.normcase(os.path.normpath(settings.get("config_path", ""))),
            os.path.normcase(os.path.normpath(env_config)),
        )
        self.assertTrue(os.path.isfile(env_config))
        code = handle.terminate()
        self.assertIsNotNone(code)
        self.assertTrue(handle.wait_port_closed())

    def test_AUDIT_SRV_03_port_env_behavior_is_target_specific(self):
        # Documented C14 addition: Rust honors PORT for the implicit server;
        # legacy cli.py ignores PORT and stays on 8998.
        unique = free_port()
        self.assertNotEqual(unique, 8998)
        if target_kind() == "rust":
            handle = self.start_server([], unique, extra_env={"PORT": str(unique)})
            status, _headers, _body = handle.request("GET", "/api/web-auth/status")
            self.assertEqual(status, 200, "AUDIT-SRV-03: Rust must listen on PORT")
            code = handle.terminate()
            self.assertIsNotNone(code)
            self.assertTrue(handle.wait_port_closed())
        else:
            self.assertTrue(port_is_free(8998), "AUDIT-SRV-03: legacy 8998 is occupied")
            handle = self.start_server([], 8998, extra_env={"PORT": str(unique)})
            status, _headers, _body = handle.request("GET", "/api/web-auth/status")
            self.assertEqual(status, 200, "AUDIT-SRV-03: legacy ignores PORT and uses 8998")
            code = handle.terminate()
            self.assertIsNotNone(code)
            self.assertTrue(handle.wait_port_closed())


if __name__ == "__main__":
    unittest.main()
