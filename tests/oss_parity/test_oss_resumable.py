"""OSS physical upload judge - >50MiB resumable branch and fallback contract.

Behavior IDs: OSS-30..OSS-35 (see README.md).

These tests prove what the legacy upload chain passes to ``oss2.resumable_upload``
and how it falls back; they use the injected fake SDK double, NOT the real
Aliyun oss2 implementation (real resume checkpoints / parallel parts remain
unverified, see README).
"""

# ruff: noqa: S101, S105, S106, S108, S324, SIM117, UP031
# pyright: reportAttributeAccessIssue=false, reportOptionalCall=false, reportIncompatibleMethodOverride=false, reportOptionalSubscript=false, reportArgumentType=false, reportOptionalMemberAccess=false, reportGeneralTypeIssues=false, reportUnknownMemberType=false, reportUnknownVariableType=false, reportUnknownParameterType=false, reportUnknownArgumentType=false, reportMissingParameterType=false, reportIndexIssue=false

import os
import sys
import threading
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from harness import OssParityBase  # noqa: E402

FIFTY_MIB = 50 * 1024 * 1024


class ResumableBranchTests(OssParityBase):
    def _make_big(self, name, size, seed):
        self.fake_oss.put_chunk_size = 8 * 1024 * 1024
        path, info = self.make_file("data/%s.bin" % name, size, seed)
        return path, info

    def test_OSS_30_over_50mib_delegates_to_oss2_resumable_upload(self):
        size = FIFTY_MIB + 1
        path, info = self._make_big("big-ok", size, "oss30")
        result = self.upload(path, custom_name="BigOk.bin")
        self.assertEqual(result.get("fileId"), "file-1",
                         "OSS-30: >50MiB resumable success continues to poll")
        self.assertEqual(
            self.cloud.paths(),
            [
                "/userres/v2/get_res_center_token",
                "/userres/v1/check_can_flash_upload",
                "/userres/v1/file/get_info_by_task_id",
            ],
            "OSS-30: >50MiB cloud call order mismatch",
        )
        self.assertEqual(
            self.fake_oss.ops(),
            ["StsAuth", "Bucket", "resumable_upload", "sdk_resumable_put"],
            "OSS-30: >50MiB unlimited upload must call oss2.resumable_upload, not put_object",
        )
        call = [c for c in self.fake_oss.calls if c["op"] == "resumable_upload"][0]
        self.assertEqual(call["key"], "objects/obj-1.bin",
                         "OSS-30: resumable_upload key must be token objectPath")
        self.assertEqual(call["filename"], path,
                         "OSS-30: resumable_upload must receive the local file path")
        self.assertEqual(call["num_threads"], 2,
                         "OSS-30: resumable_upload must request num_threads=2")
        self.assertEqual(call["kwargs"], {},
                         "OSS-30: no unexpected extra kwargs are passed to resumable_upload")
        obj = self.oss.object_for("objects/obj-1.bin")
        self.assertIsNotNone(obj, "OSS-30: resumable branch must produce an object")
        self.assertEqual(obj["size"], size, "OSS-30: >50MiB object size mismatch")
        self.assertEqual(obj["sha256"], info["sha256"],
                         "OSS-30: >50MiB object sha256 must match synthetic file bytes")
        stages = [e["stage"] for e in self.progress]
        self.assertEqual(stages[0], "hashing", "OSS-30: progress starts with hashing")
        self.assertGreaterEqual(stages.count("hashing"), 2,
                                "OSS-30: >16MiB file emits intermediate hashing progress")
        self.assertEqual(self.progress[-1]["stage"], "verifying",
                         "OSS-30: resumable upload ends with verifying")
        self.assertNotIn("completed", stages,
                         "OSS-30: non-instant resumable path emits no completed stage")
        uploading = [e for e in self.progress if e["stage"] == "uploading"]
        self.assertTrue(uploading, "OSS-30: resumable upload emits uploading progress")
        self.assertEqual(uploading[-1]["uploaded"], size,
                         "OSS-30: final uploading event must reach full file size")
        self.assertEqual(uploading[-1]["percent"], 100,
                         "OSS-30: final uploading percent must be 100")

    def test_OSS_31_over_50mib_resumable_exception_falls_back_to_put_object(self):
        size = FIFTY_MIB + 1
        path, info = self._make_big("big-fallback", size, "oss31")
        self.fake_oss.resumable_mode = "raise_generic"
        result = self.upload(path, custom_name="BigFallback.bin")
        self.assertEqual(result.get("fileId"), "file-1",
                         "OSS-31: generic resumable failure must recover via put_object and complete")
        self.assertEqual(
            self.fake_oss.ops(),
            ["StsAuth", "Bucket", "resumable_upload", "put_object"],
            "OSS-31: generic resumable failure must fall back to put_object exactly once",
        )
        resumable_calls = [c for c in self.fake_oss.calls if c["op"] == "resumable_upload"]
        put_calls = [c for c in self.fake_oss.calls if c["op"] == "put_object"]
        self.assertEqual(len(resumable_calls), 1, "OSS-31: resumable_upload attempted once")
        self.assertEqual(len(put_calls), 1, "OSS-31: put_object fallback attempted once")
        self.assertEqual(put_calls[0]["key"], "objects/obj-1.bin",
                         "OSS-31: fallback put_object key mismatch")
        self.assertEqual(put_calls[0]["size"], size,
                         "OSS-31: fallback put_object must send full file size")
        self.assertEqual(put_calls[0]["sha256"], info["sha256"],
                         "OSS-31: fallback put_object bytes hash mismatch")
        obj = self.oss.object_for("objects/obj-1.bin")
        self.assertIsNotNone(obj, "OSS-31: fallback object must exist")
        self.assertEqual(obj["sha256"], info["sha256"],
                         "OSS-31: fallback object sha256 must match synthetic file")
        self.assertEqual(
            self.cloud.paths(),
            [
                "/userres/v2/get_res_center_token",
                "/userres/v1/check_can_flash_upload",
                "/userres/v1/file/get_info_by_task_id",
            ],
            "OSS-31: fallback success continues to completion poll",
        )
        uploading = [e for e in self.progress if e["stage"] == "uploading"]
        self.assertEqual(uploading[-1]["uploaded"], size,
                         "OSS-31: fallback uploading progress must reach full size")
        self.assertEqual(uploading[-1]["percent"], 100,
                         "OSS-31: fallback uploading progress must reach 100")

    def test_OSS_32_over_50mib_resumable_cancel_does_not_fall_back(self):
        path, _info = self._make_big("big-cancel", FIFTY_MIB + 1, "oss32")
        self.fake_oss.resumable_mode = "raise_interrupted"
        with self.assertRaises(InterruptedError) as ctx:
            self.upload(path, custom_name="BigCancel.bin")
        self.assertEqual(str(ctx.exception), "上传任务已取消",
                         "OSS-32: resumable InterruptedError must propagate")
        self.assertEqual(self.fake_oss.ops(), ["StsAuth", "Bucket", "resumable_upload"],
                         "OSS-32: InterruptedError from resumable must not fall back to put_object")
        self.assertEqual(self.oss.requests, [],
                         "OSS-32: cancelled resumable upload sends no OSS bytes")
        self.assertEqual(
            self.cloud.paths(),
            [
                "/userres/v2/get_res_center_token",
                "/userres/v1/check_can_flash_upload",
            ],
            "OSS-32: cancelled resumable upload never polls",
        )

    def test_OSS_33_over_50mib_resumable_generic_error_with_cancel_flag_no_fallback(self):
        path, _info = self._make_big("big-cancel-flag", FIFTY_MIB + 1, "oss33")
        event = threading.Event()

        def hook(bucket, key, filename, progress_callback, num_threads):
            event.set()
            raise RuntimeError("mock resumable failure")

        self.fake_oss.resumable_hook = hook
        with self.assertRaises(InterruptedError) as ctx:
            self.upload(path, cancel_event=event)
        self.assertEqual(str(ctx.exception), "上传任务已取消",
                         "OSS-33: generic error while cancel_event set must raise InterruptedError")
        self.assertEqual(self.fake_oss.ops(), ["StsAuth", "Bucket", "resumable_upload"],
                         "OSS-33: cancelled generic failure must not fall back to put_object")
        self.assertEqual(self.oss.requests, [],
                         "OSS-33: cancelled generic failure sends no OSS bytes")

    def test_OSS_34_exactly_50mib_uses_put_object_not_resumable(self):
        path, info = self._make_big("big-exact50", FIFTY_MIB, "oss34")
        result = self.upload(path, custom_name="Exact50.bin")
        self.assertEqual(result.get("fileId"), "file-1",
                         "OSS-34: exactly 50MiB upload completes")
        self.assertEqual(
            self.fake_oss.ops(),
            ["StsAuth", "Bucket", "put_object"],
            "OSS-34: >50MiB threshold is strict; exactly 50MiB must use put_object",
        )
        obj = self.oss.object_for("objects/obj-1.bin")
        self.assertEqual(obj["size"], FIFTY_MIB,
                         "OSS-34: exactly 50MiB object size mismatch")
        self.assertEqual(obj["sha256"], info["sha256"],
                         "OSS-34: exactly 50MiB object sha256 mismatch")

    def test_OSS_35_cancel_inside_resumable_progress_propagates_without_fallback(self):
        path, _info = self._make_big("big-progress-cancel", FIFTY_MIB + 1, "oss35")
        event = threading.Event()
        self.fake_oss.resumable_progress_hook = lambda consumed, total: event.set()
        with self.assertRaises(InterruptedError) as ctx:
            self.upload(path, cancel_event=event)
        self.assertEqual(str(ctx.exception), "上传任务已取消",
                         "OSS-35: cancel inside resumable progress callback must raise InterruptedError")
        self.assertEqual(self.fake_oss.ops(), ["StsAuth", "Bucket", "resumable_upload"],
                         "OSS-35: progress-callback cancellation must not fall back to put_object")
        self.assertEqual(self.oss.requests, [],
                         "OSS-35: cancelled resumable progress sends no OSS bytes")
        uploading = [e for e in self.progress if e["stage"] == "uploading"]
        self.assertEqual(len(uploading), 1,
                         "OSS-35: cancellation fires after the first resumable progress event")


if __name__ == "__main__":
    unittest.main()
