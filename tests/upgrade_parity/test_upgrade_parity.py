"""D4: legacy upgrade / rollback script compatibility tests (isolated sandbox).

Covers the legacy ``cmd/*`` scripts from the sealed baseline (a422a06, unchanged
on origin/main d031a8f): path resolution, config backup/rescue, normal and
corrupted-config rollback, PID/log/port conventions, process-stop match scope,
and uninstall retention. All destructive commands are intercepted by PATH stubs.
"""

from __future__ import annotations

import ast
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

from . import harness
from .harness import CMD_DIR, REPO_ROOT, RunResult, Sandbox, StubBin

UPGRADE_INIT_STOP = [
    ("pkill", "-TERM", "-f", "guangyapan.*main\\.py"),
    ("sleep", "1"),
    ("pkill", "-9", "-f", "guangyapan.*main\\.py"),
    ("pkill", "-9", "-f", "@appdata/guangyapan/main\\.py"),
    ("pkill", "-9", "-f", "@appcenter/guangyapan/main\\.py"),
    ("fuser", "-k", "8998/tcp"),
    ("pkill", "-u", "guangyapan", "-f", "main.py"),
]

UNINSTALL_INIT_STOP = UPGRADE_INIT_STOP + [("systemctl", "stop", "guangyapan")]

MAIN_STOP_TAIL_TEMPLATE = [
    ("pkill", "-TERM", "-f", "guangyapan.*main\\.py"),
    ("sleep", "0.5"),
    ("pkill", "-9", "-f", "guangyapan.*main\\.py"),
    ("pkill", "-9", "-f", "@appdata/guangyapan/main\\.py"),
    ("pkill", "-9", "-f", "@appcenter/guangyapan/main\\.py"),
    ("pkill", "-u", "guangyapan", "-f", "main.py"),
    ("fuser", "-k", "8998/tcp"),
]

EXPECTED_CLI_COMMANDS = [
    "server",
    "list",
    "download",
    "magnet",
    "torrent",
    "tasks",
    "upload",
    "mkdir",
]

STOP_LINES = {
    "main": [
        'pkill -TERM -f "guangyapan.*main\\.py" 2>/dev/null || true',
        'pkill -9 -f "guangyapan.*main\\.py" 2>/dev/null || true',
        'pkill -9 -f "@appdata/guangyapan/main\\.py" 2>/dev/null || true',
        'pkill -9 -f "@appcenter/guangyapan/main\\.py" 2>/dev/null || true',
        "pkill -u guangyapan -f main.py 2>/dev/null || true",
        'fuser -k "${APP_PORT}/tcp" 2>/dev/null || true',
    ],
    "upgrade_init": [
        'pkill -TERM -f "guangyapan.*main\\.py" 2>/dev/null || true',
        'pkill -9 -f "guangyapan.*main\\.py" 2>/dev/null || true',
        'pkill -9 -f "@appdata/guangyapan/main\\.py" 2>/dev/null || true',
        'pkill -9 -f "@appcenter/guangyapan/main\\.py" 2>/dev/null || true',
        "fuser -k 8998/tcp 2>/dev/null || true",
        "pkill -u guangyapan -f main.py 2>/dev/null || true",
    ],
    "uninstall_init": [
        'pkill -TERM -f "guangyapan.*main\\.py" 2>/dev/null || true',
        'pkill -9 -f "guangyapan.*main\\.py" 2>/dev/null || true',
        'pkill -9 -f "@appdata/guangyapan/main\\.py" 2>/dev/null || true',
        'pkill -9 -f "@appcenter/guangyapan/main\\.py" 2>/dev/null || true',
        "fuser -k 8998/tcp 2>/dev/null || true",
        "pkill -u guangyapan -f main.py 2>/dev/null || true",
        "systemctl stop guangyapan 2>/dev/null || true",
    ],
}


def stop_lines(source: Path) -> list[str]:
    pattern = re.compile(r"^\s*(pkill|fuser|systemctl)\b")
    lines: list[str] = []
    for raw in Path(source).read_text(encoding="utf-8").splitlines():
        stripped = raw.strip()
        if stripped.startswith("#"):
            continue
        if pattern.match(raw):
            lines.append(stripped)
    return lines


def rm_lines(source: Path) -> list[str]:
    pattern = re.compile(r"^\s*rm\b")
    return [
        raw.strip()
        for raw in Path(source).read_text(encoding="utf-8").splitlines()
        if pattern.match(raw)
    ]


class UpgradeParityTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.stubs = StubBin()
        cls.bash = harness.find_bash()
        cls._base_tmp = tempfile.TemporaryDirectory(prefix="gyp_d4_")
        cls.base = Path(cls._base_tmp.name)
        cls._counter = 0

    @classmethod
    def tearDownClass(cls) -> None:
        cls.stubs.close()
        cls._base_tmp.cleanup()

    def setUp(self) -> None:
        type(self)._counter += 1
        root = self.base / f"case_{type(self)._counter:04d}"
        self.sb = Sandbox(root, self.stubs.path, self.stubs.env_file)

    def tearDown(self) -> None:
        shutil.rmtree(self.sb.root, ignore_errors=True)

    # ------------------------------------------------------------------
    # helpers
    # ------------------------------------------------------------------
    def run_cmd(self, name: str, *args: str, **kwargs) -> RunResult:
        return self.sb.run(name, *args, **kwargs)

    def events_only(self, result: RunResult, tools: tuple[str, ...]) -> list[tuple[str, ...]]:
        return [e.as_tuple() for e in result.events if e.tool in tools]

    def assert_exact_sequence(self, result: RunResult, expected: list[tuple[str, ...]]) -> None:
        tools = tuple(dict.fromkeys(item[0] for item in expected))
        actual = self.events_only(result, tools)
        self.assertEqual(actual, expected, msg=f"\nactual={actual!r}\nexpected={expected!r}")

    def assert_file_equals(self, path: Path, expected: str | bytes) -> None:
        self.assertTrue(path.exists(), f"expected file to exist: {path}")
        if isinstance(expected, bytes):
            self.assertEqual(path.read_bytes(), expected)
        else:
            self.assertEqual(path.read_text(encoding="utf-8"), expected)

    def assert_probes_only_8998(self, result: RunResult, *, minimum: int = 1) -> None:
        probes = result.probes()
        self.assertGreaterEqual(len(probes), minimum, f"expected >= {minimum} port probes")
        self.assertEqual(set(probes), {"8998"}, f"unexpected probe ports: {probes!r}")

    def check_upgrade_callback_restores(self, script_path: Path) -> None:
        self.sb.write(self.sb.data("config.json.bak"), harness.user_config("BAK"))
        result = self.sb.run(script_path, script_override=script_path)
        self.assertEqual(result.returncode, 0)
        self.assert_file_equals(self.sb.data("config.json"), harness.user_config("BAK"))
        self.assertTrue(
            any(
                c.args[:1] == ("-f",)
                and c.args[-1] == harness.to_posix(self.sb.data("config.json"))
                for c in result.calls("cp")
            ),
            "upgrade_callback did not copy config.json.bak -> config.json",
        )
        chmod_calls = result.call_args("chmod")
        self.assertIn(
            (
                "600",
                harness.to_posix(self.sb.data("config.json")),
                harness.to_posix(self.sb.data("config.json.bak")),
            ),
            chmod_calls,
        )

    def check_upgrade_init_strm_detection(self, script_path: Path) -> None:
        self.sb.write(
            self.sb.data("config.json"),
            harness.json_text({"strm_config": {"enable": True}}),
        )
        result = self.sb.run(script_path, script_override=script_path)
        self.assertEqual(result.returncode, 0)
        self.assertTrue(
            self.sb.data("config.json.bak").exists(),
            "strm_config-only config was not recognized as user config and backed up",
        )

    def check_upgrade_init_stop_sequence(self, script_path: Path) -> None:
        result = self.sb.run(script_path, script_override=script_path)
        self.assertEqual(result.returncode, 0)
        self.assert_exact_sequence(result, UPGRADE_INIT_STOP)

    def check_main_probe_port_8998(self, script_path: Path) -> None:
        result = self.sb.run(script_path, "status", script_override=script_path)
        self.assert_probes_only_8998(result)
        self.assertEqual(result.returncode, 3)

    def check_install_chmod_600(self, script_path: Path) -> None:
        result = self.sb.run(script_path, script_override=script_path)
        self.assertEqual(result.returncode, 0)
        expected = (
            "600",
            harness.to_posix(self.sb.data("config.json")),
            harness.to_posix(self.sb.data("config.json.bak")),
        )
        self.assertIn(
            expected,
            result.call_args("chmod"),
            f"missing enforced 600 mode on config files; chmod calls={result.call_args('chmod')!r}",
        )

    def check_uninstall_retention(self, script_path: Path) -> None:
        sentinel = "keep-me-sentinel\n"
        self.sb.write(self.sb.data("config.json"), harness.user_config("KEEP"))
        self.sb.write(self.sb.data("config.json.bak"), harness.user_config("KEEP-BAK"))
        self.sb.write(self.sb.data("info.log"), sentinel)
        self.sb.write(self.sb.data("app.pid"), "12345\n")
        self.sb.write(self.sb.data("downloads", "keep.txt"), sentinel)
        self.sb.write(self.sb.target("ui", "config"), "ui-config\n")
        rels = (
            ("config.json",),
            ("config.json.bak",),
            ("info.log",),
            ("app.pid",),
            ("downloads", "keep.txt"),
        )
        before = {rel: self.sb.data(*rel).read_bytes() for rel in rels}
        result = self.sb.run(script_path, script_override=script_path)
        self.assertEqual(result.returncode, 0)
        for rel in rels:
            path = self.sb.data(*rel)
            if not path.exists():
                self.fail(f"uninstall must retain @appdata payload: {rel}")
            self.assertEqual(path.read_bytes(), before[rel])
        self.assert_file_equals(self.sb.target("ui", "config"), "ui-config\n")

    def check_main_rotation_threshold(self, script_path: Path) -> None:
        self.sb.write(self.sb.target("main.py"), "# fixture\n")
        log = self.sb.data("info.log")
        self.sb.write(log, "x" * 32)
        result = self.sb.run(
            script_path,
            "start",
            script_override=script_path,
            env_overrides={"GYP_STAT_SIZE": "10485761", "GYP_PORT_MODE": "open-after:1"},
        )
        self.assertEqual(result.returncode, 0)
        mv_calls = result.call_args("mv")
        self.assertIn(
            ("-f", harness.to_posix(log), harness.to_posix(self.sb.data("info.log.1"))),
            mv_calls,
            f"expected log rotation when stat size 10485761; mv calls={mv_calls!r}",
        )

    # ------------------------------------------------------------------
    # static / baseline contract
    # ------------------------------------------------------------------
    def canonical_script_bytes(self, name: str) -> bytes:
        """Return git-canonical script bytes (Windows checkout may be CRLF)."""
        result = subprocess.run(
            ["git", "-C", str(REPO_ROOT), "show", f":cmd/{name}"],
            capture_output=True,
            timeout=30,
        )
        if result.returncode == 0 and result.stdout:
            return result.stdout
        return (CMD_DIR / name).read_bytes()

    def test_legacy_scripts_syntax_shebang_and_packaged_exec_mode(self) -> None:
        for name in harness.LEGACY_CMD_FILES:
            with self.subTest(script=name):
                path = CMD_DIR / name
                canonical = self.canonical_script_bytes(name)
                self.assertNotIn(b"\r", canonical, f"{name} canonical blob contains CR bytes")
                self.assertTrue(
                    canonical.startswith(b"#!/bin/bash\n"),
                    f"{name} must start with #!/bin/bash LF",
                )
                result = subprocess.run(
                    [self.bash, "-n", harness.to_posix(path)],
                    capture_output=True,
                    encoding="utf-8",
                    errors="replace",
                    timeout=30,
                )
                self.assertEqual(result.returncode, 0, f"bash -n failed: {result.stderr}")
        build = (REPO_ROOT / "build_fpk.py").read_text(encoding="utf-8")
        self.assertIn('0o755 if rel_path.startswith("cmd/") else 0o644', build)

    def test_cli_exposes_eight_baseline_commands(self) -> None:
        tree = ast.parse((REPO_ROOT / "cli.py").read_text(encoding="utf-8"))
        names: list[str] = []
        for node in ast.walk(tree):
            if (
                isinstance(node, ast.Call)
                and isinstance(node.func, ast.Attribute)
                and node.func.attr == "add_parser"
                and node.args
                and isinstance(node.args[0], ast.Constant)
                and isinstance(node.args[0].value, str)
            ):
                names.append(node.args[0].value)
        self.assertEqual(names, EXPECTED_CLI_COMMANDS)

    def test_stop_pattern_inventory_matches_baseline(self) -> None:
        for name, expected in STOP_LINES.items():
            with self.subTest(script=name):
                self.assertEqual(stop_lines(CMD_DIR / name), expected)
        # No legacy script may contain an unscoped kill pattern.
        for name in ("main", "upgrade_init", "uninstall_init"):
            text = (CMD_DIR / name).read_text(encoding="utf-8")
            self.assertNotIn("pkill -f main.py", text)
            self.assertNotIn("pkill -9 python", text)
            self.assertNotIn("pkill -f python", text)

    def test_uninstall_and_upgrade_scripts_do_not_delete_data(self) -> None:
        for name in (
            "config_callback",
            "config_init",
            "install_callback",
            "install_init",
            "uninstall_callback",
            "uninstall_init",
            "upgrade_callback",
            "upgrade_init",
        ):
            with self.subTest(script=name):
                self.assertEqual(rm_lines(CMD_DIR / name), [])
        self.assertEqual(rm_lines(CMD_DIR / "main"), ['rm -f "$PID_FILE"'])

    def test_path_resolution_priority_static(self) -> None:
        target_order = [
            '[ -n "$TRIM_APPDEST" ]',
            "/var/apps/guangyapan/target",
            "ls -d /vol*/@appcenter/guangyapan",
            'TARGET_DIR="/vol1/@appcenter/guangyapan"',
        ]
        data_order = [
            '[ -n "$TRIM_PKGVAR" ]',
            "/var/apps/guangyapan/var",
            "ls -d /vol*/@appdata/guangyapan",
            "ls -d /usr/local/apps/@appdata/guangyapan",
            'DATA_DIR="/vol1/@appdata/guangyapan"',
        ]
        for name in ("main", "install_callback", "upgrade_init", "upgrade_callback"):
            text = (CMD_DIR / name).read_text(encoding="utf-8")
            with self.subTest(script=name, scope="target"):
                positions = [text.find(marker) for marker in target_order]
                self.assertNotIn(-1, positions, f"missing marker: {positions}")
                self.assertEqual(positions, sorted(positions))
            with self.subTest(script=name, scope="data"):
                positions = [text.find(marker) for marker in data_order]
                self.assertNotIn(-1, positions, f"missing marker: {positions}")
                self.assertEqual(positions, sorted(positions))

    def test_pid_log_port_constants_static(self) -> None:
        main = (CMD_DIR / "main").read_text(encoding="utf-8")
        for fragment in (
            "APP_PORT=8998",
            'PID_FILE="${DATA_DIR}/app.pid"',
            'LOG_FILE="${DATA_DIR}/info.log"',
            "10485760",
            "${LOG_FILE}.1",
            "seq 1 15",
            "exit 3",
            'CONFIG_PATH="${DATA_DIR}/config.json"',
            'export PORT="${APP_PORT}"',
        ):
            self.assertIn(fragment, main)
        for name in ("upgrade_init", "uninstall_init"):
            text = (CMD_DIR / name).read_text(encoding="utf-8")
            self.assertIn("fuser -k 8998/tcp", text)
        install_init = (CMD_DIR / "install_init").read_text(encoding="utf-8")
        self.assertNotIn("pkill", install_init)

    # ------------------------------------------------------------------
    # path resolution at runtime
    # ------------------------------------------------------------------
    def test_trim_dirs_take_priority_over_fake_vol_layout(self) -> None:
        self.sb.write(self.sb.target("config.json"), harness.user_config("TRIM-TARGET"))
        self.sb.fake_config(app="appdata", marker="VOL-APPDATA")
        result = self.run_cmd("install_callback")
        self.assertEqual(result.returncode, 0)
        self.assert_file_equals(self.sb.data("config.json"), harness.user_config("TRIM-TARGET"))
        self.assertFalse(
            (self.sb.fake_root / "vol1" / "@appdata" / "guangyapan" / "config.json.bak").exists()
        )

    def test_vol_layout_resolution_without_trim(self) -> None:
        fake_appcenter = self.sb.fake_root / "vol1" / "@appcenter" / "guangyapan"
        fake_appdata = self.sb.fake_root / "vol1" / "@appdata" / "guangyapan"
        self.sb.write(fake_appcenter / "config.json", harness.user_config("VOL-TARGET"))
        result = self.run_cmd("upgrade_init", use_trim=False)
        self.assertEqual(result.returncode, 0)
        self.assert_file_equals(fake_appdata / "config.json", harness.user_config("VOL-TARGET"))
        self.assert_file_equals(fake_appdata / "config.json.bak", harness.user_config("VOL-TARGET"))

    def test_appdata_resolves_usr_local_apps_fallback_without_vol_appdata(self) -> None:
        shutil.rmtree(self.sb.fake_root / "vol1" / "@appdata" / "guangyapan")
        usr_appdata = self.sb.fake_root / "usr_local_apps" / "@appdata" / "guangyapan"
        usr_appdata.mkdir(parents=True, exist_ok=True)
        fake_appcenter = self.sb.fake_root / "vol1" / "@appcenter" / "guangyapan"
        example = fake_appcenter / "config.example.json"
        self.sb.write(example, harness.json_text({"access_token": "", "server_port": 8998}))
        result = self.run_cmd("install_callback", use_trim=False)
        self.assertEqual(result.returncode, 0)
        self.assert_file_equals(
            usr_appdata / "config.json",
            harness.json_text({"access_token": "", "server_port": 8998}),
        )

    def test_default_vol1_fallback_paths_are_guarded(self) -> None:
        shutil.rmtree(self.sb.fake_root)
        self.sb.fake_root.mkdir(parents=True, exist_ok=True)
        result = self.run_cmd("install_callback", use_trim=False)
        self.assertEqual(result.returncode, 0)
        skipped = [e for e in result.events if e.tool == "mkdir_skipped"]
        self.assertTrue(
            any("/vol1/@appdata/guangyapan" in e.args[0] for e in skipped),
            f"expected fallback /vol1 mkdir to be isolated, events={result.events!r}",
        )
        chown = result.call_args("chown")
        self.assertTrue(
            any(
                "/vol1/@appcenter/guangyapan" in args and "/vol1/@appdata/guangyapan" in args
                for args in chown
            ),
            f"expected default fallback target/data dirs in chown call, got {chown!r}",
        )

    # ------------------------------------------------------------------
    # install_callback
    # ------------------------------------------------------------------
    def test_install_user_creation_conditional(self) -> None:
        missing = self.run_cmd("install_callback", env_overrides={"GYP_ID_RC": "1"})
        self.assertEqual(missing.returncode, 0)
        self.assertIn(("guangyapan",), missing.call_args("id"))
        self.assertIn(("guangyapan",), missing.call_args("groupadd"))
        self.assertIn(
            (
                "-g",
                "901",
                "-G",
                "guangyapan",
                "-s",
                "/usr/sbin/nologin",
                "-d",
                "/home/guangyapan",
                "-M",
                "guangyapan",
            ),
            missing.call_args("useradd"),
        )
        existing = self.run_cmd("install_callback")
        self.assertEqual(existing.returncode, 0)
        self.assertEqual(existing.call_args("groupadd"), [])
        self.assertEqual(existing.call_args("useradd"), [])

    def test_install_migration_priority_bak_then_target(self) -> None:
        self.sb.write(self.sb.data("config.json.bak"), harness.user_config("BAK"))
        self.sb.write(self.sb.target("config.json"), harness.user_config("TARGET"))
        self.sb.fake_config(app="appdata", marker="VOL")
        result = self.run_cmd("install_callback")
        self.assertEqual(result.returncode, 0)
        self.assert_file_equals(self.sb.data("config.json"), harness.user_config("BAK"))
        config_copies = [
            c.args
            for c in result.calls("cp")
            if c.args and c.args[-1] == harness.to_posix(self.sb.data("config.json"))
        ]
        self.assertEqual(len(config_copies), 1)
        self.assertEqual(config_copies[0], ("-f", harness.to_posix(self.sb.data("config.json.bak")), harness.to_posix(self.sb.data("config.json"))))

    def test_install_migration_uses_target_config_before_vol_scan(self) -> None:
        self.sb.write(self.sb.target("config.json"), harness.user_config("TARGET"))
        self.sb.fake_config(app="appdata", marker="VOL")
        result = self.run_cmd("install_callback")
        self.assertEqual(result.returncode, 0)
        self.assert_file_equals(self.sb.data("config.json"), harness.user_config("TARGET"))

    def test_install_vol_scan_order_is_appdata_then_appcenter(self) -> None:
        self.sb.fake_config(app="appdata", marker="VOL-APPDATA")
        self.sb.fake_config(app="appcenter", marker="VOL-APPCENTER")
        result = self.run_cmd("install_callback")
        self.assertEqual(result.returncode, 0)
        self.assert_file_equals(self.sb.data("config.json"), harness.user_config("VOL-APPDATA"))

    def test_install_initializes_from_example_when_no_config_found(self) -> None:
        example = harness.json_text(
            {
                "access_token": "",
                "refresh_token": "",
                "sub": "",
                "web_password_hash": "",
                "web_session_secret": "",
                "server_port": 8998,
            }
        )
        self.sb.write(self.sb.target("config.example.json"), example)
        result = self.run_cmd("install_callback")
        self.assertEqual(result.returncode, 0)
        self.assert_file_equals(self.sb.data("config.json"), example)

    def test_install_keeps_existing_nonempty_config(self) -> None:
        self.sb.write(self.sb.data("config.json"), harness.user_config("KEEP"))
        self.sb.write(self.sb.target("config.json"), harness.user_config("TARGET"))
        self.sb.write(self.sb.data("config.json.bak"), harness.user_config("BAK"))
        result = self.run_cmd("install_callback")
        self.assertEqual(result.returncode, 0)
        self.assert_file_equals(self.sb.data("config.json"), harness.user_config("KEEP"))
        config_copies = [
            c.args
            for c in result.calls("cp")
            if c.args and c.args[-1] == harness.to_posix(self.sb.data("config.json"))
        ]
        self.assertEqual(config_copies, [])

    def test_install_empty_config_restores_from_bak_but_corrupt_nonempty_is_kept(self) -> None:
        # Empty (0 byte) config is treated as missing because of `-s`.
        self.sb.write(self.sb.data("config.json"), b"")
        self.sb.write(self.sb.data("config.json.bak"), harness.user_config("BAK"))
        result = self.run_cmd("install_callback")
        self.assertEqual(result.returncode, 0)
        self.assert_file_equals(self.sb.data("config.json"), harness.user_config("BAK"))

        # Corrupt but non-empty config is kept as-is (legacy compatibility baseline).
        case_root = self.base / "install_corrupt_nonempty"
        shutil.rmtree(case_root, ignore_errors=True)
        sb = Sandbox(case_root, self.stubs.path, self.stubs.env_file)
        try:
            sb.write(sb.data("config.json"), "{not-json")
            sb.write(sb.data("config.json.bak"), harness.user_config("BAK"))
            result = sb.run("install_callback")
            self.assertEqual(result.returncode, 0)
            self.assert_file_equals(sb.data("config.json"), "{not-json")
        finally:
            shutil.rmtree(case_root, ignore_errors=True)

    def test_install_permissions_and_ownership_calls(self) -> None:
        result = self.run_cmd("install_callback")
        self.assertEqual(result.returncode, 0)
        data = harness.to_posix(self.sb.data_path)
        target = harness.to_posix(self.sb.target_path)
        chmod_calls = result.call_args("chmod")
        self.assertIn(("755", data), chmod_calls)
        self.assertIn(("600", f"{data}/config.json", f"{data}/config.json.bak"), chmod_calls)
        self.assertIn(("-R", "755", "/var/apps/guangyapan/cmd", f"{target}/ui"), chmod_calls)
        self.assertIn(
            ("-R", "guangyapan:guangyapan", "/var/apps/guangyapan", target, data),
            result.call_args("chown"),
        )

    def test_install_oss2_pip_guard(self) -> None:
        present = self.run_cmd("install_callback")
        self.assertEqual(present.call_args("pgrep"), [])
        self.assertEqual(present.call_args("nohup"), [])

        guarded = self.run_cmd(
            "install_callback",
            env_overrides={"GYP_OSS2_RC": "1", "GYP_PGREP_RC": "0"},
        )
        self.assertIn(("-f", "pip install oss2"), guarded.call_args("pgrep"))
        self.assertEqual(guarded.call_args("nohup"), [])

        launch = self.run_cmd(
            "install_callback",
            env_overrides={"GYP_OSS2_RC": "1", "GYP_PGREP_RC": "1"},
        )
        nohups = launch.call_args("nohup")
        self.assertEqual(len(nohups), 1)
        joined = " ".join(nohups[0])
        self.assertIn("pip install oss2", joined)
        self.assertIn("https://pypi.org/simple", joined)
        self.assertIn("https://mirrors.aliyun.com/pypi/simple", joined)

    # ------------------------------------------------------------------
    # upgrade_init
    # ------------------------------------------------------------------
    def test_upgrade_init_backs_up_existing_valid_config(self) -> None:
        self.sb.write(self.sb.data("config.json"), harness.user_config("A"))
        result = self.run_cmd("upgrade_init")
        self.assertEqual(result.returncode, 0)
        self.assert_file_equals(self.sb.data("config.json"), harness.user_config("A"))
        self.assert_file_equals(self.sb.data("config.json.bak"), harness.user_config("A"))

    def test_upgrade_init_non_user_config_is_not_backed_up(self) -> None:
        self.sb.write(self.sb.data("config.json"), harness.json_text({"server_port": 8998}))
        result = self.run_cmd("upgrade_init")
        self.assertEqual(result.returncode, 0)
        self.assertFalse(self.sb.data("config.json.bak").exists())

    def test_upgrade_init_has_user_config_key_variants(self) -> None:
        cases = [
            ("access_token", harness.json_text({"access_token": "synthetic-token"}), True),
            ("download_dir", harness.json_text({"download_dir": "/vol1/1000/dl"}), True),
            ("web_password_hash", harness.json_text({"web_password_hash": "synthetic-hash"}), True),
            ("strm_config", harness.json_text({"strm_config": {"enable": True}}), True),
            ("whitespace", '{"access_token" : "synthetic-token"}\n', True),
            ("empty_access_token", harness.json_text({"access_token": ""}), False),
            ("empty_download_dir", harness.json_text({"download_dir": ""}), False),
            ("empty_password_hash", harness.json_text({"web_password_hash": ""}), False),
            ("null_token", harness.json_text({"access_token": None}), False),
            ("unrelated_key", harness.json_text({"server_port": 8998}), False),
            ("malformed", "{oops", False),
            ("empty_file", "", False),
        ]
        for label, text, expected in cases:
            with self.subTest(case=label):
                case_root = self.base / f"keyvariant_{label}"
                shutil.rmtree(case_root, ignore_errors=True)
                sb = Sandbox(case_root, self.stubs.path, self.stubs.env_file)
                try:
                    sb.write(sb.data("config.json"), text)
                    result = sb.run("upgrade_init")
                    self.assertEqual(result.returncode, 0)
                    self.assertEqual(
                        sb.data("config.json.bak").exists(),
                        expected,
                        f"has_user_config mismatch for {label}",
                    )
                finally:
                    shutil.rmtree(case_root, ignore_errors=True)

    def test_upgrade_init_rescues_target_config_when_data_missing(self) -> None:
        self.sb.write(self.sb.target("config.json"), harness.user_config("TARGET"))
        result = self.run_cmd("upgrade_init")
        self.assertEqual(result.returncode, 0)
        self.assert_file_equals(self.sb.data("config.json"), harness.user_config("TARGET"))
        self.assert_file_equals(self.sb.data("config.json.bak"), harness.user_config("TARGET"))

    def test_upgrade_init_target_config_overwrites_bak_even_when_data_valid(self) -> None:
        self.sb.write(self.sb.data("config.json"), harness.user_config("DATA"))
        self.sb.write(self.sb.target("config.json"), harness.user_config("TARGET"))
        result = self.run_cmd("upgrade_init")
        self.assertEqual(result.returncode, 0)
        # DATA config is protected, but legacy step 2 still refreshes .bak from TARGET.
        self.assert_file_equals(self.sb.data("config.json"), harness.user_config("DATA"))
        self.assert_file_equals(self.sb.data("config.json.bak"), harness.user_config("TARGET"))

    def test_upgrade_init_scans_vol_appcenter_then_appdata(self) -> None:
        self.sb.fake_config(app="appcenter", marker="VOL-APPCENTER")
        self.sb.fake_config(app="appdata", marker="VOL-APPDATA")
        result = self.run_cmd("upgrade_init")
        self.assertEqual(result.returncode, 0)
        self.assert_file_equals(self.sb.data("config.json"), harness.user_config("VOL-APPCENTER"))
        self.assert_file_equals(self.sb.data("config.json.bak"), harness.user_config("VOL-APPCENTER"))

    def test_upgrade_init_vol_scan_not_applied_when_data_valid(self) -> None:
        self.sb.write(self.sb.data("config.json"), harness.user_config("DATA"))
        self.sb.fake_config(app="appcenter", marker="VOL-APPCENTER")
        self.sb.fake_config(app="appdata", marker="VOL-APPDATA")
        result = self.run_cmd("upgrade_init")
        self.assertEqual(result.returncode, 0)
        self.assert_file_equals(self.sb.data("config.json"), harness.user_config("DATA"))
        self.assert_file_equals(self.sb.data("config.json.bak"), harness.user_config("DATA"))

    def test_upgrade_init_stop_sequence_and_retains_pid_log(self) -> None:
        self.sb.write(self.sb.data("app.pid"), "424242\n")
        self.sb.write(self.sb.data("info.log"), "old-log\n")
        result = self.run_cmd("upgrade_init")
        self.assertEqual(result.returncode, 0)
        self.assert_exact_sequence(result, UPGRADE_INIT_STOP)
        self.assertEqual(result.call_args("kill"), [])
        self.assertEqual(result.call_args("systemctl"), [])
        self.assert_file_equals(self.sb.data("app.pid"), "424242\n")
        self.assert_file_equals(self.sb.data("info.log"), "old-log\n")

    # ------------------------------------------------------------------
    # upgrade_callback
    # ------------------------------------------------------------------
    def test_upgrade_callback_restores_from_bak_when_config_missing(self) -> None:
        self.check_upgrade_callback_restores(CMD_DIR / "upgrade_callback")

    def test_upgrade_callback_restores_when_config_truncated_empty(self) -> None:
        self.sb.write(self.sb.data("config.json"), b"")
        self.sb.write(self.sb.data("config.json.bak"), harness.user_config("BAK"))
        result = self.run_cmd("upgrade_callback")
        self.assertEqual(result.returncode, 0)
        self.assert_file_equals(self.sb.data("config.json"), harness.user_config("BAK"))

    def test_upgrade_callback_keeps_existing_and_corrupt_nonempty_config(self) -> None:
        self.sb.write(self.sb.data("config.json"), harness.user_config("NEW"))
        self.sb.write(self.sb.data("config.json.bak"), harness.user_config("OLD"))
        result = self.run_cmd("upgrade_callback")
        self.assertEqual(result.returncode, 0)
        self.assert_file_equals(self.sb.data("config.json"), harness.user_config("NEW"))
        self.assertEqual(
            [
                c.args
                for c in result.calls("cp")
                if c.args and c.args[-1] == harness.to_posix(self.sb.data("config.json"))
            ],
            [],
        )

        # Legacy does not JSON-validate: corrupt non-empty config is not replaced by .bak.
        case_root = self.base / "upgrade_corrupt_nonempty"
        shutil.rmtree(case_root, ignore_errors=True)
        sb = Sandbox(case_root, self.stubs.path, self.stubs.env_file)
        try:
            sb.write(sb.data("config.json"), "{broken")
            sb.write(sb.data("config.json.bak"), harness.user_config("BAK"))
            result = sb.run("upgrade_callback")
            self.assertEqual(result.returncode, 0)
            self.assert_file_equals(sb.data("config.json"), "{broken")
        finally:
            shutil.rmtree(case_root, ignore_errors=True)

    def test_upgrade_callback_noop_when_both_configs_missing(self) -> None:
        result = self.run_cmd("upgrade_callback")
        self.assertEqual(result.returncode, 0)
        self.assertFalse(self.sb.data("config.json").exists())
        self.assertFalse(self.sb.data("config.json.bak").exists())
        self.assertEqual(result.call_args("cp"), [])

    def test_upgrade_callback_permissions_and_ownership_calls(self) -> None:
        result = self.run_cmd("upgrade_callback")
        self.assertEqual(result.returncode, 0)
        data = harness.to_posix(self.sb.data_path)
        target = harness.to_posix(self.sb.target_path)
        chmod_calls = result.call_args("chmod")
        self.assertIn(("600", f"{data}/config.json", f"{data}/config.json.bak"), chmod_calls)
        self.assertIn(("755", data), chmod_calls)
        self.assertIn(("-R", "755", "/var/apps/guangyapan/cmd", f"{target}/ui"), chmod_calls)
        self.assertIn(
            ("-R", "guangyapan:guangyapan", "/var/apps/guangyapan", target, data),
            result.call_args("chown"),
        )

    def test_upgrade_callback_oss2_pip_launch_uses_tsinghua_mirror(self) -> None:
        present = self.run_cmd("upgrade_callback")
        self.assertEqual(present.call_args("nohup"), [])
        self.assertEqual(present.call_args("pgrep"), [])

        guarded = self.run_cmd(
            "upgrade_callback",
            env_overrides={"GYP_OSS2_RC": "1", "GYP_PGREP_RC": "0"},
        )
        self.assertIn(("-f", "pip install oss2"), guarded.call_args("pgrep"))
        self.assertEqual(guarded.call_args("nohup"), [])

        launch = self.run_cmd(
            "upgrade_callback",
            env_overrides={"GYP_OSS2_RC": "1", "GYP_PGREP_RC": "1"},
        )
        nohups = launch.call_args("nohup")
        self.assertEqual(len(nohups), 1)
        joined = " ".join(nohups[0])
        self.assertIn("/usr/bin/python3 -m pip install oss2", joined)
        self.assertIn("https://pypi.tuna.tsinghua.edu.cn/simple", joined)
        self.assertIn("--break-system-packages", joined)

    def test_upgrade_callback_retains_pid_and_log(self) -> None:
        self.sb.write(self.sb.data("app.pid"), "424242\n")
        self.sb.write(self.sb.data("info.log"), "old-log\n")
        result = self.run_cmd("upgrade_callback")
        self.assertEqual(result.returncode, 0)
        self.assert_file_equals(self.sb.data("app.pid"), "424242\n")
        self.assert_file_equals(self.sb.data("info.log"), "old-log\n")

    # ------------------------------------------------------------------
    # cmd/main
    # ------------------------------------------------------------------
    def test_main_usage_and_invalid_command(self) -> None:
        for arguments in ([], ["bogus"]):
            with self.subTest(args=arguments):
                result = self.sb.run("main", *arguments)
                self.assertEqual(result.returncode, 1)
                self.assertIn("用法", result.stdout)
                self.assertIn("{start|stop|status|restart}", result.stdout)
                self.assertEqual(result.events, [])

    def test_main_status_exit_codes_and_port_8998(self) -> None:
        running = self.run_cmd("main", "status", env_overrides={"GYP_PORT_MODE": "open"})
        self.assertEqual(running.returncode, 0)
        self.assertIn("服务正在运行", running.stdout)
        self.assert_probes_only_8998(running)
        stopped = self.run_cmd("main", "status", env_overrides={"GYP_PORT_MODE": "closed"})
        self.assertEqual(stopped.returncode, 3)
        self.assertIn("服务未运行", stopped.stdout)
        self.assert_probes_only_8998(stopped)

    def test_main_start_already_running_short_circuits(self) -> None:
        self.sb.write(self.sb.data("info.log"), "x" * 2048)
        result = self.run_cmd(
            "main",
            "start",
            env_overrides={"GYP_PORT_MODE": "open", "GYP_STAT_SIZE": "99999999"},
        )
        self.assertEqual(result.returncode, 0)
        self.assertIn("已有实例在运行", result.stdout)
        self.assertEqual(result.call_args("nohup"), [])
        self.assertEqual(result.call_args("mv"), [])
        self.assertFalse(self.sb.data("app.pid").exists())

    def test_main_start_success_runtime_env_and_timer(self) -> None:
        self.sb.write(self.sb.target("main.py"), "# fixture entry\n")
        result = self.run_cmd(
            "main",
            "start",
            env_overrides={"GYP_PORT_MODE": "open-after:1"},
        )
        self.assertEqual(result.returncode, 0)
        self.assertIn("服务启动成功", result.stdout)
        self.assertEqual(len(result.probes()), 2)
        self.assert_probes_only_8998(result, minimum=2)
        self.assertEqual(result.call_args("sleep"), [])
        nohups = result.call_args("nohup")
        self.assertEqual(len(nohups), 1)
        self.assertEqual(nohups[0][0], "/usr/bin/python3")
        self.assertEqual(nohups[0][1], harness.to_posix(self.sb.target("main.py")))
        env = result.nohup_env()
        self.assertEqual(env.get("CONFIG_PATH"), harness.to_posix(self.sb.data("config.json")))
        self.assertEqual(env.get("PORT"), "8998")
        pid_text = self.sb.data("app.pid").read_text(encoding="utf-8").strip()
        self.assertTrue(pid_text.isdigit(), f"pid file not numeric: {pid_text!r}")
        self.assertGreater(int(pid_text), 0)

    def test_main_start_falls_back_to_data_dir_main_py(self) -> None:
        self.sb.write(self.sb.data("main.py"), "# data entry\n")
        result = self.run_cmd(
            "main",
            "start",
            env_overrides={"GYP_PORT_MODE": "open-after:1"},
        )
        self.assertEqual(result.returncode, 0)
        nohups = result.call_args("nohup")
        self.assertEqual(len(nohups), 1)
        self.assertEqual(nohups[0][1], harness.to_posix(self.sb.data("main.py")))

    def test_main_start_timeout_retries_polls_and_exits_1(self) -> None:
        self.sb.write(self.sb.target("main.py"), "# fixture\n")
        result = self.run_cmd("main", "start", env_overrides={"GYP_PORT_MODE": "closed"})
        self.assertEqual(result.returncode, 1)
        self.assertIn("服务启动失败", result.stdout)
        self.assertEqual(len(result.probes()), 17)
        self.assert_probes_only_8998(result, minimum=17)
        self.assertEqual(len(result.call_args("sleep")), 15)
        self.assertTrue(self.sb.data("app.pid").exists())

    def test_main_start_data_dir_chmod_and_config_chmod_conditional(self) -> None:
        self.sb.write(self.sb.target("main.py"), "# fixture\n")
        self.sb.write(self.sb.data("config.json"), harness.user_config("A"))
        with_config = self.run_cmd(
            "main",
            "start",
            env_overrides={"GYP_PORT_MODE": "open-after:1"},
        )
        data = harness.to_posix(self.sb.data_path)
        chmod_with = with_config.call_args("chmod")
        self.assertIn(("755", data), chmod_with)
        self.assertIn(("600", f"{data}/config.json", f"{data}/config.json.bak"), chmod_with)

        case_root = self.base / "main_no_config"
        shutil.rmtree(case_root, ignore_errors=True)
        sb = Sandbox(case_root, self.stubs.path, self.stubs.env_file)
        try:
            sb.write(sb.target("main.py"), "# fixture\n")
            result = sb.run(
                "main",
                "start",
                env_overrides={"GYP_PORT_MODE": "open-after:1"},
            )
            self.assertEqual(result.returncode, 0)
            self.assertNotIn(
                ("600", f"{harness.to_posix(sb.data_path)}/config.json", f"{harness.to_posix(sb.data_path)}/config.json.bak"),
                result.call_args("chmod"),
            )
        finally:
            shutil.rmtree(case_root, ignore_errors=True)

    def test_main_log_rotation_threshold(self) -> None:
        self.sb.write(self.sb.target("main.py"), "# fixture\n")
        log = self.sb.data("info.log")
        original = "log-payload\n"
        self.sb.write(log, original)
        rotated = self.run_cmd(
            "main",
            "start",
            env_overrides={"GYP_STAT_SIZE": "10485761", "GYP_PORT_MODE": "open-after:1"},
        )
        self.assertEqual(rotated.returncode, 0)
        mv_calls = rotated.call_args("mv")
        self.assertIn(
            ("-f", harness.to_posix(log), harness.to_posix(self.sb.data("info.log.1"))),
            mv_calls,
        )
        self.assert_file_equals(self.sb.data("info.log.1"), original)

        for size in ("10485760", "10485759"):
            with self.subTest(size=size):
                case_root = self.base / f"main_rotate_{size}"
                shutil.rmtree(case_root, ignore_errors=True)
                sb = Sandbox(case_root, self.stubs.path, self.stubs.env_file)
                try:
                    sb.write(sb.target("main.py"), "# fixture\n")
                    sb.write(sb.data("info.log"), original)
                    result = sb.run(
                        "main",
                        "start",
                        env_overrides={"GYP_STAT_SIZE": size, "GYP_PORT_MODE": "open-after:1"},
                    )
                    self.assertEqual(result.returncode, 0)
                    self.assertEqual(result.call_args("mv"), [])
                    self.assertFalse(sb.data("info.log.1").exists())
                finally:
                    shutil.rmtree(case_root, ignore_errors=True)

    def test_main_stop_kills_pid_and_uses_narrow_patterns(self) -> None:
        pid = "424242"
        self.sb.write(self.sb.data("app.pid"), pid + "\n")
        pid_file = harness.to_posix(self.sb.data("app.pid"))
        result = self.run_cmd("main", "stop")
        self.assertEqual(result.returncode, 0)
        self.assertIn("服务已停止", result.stdout)
        expected: list[tuple[str, ...]] = [("kill", "-0", pid), ("kill", "-TERM", pid)]
        for _ in range(5):
            expected += [("kill", "-0", pid), ("sleep", "0.5")]
        expected += [("kill", "-0", pid), ("kill", "-9", pid)]
        expected += MAIN_STOP_TAIL_TEMPLATE
        expected += [("rm", "-f", pid_file)]
        self.assert_exact_sequence(result, expected)
        self.assertFalse(self.sb.data("app.pid").exists())

    def test_main_stop_breaks_when_process_exits_on_term(self) -> None:
        pid = "777777"
        self.sb.write(self.sb.data("app.pid"), pid + "\n")
        pid_file = harness.to_posix(self.sb.data("app.pid"))
        result = self.run_cmd("main", "stop", env_overrides={"GYP_KILL_MODE": "dies_on_term"})
        self.assertEqual(result.returncode, 0)
        expected: list[tuple[str, ...]] = [
            ("kill", "-0", pid),
            ("kill", "-TERM", pid),
            ("kill", "-0", pid),  # loop check breaks immediately
            ("kill", "-0", pid),  # post-loop check skips kill -9
        ]
        expected += MAIN_STOP_TAIL_TEMPLATE
        expected += [("rm", "-f", pid_file)]
        self.assert_exact_sequence(result, expected)
        self.assertNotIn(("kill", "-9", pid), self.events_only(result, ("kill",)))

    def test_main_stop_dead_pid_and_missing_pid_file(self) -> None:
        pid = "888888"
        self.sb.write(self.sb.data("app.pid"), pid + "\n")
        pid_file = harness.to_posix(self.sb.data("app.pid"))
        dead = self.run_cmd("main", "stop", env_overrides={"GYP_KILL0_RC": "1"})
        self.assertEqual(dead.returncode, 0)
        expected: list[tuple[str, ...]] = [("kill", "-0", pid)]
        expected += MAIN_STOP_TAIL_TEMPLATE
        expected += [("rm", "-f", pid_file)]
        self.assert_exact_sequence(dead, expected)

        case_root = self.base / "main_stop_no_pidfile"
        shutil.rmtree(case_root, ignore_errors=True)
        sb = Sandbox(case_root, self.stubs.path, self.stubs.env_file)
        try:
            result = sb.run("main", "stop")
            self.assertEqual(result.returncode, 0)
            self.assertEqual(result.call_args("kill"), [])
            self.assertEqual(
                self.events_only(result, ("pkill", "fuser", "sleep")),
                list(MAIN_STOP_TAIL_TEMPLATE),
            )
            self.assertIn(
                ("-f", harness.to_posix(sb.data("app.pid"))),
                result.call_args("rm"),
            )
        finally:
            shutil.rmtree(case_root, ignore_errors=True)

    def test_main_restart_stops_then_starts(self) -> None:
        pid = "515151"
        self.sb.write(self.sb.data("app.pid"), pid + "\n")
        self.sb.write(self.sb.target("main.py"), "# fixture\n")
        result = self.run_cmd(
            "main",
            "restart",
            env_overrides={"GYP_PORT_MODE": "open-after:1", "GYP_KILL0_RC": "1"},
        )
        self.assertEqual(result.returncode, 0)
        self.assertIn("服务启动成功", result.stdout)
        seq = [e.tool for e in result.events]
        first_pkill = seq.index("pkill")
        first_probe = next(i for i, e in enumerate(result.events) if e.tool == "python3_event")
        first_nohup = seq.index("nohup")
        restart_sleep = [
            i
            for i, e in enumerate(result.events)
            if e.tool == "sleep" and e.args == ("1",)
        ]
        self.assertTrue(restart_sleep, f"restart must sleep 1 between stop and start: {result.events!r}")
        self.assertLess(first_pkill, restart_sleep[0])
        self.assertLess(restart_sleep[0], first_probe)
        self.assertLess(first_probe, first_nohup)
        self.assert_probes_only_8998(result, minimum=2)

    def test_main_start_oss2_pip_guard(self) -> None:
        self.sb.write(self.sb.target("main.py"), "# fixture\n")
        guarded = self.run_cmd(
            "main",
            "start",
            env_overrides={
                "GYP_PORT_MODE": "open-after:1",
                "GYP_OSS2_RC": "1",
                "GYP_PGREP_RC": "0",
            },
        )
        self.assertEqual(guarded.returncode, 0)
        self.assertIn(("-f", "pip install oss2"), guarded.call_args("pgrep"))
        self.assertEqual(
            [n for n in guarded.call_args("nohup") if "pip install oss2" in " ".join(n)],
            [],
        )
        launch = self.run_cmd(
            "main",
            "start",
            env_overrides={
                "GYP_PORT_MODE": "open-after:1",
                "GYP_OSS2_RC": "1",
                "GYP_PGREP_RC": "1",
            },
        )
        self.assertEqual(launch.returncode, 0)
        pip_launches = [n for n in launch.call_args("nohup") if "pip install oss2" in " ".join(n)]
        self.assertEqual(len(pip_launches), 1)
        joined = " ".join(pip_launches[0])
        self.assertIn("https://pypi.org/simple", joined)
        self.assertIn("https://mirrors.aliyun.com/pypi/simple", joined)

    # ------------------------------------------------------------------
    # uninstall / no-op scripts
    # ------------------------------------------------------------------
    def test_uninstall_init_stop_sequence_and_systemctl(self) -> None:
        result = self.run_cmd("uninstall_init")
        self.assertEqual(result.returncode, 0)
        self.assert_exact_sequence(result, UNINSTALL_INIT_STOP)
        self.assertEqual(result.call_args("kill"), [])

    def test_uninstall_preserves_appdata_and_target(self) -> None:
        self.check_uninstall_retention(CMD_DIR / "uninstall_init")
        result = self.run_cmd("uninstall_callback")
        self.assertEqual(result.returncode, 0)
        for rel in (
            ("config.json",),
            ("config.json.bak",),
            ("info.log",),
            ("app.pid",),
            ("downloads", "keep.txt"),
        ):
            self.assertTrue(self.sb.data(*rel).exists(), f"uninstall_callback removed {rel}")
        self.assert_file_equals(self.sb.target("ui", "config"), "ui-config\n")

    def test_other_lifecycle_scripts_are_noop_exit_zero(self) -> None:
        for name in ("config_callback", "config_init", "install_init", "uninstall_callback"):
            with self.subTest(script=name):
                case_root = self.base / f"noop_{name}"
                shutil.rmtree(case_root, ignore_errors=True)
                sb = Sandbox(case_root, self.stubs.path, self.stubs.env_file)
                try:
                    result = sb.run(name)
                    self.assertEqual(result.returncode, 0)
                    self.assertEqual(result.stdout, "")
                    self.assertEqual(result.stderr, "")
                    self.assertEqual(result.events, [])
                finally:
                    shutil.rmtree(case_root, ignore_errors=True)

    # ------------------------------------------------------------------
    # negative controls: inject fault -> assertion must catch -> restore passes
    # ------------------------------------------------------------------
    def test_negative_control_upgrade_callback_missing_bak_rescue(self) -> None:
        original_repo = (CMD_DIR / "upgrade_callback").read_bytes()
        copy_path, original = harness.copy_script(
            "upgrade_callback",
            self.sb.root / "mut_scripts" / "upgrade_callback",
            replace=(
                'if [ ! -s "${DATA_DIR}/config.json" ] && [ -s "${DATA_DIR}/config.json.bak" ]; then\n'
                '    cp -f "${DATA_DIR}/config.json.bak" "${DATA_DIR}/config.json" 2>/dev/null || true\n'
                "fi\n",
                "",
            ),
        )
        with self.assertRaises(AssertionError):
            self.check_upgrade_callback_restores(copy_path)
        harness.restore_script(copy_path, original)
        self.check_upgrade_callback_restores(copy_path)
        self.assertEqual((CMD_DIR / "upgrade_callback").read_bytes(), original_repo)

    def test_negative_control_upgrade_init_missing_strm_detection(self) -> None:
        original_repo = (CMD_DIR / "upgrade_init").read_bytes()
        copy_path, original = harness.copy_script(
            "upgrade_init",
            self.sb.root / "mut_scripts" / "upgrade_init",
            replace=(
                '|"strm_config"',
                "",
            ),
        )
        with self.assertRaises(AssertionError):
            self.check_upgrade_init_strm_detection(copy_path)
        harness.restore_script(copy_path, original)
        self.check_upgrade_init_strm_detection(copy_path)
        self.assertEqual((CMD_DIR / "upgrade_init").read_bytes(), original_repo)

    def test_negative_control_wrong_stop_port(self) -> None:
        original_repo = (CMD_DIR / "upgrade_init").read_bytes()
        copy_path, original = harness.copy_script(
            "upgrade_init",
            self.sb.root / "mut_scripts" / "upgrade_init_port",
            replace=("fuser -k 8998/tcp", "fuser -k 8999/tcp"),
        )
        with self.assertRaises(AssertionError):
            self.check_upgrade_init_stop_sequence(copy_path)
        harness.restore_script(copy_path, original)
        self.check_upgrade_init_stop_sequence(copy_path)
        self.assertEqual((CMD_DIR / "upgrade_init").read_bytes(), original_repo)

    def test_negative_control_unscoped_pkill_pattern(self) -> None:
        original_repo = (CMD_DIR / "uninstall_init").read_bytes()
        copy_path, original = harness.copy_script(
            "uninstall_init",
            self.sb.root / "mut_scripts" / "uninstall_init",
            replace=(
                'pkill -u guangyapan -f main.py 2>/dev/null || true',
                'pkill -f main.py 2>/dev/null || true',
            ),
        )
        self.assertEqual(stop_lines(CMD_DIR / "uninstall_init"), STOP_LINES["uninstall_init"])
        with self.assertRaises(AssertionError):
            self.assertEqual(stop_lines(copy_path), STOP_LINES["uninstall_init"])
        harness.restore_script(copy_path, original)
        self.assertEqual(stop_lines(copy_path), STOP_LINES["uninstall_init"])
        self.assertEqual((CMD_DIR / "uninstall_init").read_bytes(), original_repo)

    def test_negative_control_main_port_drift(self) -> None:
        original_repo = (CMD_DIR / "main").read_bytes()
        copy_path, original = harness.copy_script(
            "main",
            self.sb.root / "mut_scripts" / "main_port",
            replace=("APP_PORT=8998", "APP_PORT=9000"),
        )
        with self.assertRaises(AssertionError):
            self.check_main_probe_port_8998(copy_path)
        harness.restore_script(copy_path, original)
        self.check_main_probe_port_8998(copy_path)
        self.assertEqual((CMD_DIR / "main").read_bytes(), original_repo)

    def test_negative_control_uninstall_deletes_appdata(self) -> None:
        original_repo = (CMD_DIR / "uninstall_init").read_bytes()
        copy_path, original = harness.copy_script(
            "uninstall_init",
            self.sb.root / "mut_scripts" / "uninstall_init_rm",
            replace=(
                "exit 0\n",
                'rm -rf "${TRIM_PKGVAR}" 2>/dev/null || true\nexit 0\n',
            ),
        )
        with self.assertRaises(AssertionError):
            self.check_uninstall_retention(copy_path)
        harness.restore_script(copy_path, original)
        # Fresh sentinel state after the destructive fault run.
        self.sb.write(self.sb.data("config.json"), harness.user_config("KEEP"))
        self.sb.write(self.sb.data("config.json.bak"), harness.user_config("KEEP-BAK"))
        self.sb.write(self.sb.data("info.log"), "keep-me-sentinel\n")
        self.sb.write(self.sb.data("app.pid"), "12345\n")
        self.sb.write(self.sb.data("downloads", "keep.txt"), "keep-me-sentinel\n")
        self.sb.write(self.sb.target("ui", "config"), "ui-config\n")
        self.check_uninstall_retention(copy_path)
        self.assertEqual((CMD_DIR / "uninstall_init").read_bytes(), original_repo)

    def test_negative_control_install_missing_chmod_600(self) -> None:
        original_repo = (CMD_DIR / "install_callback").read_bytes()
        copy_path, original = harness.copy_script(
            "install_callback",
            self.sb.root / "mut_scripts" / "install_callback_chmod",
            replace=(
                'chmod 600 "${DATA_DIR}/config.json" "${DATA_DIR}/config.json.bak" 2>/dev/null || true\n',
                "",
            ),
        )
        with self.assertRaises(AssertionError):
            self.check_install_chmod_600(copy_path)
        harness.restore_script(copy_path, original)
        self.check_install_chmod_600(copy_path)
        self.assertEqual((CMD_DIR / "install_callback").read_bytes(), original_repo)

    def test_negative_control_log_rotation_threshold_drift(self) -> None:
        original_repo = (CMD_DIR / "main").read_bytes()
        copy_path, original = harness.copy_script(
            "main",
            self.sb.root / "mut_scripts" / "main_rotate",
            replace=("10485760", "104857600"),
        )
        with self.assertRaises(AssertionError):
            self.check_main_rotation_threshold(copy_path)
        # Fresh log fixture for the restored baseline check.
        log = self.sb.data("info.log")
        self.sb.write(log, "x" * 32)
        if self.sb.data("info.log.1").exists():
            self.sb.data("info.log.1").unlink()
        harness.restore_script(copy_path, original)
        self.check_main_rotation_threshold(copy_path)
        self.assertEqual((CMD_DIR / "main").read_bytes(), original_repo)


if __name__ == "__main__":
    unittest.main()
