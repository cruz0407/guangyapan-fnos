"""Lifecycle script checks: trailing LF, safe stop matching and LF packaging."""

from __future__ import annotations

import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

from . import harness, reference

EXPECTED_SCRIPTS = [
    "config_callback",
    "config_init",
    "install_callback",
    "install_init",
    "main",
    "uninstall_callback",
    "uninstall_init",
    "upgrade_callback",
    "upgrade_init",
]

BASH = shutil.which("bash")


class LifecycleStaticTests(unittest.TestCase):
    def test_all_nine_scripts_end_with_single_lf_and_no_cr(self) -> None:
        actual = sorted(
            path.name for path in harness.RUST_CMD_DIR.iterdir() if path.is_file()
        )
        self.assertEqual(actual, sorted(EXPECTED_SCRIPTS))
        for name in EXPECTED_SCRIPTS:
            path = harness.RUST_CMD_DIR / name
            data = path.read_bytes()
            with self.subTest(script=name):
                self.assertTrue(data.endswith(b"\n"), f"{name} missing trailing LF")
                self.assertFalse(
                    data.endswith(b"\n\n"), f"{name} has extra trailing blank line"
                )
                self.assertNotIn(b"\r", data, f"{name} contains CR bytes")
                data.decode("utf-8")

    def test_no_broadcast_process_kill_or_fuser(self) -> None:
        for name in EXPECTED_SCRIPTS:
            text = (harness.RUST_CMD_DIR / name).read_text(encoding="utf-8")
            with self.subTest(script=name):
                self.assertNotIn("pkill", text)
                self.assertNotIn("fuser", text)

    def test_bash_syntax(self) -> None:
        if BASH is None:
            self.skipTest("bash not available")
        for name in EXPECTED_SCRIPTS:
            path = harness.RUST_CMD_DIR / name
            result = subprocess.run(
                [BASH, "-n", str(path)],
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
            )
            with self.subTest(script=name):
                self.assertEqual(
                    result.returncode,
                    0,
                    f"bash -n failed for {name}:\n{result.stderr}",
                )


class LifecycleBehaviorTests(unittest.TestCase):
    def test_isolated_start_stop_upgrade_uninstall_and_decoys(self) -> None:
        if BASH is None:
            self.skipTest("bash not available")
        if os.name == "nt":
            candidates = [
                harness.REPO_ROOT / "target" / "release" / "guangyapan-rs.exe",
                harness.REPO_ROOT / "target" / "release" / "guangyapan-rs",
            ]
            if not any(path.is_file() for path in candidates):
                self.skipTest(
                    "Windows lifecycle behavior test needs a built target/release/guangyapan-rs(.exe)"
                )
            mode = "real"
        else:
            mode = "mock"
        mode = os.environ.get("FPK_LIFECYCLE_SERVICE_MODE", mode)
        script = harness.REPO_ROOT / "tests" / "packaging_parity" / "lifecycle_stop_checks.sh"
        result = subprocess.run(
            [BASH, str(script), mode],
            cwd=str(harness.REPO_ROOT),
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=180,
        )
        output = f"{result.stdout}\n{result.stderr}"
        if result.returncode == 77:
            self.skipTest(output.strip())
        self.assertEqual(
            result.returncode,
            0,
            f"lifecycle checks failed (mode={mode}):\n{output}",
        )
        self.assertIn("RESULT: PASS", result.stdout)

    def test_packager_normalizes_crlf_lifecycle_scripts(self) -> None:
        harness.ensure_packager_binary()
        with tempfile.TemporaryDirectory(prefix="gyp_cmd_lf_") as temp_dir:
            work = Path(temp_dir)
            fixture = harness.make_fixture(work / "fixture")
            scripts_dir = fixture / "packaging" / "rust" / "cmd"
            scripts_dir.mkdir(parents=True, exist_ok=True)
            for name in EXPECTED_SCRIPTS:
                source = (harness.RUST_CMD_DIR / name).read_bytes()
                (scripts_dir / name).write_bytes(
                    source.replace(b"\n", b"\r\n")
                )
            binary = harness.make_fake_binary(work / "fake" / "guangyapan-rs")
            out_dir = work / "out"
            app_out = work / "app.tgz"
            harness.build_new(
                fixture,
                "x86_64",
                out_dir,
                profile="rust",
                app_tgz_out=app_out,
                binary=binary,
                scripts=scripts_dir,
            )
            view = reference.read_fpk(
                harness.fpk_path(
                    out_dir, harness.read_manifest_version(fixture, "rust"), "x86_64"
                )
            )
            for name in EXPECTED_SCRIPTS:
                expected = (
                    (harness.RUST_CMD_DIR / name)
                    .read_bytes()
                    .replace(b"\r\n", b"\n")
                    .replace(b"\r", b"\n")
                )
                packaged = view.outer_blobs.get(f"cmd/{name}", b"")
                with self.subTest(script=name):
                    self.assertTrue(packaged.endswith(b"\n"))
                    self.assertNotIn(b"\r", packaged)
                    self.assertEqual(packaged, expected)


if __name__ == "__main__":
    unittest.main()
