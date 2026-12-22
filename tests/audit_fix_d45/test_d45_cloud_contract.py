"""D45 audit-fix contract checks (loopback fake cloud, Rust target).

Covers D43/D44 gaps whose behavior intentionally moved toward the legacy
contract: batch delete + 400 business errors, magnet fileIndexes cache/discard,
layered body limits, init-browser totalFiles, deleteFile truthiness, move/id
merging, browser-file fallbacks and cloud-side log center events.
"""

# ruff: noqa

import json
import os
import sys
import time
import unittest
from pathlib import Path

_HERE = Path(__file__).resolve().parent
_REPO = _HERE.parents[1]
for entry in (str(_REPO), str(_REPO / "tests" / "remaining_parity")):
    if entry not in sys.path:
        sys.path.insert(0, entry)

from fake_cloud_remaining import RemainingFakeCloud  # noqa: E402  # type: ignore
from harness import base_config, make_temp_dir, start_server  # noqa: E402  # type: ignore

SYNTH_TOKEN = "access-synth-d45-01"
MAGNET_EMPTY = "magnet:?xt=urn:btih:1111111111111111111111111111111111111111"
MAGNET_MULTI = "magnet:?xt=urn:btih:2222222222222222222222222222222222222222"
MAGNET_LAZY = "magnet:?xt=urn:btih:3333333333333333333333333333333333333333"


def multipart(fields, boundary="----D45Boundary123"):
    chunks = []
    for name, value, filename in fields:
        disp = f'Content-Disposition: form-data; name="{name}"'
        if filename:
            disp += f'; filename="{filename}"'
            ctype = "Content-Type: application/octet-stream\r\n"
        else:
            ctype = ""
        chunks.append(
            f"--{boundary}\r\n{disp}\r\n{ctype}\r\n".encode("utf-8") + value + b"\r\n"
        )
    chunks.append(f"--{boundary}--\r\n".encode("utf-8"))
    return boundary, b"".join(chunks)


class D45FakeCloud(RemainingFakeCloud):
    def __init__(self):
        super().__init__()
        self.delete_reply: dict | None = None
        self.move_reply: dict | None = None
        self.resolve_by_url = {}
        self.resolve_calls = []
        self.delete_bodies = []

    def _respond(self, method, path, body):
        data = body if isinstance(body, dict) else {}
        if path.endswith("/userres/v1/file/delete_file"):
            self.delete_bodies.append(body)
            if self.delete_reply is not None:
                return dict(self.delete_reply)
        if path.endswith("/userres/v1/file/move_file") and self.move_reply is not None:
            return dict(self.move_reply)
        if path.endswith("/cloudcollection/v1/resolve_res"):
            url = data.get("url")
            self.resolve_calls.append(url)
            if url in self.resolve_by_url:
                return {"code": 0, "data": self.resolve_by_url[url]}
        return super()._respond(method, path, body)


class D45CloudContractTest(unittest.TestCase):
    def setUp(self):
        self.tmp = make_temp_dir(self, prefix="gyp-d45-")
        self.cloud = D45FakeCloud()
        self.addCleanup(self.cloud.stop)

    def start(self, **overrides):
        cfg = base_config(
            self.tmp,
            access_token=SYNTH_TOKEN,
            refresh_token="",
            expires_at=time.time() + 3600,
            **overrides,
        )
        return start_server(self, self.tmp, cloud=self.cloud, config=cfg)

    def _logs(self, server, category):
        resp = server.request("GET", f"/api/logs?category={category}&limit=500")
        self.assertEqual(resp.status, 200)
        return [item["message"] for item in resp.json["logs"]]

    # ------------------------------------------------------------------
    # D44 P1 + G-06: batch delete payload, response contract, 400 business error
    # ------------------------------------------------------------------
    def test_delete_file_batch_array_string_alias_and_business_400(self):
        server = self.start()
        batch = server.request(
            "POST", "/api/delete-file", body={"fileId": ["a", "b", "c"]}
        )
        self.assertEqual(batch.status, 200)
        self.assertEqual(batch.json.get("status"), "success")
        self.assertEqual(batch.json.get("msg"), "删除成功")
        self.assertEqual(self.cloud.delete_bodies[-1], {"fileIds": ["a", "b", "c"]})

        single = server.request("POST", "/api/delete-file", body={"fileId": "solo"})
        self.assertEqual(single.status, 200)
        self.assertEqual(self.cloud.delete_bodies[-1], {"fileIds": ["solo"]})

        alias = server.request(
            "POST", "/api/delete-file", body={"fileIds": ["x", "y"]}
        )
        self.assertEqual(alias.status, 200)
        self.assertEqual(self.cloud.delete_bodies[-1], {"fileIds": ["x", "y"]})

        for bad in ({}, {"fileId": []}, {"fileId": "  "}):
            resp = server.request("POST", "/api/delete-file", body=bad)
            self.assertEqual(resp.status, 400, bad)
            self.assertEqual(resp.json.get("error"), "请提供 fileId")

        # Business failure code -> HTTP 400 with legacy msg.
        self.cloud.delete_reply = {"code": 1001, "msg": "delete-denied"}
        denied = server.request("POST", "/api/delete-file", body={"fileId": "f"})
        self.assertEqual(denied.status, 400)
        self.assertEqual(denied.json.get("error"), "delete-denied")

        # Business failure without msg -> legacy `(错误码: N)` fallback.
        self.cloud.delete_reply = {"code": 1001}
        fallback = server.request("POST", "/api/delete-file", body={"fileId": "f"})
        self.assertEqual(fallback.status, 400)
        self.assertEqual(fallback.json.get("error"), "删除失败 (错误码: 1001)")

        # Success spread: cloud reply keys override status/msg like legacy.
        self.cloud.delete_reply = {"code": 0, "status": "cloud", "msg": "cloud-msg"}
        spread = server.request("POST", "/api/delete-file", body={"fileId": "f"})
        self.assertEqual(spread.status, 200)
        self.assertEqual(spread.json.get("status"), "cloud")
        self.assertEqual(spread.json.get("msg"), "cloud-msg")
        self.cloud.delete_reply = None

        messages = self._logs(server, "system")
        self.assertTrue(
            any("网盘文件移入回收站" in message for message in messages),
            messages,
        )

    # ------------------------------------------------------------------
    # G-09: magnet fileIndexes subfiles cache / resolve / discard
    # ------------------------------------------------------------------
    def test_magnet_file_indexes_cache_resolve_and_discard(self):
        server = self.start()
        self.cloud.resolve_by_url[MAGNET_EMPTY] = {
            "btResInfo": {
                "infoHash": "1111111111111111111111111111111111111111",
                "fileName": "single.mp4",
                "fileSize": 10,
                "subfilesNum": 0,
                "subfiles": [],
            }
        }
        self.cloud.resolve_by_url[MAGNET_MULTI] = {
            "btResInfo": {
                "infoHash": "2222222222222222222222222222222222222222",
                "fileName": "multi",
                "fileSize": 20,
                "subfilesNum": 2,
                "subfiles": [
                    {"fileIndex": 0, "fileName": "a.mp4", "fileSize": 10},
                    {"fileIndex": 1, "fileName": "b.mp4", "fileSize": 10},
                ],
            }
        }
        self.cloud.resolve_by_url[MAGNET_LAZY] = {
            "btResInfo": {
                "infoHash": "3333333333333333333333333333333333333333",
                "fileName": "lazy",
                "fileSize": 5,
                "subfilesNum": 0,
                "subfiles": [],
            }
        }

        resolved = server.request("POST", "/api/cloud-add/resolve", body={"url": MAGNET_EMPTY})
        self.assertEqual(resolved.status, 200)
        self.assertEqual(resolved.json.get("hasSubfiles"), False)
        self.assertEqual(self.cloud.resolve_calls.count(MAGNET_EMPTY), 1)

        # Cached "no subfiles": fileIndexes is dropped, no extra resolve call.
        single = server.request(
            "POST",
            "/api/cloud-add/magnet",
            body={"url": MAGNET_EMPTY, "parentId": "p1", "fileIndexes": [0]},
        )
        self.assertEqual(single.status, 200)
        self.assertNotIn("fileIndexes", self.cloud.created_tasks[-1])
        self.assertEqual(self.cloud.resolve_calls.count(MAGNET_EMPTY), 1)

        resolved = server.request("POST", "/api/cloud-add/resolve", body={"url": MAGNET_MULTI})
        self.assertEqual(resolved.status, 200)
        self.assertEqual(resolved.json.get("hasSubfiles"), True)
        multi = server.request(
            "POST",
            "/api/cloud-add/magnet",
            body={"url": MAGNET_MULTI, "parentId": "p2", "fileIndexes": [0, 1]},
        )
        self.assertEqual(multi.status, 200)
        self.assertEqual(self.cloud.created_tasks[-1].get("fileIndexes"), [0, 1])

        # No cached resolve yet: magnet resolves internally, then drops indexes.
        lazy = server.request(
            "POST",
            "/api/cloud-add/magnet",
            body={"url": MAGNET_LAZY, "parentId": "p3", "fileIndexes": [0]},
        )
        self.assertEqual(lazy.status, 200)
        self.assertEqual(self.cloud.resolve_calls.count(MAGNET_LAZY), 1)
        self.assertNotIn("fileIndexes", self.cloud.created_tasks[-1])

        cloud_logs = self._logs(server, "cloud")
        self.assertTrue(any("提交磁力离线任务成功" in message for message in cloud_logs))
        self.assertTrue(any("解析离线资源成功" in message for message in cloud_logs))
        self.assertTrue(any("解析离线资源失败" not in message for message in cloud_logs))

    # ------------------------------------------------------------------
    # G-16: init-browser totalFiles default / invalid contract
    # ------------------------------------------------------------------
    def test_init_browser_total_files_default_and_invalid_types(self):
        server = self.start()
        init = server.request(
            "POST",
            "/api/upload/folder/init-browser",
            body={
                "folderName": "Browser",
                "parentId": "p1",
                "totalBytes": 1,
                "files": [{"name": "a.txt", "relPath": "a.txt", "size": 1}],
            },
        )
        self.assertEqual(init.status, 200, init.text)
        upload_id = init.json.get("uploadId")
        self.assertTrue(upload_id)
        status = server.request("GET", f"/api/upload/status?uploadId={upload_id}")
        self.assertEqual(status.status, 200)
        self.assertEqual(status.json.get("totalFiles"), 0)
        self.assertEqual(status.json.get("totalBytes"), 1)

        for bad in ("abc", None, [1], {"a": 1}):
            resp = server.request(
                "POST",
                "/api/upload/folder/init-browser",
                body={"folderName": "Browser", "totalFiles": bad},
            )
            self.assertEqual(resp.status, 400, f"{bad!r} -> {resp.text}")
            self.assertIn("字段 totalFiles 必须是整数", resp.json.get("error", ""))

        numeric = server.request(
            "POST",
            "/api/upload/folder/init-browser",
            body={"folderName": "Browser2", "totalFiles": "3"},
        )
        self.assertEqual(numeric.status, 200)
        status = server.request(
            "GET", f"/api/upload/status?uploadId={numeric.json['uploadId']}"
        )
        self.assertEqual(status.json.get("totalFiles"), 3)

        messages = self._logs(server, "system")
        self.assertTrue(any("初始化本机文件夹上传任务" in message for message in messages))

    # ------------------------------------------------------------------
    # G-21: deleteFile Python truthiness on cloud-add/delete
    # ------------------------------------------------------------------
    def test_cloud_add_delete_file_truthiness(self):
        server = self.start()
        cases = [
            (True, True),
            ("true", True),
            ("false", True),
            (1, True),
            ([1], True),
            (False, False),
            ("", False),
            (0, False),
            ([], False),
            ({}, False),
        ]
        for value, expected in cases:
            self.cloud.deleted.clear()
            resp = server.request(
                "POST",
                "/api/cloud-add/delete",
                body={"taskId": "t1", "deleteFile": value},
            )
            self.assertEqual(resp.status, 200, f"{value!r} -> {resp.text}")
            self.assertEqual(
                self.cloud.deleted[-1].get("deleteFile"),
                expected,
                f"deleteFile {value!r} must map to {expected}",
            )
        messages = self._logs(server, "cloud")
        self.assertTrue(any("移除云端离线任务" in message for message in messages))

    # ------------------------------------------------------------------
    # G-23 + G-26: move merge order, browser-file fallbacks
    # ------------------------------------------------------------------
    def test_move_string_file_ids_and_reply_merge_contract(self):
        server = self.start()
        moved = server.request(
            "POST",
            "/api/files/move",
            body={"fileIds": "file-abc", "targetParentId": "p9"},
        )
        self.assertEqual(moved.status, 200)
        self.assertEqual(self.cloud.moved_alt, [])
        move_reqs = [r for r in self.cloud.snapshot()
                     if r["path"].endswith("/userres/v1/file/move_file")]
        self.assertEqual(move_reqs[-1]["body"], {"fileIds": ["file-abc"], "parentId": "p9"})
        self.assertIs(moved.json.get("success"), True)
        self.assertEqual(moved.json.get("moved"), 1)

        self.cloud.move_reply = {"code": 0, "success": False, "moved": 99, "data": {}}
        overridden = server.request(
            "POST",
            "/api/files/move",
            body={"fileIds": ["a", "b"], "targetParentId": "p9"},
        )
        self.cloud.move_reply = None
        self.assertEqual(overridden.status, 200)
        self.assertIs(overridden.json.get("success"), True)
        self.assertEqual(overridden.json.get("moved"), 2)

    def test_browser_file_parent_and_rel_path_fallbacks(self):
        server = self.start()
        init = server.request(
            "POST",
            "/api/upload/folder/init-browser",
            body={
                "folderName": "BrowserTree",
                "parentId": "root",
                "totalFiles": 1,
                "totalBytes": 2,
                "directories": ["sub"],
                "files": [{"name": "hello.txt", "relPath": "sub/hello.txt", "size": 2}],
            },
        )
        self.assertEqual(init.status, 200, init.text)
        upload_id = init.json["uploadId"]
        dir_map = init.json["dirMap"]
        self.assertIn("", dir_map)
        self.assertIn("sub", dir_map)

        # No parentId and no relPath: relPath falls back to filename, parentId
        # derives from the task dir map root.
        boundary, body = multipart(
            [
                ("uploadId", upload_id.encode(), None),
                ("file", b"hi", "hello.txt"),
            ],
            boundary="----D45BrowserBoundary",
        )
        uploaded = server.request(
            "POST",
            "/api/upload/folder/browser-file",
            body=body,
            headers={"Content-Type": f"multipart/form-data; boundary={boundary}"},
            timeout=15,
        )
        self.assertEqual(uploaded.status, 200, uploaded.text)
        self.assertEqual(uploaded.json.get("relPath"), "hello.txt")
        self.assertEqual(self.cloud.snapshot()[-1]["body"].get("parentId"), dir_map[""])

        # No parentId with nested relPath: parent resolves via directory map.
        boundary, body = multipart(
            [
                ("uploadId", upload_id.encode(), None),
                ("relPath", b"sub/nested.txt", None),
                ("file", b"hi", "nested.txt"),
            ],
            boundary="----D45BrowserBoundary",
        )
        nested = server.request(
            "POST",
            "/api/upload/folder/browser-file",
            body=body,
            headers={"Content-Type": f"multipart/form-data; boundary={boundary}"},
            timeout=15,
        )
        self.assertEqual(nested.status, 200, nested.text)
        self.assertEqual(nested.json.get("relPath"), "sub/nested.txt")
        token_reqs = [r for r in self.cloud.snapshot()
                      if r["path"].endswith("/get_res_center_token")]
        self.assertEqual(token_reqs[-1]["body"].get("parentId"), dir_map["sub"])

        # finish-browser logs the completion event.
        finished = server.request(
            "POST", "/api/upload/folder/finish-browser", body={"uploadId": upload_id}
        )
        self.assertEqual(finished.status, 200)
        messages = self._logs(server, "system")
        self.assertTrue(any("本机文件夹上传完成" in message for message in messages))

    # ------------------------------------------------------------------
    # G-11: layered body limits
    # ------------------------------------------------------------------
    def test_layered_json_body_limits_and_multipart_upload_still_works(self):
        server = self.start()
        huge = b'{"name":"' + b"a" * (10 * 1024 * 1024) + b'"}'
        resp = server.request(
            "POST",
            "/api/create-folder",
            body=huge,
            headers={"Content-Type": "application/json"},
            timeout=30,
        )
        self.assertEqual(resp.status, 400)
        self.assertIn("请求格式无效: JSON 请求体超出限制 (", resp.json.get("error", ""))

        huge_init = b'{"folderName":"x","pad":"' + b"a" * (32 * 1024 * 1024) + b'"}'
        init_resp = server.request(
            "POST",
            "/api/upload/folder/init-browser",
            body=huge_init,
            headers={"Content-Type": "application/json"},
            timeout=30,
        )
        self.assertEqual(init_resp.status, 400)
        self.assertIn("请求格式无效: JSON 请求体超出限制 (", init_resp.json.get("error", ""))

        huge_multipart = (
            b"--d45\r\nContent-Disposition: form-data; name=\"torrent\"; filename=\"a.torrent\""
            b"\r\n\r\n" + b"a" * (50 * 1024 * 1024 + 1) + b"\r\n--d45--\r\n"
        )
        torrent_resp = server.request(
            "POST",
            "/api/cloud-add/resolve",
            body=huge_multipart,
            headers={"Content-Type": "multipart/form-data; boundary=d45"},
            timeout=45,
        )
        self.assertEqual(torrent_resp.status, 400)
        self.assertEqual(torrent_resp.json.get("error"), "种子文件大小超出上限 (50MB)")

        # Multipart uploads stay accepted on the generous route limit.
        boundary, body = multipart(
            [("parentId", b"p1", None), ("file", b"hello upload", "u.txt")],
            boundary="----D45UploadBoundary",
        )
        upload = server.request(
            "POST",
            "/api/upload",
            body=body,
            headers={"Content-Type": f"multipart/form-data; boundary={boundary}"},
            timeout=15,
        )
        self.assertEqual(upload.status, 200, upload.text)
        self.assertEqual(upload.json.get("status"), "started")
        self.assertEqual(upload.json.get("fileName"), "u.txt")

    def test_g10_non_object_json_remains_approved_400(self):
        server = self.start()
        for path in (
            "/api/create-folder",
            "/api/delete-file",
            "/api/cloud-add/magnet",
            "/api/files/move",
            "/api/upload/folder/init-browser",
        ):
            resp = server.request("POST", path, body=[1, 2, 3])
            self.assertEqual(resp.status, 400, path)
            self.assertEqual(resp.json.get("error"), "请求格式无效", path)


if __name__ == "__main__":
    unittest.main()