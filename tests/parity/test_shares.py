"""Isolated Web + CLI share tests against the pinned loopback TLS proxy."""

import contextlib
import http.client
import json
import secrets
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

from tests.parity.test_session_lifecycle import FakeCloud, Server, binary_path


class Shares(FakeCloud):
    def __init__(self):
        self.token = secrets.token_hex(12)
        self.url_mock = "https://www.guangyapan.com/s/mock?shareCode=route"
        self.code = secrets.token_hex(2)
        self.replies = {}
        super().__init__()

    def _respond(self, method, path, body):
        op = path.split("/")[-1]
        if op in self.replies:
            return self.replies[op]
        row = {
            "fileId": "item",
            "fileName": "file",
            "fileSize": 17,
            "signedURL": self.url_mock,
        }
        if op == "get_info_by_file_id":
            return {
                "data": {
                    "fileInfo": {
                        **row,
                        "fileId": body["fileId"],
                        "resType": 2 if body["fileId"] == "dir" else 1,
                    }
                }
            }
        if op == "get_share_page_files_list":
            n = body["cursor"]
            return {
                "data": {
                    "cursor": 1,
                    "hasMore": not n,
                    "list": [{**row, "fileId": f"root{n}"}],
                }
            }
        data = {
            "share_file": {
                "shareUrl": self.url_mock,
                "shareCode": "not-the-code",
                "code": body.get("code") or self.code,
            },
            "get_share_access_token": {"accessToken": self.token},
            "get_share_summary": {"userId": "other"},
            "get_share_file_detail": {"list": [row]},
            "share_page_search_files": {
                "list": [row],
                "hasMore": True,
                "accessToken": self.token,
            },
            "restore_share": {"taskId": "receipt"},
            "get_task_status": {"status": "2"},
        }.get(op)
        if data is None:
            return super()._respond(method, path, body)
        return {"code": None, "data": data, "msg": self.token}


class ShareContract(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.cloud = Shares()
        self.addCleanup(self.cloud.stop)
        config = Path(tmp.name, "config.json")
        config.write_text(
            json.dumps(
                {
                    "access_token": secrets.token_hex(16),
                    "expires_at": time.time() + 3600,
                    "sub": "me",
                    "download_dir": tmp.name,
                }
            ),
            encoding="utf8",
        )
        self.server = Server(tmp.name, str(config), self.cloud)
        self.addCleanup(self.server.stop)
        self.server.start()
        self.ref = {"share_url": self.cloud.url_mock + "&code=embedded"}
        self.save = dict(self.ref, target_parent_id="dir")

    def call(self, action, body, expected=200):
        status, result = self.server.req("POST", "/api/share/" + action, body)
        self.assertEqual(status, expected, result)
        self.assertNotIn(self.cloud.token, str(result))
        if action != "create" or expected != 200:
            self.assertNotIn(self.cloud.url_mock, str(result))
        return result

    def last(self, op):
        return next(
            r["body"]
            for r in reversed(self.cloud.snapshot())
            if r["path"].endswith("/" + op)
        )

    def cli(self, action, body, success=True):
        p = subprocess.run(
            [binary_path(), "share", action],
            cwd=self.server.tmp,
            env=self.server.env(),
            input=json.dumps(body).encode(),
            capture_output=True,
            timeout=20,
            check=False,
        )
        self.assertEqual(p.returncode == 0, success, p.stderr)
        self.assertNotIn(self.cloud.token.encode(), p.stdout + p.stderr)
        self.assertNotIn(self.cloud.url_mock.encode(), p.stderr)
        return json.loads(p.stdout) if success else {"error": p.stderr.decode()}

    def test_create(self):
        ids = ["item", "dir"]
        r = self.call("create", {"remote_ids": ids})
        self.assertEqual(
            r,
            {
                "title": "file等2个文件",
                "code": self.cloud.code,
                "shareUrl": self.cloud.url_mock,
            },
        )
        self.assertEqual(
            self.last("share_file"),
            {
                "fileIds": ids,
                "title": r["title"],
                "code": "",
                "shareType": 1,
                "downloadType": 1,
                "validateDuration": 0,
                "maxRestoreCount": 0,
            },
        )
        r = self.cli(
            "create",
            {
                "remote_ids": ids,
                "share_type": 2,
                "title": "test",
                "code": self.cloud.code,
                "download_type": 0,
                "validity_seconds": 31536000,
            },
        )
        self.assertEqual(r["code"], self.cloud.code)
        self.assertEqual(self.last("share_file")["validateDuration"], 31536000)
        self.assertEqual(self.last("share_file")["downloadType"], 0)
        self.assertNotIn(
            "code", self.call("create", {"remote_ids": ids, "share_type": 0})
        )
        self.assertEqual(self.cloud.count("share_page_search_files"), 0)
        self.cloud.replies["get_info_by_file_id"] = {
            "data": {"fileId": "item", "shareAuditStatus": "3"}
        }
        r = self.call("create", {"remote_ids": ids, "title": "test"}, 400)
        self.assertEqual(r["code"], "SHARE_FILE_REJECTED")
        self.assertEqual(self.cloud.count("share_file"), 3)

    def test_search_save_and_poll(self):
        q = dict(self.ref, keyword="abc", page=1, page_size=2, code=self.cloud.code)
        result = self.call("search", q)
        self.assertEqual(
            result["items"],
            [
                {
                    "id": "item",
                    "name": "file",
                    "type": "file",
                    "size": 17,
                    "parent_id": "",
                }
            ],
        )
        self.assertIsNone(result["total"])
        self.assertTrue(result["has_more"])
        self.assertEqual(
            self.last("get_share_access_token"),
            {"shareId": "mock", "code": self.cloud.code},
        )
        self.assertEqual(
            self.last("share_page_search_files"),
            {
                "accessToken": self.cloud.token,
                "keyword": "abc",
                "page": 1,
                "pageSize": 2,
            },
        )
        self.assertEqual(self.cli("search", q), result)
        self.assertEqual(len(self.call("roots", self.ref)["items"]), 2)
        result = self.call("save", self.save)
        self.assertEqual(result["state"], "SUBMITTED")
        self.assertEqual(self.last("get_share_access_token")["code"], "embedded")
        self.assertEqual(
            self.last("get_share_summary"), {"shareId": "mock", "needFileNum": False}
        )
        self.assertEqual(
            self.last("restore_share"),
            {
                "fileIds": ["root0", "root1"],
                "accessToken": self.cloud.token,
                "parentId": "dir",
                "shareCode": "route",
            },
        )
        status = {"task_id": result["task_id"]}
        self.cloud.replies["get_task_status"] = {"data": {"status": 1}}
        self.assertEqual(self.call("status", status)["state"], "RUNNING")
        self.cloud.replies["get_task_status"] = {"data": {}}
        self.assertTrue(self.call("status", status, 502)["retryable"])
        self.cloud.replies.clear()
        self.assertEqual(self.cli("status", status)["state"], "COMPLETED")
        self.assertEqual(self.cloud.count("restore_share"), 1)
        self.cli("save", dict(self.save, target_parent_id="", remote_ids=["item"]))
        self.assertEqual(self.last("restore_share")["fileIds"], ["item"])
        self.assertEqual(self.last("get_share_file_detail")["fileIds"], ["item"])
        self.assertEqual(self.cloud.count("get_share_page_files_list"), 4)

    def test_errors_no_leaks_or_resubmission(self):
        replies = self.cloud.replies
        for code in [200, 201, 202, 203, 209, 127]:
            replies["get_share_access_token"] = {
                "code": str(code),
                "msg": self.cloud.url_mock + self.cloud.token,
            }
            r = self.call("save", self.save, 429 if code == 127 else 400)
            self.assertEqual(
                r["code"],
                "REMOTE_API_ERROR_127"
                if code == 127
                else "SHARE_INVALID"
                if code <= 202
                else "SHARE_CODE_INVALID",
            )
        self.assertIn(
            "REMOTE_API_ERROR_127", self.cli("save", self.save, False)["error"]
        )
        replies.clear()
        self.assertEqual(
            self.call("save", dict(self.save, remote_ids=["missing"]), 400)["code"],
            "SHARE_FILE_NOT_FOUND",
        )
        self.assertEqual(
            self.call("save", dict(self.save, target_parent_id="item"), 400)["code"],
            "REMOTE_TARGET_NOT_DIRECTORY",
        )
        replies["get_share_summary"] = {"data": {"userId": "me"}}
        self.assertEqual(
            self.call("save", self.save, 400)["code"], "SHARE_SELF_RESTORE"
        )
        replies.clear()
        self.assertEqual(self.cloud.count("restore_share"), 0)
        replies["restore_share"] = {"code": 204}
        self.assertEqual(
            self.call("save", self.save, 400)["code"], "SHARE_SELF_RESTORE"
        )
        replies["restore_share"] = {"data": {}}
        self.assertEqual(
            self.call("save", self.save, 502)["code"], "REMOTE_RESULT_UNKNOWN"
        )
        self.assertEqual(self.cloud.count("restore_share"), 2)
        replies["get_task_status"] = {
            "data": {"status": 3, "detail": {"msg": self.cloud.token}}
        }
        self.assertEqual(
            self.call("status", {"task_id": "receipt"}, 400)["code"],
            "REMOTE_OPERATION_FAILED",
        )
        for secret in [self.cloud.url_mock, self.cloud.token, "embedded"]:
            self.assertNotIn(
                secret, Path(self.server.log_path).read_text(encoding="utf8")
            )

    def test_cli_does_not_echo_accidental_arguments(self):
        result = subprocess.run(
            [binary_path(), "share", "save", self.cloud.url_mock],
            cwd=self.server.tmp,
            env=self.server.env(),
            capture_output=True,
            timeout=10,
            check=False,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertNotIn(self.cloud.url_mock.encode(), result.stdout + result.stderr)

    def test_web_auth_and_no_store(self):
        with contextlib.closing(
            http.client.HTTPConnection("127.0.0.1", self.server.port, timeout=10)
        ) as conn:
            conn.request(
                "POST",
                "/api/share/create",
                json.dumps({"remote_ids": ["item"]}),
                {"Content-Type": "application/json"},
            )
            response = conn.getresponse()
            self.assertEqual(response.status, 200)
            self.assertEqual(response.getheader("Cache-Control"), "no-store")
            response.read()
            conn.request(
                "POST", "/api/share/create", "{}", {"Content-Type": "text/plain"}
            )
            self.assertEqual(conn.getresponse().status, 415)
        large = {"share_url": self.cloud.url_mock, "keyword": "x" * 65536}
        self.assertEqual(self.call("search", large, 400)["code"], "INVALID_REQUEST")
        self.server.stop()
        config = Path(self.server.config_path)
        cfg = json.loads(config.read_text(encoding="utf8"))
        cfg["web_password_hash"] = secrets.token_hex(32)
        cfg["web_session_secret"] = secrets.token_hex(32)
        config.write_text(json.dumps(cfg), encoding="utf8")
        self.server.start()
        for action in ["search", "save", "create", "roots", "status"]:
            self.assertTrue(self.call(action, {}, 401)["web_auth_required"])
        self.assertEqual(self.cloud.count("share_file"), 1)

    def test_malformed_and_overflow_fail_closed(self):
        replies = self.cloud.replies
        replies["share_file"] = {
            "data": {"shareUrl": self.cloud.url_mock + "&accessToken=private"}
        }
        self.assertEqual(
            self.call("create", {"remote_ids": ["item"], "share_type": 0}, 502)["code"],
            "REMOTE_RESULT_UNKNOWN",
        )
        replies["share_page_search_files"] = {
            "data": {"items": [{"fileId": "item"}] * 101}
        }
        self.assertEqual(
            self.call("search", dict(self.ref, keyword="abc"), 502)["code"],
            "INVALID_API_RESPONSE",
        )
        replies["share_page_search_files"] = {
            "data": {
                "list": [
                    {"fileId": "item", "fileName": self.cloud.token, "resType": "2"}
                ],
                "total": "10",
                "page": "1",
                "pageSize": "2",
            }
        }
        page = self.call("search", dict(self.ref, keyword="abc"))
        self.assertEqual(page["items"][0]["type"], "directory")
        self.assertEqual(
            (page["page"], page["page_size"], page["total"], page["has_more"]),
            (1, 2, 10, True),
        )
        replies["get_share_page_files_list"] = {
            "data": {"list": [{"fileId": "item"}], "hasMore": "bad"}
        }
        self.assertEqual(
            self.call("save", self.save, 502)["code"], "INVALID_API_RESPONSE"
        )
        self.assertEqual(self.cloud.count("restore_share"), 0)
        replies["get_share_page_files_list"] = {
            "data": {"list": [{"fileId": str(i)} for i in range(100)]}
        }
        self.assertEqual(self.call("save", self.save)["count"], 100)
        self.assertEqual(len(self.last("restore_share")["fileIds"]), 100)

    def test_oversized_upstream_never_reaches_output(self):
        self.cloud.replies["get_share_access_token"] = {
            "data": {"accessToken": self.cloud.token},
            "padding": "x" * (8 * 1024 * 1024),
        }
        result = self.call("search", dict(self.ref, keyword="test"), 502)
        self.assertEqual(result["code"], "INVALID_API_RESPONSE")
        self.assertEqual(self.cloud.count("share_page_search_files"), 0)

    def test_roots_and_validation(self):
        for invalid in [
            dict(self.save, target_parent_id="*"),
            dict(self.save, remote_ids=[]),
            dict(self.save, remote_ids=["a", "a"]),
            dict(self.save, remote_ids=[str(i) for i in range(101)]),
            dict(self.save, share_url="https://localhost/s/mock"),
        ]:
            self.assertEqual(self.call("save", invalid, 400)["code"], "INVALID_REQUEST")
        self.assertEqual(self.cloud.count("get_share_access_token"), 0)
        for data, expected in [
            ({"list": []}, "SHARE_CONTENT_UNAVAILABLE"),
            ({"cursor": 0, "hasMore": True}, "INVALID_API_RESPONSE"),
            (
                {"list": [{"fileId": str(i)} for i in range(101)]},
                "TOO_MANY_SHARE_ROOTS",
            ),
        ]:
            self.cloud.replies["get_share_page_files_list"] = {"data": data}
            r = self.call(
                "save", self.save, 502 if expected == "INVALID_API_RESPONSE" else 400
            )
            self.assertEqual(r["code"], expected)
            self.assertEqual(r["retryable"], expected == "SHARE_CONTENT_UNAVAILABLE")
        self.assertEqual(self.cloud.count("restore_share"), 0)


if __name__ == "__main__":
    unittest.main()
