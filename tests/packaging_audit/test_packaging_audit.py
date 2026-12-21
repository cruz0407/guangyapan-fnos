"""Unittest wrapper for the B12 independent packaging audit."""

from __future__ import annotations

import json
import shutil
import unittest

from . import audit


class PackagingAuditTest(unittest.TestCase):
    def test_b12_independent_audit(self) -> None:
        if shutil.which("cargo") is None:
            self.skipTest("cargo is required to build packaging/fpk-packager")
        report = audit.run_audit()
        summary = json.dumps(report.get("summary", {}), ensure_ascii=False, indent=2)
        self.assertTrue(report.get("ok"), f"B12 audit failed:\n{summary}")
        controls = report.get("negative_controls", {})
        self.assertGreaterEqual(controls.get("total", 0), 25)
        self.assertEqual(
            controls.get("caught"), controls.get("total"), "negative control miss"
        )
        self.assertEqual(
            controls.get("restored_ok"),
            controls.get("restore_checked"),
            "negative control restore failure",
        )
        lifecycle = report.get("lifecycle", {})
        self.assertTrue(lifecycle.get("ok"), "lifecycle static assertions failed")
        self.assertTrue(
            lifecycle.get("behavior", {}).get("ok"),
            f"lifecycle behavior checks failed: {lifecycle.get('behavior')}",
        )
        self.assertGreaterEqual(
            lifecycle.get("behavior", {}).get("pass_count", 0), 40
        )
        lcontrols = report.get("lifecycle_negative_controls", {})
        self.assertGreaterEqual(lcontrols.get("total", 0), 8)
        self.assertEqual(
            lcontrols.get("caught"),
            lcontrols.get("total"),
            "lifecycle negative control miss",
        )
        self.assertEqual(
            lcontrols.get("restored_ok"),
            lcontrols.get("restore_checked"),
            "lifecycle negative control restore failure",
        )


if __name__ == "__main__":
    unittest.main()
