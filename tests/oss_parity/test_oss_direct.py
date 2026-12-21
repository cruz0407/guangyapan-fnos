"""OSS physical upload judge - direct (non-multipart) path and instant paths.

Behavior IDs: OSS-01..OSS-12, OSS-18, OSS-19, OSS-36..OSS-38 (see README.md).
"""

# ruff: noqa: S101, S105, S106, S108, S324, SIM117, UP031
# pyright: reportAttributeAccessIssue=false, reportOptionalCall=false, reportIncompatibleMethodOverride=false, reportOptionalSubscript=false, reportArgumentType=false, reportOptionalMemberAccess=false, reportGeneralTypeIssues=false, reportUnknownMemberType=false, reportUnknownVariableType=false, reportUnknownParameterType=false, reportUnknownArgumentType=false, reportMissingParameterType=false, reportIndexIssue=false

import os
import sys
import threading
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from harness import (  # noqa: E402
    FAKE_ACCESS_TOKEN,
    FAKE_CREDS,
    OssParityBase,
    ToggleEvent,
)


class DirectUploadTests(OssParityBase):
    def test_OSS_01_non_instant_put_object_real_bytes_progress_and_cloud_order(self):
        size = 1024 * 1024
        seed = "oss01"
        path, info = self.make_file("data/report.bin", size, seed)
        self.fake_oss.put_chunk_size = 256 * 1024
        expected_result = {
            "fileId": "file-report-1",
            "fileName": "Report.bin",
            "fileSize": size,
        }
        self.cloud.poll_responses = [{"code": 0, "data": expected_result}]

        result = self.upload(path, parent_id="parent-9", custom_name="Report.bin")

        self.assertEqual(result, expected_result, "OSS-01: upload result must be the polled file data")
        self.assertEqual(
            self.cloud.paths(),
            [
                "/userres/v2/get_res_center_token",
                "/userres/v1/check_can_flash_upload",
                "/userres/v1/file/get_info_by_task_id",
            ],
            "OSS-01: non-instant upload must call token -> flash check -> completion poll in order",
        )
        flash_body = self.cloud.calls("/userres/v1/check_can_flash_upload")[0]["body"]
        self.assertEqual(flash_body.get("taskId"), "task-1", "OSS-01: flash check must carry taskId")
        self.assertEqual(
            sorted(flash_body), ["cid", "gcid", "taskId"],
            "OSS-01: flash check body keys must be taskId/gcid/cid",
        )

        self.assertEqual(
            self.fake_oss.ops(),
            ["StsAuth", "Bucket", "put_object"],
            "OSS-01: small non-limited upload must use put_object once",
        )
        self.assert_oss_auth_and_bucket()
        put_call = [c for c in self.fake_oss.calls if c["op"] == "put_object"][0]
        self.assertEqual(put_call["key"], "objects/obj-1.bin", "OSS-01: put_object must use token objectPath")
        self.assertEqual(put_call["size"], size, "OSS-01: put_object size mismatch")
        self.assertEqual(put_call["sha256"], info["sha256"], "OSS-01: put_object bytes hash mismatch")

        self.assertEqual(len(self.oss.requests), 1, "OSS-01: exactly one loopback OSS object request expected")
        oss_req = self.oss.requests[0]
        self.assertEqual(oss_req["method"], "PUT", "OSS-01: put_object must issue PUT")
        self.assertEqual(oss_req["key"], "objects/obj-1.bin", "OSS-01: OSS key mismatch")
        self.assertEqual(oss_req["body_sha256"], info["sha256"], "OSS-01: OSS body sha256 mismatch")
        self.assertEqual(
            oss_req["headers"].get("x-oss-security-token"),
            FAKE_CREDS["sessionToken"],
            "OSS-01: OSS request must carry STS session token",
        )
        self.assertIn(
            FAKE_CREDS["accessKeyID"], oss_req["headers"].get("authorization", ""),
            "OSS-01: OSS Authorization must carry fake access key id",
        )
        obj = self.oss.object_for("objects/obj-1.bin")
        self.assertIsNotNone(obj, "OSS-01: object must exist at loopback OSS")
        self.assertEqual(obj["size"], size, "OSS-01: OSS object size mismatch")
        self.assertEqual(
            obj["body"], self._payload(size, seed),
            "OSS-01: final OSS object must contain the exact synthetic file bytes",
        )

        stages = [event.get("stage") for event in self.progress]
        self.assertEqual(
            stages,
            ["hashing", "hash_ready", "uploading", "uploading", "uploading", "uploading", "verifying"],
            "OSS-01: non-instant progress stage sequence mismatch",
        )
        self.assertEqual(
            self.progress[0],
            {"stage": "hashing", "percent": 15, "file": "Report.bin", "hashed": size, "total": size},
            "OSS-01: hashing progress contract mismatch",
        )
        self.assertEqual(
            self.progress[1],
            {"stage": "hash_ready", "percent": 15, "file": "Report.bin"},
            "OSS-01: hash_ready progress contract mismatch",
        )
        uploading = self.progress[2:6]
        self.assertEqual(
            [e["percent"] for e in uploading],
            [25, 50, 75, 100],
            "OSS-01: uploading percent must use int(consumed/total*100)",
        )
        self.assertEqual(
            [e["uploaded"] for e in uploading],
            [262144, 524288, 786432, 1048576],
            "OSS-01: uploaded counters must be monotonic cumulative bytes",
        )
        for event in uploading:
            self.assertEqual(event["file"], "Report.bin", "OSS-01: uploading event file must use custom_name")
            self.assertEqual(event["total"], size, "OSS-01: uploading event total mismatch")
            self.assertIsInstance(event["percent"], int, "OSS-01: uploading percent must be int")
        self.assertEqual(
            self.progress[-1],
            {"stage": "verifying", "percent": 99, "file": "Report.bin"},
            "OSS-01: verifying progress must be percent 99",
        )
        self.assertNotIn(
            "completed", stages,
            "OSS-01: non-instant legacy path emits no completed progress stage",
        )
        for secret in (FAKE_ACCESS_TOKEN, FAKE_CREDS["secretAccessKey"]):
            self.assertNotIn(secret, repr(result), "OSS-01: secrets must not leak in result")

    def _payload(self, size, seed):
        from harness import payload
        return payload(size, seed)

    def test_OSS_02_zero_byte_file_upload_contract(self):
        path, info = self.make_file("data/empty.bin", 0, "oss02")
        self.assertEqual(info["size"], 0)
        result = self.upload(path, custom_name="Empty.bin")
        self.assertEqual(result.get("fileId"), "file-1", "OSS-02: zero-byte upload must complete via poll")
        self.assertEqual(self.fake_oss.ops(), ["StsAuth", "Bucket", "put_object"],
                         "OSS-02: zero-byte file uses put_object")
        obj = self.oss.object_for("objects/obj-1.bin")
        self.assertIsNotNone(obj, "OSS-02: zero-byte object must exist")
        self.assertEqual(obj["size"], 0, "OSS-02: zero-byte object size must be 0")
        self.assertEqual(
            [e["stage"] for e in self.progress],
            ["hash_ready", "verifying"],
            "OSS-02: zero-byte file emits no hashing/uploading percent events",
        )
        self.assertEqual(self.progress[0]["percent"], 15, "OSS-02: hash_ready percent must be 15")

    def test_OSS_03_token_code_156_returns_instant_without_oss_or_poll(self):
        path, _info = self.make_file("data/instant.bin", 4096, "oss03")
        self.cloud.token_response = {"code": 156, "data": {"fileId": "instant-156"}}
        result = self.upload(path, custom_name="Instant.bin")
        self.assertEqual(
            result, {"fileId": "instant-156", "instant": True},
            "OSS-03: code 156 must return instant result with fileId",
        )
        self.assertEqual(
            self.cloud.paths(), ["/userres/v2/get_res_center_token"],
            "OSS-03: code 156 must stop after token without flash check or poll",
        )
        self.assertEqual(self.fake_oss.calls, [], "OSS-03: code 156 must not touch oss2")
        self.assertEqual(self.oss.requests, [], "OSS-03: code 156 must not create OSS objects")
        self.assertEqual(
            [e["stage"] for e in self.progress],
            ["hashing", "hash_ready", "completed"],
            "OSS-03: code 156 progress stages mismatch",
        )
        self.assertEqual(
            self.progress[-1],
            {"stage": "completed", "percent": 100, "file": "Instant.bin", "instant": True},
            "OSS-03: code 156 must emit completed instant 100",
        )

    def test_OSS_04_token_code_156_without_fileid_still_reports_instant(self):
        path, _info = self.make_file("data/instant-empty.bin", 10, "oss04")
        self.cloud.token_response = {"code": 156, "data": {}}
        if self.safe_delivery:
            result, exc = self.upload_outcome(path, custom_name="InstantEmpty.bin")
            self.assertIsNone(
                result,
                "OSS-04: safe delivery must not return success for 156 without fileId",
            )
            self.assertIsNotNone(
                exc,
                "OSS-04: safe delivery must reject code 156 without data.fileId",
            )
            self.assertNotIn(
                "completed",
                [e.get("stage") for e in self.progress],
                "OSS-04: rejected 156 must not emit completed",
            )
            self.assertEqual(self.cloud.paths(), ["/userres/v2/get_res_center_token"],
                             "OSS-04: code 156 without fileId must not poll")
            self.assertEqual(self.oss.requests, [],
                             "OSS-04: code 156 without fileId must not upload OSS bytes")
            return
        result = self.upload(path, custom_name="InstantEmpty.bin")
        self.assertEqual(
            result, {"fileId": None, "instant": True},
            "OSS-04: legacy code 156 without data.fileId still returns instant with fileId None",
        )
        self.assertEqual(self.cloud.paths(), ["/userres/v2/get_res_center_token"],
                         "OSS-04: code 156 without fileId must not poll")
        self.assertEqual(self.progress[-1]["stage"], "completed",
                         "OSS-04: code 156 without fileId still emits completed")

    def test_OSS_05_flash_hit_emits_completed_before_poll_confirmation(self):
        path, _info = self.make_file("data/flash.bin", 2048, "oss05")
        self.cloud.flash_response = {"code": 0, "data": {"canFlashUpload": True}}
        stages_at_poll = []

        def poll_handler(body, index, headers):
            stages_at_poll.append([e["stage"] for e in self.progress])
            return 200, {"code": 0, "data": {"fileId": "file-flash", "fileName": "Flash.bin"}}

        self.cloud.poll_handler = poll_handler
        result = self.upload(path, custom_name="Flash.bin")
        self.assertEqual(result.get("fileId"), "file-flash", "OSS-05: flash hit must return polled fileId")
        self.assertEqual(
            self.cloud.paths(),
            [
                "/userres/v2/get_res_center_token",
                "/userres/v1/check_can_flash_upload",
                "/userres/v1/file/get_info_by_task_id",
            ],
            "OSS-05: flash hit skips OSS and goes straight to poll",
        )
        self.assertEqual(self.fake_oss.calls, [], "OSS-05: flash hit must not construct oss2 auth/bucket")
        self.assertEqual(self.oss.requests, [], "OSS-05: flash hit must not send OSS bytes")
        if self.safe_delivery:
            self.assertNotIn(
                "completed",
                stages_at_poll[0],
                "OSS-05: safe delivery must not emit completed before poll confirms fileId",
            )
        else:
            self.assertEqual(
                stages_at_poll, [["hashing", "hash_ready", "completed"]],
                "OSS-05: legacy emits completed before the poll confirms fileId",
            )
        self.assertNotIn("verifying", [e["stage"] for e in self.progress],
                         "OSS-05: flash hit has no verifying stage")

    def test_OSS_06_flash_hit_times_out_after_premature_completed(self):
        path, _info = self.make_file("data/flash-timeout.bin", 2048, "oss06")
        self.cloud.flash_response = {"code": 0, "data": {"canFlashUpload": True}}
        self.cloud.poll_handler = lambda body, index, headers: (200, {"code": 0, "data": {}})
        with self.assertRaises(TimeoutError) as ctx:
            self.upload(path, custom_name="FlashTimeout.bin")
        self.assertIn(
            "Timed out polling upload completion for task task-1",
            str(ctx.exception),
            "OSS-06: timeout must name the task",
        )
        self.assertEqual(
            len(self.cloud.calls("/userres/v1/file/get_info_by_task_id")), 30,
            "OSS-06: poll must attempt exactly 30 times before timing out",
        )
        self.assertEqual(self.fake_time.sleeps, [1] * 30,
                         "OSS-06: poll must sleep 1s before each of the 30 attempts")
        if self.safe_delivery:
            self.assertNotIn(
                "completed",
                [e.get("stage") for e in self.progress],
                "OSS-06: safe delivery timeout must not have emitted completed",
            )
        else:
            self.assertEqual(
                [e["stage"] for e in self.progress], ["hashing", "hash_ready", "completed"],
                "OSS-06: legacy already emitted completed even though poll timed out",
            )
        self.assertEqual(self.oss.requests, [], "OSS-06: flash timeout never uploads OSS bytes")

    def test_OSS_07_missing_task_id_raises_with_token_response(self):
        path, _info = self.make_file("data/no-task.bin", 100, "oss07")
        self.cloud.token_response = {"code": 1, "msg": "token denied", "data": {}}
        with self.assertRaises(RuntimeError) as ctx:
            self.upload(path)
        message = str(ctx.exception)
        self.assertIn("Failed to get upload token:", message,
                      "OSS-07: missing taskId error must mention upload token")
        self.assertIn("token denied", message,
                      "OSS-07: missing taskId error must include cloud response")
        self.assertEqual(self.cloud.paths(), ["/userres/v2/get_res_center_token"],
                         "OSS-07: no taskId stops before flash/OSS/poll")
        self.assertEqual(self.fake_oss.calls, [], "OSS-07: no taskId never touches oss2")
        self.assertEqual([e["stage"] for e in self.progress], ["hashing", "hash_ready"],
                         "OSS-07: missing taskId stops after hash_ready")

    def test_OSS_08_provider_not_one_raises_not_implemented(self):
        path, _info = self.make_file("data/provider0.bin", 100, "oss08")
        self.cloud.token_response["data"]["provider"] = 0
        with self.assertRaises(NotImplementedError) as ctx:
            self.upload(path)
        self.assertEqual(
            str(ctx.exception), "Unsupported storage provider: 0",
            "OSS-08: provider 0 must raise the legacy NotImplementedError message",
        )
        self.assertEqual(
            self.cloud.paths(),
            [
                "/userres/v2/get_res_center_token",
                "/userres/v1/check_can_flash_upload",
            ],
            "OSS-08: unsupported provider stops before poll",
        )
        self.assertEqual(self.fake_oss.calls, [], "OSS-08: unsupported provider must not import/use oss2")
        self.assertEqual(self.oss.requests, [], "OSS-08: unsupported provider must not send OSS bytes")

    def test_OSS_09_missing_oss2_raises_install_hint(self):
        path, _info = self.make_file("data/no-sdk.bin", 100, "oss09")
        self.disable_oss2()
        if self.safe_delivery:
            result, exc = self.upload_outcome(path)
            self.assertIsNone(
                result,
                "OSS-09: missing OSS transport must not report success",
            )
            self.assertIsNotNone(
                exc,
                "OSS-09: missing OSS transport must raise an explicit error",
            )
            self.assertRegex(
                str(exc),
                r"(?i)(oss2|sdk|storage|transport|physical|object storage|对象存储|未配置|missing)",
                "OSS-09: error must indicate missing OSS transport/SDK",
            )
            self.assertEqual(
                self.cloud.paths(),
                [
                    "/userres/v2/get_res_center_token",
                    "/userres/v1/check_can_flash_upload",
                ],
                "OSS-09: missing OSS transport must not poll",
            )
            self.assertEqual(self.oss.requests, [],
                             "OSS-09: missing OSS transport must not send OSS bytes")
            self.assertNotIn(
                "completed",
                [e.get("stage") for e in self.progress],
                "OSS-09: missing OSS transport must not emit completed",
            )
            return
        with self.assertRaises(RuntimeError) as ctx:
            self.upload(path)
        self.assertEqual(
            str(ctx.exception),
            "检测到未安装阿里云 OSS SDK (oss2)。非秒传文件需要物理上传至对象存储，"
            "请在 NAS 终端执行: pip install oss2 -i https://pypi.tuna.tsinghua.edu.cn/simple "
            "--break-system-packages",
            "OSS-09: missing oss2 must raise the exact legacy install-hint RuntimeError",
        )
        self.assertEqual(
            self.cloud.paths(),
            [
                "/userres/v2/get_res_center_token",
                "/userres/v1/check_can_flash_upload",
            ],
            "OSS-09: missing oss2 stops before poll",
        )
        self.assertEqual(self.oss.requests, [], "OSS-09: missing oss2 sends no OSS bytes")

    def test_OSS_10_missing_local_file_no_cloud_no_progress(self):
        missing = os.path.join(self.tmp, "data", "missing.bin")
        with self.assertRaises(FileNotFoundError):
            self.upload(missing)
        self.assertEqual(self.cloud.requests, [], "OSS-10: missing local file makes no cloud calls")
        self.assertEqual(self.progress, [], "OSS-10: missing local file emits no progress")
        self.assertEqual(self.fake_oss.calls, [], "OSS-10: missing local file never touches oss2")

    def test_OSS_11_pre_cancelled_event_no_cloud_no_progress(self):
        path, _info = self.make_file("data/cancelled.bin", 100, "oss11")
        event = threading.Event()
        event.set()
        with self.assertRaises(InterruptedError) as ctx:
            self.upload(path, cancel_event=event)
        self.assertEqual(str(ctx.exception), "上传任务已取消",
                         "OSS-11: pre-cancel must raise the legacy cancellation message")
        self.assertEqual(self.cloud.requests, [], "OSS-11: pre-cancel makes no cloud calls")
        self.assertEqual(self.progress, [], "OSS-11: pre-cancel emits no progress")
        self.assertEqual(self.fake_oss.calls, [], "OSS-11: pre-cancel never touches oss2")

    def test_OSS_12_flash_check_error_code_is_ignored_and_upload_continues(self):
        path, _info = self.make_file("data/flash-error.bin", 512, "oss12")
        self.cloud.flash_response = {"code": 500, "msg": "flash check failed", "data": {}}
        result = self.upload(path)
        self.assertEqual(result.get("fileId"), "file-1",
                         "OSS-12: non-zero flash response code is ignored by legacy upload chain")
        self.assertEqual(
            self.cloud.paths(),
            [
                "/userres/v2/get_res_center_token",
                "/userres/v1/check_can_flash_upload",
                "/userres/v1/file/get_info_by_task_id",
            ],
            "OSS-12: flash error response still proceeds to OSS and poll",
        )
        self.assertIn("put_object", self.fake_oss.ops(),
                      "OSS-12: flash error response still performs physical upload")

    def test_OSS_18_cancel_after_token_before_flash_check(self):
        path, _info = self.make_file("data/cancel-token.bin", 512, "oss18")
        event = threading.Event()

        def token_handler(body, index):
            event.set()
            return 200, self.cloud.token_response

        self.cloud.token_handler = token_handler
        with self.assertRaises(InterruptedError) as ctx:
            self.upload(path, cancel_event=event)
        self.assertEqual(str(ctx.exception), "上传任务已取消",
                         "OSS-18: cancel after token must raise InterruptedError")
        self.assertEqual(self.cloud.paths(), ["/userres/v2/get_res_center_token"],
                         "OSS-18: cancel after token must skip flash check/OSS/poll")
        self.assertEqual(self.fake_oss.calls, [], "OSS-18: cancel after token never touches oss2")

    def test_OSS_19_cancel_after_flash_before_oss(self):
        path, _info = self.make_file("data/cancel-flash.bin", 512, "oss19")
        event = threading.Event()

        def flash_handler(body, index):
            event.set()
            return 200, self.cloud.flash_response

        self.cloud.flash_handler = flash_handler
        with self.assertRaises(InterruptedError):
            self.upload(path, cancel_event=event)
        self.assertEqual(
            self.cloud.paths(),
            [
                "/userres/v2/get_res_center_token",
                "/userres/v1/check_can_flash_upload",
            ],
            "OSS-19: cancel after flash must not poll or upload OSS",
        )
        self.assertEqual(self.fake_oss.calls, [], "OSS-19: cancel after flash never touches oss2")

    def test_OSS_36_cancel_inside_put_object_progress_stops_before_poll(self):
        size = 1024 * 1024
        path, _info = self.make_file("data/cancel-progress.bin", size, "oss36")
        self.fake_oss.put_chunk_size = 256 * 1024
        event = threading.Event()
        self.fake_oss.put_progress_hook = lambda consumed, total: event.set()
        with self.assertRaises(InterruptedError) as ctx:
            self.upload(path, custom_name="CancelProg.bin", cancel_event=event)
        self.assertEqual(str(ctx.exception), "上传任务已取消",
                         "OSS-36: cancel inside progress callback must raise InterruptedError")
        self.assertEqual(
            self.cloud.paths(),
            [
                "/userres/v2/get_res_center_token",
                "/userres/v1/check_can_flash_upload",
            ],
            "OSS-36: cancel during OSS upload must skip poll",
        )
        self.assertEqual(self.oss.requests, [],
                         "OSS-36: cancelled upload must not send a completed OSS PUT through the fake SDK")
        self.assertEqual(
            [e["stage"] for e in self.progress],
            ["hashing", "hash_ready", "uploading"],
            "OSS-36: cancellation stops after the first uploading event",
        )
        self.assertEqual(self.progress[-1]["percent"], 25,
                         "OSS-36: first chunk progress is 25 percent before cancel")

    def test_OSS_37_put_object_exception_propagates_without_poll(self):
        size = 512 * 1024
        path, _info = self.make_file("data/put-fail.bin", size, "oss37")
        self.fake_oss.put_error = RuntimeError("mock put_object failure")
        with self.assertRaises(RuntimeError) as ctx:
            self.upload(path)
        self.assertEqual(str(ctx.exception), "mock put_object failure",
                         "OSS-37: put_object failure must propagate unchanged")
        self.assertEqual(
            self.cloud.paths(),
            [
                "/userres/v2/get_res_center_token",
                "/userres/v1/check_can_flash_upload",
            ],
            "OSS-37: put_object failure must not poll",
        )
        self.assertEqual(self.oss.requests, [],
                         "OSS-37: failed put_object must send no object to loopback OSS")
        self.assertNotIn("verifying", [e["stage"] for e in self.progress],
                         "OSS-37: failed put_object must not emit verifying")

    def test_OSS_38_endpoint_falls_back_to_bucket_subdomain_when_full_endpoint_absent(self):
        path, _info = self.make_file("data/endpoint-fallback.bin", 256, "oss38")
        del self.cloud.token_response["data"]["fullEndPoint"]
        result = self.upload(path)
        self.assertEqual(result.get("fileId"), "file-1",
                         "OSS-38: upload still completes via mock SDK loopback transport")
        self.assertEqual(
            self.fake_oss.buckets[0]["endpoint"],
            "https://test-bucket.oss.example.invalid",
            "OSS-38: legacy builds https://<bucket>.<endPoint> when fullEndPoint is absent",
        )

    def test_OSS_39_toggle_event_counts_pre_token_cancellation(self):
        """A cancel event checked before token can abort without cloud/OSS calls."""
        path, _info = self.make_file("data/toggle-cancel.bin", 100, "oss39")
        event = ToggleEvent(set_after=1)
        with self.assertRaises(InterruptedError):
            self.upload(path, cancel_event=event)
        self.assertEqual(event.calls, 1, "OSS-39: entry cancel check calls is_set once")
        self.assertEqual(self.cloud.requests, [], "OSS-39: entry cancel makes no cloud call")
        self.assertEqual(self.fake_oss.calls, [], "OSS-39: entry cancel never touches oss2")


if __name__ == "__main__":
    unittest.main()
