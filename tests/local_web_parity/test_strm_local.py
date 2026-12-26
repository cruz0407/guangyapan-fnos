"""D9 STRM local interface + pure helper parity judge.

Two layers:
1. HTTP legacy contract for the local-only STRM routes (config/status, disabled
   gateway, clear-cache, clear-files volume guard).  No cloud login and an
   outbound network guard is active; cloud sync is intentionally not triggered.
2. A zero-dependency probe compiled from ``src/strm/mod.rs`` compared against
   the real sealed legacy Python helpers extracted from ``a422a06`` plus the
   documented ``checked_*`` path-traversal guards.  The probe lives in a temp
   dir and never modifies the repository or contacts the network.
"""

# ruff: noqa: S101, S603

import ast
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from typing import Any, cast

_HERE = os.path.dirname(os.path.abspath(__file__))
if _HERE not in sys.path:
    sys.path.insert(0, _HERE)

from harness import (  # noqa: E402
    REPO_ROOT,
    MockNetworkGuard,
    base_config,
    make_temp_dir,
    start_server,
)


def _is_rust_target():
    """True when the local-web target is the Rust binary, not sealed legacy."""
    exe = (
        os.environ.get("LOCAL_WEB_TARGET_EXE")
        or os.environ.get("REMAINING_TARGET_EXE")
        or os.environ.get("PARITY_TARGET_EXE")
        or ""
    )
    return bool(exe) and "python" not in os.path.basename(exe).lower()


STRM_DEFAULT_KEYS = {
    "enabled",
    "base_url",
    "output_dir",
    "cloud_parent_id",
    "cloud_folder_path",
    "download_subtitles",
    "download_metadata",
    "overwrite",
    "clean_orphans",
    "auto_sync_offline",
    "schedule_interval_min",
    "use_proxy",
}


class StrmLocalHttpParityTest(unittest.TestCase):
    def setUp(self):
        self.tmp = make_temp_dir(self, prefix="gyp-d9-strm-")
        self.guard = MockNetworkGuard().start()
        self.addCleanup(self.guard.stop)

    def start(self, **overrides):
        cfg = base_config(self.tmp, **overrides)
        return start_server(self, self.tmp, guard=self.guard, config=cfg)

    def test_strm_config_status_merge_persist_and_disable_safety(self):
        out_dir = os.path.join(self.tmp, "strm-out")
        server = self.start()
        cfg = server.request("GET", "/api/strm/config")
        status = server.request("GET", "/api/strm/status")
        self.assertEqual(cfg.status, 200)
        self.assertEqual(status.status, 200)
        payload = cfg.json
        for key in ("config", "detected_ip", "cache_count", "total_hits", "status"):
            self.assertIn(key, payload)
        self.assertEqual(set(payload["config"].keys()), STRM_DEFAULT_KEYS)
        self.assertEqual(payload["config"], status.json["config"])
        self.assertEqual(payload["config"]["cloud_folder_path"], "全部文件")
        expected_default = not _is_rust_target()
        self.assertIs(
            payload["config"]["enabled"],
            expected_default,
            "enabled defaults off on Rust and stays legacy-true on the sealed baseline",
        )
        self.assertEqual(payload["status"]["status"], "idle")
        self.assertIs(payload["status"]["running"], False)

        saved = server.request(
            "POST",
            "/api/strm/config",
            body={
                "base_url": "http://nas.test:8998/",
                "output_dir": out_dir.replace("\\", "/") + "/",
                "cloud_parent_id": "root-1",
                "cloud_folder_path": "",
                "download_subtitles": False,
                "download_metadata": True,
                "overwrite": False,
                "clean_orphans": True,
                "auto_sync_offline": False,
                "schedule_interval_min": -3,
                "use_proxy": True,
            },
        )
        self.assertEqual(saved.status, 200)
        self.assertIs(saved.json["success"], True)
        conf = saved.json["config"]
        self.assertEqual(conf["base_url"], "http://nas.test:8998")
        self.assertEqual(conf["output_dir"], out_dir.replace("\\", "/"))
        self.assertEqual(conf["cloud_folder_path"], "全部文件")
        self.assertIs(conf["download_subtitles"], False)
        self.assertIs(conf["download_metadata"], True)
        self.assertIs(conf["overwrite"], False)
        self.assertIs(conf["clean_orphans"], True)
        self.assertIs(conf["auto_sync_offline"], False)
        self.assertEqual(conf["schedule_interval_min"], 0)
        self.assertIs(conf["use_proxy"], True)
        self.assertTrue(os.path.isdir(out_dir), "output_dir must be created")
        persisted = server.read_config()["strm_config"]
        self.assertEqual(persisted["output_dir"], out_dir.replace("\\", "/"))
        self.assertEqual(persisted["cloud_parent_id"], "root-1")

        disabled = server.request("POST", "/api/strm/config", body={"enabled": False})
        self.assertEqual(disabled.status, 200)
        self.assertIs(disabled.json["config"]["enabled"], False)
        sync = server.request("POST", "/api/strm/sync", body={})
        self.assertEqual(sync.status, 200)
        self.assertIs(sync.json.get("started"), False)
        self.assertIn("已关闭", sync.json.get("error", ""))
        gw = server.request("GET", "/strm/f1/Movie.mp4")
        self.assertEqual(gw.status, 403)
        self.assertEqual(gw.json, {"error": "STRM 影视库与 302 网关已关闭"})
        self.assertEqual(gw.header("Access-Control-Allow-Origin"), chr(42))
        head = server.request("HEAD", "/strm/f1/Movie.mp4")
        self.assertEqual(head.status, 403)
        self.assertEqual(head.body, b"")
        self.assertEqual(head.header("Access-Control-Allow-Origin"), chr(42))
        self.assertEqual(self.guard.snapshot(), [], "local STRM routes must not call network")

    def test_strm_gateway_missing_fileid_clear_cache_and_volume_guard(self):
        out_dir = os.path.join(self.tmp, "strm-local").replace("\\", "/")
        server = self.start(
            strm_config={
                "enabled": True,
                "output_dir": out_dir,
                "base_url": "http://127.0.0.1:8998",
            }
        )
        os.makedirs(out_dir, exist_ok=True)
        keep = os.path.join(out_dir, "Movie.strm")
        with open(keep, "w", encoding="utf-8") as handle:
            handle.write("http://127.0.0.1:8998/strm/f1/Movie.mp4\n")

        missing = server.request("GET", "/strm/")
        self.assertEqual(missing.status, 400, "missing fileId must be rejected locally")
        self.assertEqual(missing.json, {"error": "Missing fileId for STRM stream"})
        self.assertEqual(missing.header("Access-Control-Allow-Origin"), chr(42))

        cleared = server.request("POST", "/api/strm/clear-cache")
        self.assertEqual(cleared.status, 200)
        self.assertEqual(cleared.json, {"success": True, "cleared": 0})

        # Non-/volN output dir must be refused before deleting any .strm file.
        refused = server.request("POST", "/api/strm/clear-files")
        self.assertEqual(refused.status, 400, "non-/volN output dir must be refused")
        self.assertIs(refused.json.get("ok"), False)
        self.assertTrue(os.path.isfile(keep), "clear-files must delete nothing")
        self.assertEqual(self.guard.snapshot(), [], "local STRM routes must not call network")


def _rust_literal(value):
    return json.dumps(value, ensure_ascii=False)


def _legacy_helpers():
    """Load the real legacy sanitizers from sealed ``a422a06``."""
    source = subprocess.run(
        ["git", "show", "a422a06:guangyapan/web_server.py"],
        cwd=str(REPO_ROOT),
        capture_output=True,
        text=True,
        encoding="utf-8",
        check=True,
    ).stdout
    tree = ast.parse(source)
    wanted = {}
    for node in ast.walk(tree):
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)) and node.name in (
            "sanitize_fs_name",
            "_sanitize_cloud_folder_name",
        ):
            segment = ast.get_source_segment(source, node)
            wanted[node.name] = segment
    missing = {"sanitize_fs_name", "_sanitize_cloud_folder_name"} - set(wanted)
    if missing:
        raise AssertionError(f"sealed legacy functions missing: {sorted(missing)}")
    ns: dict[str, Any] = {"re": re}
    exec(wanted["sanitize_fs_name"], ns)  # noqa: S102
    exec(wanted["_sanitize_cloud_folder_name"], ns)  # noqa: S102
    sanitize_fn = cast(Any, ns["sanitize_fs_name"])
    cloud_fn = cast(Any, ns["_sanitize_cloud_folder_name"])
    return sanitize_fn, cloud_fn


class StrmHelperProbeTest(unittest.TestCase):
    """Compile src/strm/mod.rs into a temp probe and compare with legacy."""

    def test_strm_pure_helpers_match_legacy_and_guard_traversal(self):
        rustc = shutil.which("rustc") or shutil.which("rustc.exe")
        if not rustc:
            self.skipTest("rustc is not available to build the local STRM probe")
        mod_path = REPO_ROOT / "src" / "strm" / "mod.rs"
        if not mod_path.is_file():
            self.skipTest("src/strm/mod.rs is not present in this checkout")

        sanitize_cases = [
            "",
            "a/b:c\\d",
            "  ..  ",
            "a\u3000b",
            "保险箱",
            ".",
            "..",
            "a*b?\"<>|",
            "   ",
            "caf\u00e9_2024.mkv",
        ]
        cloud_cases = [
            "",
            " . ",
            "  ..a/b:c*?\"<>|d..  ",
            "任务: 2024",
            "a b" * 80,
            "保险箱",
        ]
        legacy_sanitize, legacy_cloud = _legacy_helpers()

        lines = [
            "#[path = " + _rust_literal(str(mod_path)) + "] mod strm;",
            "fn main() {",
        ]
        for index, value in enumerate(sanitize_cases):
            lines.append(
                f'    println!("S{index}\\t{{}}", strm::sanitize_fs_name({_rust_literal(value)}));'
            )
        for index, value in enumerate(cloud_cases):
            lines.append(
                f'    println!("C{index}\\t{{}}", strm::sanitize_cloud_folder_name({_rust_literal(value)}));'
            )
        lines.extend(
            [
                '    println!("G0\\t{}", strm::is_within_root("/vol1/1000/strm", "/vol1/1000/strm/../outside"));',
                '    println!("G1\\t{}", strm::checked_local_join("/vol1/1000/strm", "..").is_err());',
                '    println!("G2\\t{}", strm::checked_local_join("/vol1/1000/strm", ".").is_err());',
                '    println!("G3\\t{}", strm::checked_local_join("/vol1/1000/strm", "剧集:2024").unwrap_or_default());',
                '    println!("G4\\t{}", strm::checked_child_dir("/vol1/1000/strm", "/vol1/1000/strm", "..").is_err());',
                '    println!("G5\\t{}", strm::validate_strm_output_dir("/vol1/1000/strm").unwrap_or_default());',
                '    println!("G6\\t{}", strm::validate_strm_output_dir("/vol1/1000").is_err());',
                '    println!("G7\\t{}", strm::validate_strm_output_dir("/volx/1000/strm").is_err());',
                '    println!("G8\\t{}", strm::validate_strm_output_dir("relative/dir").is_err());',
                '    println!("G9\\t{}", strm::is_within_root("/vol1/1000/strm", "/vol1/1000/strm/link/file"));',
                '    println!("F0\\t{}", strm::file_id_from_strm_request("/strm/f1/Movie.mp4", None).unwrap_or_default());',
                '    println!("F1\\t{}", strm::file_id_from_strm_request("/strm//x", Some(" q1 ")).unwrap_or_default());',
                '    println!("F2\\t{}", strm::file_id_from_strm_request("/strm/", None).is_err());',
                "}",
            ]
        )
        tmp = tempfile.mkdtemp(prefix="gyp-d9-strm-probe-")
        try:
            main_rs = Path(tmp) / "main.rs"
            probe_exe = Path(tmp) / (
                "probe.exe" if os.name == "nt" else "probe"
            )
            main_rs.write_text("\n".join(lines) + "\n", encoding="utf-8")
            build = subprocess.run(
                [rustc, "--edition=2024", str(main_rs), "-o", str(probe_exe)],
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
            )
            self.assertEqual(
                build.returncode,
                0,
                f"STRM probe failed to compile: {build.stderr[-2000:]}",
            )
            run = subprocess.run(
                [str(probe_exe)],
                capture_output=True,
                text=True,
                encoding="utf-8",
            )
            self.assertEqual(run.returncode, 0, run.stderr)
        finally:
            shutil.rmtree(tmp, ignore_errors=True)
        observed = dict(
            line.split("\t", 1) for line in run.stdout.splitlines() if "\t" in line
        )
        for index, value in enumerate(sanitize_cases):
            self.assertEqual(
                observed[f"S{index}"],
                legacy_sanitize(value),
                f"sanitize_fs_name mismatch for {value!r}",
            )
        for index, value in enumerate(cloud_cases):
            self.assertEqual(
                observed[f"C{index}"],
                legacy_cloud(value),
                f"sanitize_cloud_folder_name mismatch for {value!r}",
            )
        self.assertEqual(observed["G0"], "false", "lexical .. escape must be outside")
        self.assertEqual(observed["G1"], "true", "checked_local_join must reject ..")
        self.assertEqual(observed["G2"], "true", "checked_local_join must reject .")
        self.assertEqual(
            observed["G3"], "/vol1/1000/strm/剧集_2024", "normal component mapping"
        )
        self.assertEqual(observed["G4"], "true", "checked_child_dir must reject ..")
        self.assertEqual(observed["G5"], "/vol1/1000/strm")
        self.assertEqual(observed["G6"], "true", "too shallow volume path rejected")
        self.assertEqual(observed["G7"], "true", "non-numeric vol suffix rejected")
        self.assertEqual(observed["G8"], "true", "relative output dir rejected")
        self.assertEqual(
            observed["G9"],
            "true",
            "lexical guard does not resolve symlinks (documented limitation)",
        )
        self.assertEqual(observed["F0"], "f1")
        self.assertEqual(observed["F1"], "q1")
        self.assertEqual(observed["F2"], "true")
        # Negative control for the probe itself: a temp mutated copy that drops
        # the '.'/'..' rejection must make the guard assertion fail.
        self._assert_mutation_detected(rustc, mod_path)

    def _assert_mutation_detected(self, rustc, mod_path):
        source = mod_path.read_text(encoding="utf-8")
        needle = "'/' | '\\\\' | ':' | '\\0' => replaced.push('_'),"
        self.assertIn(needle, source, "expected sanitize_fs_name match arm")
        mutated = source.replace(
            needle, "'/' | '\\\\' | '\\0' => replaced.push('_'),"
        )
        tmp = tempfile.mkdtemp(prefix="gyp-d9-strm-mut-")
        try:
            mod_copy = Path(tmp) / "mod.rs"
            mod_copy.write_text(mutated, encoding="utf-8")
            main_rs = Path(tmp) / "main.rs"
            exe = Path(tmp) / ("probe.exe" if os.name == "nt" else "probe")
            main_rs.write_text(
                "#[path = "
                + _rust_literal(str(mod_copy))
                + '] mod strm;\nfn main() { println!("{}", strm::sanitize_fs_name("a/b:c")); }\n',
                encoding="utf-8",
            )
            build = subprocess.run(
                [rustc, "--edition=2024", str(main_rs), "-o", str(exe)],
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
            )
            self.assertEqual(build.returncode, 0, build.stderr[-1000:])
            run = subprocess.run(
                [str(exe)], capture_output=True, text=True, encoding="utf-8"
            )
            self.assertNotEqual(
                run.stdout.strip(),
                "a_b_c",
                "mutated sanitizer must be caught by the legacy comparison (negative control hit)",
            )
            self.assertEqual(run.stdout.strip(), "a_b:c")
        finally:
            shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    unittest.main()
