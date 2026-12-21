"""OSS physical upload judge - completion poll (get_info_by_task_id) contract.

Behavior IDs: OSS-13..OSS-17 (see README.md).
"""

# ruff: noqa: S101, S105, S106, S108, S324, SIM117, UP031
# pyright: reportAttributeAccessIssue=false, reportOptionalCall=false, reportIncompatibleMethodOverride=false, reportOptionalSubscript=false, reportArgumentType=false, reportOptionalMemberAccess=false, reportGeneralTypeIssues=false, reportUnknownMemberType=false, reportUnknownVariableType=false, reportUnknownParameterType=false, reportUnknownArgumentType=false, reportMissingParameterType=false, reportIndexIssue=false

import os
import sys
import threading
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from harness import OssParityBase  # noqa: E402


class PollContractTests(OssParityBase):
    def _upload_small(self, seed, cancel_event=None):
        path, info = self.make_file("data/%s.bin" % seed, 4096, seed)
        return self.upload(path, custom_name="%s.bin" % seed, cancel_event=cancel_event), info

    def test_OSS_13_poll_code_147_and_empty_data_retry_until_fileid(self):
        self.cloud.poll_responses = [
            {"code": 147, "msg": "pending"},
            {"code": 0, "data": {}},
            {
                "code": 0,
                "data": {"fileId": "file-after-retry", "fileName": "Retry.bin", "fileSize": 4096},
            },
        ]
        result, _info = self._upload_small("oss13")
        self.assertEqual(result["fileId"], "file-after-retry",
                         "OSS-13: poll must retry code 147 and missing fileId until fileId appears")
        self.assertEqual(
            len(self.cloud.calls("/userres/v1/file/get_info_by_task_id")), 3,
            "OSS-13: expected exactly three poll attempts",
        )
        self.assertEqual(self.fake_time.sleeps, [1, 1, 1],
                         "OSS-13: every poll attempt must sleep 1s before its request")
        self.assertEqual(
            self.cloud.paths(),
            [
                "/userres/v2/get_res_center_token",
                "/userres/v1/check_can_flash_upload",
                "/userres/v1/file/get_info_by_task_id",
                "/userres/v1/file/get_info_by_task_id",
                "/userres/v1/file/get_info_by_task_id",
            ],
            "OSS-13: full cloud call order mismatch",
        )
        self.assertEqual(
            [e["stage"] for e in self.progress].count("verifying"), 1,
            "OSS-13: verifying emitted once before polling",
        )

    def test_OSS_14_poll_nonzero_error_raises_after_bytes_uploaded(self):
        self.cloud.poll_responses = [{"code": 148, "msg": "verify failed"}]
        path, _info = self.make_file("data/oss14.bin", 4096, "oss14")
        with self.assertRaises(RuntimeError) as ctx:
            self.upload(path)
        self.assertEqual(
            str(ctx.exception), "Upload verification failed with code 148: verify failed",
            "OSS-14: non-zero non-147 poll code must raise the exact legacy RuntimeError",
        )
        self.assertEqual(
            len(self.cloud.calls("/userres/v1/file/get_info_by_task_id")), 1,
            "OSS-14: non-zero poll code must not retry",
        )
        self.assertEqual(self.fake_time.sleeps, [1],
                         "OSS-14: failed poll still slept once before the request")
        self.assertIsNotNone(self.oss.object_for("objects/obj-1.bin"),
                             "OSS-14: OSS bytes were already uploaded before verification failed")

    def test_OSS_15_poll_timeout_after_exactly_30_attempts(self):
        self.cloud.poll_handler = lambda body, index, headers: (200, {"code": 0, "data": {}})
        path, _info = self.make_file("data/oss15.bin", 1024, "oss15")
        with self.assertRaises(TimeoutError) as ctx:
            self.upload(path)
        self.assertEqual(
            str(ctx.exception), "Timed out polling upload completion for task task-1",
            "OSS-15: timeout error must match legacy message and task id",
        )
        self.assertEqual(
            len(self.cloud.calls("/userres/v1/file/get_info_by_task_id")), 30,
            "OSS-15: poll timeout must occur after exactly 30 attempts",
        )
        self.assertEqual(self.fake_time.sleeps, [1] * 30,
                         "OSS-15: poll must sleep 1s on each of 30 attempts")
        self.assertEqual(
            [e["stage"] for e in self.progress][-1], "verifying",
            "OSS-15: non-instant timeout ends after verifying, no completed stage",
        )

    def test_OSS_16_cancel_mid_poll_stops_before_next_request(self):
        event = threading.Event()

        def poll_handler(body, index, headers):
            if index == 0:
                event.set()
                return 200, {"code": 147, "msg": "pending"}
            return 200, {"code": 0, "data": {"fileId": "should-not-reach"}}

        self.cloud.poll_handler = poll_handler
        path, _info = self.make_file("data/oss16.bin", 1024, "oss16")
        with self.assertRaises(InterruptedError) as ctx:
            self.upload(path, cancel_event=event)
        self.assertEqual(str(ctx.exception), "上传任务已取消",
                         "OSS-16: cancel during poll must raise InterruptedError")
        self.assertEqual(
            len(self.cloud.calls("/userres/v1/file/get_info_by_task_id")), 1,
            "OSS-16: cancel after first pending poll must not issue a second poll",
        )
        self.assertEqual(self.fake_time.sleeps, [1],
                         "OSS-16: cancel takes effect at the next loop top before sleeping again")
        self.assertIsNotNone(self.oss.object_for("objects/obj-1.bin"),
                             "OSS-16: cancellation during poll does not undo uploaded OSS object")

    def test_OSS_17_falsy_fileid_values_do_not_complete_poll(self):
        self.cloud.poll_responses = [
            {"code": 0, "data": {"fileId": ""}},
            {"code": 0, "data": {"fileId": None}},
            {"code": 0, "data": {"fileId": "file-truthy"}},
        ]
        result, _info = self._upload_small("oss17")
        self.assertEqual(result["fileId"], "file-truthy",
                         "OSS-17: only a truthy data.fileId completes polling")
        self.assertEqual(
            len(self.cloud.calls("/userres/v1/file/get_info_by_task_id")), 3,
            "OSS-17: empty/None fileId responses must keep polling",
        )
        self.assertEqual(self.fake_time.sleeps, [1, 1, 1],
                         "OSS-17: every falsy fileId response causes another 1s wait")


if __name__ == "__main__":
    unittest.main()
