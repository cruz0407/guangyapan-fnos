"""Cloud file/user/trash/offline public route parity judge (D5).

All cloud traffic is isolated through a throwaway-CA loopback TLS proxy
(`RemainingFakeCloud`).  No real credential, cloud, OSS or NAS endpoint is
contacted.  Behavior IDs map to the frozen A matrix:
  GYP-FILE-01..08, GYP-OFF-01..04/09/10, GYP-AUTH-04-ish account profile.
"""

# ruff: noqa

import json
import os
import sys
import time
import unittest

_HERE = os.path.dirname(os.path.abspath(__file__))
if _HERE not in sys.path:
    sys.path.insert(0, _HERE)

from harness import (  # noqa: E402
    base_config,
    make_temp_dir,
    start_server,
)
from fake_cloud_remaining import RemainingFakeCloud  # noqa: E402

MAGNET = "magnet:?xt=urn:btih:0123456789ABCDEF0123456789ABCDEF01234567"
SYNTH_TOKEN = "access-synth-remaining-01"


def _is_rust_target():
    """True when the parity target is the Rust binary, not sealed legacy."""
    exe = (
        os.environ.get("REMAINING_TARGET_EXE")
        or os.environ.get("PARITY_TARGET_EXE")
        or ""
    )
    return bool(exe) and "python" not in os.path.basename(exe).lower()


def multipart(fields, boundary="----RemainingBoundary123"):
    chunks = []
    for name, value, filename in fields:
        disp = f'Content-Disposition: form-data; name="{name}"'
        if filename:
            disp += f'; filename="{filename}"'
            ctype = "Content-Type: application/x-bittorrent\r\n"
        else:
            ctype = ""
        chunks.append(
            f"--{boundary}\r\n{disp}\r\n{ctype}\r\n".encode("utf-8")
            + value
            + b"\r\n"
        )
    chunks.append(f"--{boundary}--\r\n".encode("utf-8"))
    return boundary, b"".join(chunks)


class CloudFileOfflineParityTest(unittest.TestCase):
    def setUp(self):
        self.tmp = make_temp_dir(self, prefix="gyp-remaining-cloud-")
        self.cloud = RemainingFakeCloud()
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

    def _reqs(self, suffix):
        return [item for item in self.cloud.snapshot()
                if item["path"].endswith(suffix)]

    # ------------------------------------------------------------------
    # FILE-01..04: user, files pagination, download URL
    # ------------------------------------------------------------------
    def test_FILE_01_04_user_files_pagination_and_download_url(self):
        """FILE-01/02/04/12: profile+assets merge, paginated dedup list, download URL."""
        f1 = {"fileId": "f1", "fileName": "a.mp4", "fileSize": 10, "resType": 1}
        f2 = {"fileId": "f2", "fileName": "b.mp4", "fileSize": 20, "resType": 1}
        self.cloud.file_pages["root1"] = {0: [f1], 1: [f1, f2]}
        server = self.start()

        user = server.request("GET", "/api/user")
        self.assertEqual(user.status, 200, "FILE-01: /api/user must answer 200")
        self.assertIs(user.json.get("is_logged_in"), True,
                      "FILE-01: logged-in profile must be marked")
        self.assertEqual(user.json.get("name"), "Synthetic User",
                         "FILE-01: profile fields must pass through")
        self.assertEqual(user.json.get("assets"), self.cloud.assets["data"],
                         "FILE-01: successful assets response must be merged")
        self.assertEqual(len(self._reqs("/v1/user/me")), 1,
                         "FILE-01: profile must be fetched once")

        files = server.request("GET", "/api/files?parentId=root1")
        self.assertEqual(files.status, 200, "FILE-02: /api/files must answer 200")
        self.assertEqual([item["fileId"] for item in files.json["list"]],
                         ["f1", "f2"],
                         "FILE-02/12: multi-page list must merge and dedupe ids")
        self.assertEqual(files.json["total"], 2,
                         "FILE-02: total must equal merged item count")
        list_reqs = self._reqs("/userres/v1/file/get_file_list")
        self.assertGreaterEqual(len(list_reqs), 2,
                                "FILE-12: pagination must issue more than one page")
        first_body = list_reqs[0]["body"]
        self.assertEqual(first_body.get("parentId"), "root1",
                         "FILE-02: parentId must be forwarded")
        self.assertEqual(first_body.get("pageSize"), 100,
                         "FILE-02: list_all_files must request pageSize 100")
        self.assertEqual(first_body.get("orderBy"), 3,
                         "FILE-02: list orderBy default must be 3")
        self.assertEqual(first_body.get("sortType"), 1,
                         "FILE-02: list sortType default must be 1")

        dl = server.request("GET", "/api/download-url?fileId=f1")
        self.assertEqual(dl.status, 200, "FILE-04: /api/download-url -> 200")
        self.assertEqual(dl.json.get("signedURL"),
                         f"{self.cloud.download_base}/download/f1",
                         "FILE-04: signedURL must pass through")
        self.assertEqual(dl.json.get("urlDuration"), 1800,
                         "FILE-04: urlDuration must pass through")
        self.assertEqual(self._reqs("/userres/v1/get_res_download_url")[-1]["body"],
                         {"fileId": "f1"},
                         "FILE-04: fileId must be forwarded to the cloud")

        self.cloud.assets_error = "assets-down"
        user_no_assets = server.request("GET", "/api/user")
        self.assertEqual(user_no_assets.status, 200,
                         "FILE-01: asset failure must not fail the user route")
        self.assertNotIn("assets", user_no_assets.json,
                         "FILE-01: failed assets response must not be merged")

        self.cloud.list_error = "list-down"
        files_err = server.request("GET", "/api/files?parentId=root1")
        self.assertEqual(files_err.status, 500,
                         "FILE-02: cloud list failure must return 500")
        self.assertIn("list-down", files_err.json.get("error", ""),
                      "FILE-02: cloud error message must be surfaced")

    # ------------------------------------------------------------------
    # FILE-05..08: folder, move, delete, trash
    # ------------------------------------------------------------------
    def test_FILE_05_07_folder_move_delete_and_errors(self):
        """FILE-05/06/07: create-folder, move/fallback, delete and validation."""
        server = self.start()

        bad_folder = server.request("POST", "/api/create-folder", body={})
        self.assertEqual(bad_folder.status, 400,
                         "FILE-05: missing folder name must return 400")
        self.assertEqual(bad_folder.json.get("msg"), "文件夹名称不能为空",
                         "FILE-05: missing name message must be stable")
        self.assertEqual(self._reqs("/userres/v1/file/create_dir"), [],
                         "FILE-05: missing name must not call cloud")

        created = server.request(
            "POST", "/api/create-folder",
            body={"name": "新目录", "parentId": "p1"},
        )
        self.assertEqual(created.status, 200, "FILE-05: create-folder -> 200")
        self.assertEqual(created.json.get("code"), 0,
                         "FILE-05: successful cloud code must pass through")
        self.assertEqual(created.json.get("data", {}).get("fileId"), "dir-1",
                         "FILE-05: folder id must pass through")
        create_body = self._reqs("/userres/v1/file/create_dir")[-1]["body"]
        self.assertEqual(create_body, {"dirName": "新目录", "name": "新目录",
                                       "parentId": "p1"},
                         "FILE-05: create_dir body must carry name/parentId")

        self.cloud.create_dir_error = "dir-exists"
        created_err = server.request(
            "POST", "/api/create-folder",
            body={"dirName": "dup", "parentId": ""},
        )
        self.assertEqual(created_err.status, 200,
                         "FILE-05: cloud logical error is returned as HTTP 200 body")
        self.assertEqual(created_err.json.get("code"), 1,
                         "FILE-05: cloud error code must pass through")
        self.assertIn("dir-exists", created_err.json.get("msg", ""),
                      "FILE-05: cloud error message must pass through")
        self.cloud.create_dir_error = None

        bad_move = server.request("POST", "/api/files/move", body={})
        self.assertEqual(bad_move.status, 400,
                         "FILE-06: missing fileIds must return 400")
        self.assertEqual(bad_move.json.get("error"), "请选择要移动的文件",
                         "FILE-06: missing move error message must be stable")

        moved = server.request(
            "POST", "/api/files/move",
            body={"fileIds": ["f1", "f2"], "targetParentId": "p2"},
        )
        self.assertEqual(moved.status, 200, "FILE-06: move -> 200")
        self.assertIs(moved.json.get("success"), True, "FILE-06: move must succeed")
        self.assertEqual(moved.json.get("moved"), 2,
                         "FILE-06: moved count must equal input fileIds")
        move_body = self._reqs("/userres/v1/file/move_file")[-1]["body"]
        self.assertEqual(move_body, {"fileIds": ["f1", "f2"], "parentId": "p2"},
                         "FILE-06: move body must carry fileIds/parentId")

        single = server.request(
            "POST", "/api/files/move",
            body={"fileId": "f3", "targetParentId": "p3"},
        )
        self.assertEqual(single.status, 200, "FILE-06: single fileId move -> 200")
        self.assertEqual(self._reqs("/userres/v1/file/move_file")[-1]["body"],
                         {"fileIds": ["f3"], "parentId": "p3"},
                         "FILE-06: single fileId must normalize to fileIds array")

        self.cloud.move_error = "short-route-unavailable"
        fallback = server.request(
            "POST", "/api/files/move",
            body={"fileIds": ["f4"], "targetParentId": "p4"},
        )
        self.assertEqual(fallback.status, 200,
                         "FILE-06: alternate move route must be used on failure")
        self.assertEqual(self.cloud.moved_alt[-1],
                         {"fileIds": ["f4"], "parentId": "p4"},
                         "FILE-06: fallback route must receive the same body")
        self.cloud.move_error = None

        bad_delete = server.request("POST", "/api/delete-file", body={})
        self.assertEqual(bad_delete.status, 400,
                         "FILE-07: missing fileId must return 400")
        self.assertEqual(bad_delete.json.get("error"), "请提供 fileId",
                         "FILE-07: missing fileId message must be stable")

        deleted = server.request("POST", "/api/delete-file", body={"fileId": "f9"})
        self.assertEqual(deleted.status, 200, "FILE-07: delete-file -> 200")
        self.assertEqual(deleted.json.get("status"), "success",
                         "FILE-07: clear restore success marker required")
        self.assertEqual(deleted.json.get("msg"), "删除成功",
                         "FILE-07: delete success message must be stable")
        self.assertEqual(self._reqs("/userres/v1/file/delete_file")[-1]["body"],
                         {"fileIds": ["f9"]},
                         "FILE-07: delete body must wrap fileId in fileIds")

        self.cloud.delete_error = "delete-denied"
        delete_err = server.request("POST", "/api/delete-file", body={"fileId": "f9"})
        # D45 G-06: Rust maps cloud business delete failures to 400; the sealed
        # legacy baseline keeps its historical 500. Both exact contracts are
        # asserted per target, without weakening the error-message check below.
        expected_delete_status = 400 if _is_rust_target() else 500
        self.assertEqual(
            delete_err.status,
            expected_delete_status,
            "FILE-07: cloud business delete failure must return "
            "400 for Rust (D43 G-06) / 500 for legacy baseline",
        )
        self.assertIn("delete-denied", delete_err.json.get("error", ""),
                      "FILE-07: cloud business delete error message must be surfaced")
        self.cloud.delete_error = None

    def test_FILE_03_08_trash_list_restore_delete_clear(self):
        """FILE-03/08: trash list params/error and restore/delete/clear operations."""
        self.cloud.trash_list = [{"fileId": "t1", "fileName": "trash.mp4"}]
        server = self.start()

        listing = server.request("GET", "/api/trash?page=2&pageSize=3")
        self.assertEqual(listing.status, 200, "FILE-03: trash list -> 200")
        self.assertEqual(listing.json.get("list"), self.cloud.trash_list,
                         "FILE-03: trash list must pass through")
        self.assertEqual(listing.json.get("total"), 1,
                         "FILE-03: trash total must pass through")
        body = self._reqs("/userres/v1/file/get_file_list")[-1]["body"]
        self.assertEqual(body.get("dirType"), 4,
                         "FILE-03: trash list must use dirType=4")
        self.assertEqual((body.get("page"), body.get("pageSize")), (2, 3),
                         "FILE-03: valid page/pageSize must be forwarded")
        self.assertEqual((body.get("orderBy"), body.get("sortType")), (12, 1),
                         "FILE-03: trash list defaults must be orderBy 12/sortType 1")

        invalid = server.request("GET", "/api/trash?page=bad&pageSize=bad")
        self.assertEqual(invalid.status, 200,
                         "FILE-03: invalid paging must fall back, not crash")
        fallback = self._reqs("/userres/v1/file/get_file_list")[-1]["body"]
        self.assertEqual((fallback.get("page"), fallback.get("pageSize")), (0, 100),
                         "FILE-03: invalid paging falls back to page 0/size 100")

        self.cloud.trash_error = "trash-down"
        trash_err = server.request("GET", "/api/trash")
        self.assertEqual(trash_err.status, 500,
                         "FILE-03: cloud trash failure must return 500")
        self.assertEqual(trash_err.json.get("list"), [],
                         "FILE-03: trash error body must include empty list")
        self.assertEqual(trash_err.json.get("total"), 0,
                         "FILE-03: trash error body must include total 0")
        self.assertIn("trash-down", trash_err.json.get("error", ""),
                      "FILE-03: trash error must be surfaced")
        self.cloud.trash_error = None

        restore_missing = server.request("POST", "/api/trash/restore", body={})
        self.assertEqual(restore_missing.status, 400,
                         "FILE-08: restore without fileIds must be 400")
        restore = server.request(
            "POST", "/api/trash/restore", body={"fileIds": ["t1", "t2"]}
        )
        self.assertEqual(restore.status, 200, "FILE-08: restore -> 200")
        self.assertEqual(restore.json.get("status"), "success",
                         "FILE-08: restore must report success status")
        self.assertEqual(self.cloud.recycled[-1], {"fileIds": ["t1", "t2"]},
                         "FILE-08: restore must send fileIds to recycle_file")

        delete_missing = server.request("POST", "/api/trash/delete", body={})
        self.assertEqual(delete_missing.status, 400,
                         "FILE-08: trash delete without fileIds must be 400")
        purge = server.request(
            "POST", "/api/trash/delete", body={"fileIds": ["t3"]}
        )
        self.assertEqual(purge.status, 200, "FILE-08: trash purge -> 200")
        self.assertEqual(purge.json.get("status"), "success",
                         "FILE-08: trash purge must report success status")
        self.assertEqual(self._reqs("/userres/v1/file/delete_file")[-1]["body"],
                         {"fileIds": ["t3"]},
                         "FILE-08: trash purge uses delete_file with fileIds")

        cleared = server.request("POST", "/api/trash/clear")
        self.assertEqual(cleared.status, 200, "FILE-08: trash clear -> 200")
        self.assertEqual(cleared.json.get("status"), "success",
                         "FILE-08: trash clear must report success status")
        self.assertTrue(self.cloud.cleared_recycle,
                        "FILE-08: trash clear must call clear_recycle_bin")

    # ------------------------------------------------------------------
    # OFF-01..11: resolve / magnet / torrent / controls
    # ------------------------------------------------------------------
    def test_OFF_02_04_resolve_magnet_torrent_controls(self):
        """OFF-02/03/04/05/06/07/09/10/11: resolve shapes and cloud task controls."""
        server = self.start()

        empty = server.request("POST", "/api/cloud-add/resolve", body={})
        self.assertEqual(empty.status, 400,
                         "OFF-11: resolve without url must be 400")
        self.assertEqual(empty.json.get("error"), "URL 不能为空",
                         "OFF-11: empty url message must be stable")
        self.assertEqual(self._reqs("/cloudcollection/v1/resolve_res"), [],
                         "OFF-11: empty url must not call cloud resolve")

        self.cloud.resolve_data = {
            "btResInfo": {
                "fileName": "Title",
                "fileSize": 100,
                "subfilesNum": 2,
                "subfiles": [
                    {"fileIndex": 0, "fileName": "a.mp4", "fileSize": 60},
                    {"fileIndex": 1, "fileName": "b.srt", "fileSize": 40},
                ],
                "excludeIndices": [1],
            }
        }
        bt = server.request("POST", "/api/cloud-add/resolve",
                            body={"url": MAGNET})
        self.assertEqual(bt.status, 200, "OFF-11: resolve bt -> 200")
        payload = bt.json
        self.assertIs(payload.get("success"), True, "OFF-11: success flag required")
        self.assertEqual(payload.get("type"), "bt", "OFF-11: btResInfo -> type=bt")
        self.assertEqual(payload.get("title"), "Title", "OFF-11: title mapping")
        self.assertEqual(payload.get("totalSize"), 100, "OFF-11: totalSize mapping")
        self.assertEqual(payload.get("formattedTotalSize"), "100 B",
                         "OFF-11: formattedTotalSize mapping")
        self.assertEqual(payload.get("url"), MAGNET, "OFF-11: url echo")
        self.assertIs(payload.get("hasSubfiles"), True,
                      "OFF-11: subfiles present -> hasSubfiles true")
        self.assertEqual(len(payload.get("files", [])), 2,
                         "OFF-11: file entries must be preserved")
        self.assertEqual([f["selected"] for f in payload["files"]], [True, False],
                         "OFF-11: excludeIndices must clear selected flag")
        self.assertEqual(payload["files"][0]["fileIndex"], 0,
                         "OFF-11: fileIndex must be present")
        self.assertEqual(payload["files"][0]["formattedSize"], "60 B",
                         "OFF-11: per-file formattedSize must be present")
        self.assertEqual(self._reqs("/cloudcollection/v1/resolve_res")[-1]["body"],
                         {"url": MAGNET},
                         "OFF-11: resolve_res body must carry url")

        self.cloud.resolve_data = {
            "urlResInfo": {"fileName": "direct.bin", "fileSize": 2048}
        }
        url_res = server.request("POST", "/api/cloud-add/resolve",
                                 body={"url": "http://example.invalid/direct.bin"})
        self.assertEqual(url_res.status, 200, "OFF-11: resolve url -> 200")
        self.assertEqual(url_res.json.get("type"), "url",
                         "OFF-11: urlResInfo -> type=url")
        self.assertEqual(url_res.json.get("totalSize"), 2048,
                         "OFF-11: url fileSize mapping")
        self.assertEqual(url_res.json.get("formattedTotalSize"), "2.0 KB",
                         "OFF-11: url formatted size mapping")
        self.assertEqual(len(url_res.json.get("files", [])), 1,
                         "OFF-11: url resolution emits one file entry")
        self.assertIs(url_res.json["files"][0].get("selected"), True,
                      "OFF-11: url file is selected by default")

        self.cloud.resolve_data = {}
        generic = server.request("POST", "/api/cloud-add/resolve",
                                 body={"url": "http://example.invalid/plain"})
        self.assertEqual(generic.json.get("type"), "generic",
                         "OFF-11: unknown resource -> type=generic")
        self.assertEqual(generic.json.get("totalSize"), 0,
                         "OFF-11: generic totalSize must be 0")
        self.assertEqual(generic.json.get("formattedTotalSize"), "未知大小",
                         "OFF-11: generic formatted size must be stable")
        self.assertEqual(generic.json.get("files"), [],
                         "OFF-11: generic has no file entries")

        self.cloud.resolve_error = "resolve-fail"
        failed = server.request("POST", "/api/cloud-add/resolve",
                                body={"url": MAGNET})
        self.assertEqual(failed.status, 500,
                         "OFF-11: cloud resolve failure must return 500")
        self.assertIn("resolve-fail", failed.json.get("error", ""),
                      "OFF-11: resolve failure message must be surfaced")
        self.cloud.resolve_error = None

        # multipart torrent resolution
        self.cloud.torrent_resolve = {
            "btResInfo": {
                "infoHash": "INFO123",
                "fileName": "TorrentTitle",
                "fileSize": 123,
                "subfilesNum": 1,
                "subfiles": [{"fileIndex": 0, "fileName": "x.mp4", "fileSize": 123}],
                "excludeIndices": [],
            }
        }
        boundary, body = multipart([
            ("torrent", b"TORRENT-SYNTHETIC-BYTES", "sample.torrent"),
        ])
        torrent_resolve = server.request(
            "POST", "/api/cloud-add/resolve", body=body,
            headers={"Content-Type": f"multipart/form-data; boundary={boundary}"},
        )
        self.assertEqual(torrent_resolve.status, 200,
                         "OFF-11: torrent multipart resolve -> 200")
        self.assertEqual(torrent_resolve.json.get("type"), "bt",
                         "OFF-11: torrent resolve returns type=bt")
        self.assertEqual(torrent_resolve.json.get("title"), "TorrentTitle",
                         "OFF-11: torrent title mapping")
        self.assertEqual(torrent_resolve.json.get("url"),
                         "magnet:?xt=urn:btih:INFO123",
                         "OFF-11: torrent url derived from infoHash")
        self.assertEqual(len(torrent_resolve.json.get("files", [])), 1,
                         "OFF-11: torrent subfiles mapped")
        resolve_torrent_reqs = self._reqs("/cloudcollection/v1/resolve_torrent")
        self.assertTrue(resolve_torrent_reqs,
                        "OFF-11: torrent resolve must call resolve_torrent")
        self.assertIn("TORRENT-SYNTHETIC-BYTES",
                      str(resolve_torrent_reqs[-1]["body"]),
                      "OFF-11: torrent bytes must be forwarded")

        _, no_torrent_body = multipart([("parentId", b"p1", None)])
        missing_torrent = server.request(
            "POST", "/api/cloud-add/resolve", body=no_torrent_body,
            headers={"Content-Type": f"multipart/form-data; boundary={boundary}"},
        )
        self.assertEqual(missing_torrent.status, 400,
                         "OFF-11: multipart without torrent field must be 400")
        self.assertEqual(missing_torrent.json.get("error"), "未找到 .torrent 种子文件",
                         "OFF-11: missing torrent message must be stable")

        # magnet submit without wrap folder
        magnet = server.request(
            "POST", "/api/cloud-add/magnet",
            body={"url": MAGNET, "parentId": "p1", "newName": "Renamed"},
        )
        self.assertEqual(magnet.status, 200, "OFF-03: magnet submit -> 200")
        self.assertEqual(magnet.json.get("data", {}).get("taskId"), "ct-1",
                         "OFF-03: taskId must pass through")
        self.assertEqual(self.cloud.created_tasks[-1],
                         {"url": MAGNET, "parentId": "p1", "newName": "Renamed"},
                         "OFF-09: create_task body must carry url/parentId/newName")

        # magnet with wrap folder creates/reuses folder first
        self.cloud.file_pages["p1"] = []
        wrapped = server.request(
            "POST", "/api/cloud-add/magnet",
            body={"url": MAGNET, "parentId": "p1",
                  "wrapFolderName": "WrapName"},
        )
        self.assertEqual(wrapped.status, 200, "OFF-03: wrapped magnet -> 200")
        self.assertEqual(wrapped.json.get("wrapFolderName"), "WrapName",
                         "OFF-03: response must echo wrapFolderName")
        self.assertEqual(self._reqs("/userres/v1/file/create_dir")[-1]["body"]
                         .get("dirName"), "WrapName",
                         "OFF-03: wrap folder must be created by sanitized name")
        self.assertEqual(self.cloud.created_tasks[-1].get("parentId"), "dir-1",
                         "OFF-03: create_task must target the new wrap folder")

        self.cloud.create_error = "create-fail"
        failed_magnet = server.request(
            "POST", "/api/cloud-add/magnet",
            body={"url": MAGNET, "parentId": "p1"},
        )
        self.assertEqual(failed_magnet.status, 200,
                         "OFF-03: cloud create logical error stays HTTP 200 body")
        self.assertEqual(failed_magnet.json.get("code"), 1,
                         "OFF-03: cloud create error code passes through")
        self.assertIn("create-fail", failed_magnet.json.get("msg", ""),
                      "OFF-03: cloud create error message passes through")
        self.cloud.create_error = None

        # torrent submit (resolve_torrent + create_task)
        _, torrent_body = multipart([
            ("torrent", b"TORRENT-ADD-BYTES", "add.torrent"),
            ("parentId", b"p2", None),
            ("fileIndexes", b"[0]", None),
            ("newName", b"CustomTorrent", None),
        ])
        torrent_add = server.request(
            "POST", "/api/cloud-add/torrent", body=torrent_body,
            headers={"Content-Type": f"multipart/form-data; boundary={boundary}"},
        )
        self.assertEqual(torrent_add.status, 200, "OFF-04: torrent add -> 200")
        self.assertTrue(
            str(torrent_add.json.get("data", {}).get("taskId") or "").startswith("ct-"),
            "OFF-04: torrent taskId must pass through",
        )
        self.assertEqual(self.cloud.created_tasks[-1], {
            "url": "magnet:?xt=urn:btih:INFO123",
            "parentId": "p2",
            "fileIndexes": [0],
            "newName": "CustomTorrent",
        }, "OFF-04/09: torrent submit must map to create_task body")

        missing_add = server.request(
            "POST", "/api/cloud-add/torrent", body=no_torrent_body,
            headers={"Content-Type": f"multipart/form-data; boundary={boundary}"},
        )
        self.assertEqual(missing_add.status, 400,
                         "OFF-04: torrent add without torrent field must be 400")
        self.assertEqual(missing_add.json.get("error"), "No torrent file found",
                         "OFF-04: torrent add missing message must be stable")

        # cloud task controls
        self.cloud.tasks = [{"taskId": "t1", "status": 1, "fileName": "run.mp4"}]
        tasks = server.request("GET", "/api/cloud-add/tasks")
        self.assertEqual(tasks.status, 200, "OFF-01: cloud tasks -> 200")
        self.assertEqual(tasks.json.get("total"), 1, "OFF-01: total must pass through")
        self.assertEqual(tasks.json.get("list"), self.cloud.tasks,
                         "OFF-01: list must pass through")
        self.assertEqual(self._reqs("/cloudcollection/v1/list_task")[-1]["body"],
                         {"page": 0, "pageSize": 100, "type": 0},
                         "OFF-01/10: list_task body must request first 100 tasks")

        deleted = server.request(
            "POST", "/api/cloud-add/delete",
            body={"taskId": "t1", "deleteFile": True},
        )
        self.assertEqual(deleted.status, 200, "OFF-05: cloud delete -> 200")
        self.assertEqual(self.cloud.deleted[-1],
                         {"taskIds": ["t1"], "deleteFile": True},
                         "OFF-05: delete body must use taskIds list + deleteFile bool")

        deleted_keep = server.request(
            "POST", "/api/cloud-add/delete",
            body={"taskId": "t2", "deleteFile": False},
        )
        self.assertEqual(deleted_keep.status, 200, "OFF-05: delete without file -> 200")
        self.assertEqual(self.cloud.deleted[-1],
                         {"taskIds": ["t2"], "deleteFile": False},
                         "OFF-05: deleteFile false must be preserved")

        retried = server.request("POST", "/api/cloud-add/retry",
                                 body={"taskId": "t1"})
        self.assertEqual(retried.status, 200, "OFF-06: retry -> 200")
        self.assertEqual(self.cloud.retried[-1], {"taskIds": ["t1"]},
                         "OFF-06: retry body must use taskIds list")

        paused = server.request("POST", "/api/cloud-add/pause",
                                body={"taskId": "t1"})
        self.assertEqual(paused.status, 200, "OFF-07: pause -> 200")
        self.assertEqual(self.cloud.paused[-1], {"taskIds": ["t1"]},
                         "OFF-07: pause body must use taskIds list")
        self.cloud.pause_error = {"code": 128, "msg": "路径不允许访问"}
        pause_busy = server.request("POST", "/api/cloud-add/pause",
                                    body={"taskId": "t1"})
        self.assertEqual(pause_busy.status, 200,
                         "OFF-07: logical pause error stays HTTP 200 body")
        self.assertEqual(pause_busy.json, self.cloud.pause_error,
                         "OFF-07: cloud 128 error body must pass through")
        self.cloud.pause_error = None


    # ------------------------------------------------------------------
    # OFF-11: 1.3.35 large-file cloud task list / clear contract
    # ------------------------------------------------------------------
    @unittest.skipUnless(
        _is_rust_target(),
        "1.3.35 Rust only: cloud task list/clear contract (legacy archive keeps 1.3.34)",
    )
    def test_OFF_11_large_file_cloud_task_list_shapes_and_clear(self):
        """OFF-11: live empty payloads, huge values, status-driven clear, cursor."""
        self.cloud.list_task_payload = {
            "statusCounts": [{}, {"status": 1}, {"status": 2}, {"status": 3},
                             {"status": 1}, {"status": 5}],
        }
        server = self.start()

        # 1) Live 1.3.34 answer for an account without task records: only
        # statusCounts, no `list` key. The route must still expose list: [].
        empty = server.request("GET", "/api/cloud-add/tasks")
        self.assertEqual(empty.status, 200, empty.text)
        self.assertEqual(empty.json.get("list"), [],
                         "OFF-11: omitted list must normalize to an empty array")
        self.assertEqual(empty.json.get("statusCounts"),
                         self.cloud.list_task_payload["statusCounts"],
                         "OFF-11: statusCounts must pass through untouched")
        self.assertEqual(self.cloud.list_task_requests[-1],
                         {"page": 0, "pageSize": 100, "type": 0},
                         "OFF-11: first page keeps the proven legacy body")

        # 2) New API shape: 64-bit numeric ids, string size/status/progress,
        # placeholder fileId while running (SNOS-334, 24.47 GB).
        self.cloud.list_task_payload = {
            "list": [{
                "taskId": 1985040382926712915,
                "status": "1",
                "progress": "0%",
                "totalSize": "26242646022",
                "fileId": 1985040393043357778,
                "errCode": "0",
                "fileName": "489155.com@SNOS-334.mp4",
                "isDir": False,
                "files": [{
                    "name": "489155.com@SNOS-334.mp4",
                    "size": "26242646022",
                    "progress": "0%",
                    "status": "1",
                    "btIndex": 0,
                    "selected": True,
                }],
            }],
            "total": 1,
            "hasMore": False,
        }
        listed = server.request("GET", "/api/cloud-add/tasks")
        self.assertEqual(listed.status, 200, listed.text)
        task = listed.json["list"][0]
        self.assertEqual(task["taskId"], "1985040382926712915",
                         "OFF-11: 64-bit taskId must stay an exact string")
        self.assertEqual(task["fileId"], "1985040393043357778",
                         "OFF-11: 64-bit fileId must stay an exact string")
        self.assertEqual(task["status"], 1, "OFF-11: numeric status string normalizes")
        self.assertEqual(task["progress"], 0, "OFF-11: '0%' progress normalizes")
        self.assertEqual(task["totalSize"], 26242646022,
                         "OFF-11: string 24.47 GB size normalizes to a number")
        self.assertEqual(task["errCode"], 0, "OFF-11: errCode '0' is not an error")
        self.assertEqual(task["files"][0]["size"], 26242646022)
        self.assertEqual(listed.json["hasMore"], False)

        # 3) clear-finished only deletes terminal records: a running task that
        # already carries a placeholder fileId keeps its record.
        self.cloud.list_task_payload = {
            "list": [
                {"taskId": "run-1", "status": 1, "fileId": "placeholder",
                 "errCode": "0", "fileName": "SNOS-334.mp4"},
                {"taskId": "done-1", "status": 2, "fileId": "f-done", "progress": 100},
                {"taskId": "fail-1", "status": 3, "errCode": 7},
            ],
            "total": 3,
        }
        self.cloud.deleted.clear()
        cleared = server.request("POST", "/api/cloud-add/clear-finished", body={})
        self.assertEqual(cleared.status, 200, cleared.text)
        self.assertEqual(cleared.json.get("cleared"), 2,
                         "OFF-11: only terminal records are cleared")
        self.assertEqual(cleared.json.get("total"), 3)
        self.assertEqual(cleared.json.get("failed"), 0)
        self.assertEqual(self.cloud.deleted[-1],
                         {"taskIds": ["done-1", "fail-1"], "deleteFile": False},
                         "OFF-11: running placeholder task must not be deleted")

        # 4) Cursor-paginated responses are followed and echoed on later pages.
        self.cloud.list_task_payload = None
        self.cloud.list_task_pages = [
            {"list": [{"taskId": "t1", "status": 2, "fileId": "f1"}],
             "hasMore": True, "cursor": "c2"},
            {"list": [{"taskId": "t2", "status": 1, "fileId": "placeholder"}],
             "hasMore": False, "cursor": "c3"},
        ]
        self.cloud.deleted.clear()
        before = len(self.cloud.list_task_requests)
        cleared = server.request("POST", "/api/cloud-add/clear-finished", body={})
        self.assertEqual(cleared.status, 200, cleared.text)
        self.assertEqual(cleared.json.get("cleared"), 1, cleared.text)
        pages = self.cloud.list_task_requests[before:]
        self.assertEqual(pages, [
            {"page": 0, "pageSize": 100, "type": 0},
            {"page": 1, "pageSize": 100, "type": 0, "cursor": "c2"},
        ], "OFF-11: cursor continuation echoes cursor on the next page")
        self.assertEqual(self.cloud.deleted[-1],
                         {"taskIds": ["t1"], "deleteFile": False})

if __name__ == "__main__":
    unittest.main()