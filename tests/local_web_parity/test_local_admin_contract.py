"""D9 local administration HTTP contract judge (legacy baseline + replaceable target).

Black-box over loopback HTTP.  Assertions encode the sealed legacy `a422a06`
public contract for the seven routes wired by D6:

  GET  /api/logs        GET  /api/logs/export   POST /api/logs/clear
  POST /api/logs/report GET  /api/fs/browse     GET  /api/fs/check-file
  POST /api/fs/mkdir

Running the suite with the default target (``python main.py``) is the legacy
baseline; pointing ``LOCAL_WEB_TARGET_EXE`` at the Rust binary yields the
independent differential result.  Known legacy defects and approved tightening
differences are recorded explicitly; assertions are never relaxed per target.
"""

# ruff: noqa: S101

import os
import sys
import unittest
import urllib.parse

_HERE = os.path.dirname(os.path.abspath(__file__))
if _HERE not in sys.path:
    sys.path.insert(0, _HERE)

from harness import (  # noqa: E402
    MockNetworkGuard,
    base_config,
    make_link,
    make_temp_dir,
    pbkdf2_hash,
    start_server,
)

PASSWORD = "d9-parity-pass-123"  # noqa: S105


class LocalAdminParityTest(unittest.TestCase):
    def setUp(self):
        self.tmp = make_temp_dir(self, prefix="gyp-d9-local-")
        self.guard = MockNetworkGuard().start()
        self.addCleanup(self.guard.stop)

    def start(self, *, password=None, **overrides):
        cfg = base_config(self.tmp, **overrides)
        if password is not None:
            cfg["web_password_hash"] = pbkdf2_hash(password)
            cfg["web_session_secret"] = "s" * 64
        return start_server(
            self,
            self.tmp,
            guard=self.guard,
            config=cfg,
        )

    def login(self, server):
        resp = server.request(
            "POST", "/api/web-auth/login", body={"password": PASSWORD}
        )
        self.assertEqual(resp.status, 200, "auth: login must answer 200")
        token = (resp.json or {}).get("session_token") or ""
        self.assertTrue(token, "auth: login must return a session token")
        return token

    # ------------------------------------------------------------------
    # Authentication and no-store contract
    # ------------------------------------------------------------------
    def test_auth_401_no_store_all_seven_routes_and_no_side_effects(self):
        server = self.start(password=PASSWORD)
        deny_dir = os.path.join(self.tmp, "denied-mkdir").replace("\\", "/")
        cases = [
            ("GET", "/api/logs", None),
            ("GET", "/api/logs/export", None),
            ("POST", "/api/logs/clear", None),
            ("POST", "/api/logs/report", {"message": "denied-marker"}),
            ("GET", "/api/fs/browse", None),
            (
                "GET",
                f"/api/fs/check-file?targetDir={server.download_dir.as_posix()}&fileName=x",
                None,
            ),
            ("POST", "/api/fs/mkdir", {"path": deny_dir}),
        ]
        for method, path, body in cases:
            for label, headers in (
                ("no-token", None),
                ("bad-header", {"X-Web-Session": "not-a-valid-token"}),
                ("bad-cookie", {"Cookie": "gyp_web_session=not-a-valid-token"}),
            ):
                resp = server.request(method, path, body=body, headers=headers)
                self.assertEqual(resp.status, 401, f"{method} {path} ({label})")
                self.assertIn(
                    "application/json",
                    (resp.header("Content-Type") or "").lower(),
                    f"{method} {path}: 401 must be JSON",
                )
                self.assertEqual(
                    resp.header("Cache-Control"),
                    "no-store",
                    f"{method} {path}: 401 must carry Cache-Control no-store",
                )
                self.assertEqual(
                    resp.json,
                    {
                        "error": "需要验证 Web 访问密码",
                        "web_auth_required": True,
                    },
                    f"{method} {path}: stable unauthorized body",
                )
        self.assertFalse(
            os.path.exists(deny_dir),
            "auth: unauthorized mkdir must not create a directory",
        )
        logs = server.request("GET", "/api/logs?limit=100")
        self.assertEqual(logs.status, 401)
        self.assertEqual(self.guard.snapshot(), [], "auth must not call network")

    def test_auth_header_cookie_query_and_logout_revocation(self):
        server = self.start(password=PASSWORD)
        token = self.login(server)
        for label, headers in (
            ("header", {"X-Web-Session": token}),
            ("cookie", {"Cookie": f"gyp_web_session={token}"}),
        ):
            resp = server.request("GET", "/api/logs?limit=1", headers=headers)
            self.assertEqual(resp.status, 200, f"auth via {label} must succeed")
        resp = server.request("GET", f"/api/logs?limit=1&web_session={token}")
        self.assertEqual(resp.status, 200, "auth via query web_session must succeed")

        # All seven routes accept the login token in header form.
        root = os.path.join(self.tmp, "auth-ok").replace("\\", "/")
        os.makedirs(root, exist_ok=True)
        headers = {"X-Web-Session": token}
        for method, path, body in (
            ("GET", "/api/logs", None),
            ("GET", "/api/logs/export", None),
            ("POST", "/api/logs/report", {"message": "auth-ok"}),
            ("GET", f"/api/fs/browse?path={root}", None),
            ("GET", f"/api/fs/check-file?targetDir={root}&fileName=x", None),
            ("POST", "/api/fs/mkdir", {"path": f"{root}/child"}),
            ("POST", "/api/logs/clear", None),
        ):
            r = server.request(method, path, body=body, headers=headers)
            self.assertEqual(r.status, 200, f"{method} {path} must be authenticated")
            if path != "/api/logs/export":
                self.assertEqual(
                    r.header("Cache-Control"),
                    "no-store",
                    f"{method} {path}: success JSON must be no-store",
                )

        logout = server.request(
            "POST", "/api/web-auth/logout", headers={"X-Web-Session": token}
        )
        self.assertEqual(logout.status, 200, "logout must answer 200")
        revoked = server.request(
            "GET", "/api/logs", headers={"X-Web-Session": token}
        )
        self.assertEqual(revoked.status, 401, "logout must revoke the token")
        self.assertEqual(revoked.header("Cache-Control"), "no-store")
        self.assertEqual(self.guard.snapshot(), [], "auth must not call network")

    # ------------------------------------------------------------------
    # Logs: filters, report, export, clear
    # ------------------------------------------------------------------
    def test_logs_filters_report_export_clear_and_file_mirror(self):
        server = self.start()
        log_path = os.path.join(os.path.dirname(str(server.config_path)), "app.log")

        initial = server.request("GET", "/api/logs?limit=1000")
        self.assertEqual(initial.status, 200)
        data = initial.json
        for key in ("logs", "total", "max_id", "categories"):
            self.assertIn(key, data)
        self.assertGreaterEqual(len(data["logs"]), 2, "startup logs expected")
        self.assertTrue(
            any("核心引擎初始化" in item["message"] for item in data["logs"])
        )
        self.assertEqual(data["categories"]["all"], len(data["logs"]))
        for category in ("download", "cloud", "strm", "system"):
            self.assertIn(category, data["categories"])
        for item in data["logs"]:
            self.assertRegex(
                item["time"],
                r"^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$",
                "log time keeps the legacy text layout",
            )
            for key in ("id", "ts", "level", "category", "message", "details"):
                self.assertIn(key, item)
        initial_max = data["max_id"]

        report = server.request(
            "POST",
            "/api/logs/report",
            body={
                "category": "CLOUD",
                "level": "warn",
                "message": "  unique-marker  ",
                "details": "  unique-detail  ",
            },
        )
        self.assertEqual(report.status, 200)
        self.assertEqual(report.json, {"ok": True})

        empty = server.request("POST", "/api/logs/report")
        self.assertEqual(empty.status, 200)
        self.assertEqual(empty.json, {"ok": True})

        cloud = server.request("GET", "/api/logs?category=cloud&level=WARN&limit=100")
        self.assertEqual(cloud.json["total"], 1, "category+level filter expected")
        item = cloud.json["logs"][0]
        self.assertEqual(item["level"], "WARN", "level must be upper-cased")
        self.assertEqual(item["category"], "cloud", "category must be lower-cased")
        self.assertEqual(item["message"], "🌐 [Web 前端]   unique-marker")
        self.assertEqual(item["details"], "unique-detail")

        kw = server.request("GET", "/api/logs?keyword=unique-detail&limit=100").json
        self.assertEqual(kw["total"], 1, "keyword must search details too")
        default = server.request("GET", "/api/logs?keyword=" + urllib.parse.quote("前端运行异常")).json
        self.assertEqual(default["total"], 1, "default report message expected")

        since = server.request(
            "GET", f"/api/logs?since_id={initial_max}&limit=100"
        ).json
        self.assertEqual(
            [entry["id"] for entry in since["logs"]], [initial_max + 1, initial_max + 2]
        )
        self.assertTrue(all(entry["id"] > initial_max for entry in since["logs"]))

        tail = server.request("GET", "/api/logs?limit=2").json
        all_now = server.request("GET", "/api/logs?limit=0").json
        self.assertEqual(len(tail["logs"]), 2, "limit<0 must not truncate; limit=2 tail")
        self.assertEqual(
            [entry["id"] for entry in tail["logs"]],
            [entry["id"] for entry in all_now["logs"][-2:]],
            "limit must keep the newest entries",
        )
        fallback = server.request(
            "GET", "/api/logs?limit=bad&since_id=bad&category=all&level=ALL"
        ).json
        self.assertEqual(fallback["total"], all_now["total"])

        self.assertTrue(os.path.isfile(log_path), "app.log must exist beside config")
        with open(log_path, encoding="utf-8", errors="replace") as handle:
            file_text = handle.read()
        self.assertIn("unique-marker", file_text)
        self.assertIn("unique-detail", file_text)

        export = server.request("GET", "/api/logs/export")
        self.assertEqual(export.status, 200)
        self.assertEqual(export.header("Content-Type"), "text/plain; charset=utf-8")
        self.assertRegex(
            export.header("Content-Disposition") or "",
            r'^attachment; filename="guangyapan_logs_\d{8}_\d{6}\.txt"$',
        )
        text = export.body.decode("utf-8")
        self.assertTrue(
            text.startswith("# 光鸭网盘 fnOS 原生客户端系统运行日志\n"),
            "export header must be the legacy 4-line block",
        )
        self.assertIn("\n# 记录条数: ", text)
        self.assertIn("\n" + "-" * 60 + "\n\n", text)
        self.assertIn("unique-marker", text)
        self.assertIn("    详情: unique-detail", text)
        self.assertFalse(text.endswith("\n"), "legacy export has no trailing newline")

        cleared = server.request("POST", "/api/logs/clear")
        self.assertEqual(cleared.status, 200)
        self.assertEqual(cleared.json, {"success": True})
        after = server.request("GET", "/api/logs?limit=100").json
        self.assertEqual(after["total"], 1, "clear leaves exactly its own event")
        self.assertIn("用户清空了系统运行日志", after["logs"][0]["message"])
        self.assertEqual(after["logs"][0]["category"], "system")
        self.assertEqual(after["logs"][0]["level"], "INFO")
        self.assertGreater(after["max_id"], all_now["max_id"], "max_id keeps increasing")
        with open(log_path, encoding="utf-8", errors="replace") as handle:
            file_after = handle.read()
        self.assertNotIn("unique-marker", file_after, "clear truncates app.log")
        self.assertIn("用户清空了系统运行日志", file_after)
        self.assertEqual(self.guard.snapshot(), [], "logs must not call network")

    # ------------------------------------------------------------------
    # Filesystem: browse, check-file, mkdir
    # ------------------------------------------------------------------
    def test_fs_browse_check_file_and_mkdir_contract(self):
        server = self.start()
        root = os.path.join(self.tmp, "fs-root")
        for name in ("DirB", "DirA", "1000", ".hidden", "@eaDir"):
            os.makedirs(os.path.join(root, name), exist_ok=True)
        for name, payload in (("b.txt", b"bb"), ("A.txt", b"a"), (".dot", b"x")):
            with open(os.path.join(root, name), "wb") as handle:
                handle.write(payload)
        root_slash = root.replace("\\", "/")

        no_files = server.request("GET", f"/api/fs/browse?path={root_slash}")
        self.assertEqual(no_files.status, 200)
        payload = no_files.json
        self.assertEqual(payload["currentPath"], root_slash)
        names = [entry["name"] for entry in payload["folders"]]
        self.assertEqual(
            names,
            ["DirA", "DirB", "用户空间 (1000)"],
            "folders filter dot/@, label numeric>=1000 and sort case-insensitively",
        )
        self.assertEqual(payload["files"], [])
        self.assertIsInstance(payload["freeBytes"], int)
        self.assertIsInstance(payload["totalBytes"], int)

        # A directory literally named 1000 under another path gets the label.
        nested = os.path.join(self.tmp, "nested-root")
        os.makedirs(os.path.join(nested, "1000"))
        labeled = server.request(
            "GET", f"/api/fs/browse?path={nested.replace(os.sep, '/')}"
        ).json
        self.assertEqual(labeled["folders"][0]["name"], "用户空间 (1000)")

        with_files = server.request(
            "GET", f"/api/fs/browse?path={root_slash}&includeFiles=1"
        ).json
        self.assertEqual([f["name"] for f in with_files["files"]], ["A.txt", "b.txt"])
        self.assertEqual(
            {f["name"]: f["size"] for f in with_files["files"]},
            {"A.txt": 1, "b.txt": 2},
        )
        self.assertTrue(all(f["is_dir"] is False for f in with_files["files"]))
        for flag in ("true", "yes"):
            r = server.request("GET", f"/api/fs/browse?path={root_slash}&includeFiles={flag}")
            self.assertEqual(len(r.json["files"]), 2, f"includeFiles={flag}")

        empty = server.request("GET", "/api/fs/browse")
        self.assertEqual(empty.status, 200)
        self.assertEqual(empty.json["currentPath"], "")
        self.assertEqual(empty.json["files"], [])
        self.assertTrue(empty.json["folders"])

        missing = server.request(
            "GET", f"/api/fs/browse?path={os.path.join(root, 'nope').replace(os.sep, '/')}"
        )
        self.assertEqual(missing.status, 400)
        self.assertEqual(missing.json["error"], "Path does not exist")
        self.assertEqual(missing.json["folders"], [])
        self.assertEqual(missing.json["files"], [])

        # check-file: default dir, sanitize, conflict suggestions, no writes
        target = server.download_dir
        os.makedirs(target, exist_ok=True)
        for name in ("Movie.mkv", "Movie (1).mkv", "Movie (2).mkv"):
            (target / name).write_bytes(b"x")
        before = sorted(os.listdir(target))
        conflict = server.request(
            "GET", f"/api/fs/check-file?targetDir={target.as_posix()}&fileName=Movie.mkv"
        ).json
        self.assertIs(conflict["exists"], True)
        self.assertEqual(conflict["suggestedName"], "Movie (3).mkv")
        self.assertEqual(
            conflict["path"].replace("\\", "/"),
            (str(target) + "/Movie.mkv").replace("\\", "/"),
        )
        default_dir = server.request(
            "GET", "/api/fs/check-file?fileName=Movie.mkv"
        ).json
        self.assertIs(default_dir["exists"], True)
        self.assertEqual(default_dir["suggestedName"], "Movie (3).mkv")
        sanitized = server.request(
            "GET", f"/api/fs/check-file?targetDir={target.as_posix()}&fileName=a/b:c%00d.txt"
        ).json
        self.assertEqual(sanitized["suggestedName"], "a_b_c_d.txt")
        self.assertEqual(
            sanitized["path"].replace("\\", "/"),
            (str(target) + "/a_b_c_d.txt").replace("\\", "/"),
        )
        self.assertEqual(sorted(os.listdir(target)), before, "check-file writes nothing")

        # mkdir: empty, nested, idempotent, file conflict
        empty_mkdir = server.request("POST", "/api/fs/mkdir", body={"path": "   "})
        self.assertEqual(empty_mkdir.status, 400)
        self.assertEqual(empty_mkdir.json, {"error": "Empty path"})
        nested_dir = os.path.join(self.tmp, "fs-mkdir", "a", "b")
        nested_slash = nested_dir.replace("\\", "/")
        created = server.request("POST", "/api/fs/mkdir", body={"path": nested_slash})
        self.assertEqual(created.status, 200)
        self.assertEqual(created.json, {"success": True, "path": nested_slash})
        self.assertTrue(os.path.isdir(nested_dir))
        again = server.request("POST", "/api/fs/mkdir", body={"path": nested_slash})
        self.assertEqual(again.status, 200)
        self.assertIs(again.json["success"], True)
        blocker = os.path.join(self.tmp, "not-a-dir.txt")
        with open(blocker, "wb") as handle:
            handle.write(b"x")
        conflict_mk = server.request(
            "POST",
            "/api/fs/mkdir",
            body={"path": os.path.join(blocker, "child").replace("\\", "/")},
        )
        self.assertEqual(conflict_mk.status, 500)
        self.assertIn("error", conflict_mk.json or {})
        self.assertEqual(self.guard.snapshot(), [], "fs endpoints must not call network")

    # ------------------------------------------------------------------
    # Path traversal and symlink/junction behaviour
    # ------------------------------------------------------------------
    def test_path_traversal_and_symlink_escape_behaviour(self):
        server = self.start()
        root = os.path.join(self.tmp, "traversal-root")
        outside = os.path.join(self.tmp, "outside-secret")
        os.makedirs(root, exist_ok=True)
        os.makedirs(outside, exist_ok=True)
        with open(os.path.join(outside, "secret.txt"), "wb") as handle:
            handle.write(b"secret")

        for name, expected in (
            ("../escape.txt", ".._escape.txt"),
            ("..\\escape.txt", ".._escape.txt"),
            ("../../x", ".._.._x"),
        ):
            resp = server.request(
                "GET",
                f"/api/fs/check-file?targetDir={root.replace(os.sep, '/')}"
                f"&fileName={name.replace('#', '%23')}",
            )
            self.assertEqual(resp.status, 200)
            self.assertEqual(resp.json["suggestedName"], expected)
            self.assertEqual(
                resp.json["path"].replace("\\", "/"),
                (root + "/" + expected).replace("\\", "/"),
                "sanitised name must stay directly under targetDir",
            )
        self.assertFalse(os.path.exists(os.path.join(self.tmp, "escape.txt")))

        # Legacy defect preserved: the exact component ".." is NOT sanitised.
        dotdot = server.request(
            "GET", f"/api/fs/check-file?targetDir={root.replace(os.sep, '/')}&fileName=.."
        )
        self.assertEqual(dotdot.status, 200)
        self.assertIs(dotdot.json["exists"], True, "targetDir/.. exists")
        self.assertTrue(
            dotdot.json["path"].replace("\\", "/").endswith("/.."),
            "exact '..' component is preserved (legacy defect)",
        )

        # Symlink/junction escape: both legacy and current Rust follow it.
        link = os.path.join(root, "link")
        self.assertTrue(
            make_link(link, outside),
            "could not create symlink/junction for traversal check",
        )
        browse = server.request(
            "GET", f"/api/fs/browse?path={root.replace(os.sep, '/')}&includeFiles=1"
        ).json
        folder_names = [entry["name"] for entry in browse["folders"]]
        self.assertIn("link", folder_names, "symlinked directory is listed")
        through_link = server.request(
            "GET",
            f"/api/fs/check-file?targetDir={link.replace(os.sep, '/')}&fileName=secret.txt",
        )
        self.assertEqual(through_link.status, 200)
        self.assertIs(
            through_link.json["exists"],
            True,
            "check-file follows targetDir symlink outside the browse root",
        )
        self.assertEqual(through_link.json["suggestedName"], "secret (1).txt")

        # mkdir is intentionally unrestricted (auth-gated local admin).
        made = server.request(
            "POST", "/api/fs/mkdir", body={"path": outside.replace("\\", "/") + "/made"}
        )
        self.assertEqual(made.status, 200)
        self.assertTrue(os.path.isdir(os.path.join(outside, "made")))
        self.assertEqual(self.guard.snapshot(), [], "fs endpoints must not call network")

    # ------------------------------------------------------------------
    # Bad / large inputs and known legacy-vs-Rust differences
    # ------------------------------------------------------------------
    def test_malformed_and_non_dict_json_bodies(self):
        server = self.start()
        bad_json = server.request(
            "POST",
            "/api/logs/report",
            body=b"{",
            headers={"Content-Type": "application/json"},
        )
        self.assertEqual(bad_json.status, 400)
        self.assertIn("请求格式无效", bad_json.json.get("error", ""))

        non_dict = server.request(
            "POST",
            "/api/logs/report",
            body=[1, 2, 3],
            headers={"Content-Type": "application/json"},
        )
        # Legacy `_read_json_body` coerces non-dict JSON to {}; Rust tightens to 400.
        self.assertEqual(non_dict.status, 200, "legacy non-dict JSON -> defaults")
        self.assertEqual(non_dict.json, {"ok": True})

        empty = server.request("POST", "/api/logs/report")
        self.assertEqual(empty.status, 200)
        self.assertEqual(empty.json, {"ok": True})

        logs = server.request("GET", "/api/logs?limit=100").json
        self.assertTrue(
            any("🌐 [Web 前端] 前端运行异常" in entry["message"] for entry in logs["logs"])
        )
        self.assertEqual(self.guard.snapshot(), [])

    def test_large_json_body_within_legacy_10mib_limit(self):
        server = self.start()
        # Legacy accepts up to 10 MiB JSON; Rust axum default limit is ~2 MiB.
        large = server.request(
            "POST",
            "/api/logs/report",
            body={"message": "large-" + "x" * (3 * 1024 * 1024)},
            timeout=20,
        )
        self.assertEqual(large.status, 200, "3 MiB JSON report is within legacy 10 MiB")
        self.assertEqual(large.json, {"ok": True})
        self.assertEqual(self.guard.snapshot(), [])

    def test_field_type_handling_on_report_and_mkdir(self):
        server = self.start()
        # Legacy field-type behaviour (tightened to 400 by Rust).
        msg_int = server.request("POST", "/api/logs/report", body={"message": 123})
        self.assertEqual(msg_int.status, 200, "legacy stringifies message")
        level_int = server.request("POST", "/api/logs/report", body={"level": 123})
        self.assertEqual(level_int.status, 500, "legacy int level raises -> 500")
        self.assertIn("error", level_int.json or {})
        non_string_path = server.request("POST", "/api/fs/mkdir", body={"path": 123})
        self.assertIn(non_string_path.status, (400, 500))
        self.assertEqual(self.guard.snapshot(), [])

    def test_nul_inputs_browse_mkdir_and_check_file(self):
        server = self.start()
        root = os.path.join(self.tmp, "bad-input")
        os.makedirs(root, exist_ok=True)
        browse_nul = server.request(
            "GET", f"/api/fs/browse?path={root.replace(os.sep, '/')}%00x"
        )
        self.assertEqual(browse_nul.status, 400)
        self.assertEqual(browse_nul.json["error"], "Path does not exist")
        mkdir_nul = server.request(
            "POST", "/api/fs/mkdir", body={"path": "bad\u0000path"}
        )
        self.assertEqual(mkdir_nul.status, 500, "legacy NUL mkdir raises -> 500")
        self.assertIn("error", mkdir_nul.json or {})
        self.assertFalse(os.path.exists("bad\u0000path"))
        self.assertEqual(self.guard.snapshot(), [])

    def test_head_content_length_legacy_contract(self):
        server = self.start()
        get_root = server.request("GET", "/")
        head_root = server.request("HEAD", "/")
        self.assertEqual(head_root.status, 200)
        self.assertEqual(head_root.body, b"")
        self.assertEqual(head_root.header("Content-Length"), str(len(get_root.body)))
        for path in ("/api/settings", "/api/logs", "/api/fs/browse"):
            with self.subTest(path=path):
                head = server.request("HEAD", path)
                self.assertEqual(head.status, 200, f"HEAD {path} must answer 200")
                self.assertEqual(head.body, b"", f"HEAD {path} must have empty body")
                self.assertEqual(
                    head.header("Content-Length"),
                    "0",
                    f"HEAD {path}: legacy empty 200 advertises Content-Length 0",
                )
        self.assertEqual(self.guard.snapshot(), [])

    def test_check_file_exact_dotdot_suggestion_format(self):
        server = self.start()
        root = os.path.join(self.tmp, "dotdot-format")
        os.makedirs(root, exist_ok=True)
        resp = server.request(
            "GET", f"/api/fs/check-file?targetDir={root.replace(os.sep, '/')}&fileName=.."
        )
        self.assertEqual(resp.status, 200)
        self.assertIs(resp.json["exists"], True)
        # Python os.path.splitext("..") == ("..", "") -> ".. (1)".
        self.assertEqual(
            resp.json["suggestedName"],
            ".. (1)",
            "legacy splitext treats all-dot names as having no extension",
        )


if __name__ == "__main__":
    unittest.main()
