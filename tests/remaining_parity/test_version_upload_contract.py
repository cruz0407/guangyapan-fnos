"""Version check and upload HTTP task-layer parity judge (D5).

GitHub API and cloud endpoints are isolated through the throwaway-CA loopback
TLS fake cloud; offline failure uses the local black-hole proxy.  Behavior IDs
map to the frozen A matrix:
  GYP-HTTP-18, GYP-UP-01/02/06/07/13 (partial; browser-folder layer listed gap).
"""

# ruff: noqa

import glob
import json
import os
import sys
import time
import unittest

_HERE = os.path.dirname(os.path.abspath(__file__))
if _HERE not in sys.path:
    sys.path.insert(0, _HERE)

from harness import (  # noqa: E402
    MockNetworkGuard,
    base_config,
    make_temp_dir,
    start_server,
    wait_until,
)
from fake_cloud_remaining import RemainingFakeCloud  # noqa: E402

SYNTH_TOKEN = "access-synth-remaining-up"
RUST_RELEASE_URL = "https://github.com/cruz0407/guangyapan-fnos/releases"
# Frozen sealed legacy target (a422a06) still emits its archived upstream URL.
LEGACY_RELEASE_URL = "https://github.com/lawzhougc/guangyapan-fnos/releases"


def _is_rust_target():
    """True when the parity target is the Rust binary, not sealed legacy."""
    exe = (
        os.environ.get("REMAINING_TARGET_EXE")
        or os.environ.get("PARITY_TARGET_EXE")
        or ""
    )
    return bool(exe) and "python" not in os.path.basename(exe).lower()


def _github_repo_slug():
    return "cruz0407/guangyapan-fnos" if _is_rust_target() else "lawzhougc/guangyapan-fnos"


def multipart_file(fields, file_field, filename, content,
                   boundary="----RemainingUploadBoundary"):
    chunks = []
    for name, value in fields:
        chunks.append(
            f'--{boundary}\r\nContent-Disposition: form-data; name="{name}"\r\n'
            f"\r\n{value}\r\n".encode("utf-8")
        )
    chunks.append(
        f'--{boundary}\r\n'
        f'Content-Disposition: form-data; name="{file_field}"; filename="{filename}"\r\n'
        f"Content-Type: application/octet-stream\r\n\r\n".encode("utf-8")
        + content
        + b"\r\n"
    )
    chunks.append(f"--{boundary}--\r\n".encode("utf-8"))
    return boundary, b"".join(chunks)


class VersionUploadParityTest(unittest.TestCase):
    def setUp(self):
        self.tmp = make_temp_dir(self, prefix="gyp-remaining-vu-")
        self.cloud = RemainingFakeCloud()
        self.addCleanup(self.cloud.stop)

    def start(self, *, guard=None, cloud=True):
        cfg = base_config(
            self.tmp,
            access_token=SYNTH_TOKEN,
            refresh_token="",
            expires_at=time.time() + 3600,
        )
        return start_server(
            self, self.tmp,
            cloud=self.cloud if cloud else None,
            guard=guard,
            config=cfg,
        )

    def _reqs(self, suffix):
        return [item for item in self.cloud.snapshot()
                if item["path"].endswith(suffix)]

    # ------------------------------------------------------------------
    # HTTP-18: version check
    # ------------------------------------------------------------------
    def test_HTTP_18_version_check_update_fields_and_force_cache(self):
        """HTTP-18: GitHub release fields mapped; 300s cache respects force=1."""
        self.cloud.github_release = {
            "tag_name": "v1.3.0",
            "html_url": "https://github.com/cruz0407/guangyapan-fnos/releases/tag/v1.3.0",
            "name": "Release 1.3.0",
            "body": "synthetic notes",
            "published_at": "2025-12-01T00:00:00Z",
        }
        server = self.start()

        forced = server.request("GET", "/api/version/check?force=1")
        self.assertEqual(forced.status, 200, "HTTP-18: version check -> 200")
        payload = forced.json
        self.assertEqual(payload.get("current_version"), "1.2.19",
                         "HTTP-18: current_version must be 1.2.19")
        self.assertEqual(payload.get("latest_version"), "1.3.0",
                         "HTTP-18: latest tag must strip leading v")
        self.assertIs(payload.get("has_update"), True,
                      "HTTP-18: newer release must set has_update=true")
        self.assertEqual(payload.get("release_url"),
                         "https://github.com/cruz0407/guangyapan-fnos/releases/tag/v1.3.0",
                         "HTTP-18: html_url must map to release_url")
        self.assertEqual(payload.get("release_title"), "Release 1.3.0",
                         "HTTP-18: release name must map to release_title")
        self.assertEqual(payload.get("release_notes"), "synthetic notes",
                         "HTTP-18: body must map to release_notes")
        self.assertEqual(payload.get("published_at"), "2025-12-01T00:00:00Z",
                         "HTTP-18: published_at must pass through")
        self.assertIsNone(payload.get("error"),
                          "HTTP-18: successful check must have error=null")
        github_calls = self._reqs(f"/repos/{_github_repo_slug()}/releases/latest")
        self.assertEqual(len(github_calls), 1,
                         "HTTP-18: force=1 must query GitHub once")

        self.cloud.github_release = dict(self.cloud.github_release,
                                         tag_name="v1.4.0", name="Release 1.4.0")
        cached = server.request("GET", "/api/version/check")
        self.assertEqual(cached.json.get("latest_version"), "1.3.0",
                         "HTTP-18: non-forced call must use the cached result")
        self.assertEqual(len(self._reqs(
            f"/repos/{_github_repo_slug()}/releases/latest")), 1,
            "HTTP-18: cache hit must not query GitHub again")

        refreshed = server.request("GET", "/api/version/check?force=1")
        self.assertEqual(refreshed.json.get("latest_version"), "1.4.0",
                         "HTTP-18: force=1 must refresh the cached result")
        self.assertEqual(len(self._reqs(
            f"/repos/{_github_repo_slug()}/releases/latest")), 2,
            "HTTP-18: force refresh must query GitHub again")

        same = server.request("GET", "/api/version/check?force=1")
        self.assertIs(same.json.get("has_update"), True,
                      "HTTP-18: newer version still reports update after refresh")

    def test_HTTP_18_version_check_offline_error_and_failure_cache(self):
        """HTTP-18: network failure returns error/error_hint; cached 15s unless force."""
        guard = MockNetworkGuard().start()
        self.addCleanup(guard.stop)
        server = self.start(guard=guard, cloud=False)

        failed = server.request("GET", "/api/version/check")
        self.assertEqual(failed.status, 200,
                         "HTTP-18: offline failure still answers 200")
        payload = failed.json
        self.assertEqual(payload.get("current_version"), "1.2.19",
                         "HTTP-18: current_version remains available offline")
        self.assertEqual(payload.get("latest_version"), "1.2.19",
                         "HTTP-18: latest_version defaults to current on failure")
        self.assertIs(payload.get("has_update"), False,
                      "HTTP-18: failed check must not claim an update")
        expected_release_url = (
            RUST_RELEASE_URL if _is_rust_target() else LEGACY_RELEASE_URL
        )
        self.assertEqual(payload.get("release_url"), expected_release_url,
                         "HTTP-18: failure keeps the releases URL")
        self.assertTrue(payload.get("error"),
                        "HTTP-18: failure must set error")
        self.assertEqual(
            payload.get("error_hint"),
            "无法连接 GitHub API 或仓库为私有，请直接访问 GitHub Releases 页面查看最新发布包",
            "HTTP-18: offline failure must include the legacy error_hint",
        )
        guard_calls = len(guard.snapshot())
        self.assertGreaterEqual(guard_calls, 1,
                                "HTTP-18: offline check must attempt the real host "
                                "through the local guard")
        self.assertTrue(any(item["method"] == "CONNECT"
                            for item in guard.snapshot()),
                        "HTTP-18: HTTPS check must be intercepted by the local guard")

        cached = server.request("GET", "/api/version/check")
        self.assertEqual(cached.json.get("error"), payload.get("error"),
                         "HTTP-18: second call returns cached failure")
        self.assertEqual(len(guard.snapshot()), guard_calls,
                         "HTTP-18: 15s failure cache must avoid another request")

        forced = server.request("GET", "/api/version/check?force=1")
        self.assertTrue(forced.json.get("error"),
                        "HTTP-18: forced retry still reports the error")
        self.assertGreater(len(guard.snapshot()), guard_calls,
                           "HTTP-18: force=1 must bypass the failure cache")
        self.cloud.stop()

    # ------------------------------------------------------------------
    # UP-01/06/07/13: single-file upload task via NAS JSON path
    # ------------------------------------------------------------------
    def test_UP_01_06_upload_nas_json_task_lifecycle_and_errors(self):
        """UP-01/06/07/13: validation, instant upload task, status/list/clear."""
        server = self.start()
        sample = os.path.join(self.tmp, "sample.bin")
        with open(sample, "wb") as handle:
            handle.write(b"hello-upload")
        # Contract MD5 vector for the synthetic 12-byte payload b"hello-upload".
        expected_md5 = "dbcc4f6e37b838b76c1c15ef44effe2e"

        missing = server.request(
            "POST", "/api/upload",
            body={}, headers={"Content-Type": "application/json"},
        )
        self.assertEqual(missing.status, 400,
                         "UP-01: JSON upload without nasPath must be 400")
        self.assertEqual(missing.json.get("error"),
                         "请提供 NAS 文件路径 (nasPath 或 nasPaths)",
                         "UP-01: missing nasPath message must be stable")

        absent = server.request(
            "POST", "/api/upload",
            body={"nasPath": os.path.join(self.tmp, "absent.bin")},
            headers={"Content-Type": "application/json"},
        )
        self.assertEqual(absent.status, 400,
                         "UP-01: nonexistent NAS path must be 400")
        self.assertIn("NAS 文件不存在:", absent.json.get("error", ""),
                      "UP-01: nonexistent path must explain the missing file")

        folder_as_file = server.request(
            "POST", "/api/upload",
            body={"nasPath": self.tmp},
            headers={"Content-Type": "application/json"},
        )
        self.assertEqual(folder_as_file.status, 400,
                         "UP-01: directory as nasPath must be 400")
        self.assertIn("所选路径为文件夹，请选择具体文件:",
                      folder_as_file.json.get("error", ""),
                      "UP-01: directory path must be rejected clearly")

        started = server.request(
            "POST", "/api/upload",
            body={"nasPath": sample, "parentId": "p9",
                  "customName": "custom.bin"},
            headers={"Content-Type": "application/json"},
        )
        self.assertEqual(started.status, 200, "UP-01: NAS upload start -> 200")
        self.assertEqual(started.json.get("status"), "started",
                         "UP-01: upload start must report status=started")
        uid = started.json.get("uploadId")
        self.assertTrue(uid, "UP-01: upload start must return uploadId")
        self.assertEqual(started.json.get("count"), 1,
                         "UP-01: single NAS path must count 1")

        def _done():
            resp = server.request("GET", f"/api/upload/status?uploadId={uid}")
            if resp.status != 200:
                return None
            if resp.json.get("status") in ("completed", "failed", "cancelled"):
                return resp.json
            return None

        task = wait_until(_done, timeout=15.0, interval=0.1)
        self.assertIsNotNone(task, "UP-01: upload task must finish")
        assert task is not None
        self.assertEqual(task.get("status"), "completed",
                         "UP-01: instant upload must complete")
        self.assertEqual(task.get("percent"), 100,
                         "UP-01: completed task must be at 100 percent")
        self.assertIs(task.get("isInstant"), True,
                      "UP-01: code 156 must mark isInstant=true")
        self.assertEqual(task.get("fileName"), "custom.bin",
                         "UP-01: customName must be used as the upload filename")
        self.assertIsNone(task.get("error"),
                          "UP-01: successful upload must have no error")
        self.assertEqual(task.get("result", {}).get("fileId"), "uploaded-1",
                         "UP-01: instant fileId must be preserved in result")
        self.assertEqual(task.get("stage"), "completed",
                         "UP-01: stage must end at completed")
        self.assertIn("秒传成功", task.get("stageText", ""),
                      "UP-01: instant completion text must mention instant upload")

        token_reqs = self._reqs("/userres/v2/get_res_center_token")
        self.assertTrue(token_reqs, "UP-01: upload chain must request a token")
        token_body = token_reqs[-1]["body"]
        self.assertEqual(token_body.get("capacity"), 30,
                         "UP-01: token request must use capacity 30")
        self.assertEqual(token_body.get("name"), "custom.bin",
                         "UP-01: token name must be the upload filename")
        self.assertEqual(token_body.get("parentId"), "p9",
                         "UP-01: token must forward parentId")
        self.assertEqual(token_body.get("res"),
                         {"fileSize": 12, "md5": expected_md5},
                         "UP-01: token res must carry fileSize and md5")

        uploads = server.request("GET", "/api/transfers/uploads")
        self.assertEqual(uploads.status, 200, "UP-07: upload list -> 200")
        self.assertIn(uid, uploads.json,
                      "UP-07: task must appear in /api/transfers/uploads")
        item = uploads.json[uid]
        self.assertEqual(item.get("taskType"), "file",
                         "UP-07: single upload taskType must be file")
        self.assertFalse(any(k.startswith("_") for k in item),
                         "UP-07: internal underscore fields must be filtered")
        alias = server.request("GET", "/api/upload/tasks")
        self.assertEqual(alias.json, uploads.json,
                         "UP-07: /api/upload/tasks must match /api/transfers/uploads")

        cancels = server.request("POST", "/api/upload/cancel",
                                 body={"uploadId": "missing-id"})
        self.assertEqual(cancels.status, 200, "UP-13: cancel unknown -> 200")
        self.assertEqual(cancels.json, {"ok": False},
                         "UP-13: cancel unknown id must return ok=false")

        cleared = server.request("POST", "/api/upload/clear-completed")
        self.assertEqual(cleared.status, 200, "UP-13: clear-completed -> 200")
        self.assertEqual(cleared.json.get("cleared"), 1,
                         "UP-13: clear-completed must remove the finished task")
        gone = server.request("GET", f"/api/upload/status?uploadId={uid}")
        self.assertEqual(gone.status, 404, "UP-06: cleared task status -> 404")
        self.assertEqual(gone.json, {"error": "Upload task not found"},
                         "UP-06: unknown upload task message must be stable")
        self.assertEqual(server.request("GET", "/api/transfers/uploads").json, {},
                         "UP-07: list must be empty after clear")

        self.cloud.upload_token_error = "token-rejected"
        failed_start = server.request(
            "POST", "/api/upload",
            body={"nasPath": sample, "parentId": "p9"},
            headers={"Content-Type": "application/json"},
        )
        self.assertEqual(failed_start.status, 200,
                         "UP-01: upload start accepts the request before worker failure")
        fail_uid = failed_start.json.get("uploadId")

        def _failed():
            resp = server.request("GET", f"/api/upload/status?uploadId={fail_uid}")
            if resp.status != 200:
                return None
            if resp.json.get("status") in ("completed", "failed", "cancelled"):
                return resp.json
            return None

        failed_task = wait_until(_failed, timeout=15.0, interval=0.1)
        self.assertIsNotNone(failed_task, "UP-01: failed upload task must settle")
        assert failed_task is not None
        self.assertEqual(failed_task.get("status"), "failed",
                         "UP-01: cloud token failure must mark task failed")
        self.assertIn("Failed to get upload token",
                      failed_task.get("error", ""),
                      "UP-01: token failure error must be surfaced on the task")

    # ------------------------------------------------------------------
    # UP-01/06: multipart upload from browser / test client
    # ------------------------------------------------------------------
    def test_UP_01_06_upload_multipart_stream_and_temp_cleanup(self):
        """UP-01/06: multipart stream, filename/parentId parsing, temp cleanup."""
        server = self.start()

        unsupported = server.request(
            "POST", "/api/upload", body=b"raw",
            headers={"Content-Type": "application/xml"},
        )
        self.assertEqual(unsupported.status, 400,
                         "UP-01: unsupported Content-Type must be 400")
        self.assertEqual(unsupported.json.get("error"), "Unsupported Content-Type",
                         "UP-01: unsupported type message must be stable")

        bad_boundary = server.request(
            "POST", "/api/upload", body=b"raw",
            headers={"Content-Type": "multipart/form-data"},
        )
        self.assertEqual(bad_boundary.status, 400,
                         "UP-01: multipart without boundary must be 400")
        self.assertEqual(bad_boundary.json.get("error"), "Invalid multipart boundary",
                         "UP-01: invalid boundary message must be stable")

        # Explicit multipart with only a text field and no file part.
        boundary = "----RemainingUploadBoundary"
        no_file_body = (
            f"--{boundary}\r\n"
            f'Content-Disposition: form-data; name="parentId"\r\n\r\n'
            f"p-parent\r\n"
            f"--{boundary}--\r\n"
        ).encode("utf-8")
        missing_file = server.request(
            "POST", "/api/upload", body=no_file_body,
            headers={"Content-Type": f"multipart/form-data; boundary={boundary}"},
        )
        self.assertEqual(missing_file.status, 400,
                         "UP-01: multipart without file part must be 400")
        self.assertEqual(missing_file.json.get("error"), "未接收到有效文件数据",
                         "UP-01: missing file part message must be stable")

        boundary, body = multipart_file(
            [("parentId", "p-parent")], "file", "local.txt",
            b"multipart-bytes",
        )
        started = server.request(
            "POST", "/api/upload", body=body,
            headers={"Content-Type": f"multipart/form-data; boundary={boundary}"},
        )
        self.assertEqual(started.status, 200,
                         "UP-01: multipart upload start -> 200")
        self.assertEqual(started.json.get("status"), "started",
                         "UP-01: multipart upload must start")
        self.assertEqual(started.json.get("fileName"), "local.txt",
                         "UP-01: multipart filename must be parsed")
        uid = started.json.get("uploadId")
        self.assertTrue(uid, "UP-01: multipart upload must return uploadId")

        def _done():
            resp = server.request("GET", f"/api/upload/status?uploadId={uid}")
            if resp.status != 200:
                return None
            if resp.json.get("status") in ("completed", "failed", "cancelled"):
                return resp.json
            return None

        task = wait_until(_done, timeout=15.0, interval=0.1)
        self.assertIsNotNone(task, "UP-01: multipart task must finish")
        assert task is not None
        self.assertEqual(task.get("status"), "completed",
                         "UP-01: multipart upload must complete")
        self.assertIs(task.get("isInstant"), True,
                      "UP-01: multipart upload hit instant token")
        token_body = self._reqs("/userres/v2/get_res_center_token")[-1]["body"]
        self.assertEqual(token_body.get("name"), "local.txt",
                         "UP-01: multipart filename must reach upload_file")
        self.assertEqual(token_body.get("parentId"), "p-parent",
                         "UP-01: multipart parentId field must be forwarded")
        self.assertEqual(token_body.get("res", {}).get("fileSize"), 15,
                         "UP-01: multipart streamed bytes must be hashed accurately")
        leftovers = glob.glob(os.path.join(str(server.download_dir),
                                           ".upload_tmp_*"))
        self.assertEqual(leftovers, [],
                         "UP-01: multipart temp file must be removed after task")

    # ------------------------------------------------------------------
    # UP-02/06: NAS folder upload task
    # ------------------------------------------------------------------
    def test_UP_02_06_upload_nas_folder_validation_and_tree(self):
        """UP-02/06: folder validation, cloud tree creation, file upload, status."""
        server = self.start()

        missing = server.request("POST", "/api/upload/folder", body={})
        self.assertEqual(missing.status, 400,
                         "UP-02: missing nasPath must be 400")
        self.assertEqual(missing.json.get("error"),
                         "请提供 NAS 文件夹路径 (nasPath)",
                         "UP-02: missing folder path message must be stable")

        absent = server.request(
            "POST", "/api/upload/folder",
            body={"nasPath": os.path.join(self.tmp, "no-folder")},
        )
        self.assertEqual(absent.status, 400,
                         "UP-02: nonexistent folder must be 400")
        self.assertIn("NAS 路径不存在:", absent.json.get("error", ""),
                      "UP-02: nonexistent folder must explain the path")

        plain_file = os.path.join(self.tmp, "plain.txt")
        with open(plain_file, "wb") as handle:
            handle.write(b"x")
        not_dir = server.request(
            "POST", "/api/upload/folder", body={"nasPath": plain_file}
        )
        self.assertEqual(not_dir.status, 400,
                         "UP-02: file path as folder must be 400")
        self.assertIn("所选路径不是文件夹:", not_dir.json.get("error", ""),
                      "UP-02: non-folder path must be rejected clearly")

        folder = os.path.join(self.tmp, "nas-folder")
        os.makedirs(os.path.join(folder, "sub"), exist_ok=True)
        with open(os.path.join(folder, "sub", "f1.txt"), "wb") as handle:
            handle.write(b"abc")
        with open(os.path.join(folder, ".DS_Store"), "wb") as handle:
            handle.write(b"ignored")

        started = server.request(
            "POST", "/api/upload/folder",
            body={"nasPath": folder, "parentId": "p-folder"},
        )
        self.assertEqual(started.status, 200, "UP-02: folder upload start -> 200")
        self.assertEqual(started.json.get("status"), "started",
                         "UP-02: folder upload must report started")
        uid = started.json.get("uploadId")
        self.assertTrue(uid, "UP-02: folder upload must return uploadId")

        def _done():
            resp = server.request("GET", f"/api/upload/folder/status?uploadId={uid}")
            if resp.status != 200:
                return None
            if resp.json.get("status") in ("completed", "partially_failed",
                                           "failed", "cancelled"):
                return resp.json
            return None

        task = wait_until(_done, timeout=20.0, interval=0.1)
        self.assertIsNotNone(task, "UP-02: folder upload must finish")
        assert task is not None
        self.assertEqual(task.get("status"), "completed",
                         "UP-02: NAS folder upload must complete")
        self.assertEqual(task.get("totalFiles"), 1,
                         "UP-02: ignored .DS_Store must not be counted")
        self.assertEqual(task.get("finishedFiles"), 1,
                         "UP-02: folder file must be counted as finished")
        self.assertEqual(task.get("failedFiles"), 0,
                         "UP-02: clean folder must have zero failures")
        self.assertEqual(task.get("skippedFiles"), 0,
                         "UP-02: new cloud folder must not skip files")
        self.assertEqual(task.get("overallPercent"), 100,
                         "UP-02: completed folder task must be at 100 percent")
        create_bodies = [item["body"] for item in
                         self._reqs("/userres/v1/file/create_dir")]
        names = [body.get("dirName") for body in create_bodies]
        self.assertIn("nas-folder", names,
                      "UP-02: root folder must be created in the cloud")
        self.assertIn("sub", names,
                      "UP-02: nested folder must be created in the cloud")
        token_body = self._reqs("/userres/v2/get_res_center_token")[-1]["body"]
        self.assertEqual(token_body.get("name"), "f1.txt",
                         "UP-02: nested file must be uploaded")
        self.assertNotEqual(token_body.get("parentId"), "p-folder",
                            "UP-02: nested file must target the created subfolder")


if __name__ == "__main__":
    unittest.main()