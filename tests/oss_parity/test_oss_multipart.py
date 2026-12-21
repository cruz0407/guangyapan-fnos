"""OSS physical upload judge - throttled multipart path (_oss_upload_limited).

Behavior IDs: OSS-20..OSS-29 (see README.md).
"""

# ruff: noqa: S101, S105, S106, S108, S324, SIM117, UP031
# pyright: reportAttributeAccessIssue=false, reportOptionalCall=false, reportIncompatibleMethodOverride=false, reportOptionalSubscript=false, reportArgumentType=false, reportOptionalMemberAccess=false, reportGeneralTypeIssues=false, reportUnknownMemberType=false, reportUnknownVariableType=false, reportUnknownParameterType=false, reportUnknownArgumentType=false, reportMissingParameterType=false, reportIndexIssue=false

import hashlib
import os
import sys
import threading
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from harness import OssParityBase, StubRateLimiter, payload  # noqa: E402


class MultipartUploadTests(OssParityBase):
    def _progress_payload(self, size):
        return payload(size, self._seed)

    def test_OSS_20_limited_multipart_real_bytes_parts_etags_progress(self):
        size = 2 * 1024 * 1024 + 123
        seed = "oss20"
        self._seed = seed
        path, info = self.make_file("data/multi.bin", size, seed)
        expected = self._progress_payload(size)
        self.assertEqual(len(expected), size)
        limiter = StubRateLimiter(active=True)

        result = self.upload(path, custom_name="Multi.bin", rate_limiter=limiter)

        self.assertEqual(result.get("fileId"), "file-1",
                         "OSS-20: multipart upload must continue to completion poll")
        self.assertEqual(
            self.cloud.paths(),
            [
                "/userres/v2/get_res_center_token",
                "/userres/v1/check_can_flash_upload",
                "/userres/v1/file/get_info_by_task_id",
            ],
            "OSS-20: cloud call order mismatch",
        )
        self.assertEqual(
            self.fake_oss.ops(),
            [
                "StsAuth",
                "Bucket",
                "init_multipart_upload",
                "upload_part",
                "upload_part",
                "upload_part",
                "complete_multipart_upload",
            ],
            "OSS-20: throttled path must perform init -> 3 parts -> complete without abort",
        )
        self.assert_oss_auth_and_bucket()

        init_call = [c for c in self.fake_oss.calls if c["op"] == "init_multipart_upload"][0]
        self.assertEqual(init_call["key"], "objects/obj-1.bin",
                         "OSS-20: init_multipart_upload must use token objectPath")
        parts = [c for c in self.fake_oss.calls if c["op"] == "upload_part"]
        self.assertEqual([p["part_number"] for p in parts], [1, 2, 3],
                         "OSS-20: part numbers must be sequential from 1")
        self.assertEqual([p["size"] for p in parts], [1048576, 1048576, 123],
                         "OSS-20: 2MiB+123 must split into 1MiB/1MiB/123 byte parts")
        part1_expected = expected[:1048576]
        part2_expected = expected[1048576:2 * 1048576]
        part3_expected = expected[2 * 1048576:]
        self.assertEqual(parts[0]["sha256"], hashlib.sha256(part1_expected).hexdigest(),
                         "OSS-20: part 1 bytes mismatch")
        self.assertEqual(parts[1]["sha256"], hashlib.sha256(part2_expected).hexdigest(),
                         "OSS-20: part 2 bytes mismatch")
        self.assertEqual(parts[2]["sha256"], hashlib.sha256(part3_expected).hexdigest(),
                         "OSS-20: part 3 bytes mismatch")
        for part in parts:
            self.assertEqual(part["upload_id"], "upload-1",
                             "OSS-20: all parts must share the init upload id")

        self.assertEqual(
            [c["nbytes"] for c in limiter.consumed], [1048576, 1048576, 123],
            "OSS-20: every part must pay the rate limiter before upload_part",
        )
        for entry in limiter.consumed:
            self.assertIs(entry["is_cancelled_callable"], False,
                          "OSS-20: without cancel_event the limiter receives is_cancelled=None")
            self.assertIsNone(entry["cancelled"],
                              "OSS-20: no is_cancelled callback is supplied when cancel_event is None")
        self.assertEqual(
            [c["op"] for c in self.fake_oss.calls].count("complete_multipart_upload"), 1,
            "OSS-20: complete_multipart_upload called exactly once",
        )
        complete_call = [c for c in self.fake_oss.calls if c["op"] == "complete_multipart_upload"][0]
        self.assertEqual(
            complete_call["parts"], self.fake_oss.part_infos,
            "OSS-20: complete must pass PartInfo list with part_number/etag/size",
        )
        self.assertEqual(
            [p["part_number"] for p in self.fake_oss.part_infos], [1, 2, 3],
            "OSS-20: PartInfo order must match upload order",
        )
        self.assertEqual(
            [p["size"] for p in self.fake_oss.part_infos], [1048576, 1048576, 123],
            "OSS-20: PartInfo sizes must match each uploaded part",
        )
        self.assertEqual(
            [p["etag"] for p in complete_call["parts"]],
            [p["etag"] for p in parts],
            "OSS-20: complete PartInfo etags must equal upload_part returned etags",
        )
        self.assertTrue(
            all(p["etag"] for p in complete_call["parts"]),
            "OSS-20: every complete PartInfo etag must be non-empty",
        )

        self.assertEqual(
            [r["method"] for r in self.oss.requests],
            ["POST", "PUT", "PUT", "PUT", "POST"],
            "OSS-20: loopback OSS request sequence mismatch",
        )
        self.assertEqual(
            self.oss.requests[0]["query"], {"uploads": ""},
            "OSS-20: init request must use ?uploads",
        )
        self.assertEqual(
            [(r["query"].get("partNumber"), r["query"].get("uploadId")) for r in self.oss.requests[1:4]],
            [("1", "upload-1"), ("2", "upload-1"), ("3", "upload-1")],
            "OSS-20: upload_part query parameters mismatch",
        )
        self.assertEqual(self.oss.aborted_uploads, [],
                         "OSS-20: successful multipart upload must not abort")
        self.assertEqual(
            len(self.oss.completed_uploads), 1,
            "OSS-20: complete_multipart_upload must finalize exactly one OSS upload",
        )
        self.assertEqual(self.oss.completed_uploads[0]["parts"], [1, 2, 3],
                         "OSS-20: completed OSS upload part list mismatch")
        obj = self.oss.object_for("objects/obj-1.bin")
        self.assertIsNotNone(obj, "OSS-20: completed object must exist at loopback OSS")
        self.assertEqual(obj["sha256"], info["sha256"],
                         "OSS-20: assembled OSS object sha256 must match synthetic file")
        self.assertEqual(obj["body"], expected,
                         "OSS-20: assembled OSS object must equal the exact synthetic file bytes")
        self.assertEqual(
            [("part_number", p["part_number"], "size", p["size"]) for p in obj["parts"]],
            [("part_number", 1, "size", 1048576),
             ("part_number", 2, "size", 1048576),
             ("part_number", 3, "size", 123)],
            "OSS-20: OSS part metadata mismatch",
        )

        stages = [e["stage"] for e in self.progress]
        self.assertEqual(
            stages,
            ["hashing", "hash_ready", "uploading", "uploading", "uploading", "verifying"],
            "OSS-20: throttled multipart progress stage sequence mismatch",
        )
        uploading = self.progress[2:5]
        self.assertEqual(
            [e["percent"] for e in uploading], [49, 99, 100],
            "OSS-20: uploading percents must truncate int(uploaded/total*100)",
        )
        self.assertEqual(
            [e["uploaded"] for e in uploading], [1048576, 2097152, 2097275],
            "OSS-20: uploaded counters must accumulate part bytes",
        )
        for event in uploading:
            self.assertEqual(event["file"], "Multi.bin",
                             "OSS-20: uploading event must use custom name")
            self.assertEqual(event["total"], size,
                             "OSS-20: uploading total mismatch")
        self.assertEqual(
            self.progress[-1],
            {"stage": "verifying", "percent": 99, "file": "Multi.bin"},
            "OSS-20: verifying event mismatch",
        )
        self.assertNotIn("completed", stages,
                         "OSS-20: non-instant multipart emits no completed stage")

    def test_OSS_21_limited_threshold_100kib_boundary_and_inactive_limiter(self):
        limiter = StubRateLimiter(active=True)

        below_path, _below = self.make_file("data/below.bin", 100 * 1024 - 1, "oss21a")
        result = self.upload(below_path, rate_limiter=limiter)
        self.assertEqual(result.get("fileId"), "file-1", "OSS-21: below threshold upload succeeds")
        self.assertEqual(self.fake_oss.ops(), ["StsAuth", "Bucket", "put_object"],
                         "OSS-21: 100KiB-1 file falls back to put_object even with active limiter")
        self.assertEqual(limiter.consumed, [],
                         "OSS-21: put_object path does not consult the limiter")
        self.assertEqual(self.oss.object_for("objects/obj-1.bin")["size"], 100 * 1024 - 1,
                         "OSS-21: below threshold object size mismatch")

        self.reset_records()
        limiter = StubRateLimiter(active=True)
        exact_path, _exact = self.make_file("data/exact.bin", 100 * 1024, "oss21b")
        result = self.upload(exact_path, rate_limiter=limiter)
        self.assertEqual(result.get("fileId"), "file-1", "OSS-21: exact threshold upload succeeds")
        self.assertEqual(
            self.fake_oss.ops(),
            [
                "StsAuth",
                "Bucket",
                "init_multipart_upload",
                "upload_part",
                "complete_multipart_upload",
            ],
            "OSS-21: exactly 100KiB with active limiter must use multipart with one part",
        )
        parts = [c for c in self.fake_oss.calls if c["op"] == "upload_part"]
        self.assertEqual([p["size"] for p in parts], [102400],
                         "OSS-21: single multipart part must be 100KiB")
        self.assertEqual([c["nbytes"] for c in limiter.consumed], [102400],
                         "OSS-21: single part must pay the limiter once")
        obj = self.oss.object_for("objects/obj-1.bin")
        self.assertEqual(obj["body"], payload(100 * 1024, "oss21b"),
                         "OSS-21: 100KiB multipart bytes mismatch")

        self.reset_records()
        inactive = StubRateLimiter(active=False)
        big_path, _big = self.make_file("data/inactive.bin", 2 * 1024 * 1024, "oss21c")
        result = self.upload(big_path, rate_limiter=inactive)
        self.assertEqual(result.get("fileId"), "file-1", "OSS-21: inactive limiter upload succeeds")
        self.assertEqual(self.fake_oss.ops(), ["StsAuth", "Bucket", "put_object"],
                         "OSS-21: inactive limiter (rate=0) must use put_object even above 100KiB")
        self.assertEqual(inactive.consumed, [],
                         "OSS-21: inactive limiter must not be consumed")

    def test_OSS_22_multipart_part_failure_aborts_and_never_completes(self):
        path, _info = self.make_file("data/part-fail.bin", 2 * 1024 * 1024 + 123, "oss22")
        limiter = StubRateLimiter(active=True)
        self.fake_oss.fail_upload_part_numbers = {2}
        with self.assertRaises(RuntimeError) as ctx:
            self.upload(path, rate_limiter=limiter)
        self.assertEqual(str(ctx.exception), "mock upload_part failure",
                         "OSS-22: upload_part failure must propagate unchanged")
        ops = self.fake_oss.ops()
        self.assertEqual(
            ops,
            [
                "StsAuth",
                "Bucket",
                "init_multipart_upload",
                "upload_part",
                "upload_part",
                "abort_multipart_upload",
            ],
            "OSS-22: part 2 failure must abort the multipart upload without completing",
        )
        self.assertEqual(self.fake_oss.calls[-1]["upload_id"], "upload-1",
                         "OSS-22: abort must reference the init upload id")
        self.assertEqual(self.oss.aborted_uploads, ["upload-1"],
                         "OSS-22: loopback OSS must receive the abort request")
        self.assertEqual(self.oss.objects, {},
                         "OSS-22: failed multipart must not publish an object")
        self.assertEqual(self.oss.completed_uploads, [],
                         "OSS-22: failed multipart must not complete")
        self.assertEqual([e["stage"] for e in self.progress],
                         ["hashing", "hash_ready", "uploading"],
                         "OSS-22: failure after part 1 stops progress before verifying")
        self.assertEqual(self.cloud.paths(),
                         ["/userres/v2/get_res_center_token", "/userres/v1/check_can_flash_upload"],
                         "OSS-22: multipart failure must not poll completion")

    def test_OSS_23_complete_failure_aborts_upload(self):
        path, _info = self.make_file("data/complete-fail.bin", 1024 * 1024, "oss23")
        limiter = StubRateLimiter(active=True)
        self.fake_oss.fail_complete = True
        with self.assertRaises(RuntimeError) as ctx:
            self.upload(path, rate_limiter=limiter)
        self.assertEqual(str(ctx.exception), "mock complete_multipart_upload failure",
                         "OSS-23: complete failure must propagate unchanged")
        self.assertEqual(
            self.fake_oss.ops(),
            [
                "StsAuth",
                "Bucket",
                "init_multipart_upload",
                "upload_part",
                "complete_multipart_upload",
                "abort_multipart_upload",
            ],
            "OSS-23: complete failure must still abort the unfinished multipart upload",
        )
        self.assertEqual(self.oss.aborted_uploads, ["upload-1"],
                         "OSS-23: complete failure sends abort to loopback OSS")
        self.assertEqual(self.oss.objects, {},
                         "OSS-23: complete failure publishes no object")
        self.assertEqual(self.cloud.calls("/userres/v1/file/get_info_by_task_id"), [],
                         "OSS-23: complete failure must not poll")

    def test_OSS_24_abort_failure_is_swallowed_original_error_surfaces(self):
        path, _info = self.make_file("data/abort-fail.bin", 1024 * 1024, "oss24")
        limiter = StubRateLimiter(active=True)
        self.fake_oss.fail_upload_part_numbers = {1}
        self.fake_oss.fail_abort = True
        with self.assertRaises(RuntimeError) as ctx:
            self.upload(path, rate_limiter=limiter)
        self.assertEqual(str(ctx.exception), "mock upload_part failure",
                         "OSS-24: original part error must survive abort failure")
        self.assertIn("abort_multipart_upload", self.fake_oss.ops(),
                      "OSS-24: abort is still attempted")
        self.assertEqual(self.oss.aborted_uploads, [],
                         "OSS-24: fake abort raised before HTTP DELETE; no abort reached OSS")
        self.assertEqual(self.oss.objects, {},
                         "OSS-24: no object published when abort also fails")

    def test_OSS_25_cancel_mid_multipart_aborts_remaining_parts(self):
        size = 2 * 1024 * 1024 + 123
        path, _info = self.make_file("data/multi-cancel.bin", size, "oss25")
        limiter = StubRateLimiter(active=True)
        event = threading.Event()
        self.fake_oss.upload_part_hook = lambda key, uid, part_no, data: event.set()
        with self.assertRaises(InterruptedError) as ctx:
            self.upload(path, custom_name="MultiCancel.bin", rate_limiter=limiter,
                        cancel_event=event)
        self.assertEqual(str(ctx.exception), "上传任务已取消",
                         "OSS-25: cancel after first part must raise InterruptedError")
        self.assertEqual(
            self.fake_oss.ops(),
            [
                "StsAuth",
                "Bucket",
                "init_multipart_upload",
                "upload_part",
                "abort_multipart_upload",
            ],
            "OSS-25: cancel after part 1 must abort before part 2 and never complete",
        )
        self.assertEqual([c["nbytes"] for c in limiter.consumed], [1048576],
                         "OSS-25: only the first part may pay the limiter before cancel")
        self.assertEqual(self.oss.aborted_uploads, ["upload-1"],
                         "OSS-25: loopback OSS must receive abort on cancellation")
        self.assertEqual(self.oss.objects, {},
                         "OSS-25: cancelled multipart must publish no object")
        self.assertEqual(
            [e["stage"] for e in self.progress],
            ["hashing", "hash_ready"],
            "OSS-25: cancel set before progress callback suppresses the uploading event",
        )
        self.assertNotIn("verifying", [e["stage"] for e in self.progress],
                         "OSS-25: cancelled upload must not emit verifying")

    def test_OSS_26_cancel_detected_by_limiter_returns_false_aborts(self):
        path, _info = self.make_file("data/limiter-cancel.bin", 1024 * 1024, "oss26")
        event = threading.Event()

        def on_consume(nbytes, is_cancelled):
            event.set()
            return False

        limiter = StubRateLimiter(active=True, consume_result=True, on_consume=on_consume)
        with self.assertRaises(InterruptedError) as ctx:
            self.upload(path, rate_limiter=limiter, cancel_event=event)
        self.assertEqual(str(ctx.exception), "上传任务已取消",
                         "OSS-26: limiter returning False must raise InterruptedError")
        self.assertEqual(
            self.fake_oss.ops(),
            [
                "StsAuth",
                "Bucket",
                "init_multipart_upload",
                "abort_multipart_upload",
            ],
            "OSS-26: limiter cancellation must abort before any upload_part",
        )
        self.assertEqual(len(limiter.consumed), 1,
                         "OSS-26: limiter consulted exactly once")
        self.assertEqual(limiter.consumed[0]["nbytes"], 1048576,
                         "OSS-26: limiter asked for the whole first part")
        self.assertTrue(limiter.consumed[0]["is_cancelled_callable"],
                        "OSS-26: limiter must receive is_cancelled callable")
        self.assertEqual(self.oss.aborted_uploads, ["upload-1"],
                         "OSS-26: limiter cancellation aborts multipart on OSS")

    def test_OSS_27_init_failure_propagates_without_abort(self):
        path, _info = self.make_file("data/init-fail.bin", 1024 * 1024, "oss27")
        limiter = StubRateLimiter(active=True)
        self.fake_oss.fail_init = True
        with self.assertRaises(RuntimeError) as ctx:
            self.upload(path, rate_limiter=limiter)
        self.assertEqual(str(ctx.exception), "mock init_multipart_upload failure",
                         "OSS-27: init failure must propagate unchanged")
        self.assertEqual(self.fake_oss.ops(),
                         ["StsAuth", "Bucket", "init_multipart_upload"],
                         "OSS-27: init failure has no upload_id so no abort is attempted")
        self.assertEqual(limiter.consumed, [],
                         "OSS-27: init failure never pays the limiter")
        self.assertEqual(self.oss.requests, [],
                         "OSS-27: init failure in fake SDK sends no OSS request")

    def test_OSS_28_ten_mib_limited_uses_one_mib_parts(self):
        size = 10 * 1024 * 1024
        seed = "oss28"
        path, info = self.make_file("data/ten.bin", size, seed)
        limiter = StubRateLimiter(active=True)
        result = self.upload(path, custom_name="Ten.bin", rate_limiter=limiter)
        self.assertEqual(result.get("fileId"), "file-1",
                         "OSS-28: 10MiB limited upload succeeds")
        parts = [c for c in self.fake_oss.calls if c["op"] == "upload_part"]
        self.assertEqual(len(parts), 10,
                         "OSS-28: 10MiB limited upload splits into ten 1MiB parts")
        self.assertEqual(
            [p["size"] for p in parts], [1024 * 1024] * 10,
            "OSS-28: part_size for 10MiB stays at the 1MiB floor",
        )
        self.assertEqual(
            [c["nbytes"] for c in limiter.consumed], [1024 * 1024] * 10,
            "OSS-28: every 1MiB part pays the limiter once",
        )
        self.assertEqual(
            [e["percent"] for e in self.progress if e["stage"] == "uploading"],
            [10, 20, 30, 40, 50, 60, 70, 80, 90, 100],
            "OSS-28: uploading percents increase by 10 per 1MiB part",
        )
        obj = self.oss.object_for("objects/obj-1.bin")
        self.assertEqual(obj["sha256"], info["sha256"],
                         "OSS-28: 10MiB assembled object sha256 mismatch")
        self.assertEqual(obj["size"], size,
                         "OSS-28: 10MiB assembled object size mismatch")
        self.assertIsNone(obj["body"],
                          "OSS-28: 10MiB object body exceeds loopback keep limit and is hash-only")
        self.assertEqual(obj["parts"][-1]["part_number"], 10,
                         "OSS-28: tenth part metadata present")

    def test_OSS_29_zero_byte_with_active_limiter_uses_put_object(self):
        path, _info = self.make_file("data/zero-limited.bin", 0, "oss29")
        limiter = StubRateLimiter(active=True)
        result = self.upload(path, rate_limiter=limiter)
        self.assertEqual(result.get("fileId"), "file-1",
                         "OSS-29: zero-byte upload with active limiter succeeds")
        self.assertEqual(self.fake_oss.ops(), ["StsAuth", "Bucket", "put_object"],
                         "OSS-29: zero-byte file is below 100KiB so public path uses put_object")
        self.assertEqual(limiter.consumed, [],
                         "OSS-29: zero-byte put_object path does not consume limiter")
        self.assertEqual(self.oss.object_for("objects/obj-1.bin")["size"], 0,
                         "OSS-29: zero-byte object stored with size 0")


if __name__ == "__main__":
    unittest.main()
