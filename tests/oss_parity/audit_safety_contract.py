"""Safety-delivery contract for OSS physical upload (explicit run, not default).

These are delivery requirements for the Rust rewrite, kept separate from the
legacy parity contract in ``test_*.py``.  The sealed legacy Python version is
known to fail SAFE-OSS-01..03; that failure is a recorded legacy risk baseline,
not a passing judge case.  SAFE-OSS-04 is a positive legacy check that physical
upload success is decided by the polled fileId, never by hashing/upload events.

Run explicitly from the repository root:

    PYTHONDONTWRITEBYTECODE=1 python -m unittest tests.oss_parity.audit_safety_contract -v
"""

# ruff: noqa: S101, S105, S106, S108, SIM117
# pyright: reportAttributeAccessIssue=false, reportOptionalCall=false, reportIncompatibleMethodOverride=false, reportOptionalSubscript=false, reportArgumentType=false, reportOptionalMemberAccess=false, reportGeneralTypeIssues=false, reportUnknownMemberType=false, reportUnknownVariableType=false, reportUnknownParameterType=false, reportUnknownArgumentType=false, reportMissingParameterType=false, reportIndexIssue=false

import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from harness import OssParityBase  # noqa: E402


class SafetyContractTests(OssParityBase):
    def test_SAFE_OSS_01_156_without_fileid_must_not_report_success(self):
        path, _info = self.make_file("data/safe-156.bin", 128, "safe01")
        self.cloud.token_response = {"code": 156, "data": {}}
        result, exc = self.upload_outcome(path)
        if exc is not None:
            self.assertIsNone(
                result,
                "SAFE-OSS-01: explicit rejection must not also return a success result",
            )
            stages = [e.get("stage") for e in self.progress]
            self.assertNotIn(
                "completed",
                stages,
                "SAFE-OSS-01: rejected 156 must not emit completed",
            )
        else:
            self.assertIsInstance(result, dict,
                                  "SAFE-OSS-01: returned result must be a mapping")
            self.assertTrue(
                result.get("fileId"),
                "SAFE-OSS-01: code 156 without data.fileId must not report success without a fileId",
            )
        self.assertEqual(
            self.cloud.paths(),
            ["/userres/v2/get_res_center_token"],
            "SAFE-OSS-01: code 156 without fileId must not call flash/OSS/poll",
        )
        self.assertEqual(self.oss.requests, [],
                         "SAFE-OSS-01: code 156 without fileId must not send OSS bytes")

    def test_SAFE_OSS_02_flash_completed_event_must_wait_for_poll_confirmation(self):
        path, _info = self.make_file("data/safe-flash.bin", 256, "safe02")
        self.cloud.flash_response = {"code": 0, "data": {"canFlashUpload": True}}
        stages_at_poll = []

        def poll_handler(body, index, headers):
            stages_at_poll.append([e["stage"] for e in self.progress])
            return 200, {"code": 0, "data": {"fileId": "file-safe-02"}}

        self.cloud.poll_handler = poll_handler
        result = self.upload(path)
        self.assertEqual(result.get("fileId"), "file-safe-02",
                         "SAFE-OSS-02: flash completion must return polled fileId")
        self.assertNotIn(
            "completed",
            stages_at_poll[0],
            "SAFE-OSS-02: completed must not be emitted before poll confirms fileId",
        )

    def test_SAFE_OSS_03_flash_poll_timeout_must_not_have_emitted_completed(self):
        path, _info = self.make_file("data/safe-flash-timeout.bin", 256, "safe03")
        self.cloud.flash_response = {"code": 0, "data": {"canFlashUpload": True}}
        self.cloud.poll_handler = lambda body, index, headers: (200, {"code": 0, "data": {}})
        with self.assertRaises(TimeoutError):
            self.upload(path)
        self.assertNotIn(
            "completed",
            [e["stage"] for e in self.progress],
            "SAFE-OSS-03: poll timeout must not have emitted completed/success for flash upload",
        )

    def test_SAFE_OSS_04_physical_timeout_raises_without_completed_success_event(self):
        path, _info = self.make_file("data/safe-physical-timeout.bin", 1024, "safe04")
        self.cloud.poll_handler = lambda body, index, headers: (200, {"code": 0, "data": {}})
        with self.assertRaises(TimeoutError):
            self.upload(path)
        self.assertIsNotNone(self.oss.object_for("objects/obj-1.bin"),
                             "SAFE-OSS-04: bytes may be uploaded before poll verification fails")
        self.assertNotIn(
            "completed",
            [e["stage"] for e in self.progress],
            "SAFE-OSS-04: physical upload timeout emits no completed/success event",
        )


if __name__ == "__main__":
    unittest.main()
