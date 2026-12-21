"""Unittest suite for Rust FPK packager parity and contract enforcement."""

from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from . import contract, harness
from .run_negative_controls import run_all as run_negative_controls


class PackagingParityTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls._temp = tempfile.TemporaryDirectory(prefix="gyp_pkg_parity_")
        cls.work = Path(cls._temp.name)
        cls.fixture = harness.make_fixture(cls.work / "fixture")
        harness.ensure_packager_binary()

    @classmethod
    def tearDownClass(cls) -> None:
        cls._temp.cleanup()

    def assert_result(self, result: dict) -> None:
        errors = result.get("errors") or []
        self.assertTrue(result.get("ok"), "\n".join(str(item) for item in errors))

    def test_legacy_parity_x86_64(self) -> None:
        self.assert_result(
            contract.check_legacy_arch(self.fixture, "x86_64", self.work / "parity_x86")
        )

    def test_legacy_parity_arm(self) -> None:
        self.assert_result(
            contract.check_legacy_arch(self.fixture, "arm", self.work / "parity_arm")
        )

    def test_lf_normalization_with_crlf_inputs(self) -> None:
        self.assert_result(
            contract.check_crlf_parity(self.fixture, self.work / "crlf")
        )

    def test_rust_profile_contract_x86_64(self) -> None:
        self.assert_result(
            contract.check_rust_profile(
                self.fixture, "x86_64", self.work / "rust_x86"
            )
        )

    def test_rust_profile_contract_arm(self) -> None:
        self.assert_result(
            contract.check_rust_profile(self.fixture, "arm", self.work / "rust_arm")
        )

    def test_rust_profile_requires_binary(self) -> None:
        result = harness.build_new(
            self.fixture,
            "x86_64",
            self.work / "missing_binary_out",
            profile="rust",
            scripts=harness.RUST_CMD_DIR,
            check=False,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("--binary", result.stderr)

    def test_missing_payload_source_fails_loudly(self) -> None:
        broken = harness.copy_fixture(self.fixture, self.work / "broken_source")
        (broken / "guangyapan" / "web_server.py").unlink()
        result = harness.build_new(
            broken,
            "x86_64",
            self.work / "broken_source_out",
            app_tgz_out=self.work / "broken_source_out" / "app.tgz",
            check=False,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("web_server.py", result.stderr)

    def test_missing_icon_fails_loudly(self) -> None:
        broken = harness.copy_fixture(self.fixture, self.work / "broken_icon")
        (broken / "icon.png").unlink()
        result = harness.build_new(
            broken,
            "x86_64",
            self.work / "broken_icon_out",
            app_tgz_out=self.work / "broken_icon_out" / "app.tgz",
            check=False,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("icon", result.stderr.lower())

    def test_deterministic_output(self) -> None:
        self.assert_result(
            contract.check_determinism(self.fixture, "x86_64", self.work / "det")
        )

    def test_config_json_never_bundled(self) -> None:
        self.assert_result(
            contract.check_config_json_absent(self.fixture, self.work / "secrets")
        )

    def test_arch_all_matches_individual_builds(self) -> None:
        self.assert_result(contract.check_arch_all(self.fixture, self.work / "all"))

    def test_negative_controls_catch_faults(self) -> None:
        report = run_negative_controls(self.work / "negative_controls")
        self.assertTrue(
            report["ok"],
            f"some negative controls were missed: {report}",
        )
        self.assertGreaterEqual(len(report["comparator_controls"]), 10)
        self.assertGreaterEqual(len(report["packager_controls"]), 5)


if __name__ == "__main__":
    unittest.main()
