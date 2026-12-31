"""Local HTTP/static/log/settings/fs public contract parity judge (D5).

These interfaces do not require any cloud credentials or external service.
Every assertion is black-box over HTTP and runs against a replaceable target
(see harness.py).  Behavior IDs map to the frozen A matrix:
  GYP-HTTP-01..12/19/20, GYP-LOG-01..06, GYP-CFG-13/14/15/19,
  GYP-RATE-06/09/10/11, GYP-FILE-09/10/11/17.
"""

# ruff: noqa

import json
import os
import re
import sys
import unittest
from pathlib import Path

_HERE = os.path.dirname(os.path.abspath(__file__))
if _HERE not in sys.path:
    sys.path.insert(0, _HERE)

# Keep the import block explicit and independent from the frozen suites.
from harness import (  # noqa: E402
    MockNetworkGuard,
    base_config,
    make_temp_dir,
    start_server,
)

APP_VERSION = "1.2.19"
RUST_GITHUB_REPO_URL = "https://github.com/cruz0407/guangyapan-fnos"
# Frozen sealed legacy target (a422a06) still emits its archived upstream URL.
LEGACY_GITHUB_REPO_URL = "https://github.com/lawzhougc/guangyapan-fnos"


def _is_rust_target():
    """True when the parity target is the Rust binary, not sealed legacy."""
    exe = (
        os.environ.get("REMAINING_TARGET_EXE")
        or os.environ.get("PARITY_TARGET_EXE")
        or ""
    )
    return bool(exe) and "python" not in os.path.basename(exe).lower()


class LocalHttpParityTest(unittest.TestCase):
    def setUp(self):
        self.tmp = make_temp_dir(self, prefix="gyp-remaining-")
        self.guard = MockNetworkGuard().start()
        self.addCleanup(self.guard.stop)

    def start(self, config=None):
        return start_server(
            self,
            self.tmp,
            guard=self.guard,
            config=config if config is not None else base_config(self.tmp),
        )

    # ------------------------------------------------------------------
    # Static resources / HTTP basics
    # ------------------------------------------------------------------
    def test_HTTP_01_ui_shell_and_static_assets_contract(self):
        """HTTP-01..05: embedded UI shell and canonical static asset headers/bytes."""
        server = self.start()

        root = server.request("GET", "/")
        index = server.request("GET", "/index.html")
        self.assertEqual(root.status, 200, "HTTP-01: GET / must answer 200")
        self.assertEqual(index.status, 200, "HTTP-01: GET /index.html must answer 200")
        self.assertIn("text/html", (root.header("Content-Type") or "").lower(),
                      "HTTP-01: UI shell must be HTML")
        self.assertIn("charset=utf-8", (root.header("Content-Type") or "").lower(),
                      "HTTP-01: UI shell charset must be utf-8")
        self.assertEqual(root.body, index.body,
                         "HTTP-01: / and /index.html must serve the same embedded SPA")
        self.assertIn(b"<!doctype html", root.body[:200].lower(),
                      "HTTP-01: UI shell must be a complete HTML document")
        self.assertEqual(root.header("Content-Length"), str(len(root.body)),
                         "HTTP-01: Content-Length must equal HTML byte length")
        self.assertIn("no-store", (root.header("Cache-Control") or "").lower(),
                      "HTTP-01: UI shell must be non-cacheable")
        self.assertEqual(self.guard.snapshot(), [],
                         "HTTP-01: static UI must not call external network")

        if _is_rust_target():
            # Final root-switch candidate: `/` and `/index.html` serve the new
            # embedded shell with the same bytes/headers as the `/next/`
            # aliases; the fixed `/legacy/` entry preserves the legacy bytes.
            csp = root.header("Content-Security-Policy") or ""
            self.assertIn("script-src 'self'", csp,
                          "HTTP-01: new root shell must keep same-origin CSP")
            self.assertIn("object-src 'none'", csp,
                          "HTTP-01: new root shell must keep object-src none")
            self.assertEqual(root.header("Referrer-Policy"), "no-referrer",
                             "HTTP-01: new root shell must set no-referrer")
            self.assertIn(b"/ui-v2/assets/", root.body,
                          "HTTP-01: GET / must serve the new embedded shell")
            self.assertIn(b'href="/legacy/"', root.body,
                          "HTTP-01: new root shell keeps the /legacy/ fallback link")
            for alias_path in ("/next/", "/next/index.html"):
                alias = server.request("GET", alias_path)
                self.assertEqual(alias.status, 200, f"HTTP-01: {alias_path} alias status")
                self.assertEqual(alias.body, root.body,
                                 f"HTTP-01: {alias_path} must match root bytes")
                self.assertEqual(alias.header("Content-Length"), str(len(root.body)),
                                 f"HTTP-01: {alias_path} length")
                self.assertEqual(alias.header("Content-Security-Policy"), csp,
                                 f"HTTP-01: {alias_path} CSP")
                self.assertEqual(alias.header("Referrer-Policy"), "no-referrer",
                                 f"HTTP-01: {alias_path} referrer")
                self.assertIn("no-store", (alias.header("Cache-Control") or "").lower(),
                              f"HTTP-01: {alias_path} no-store")

            old_path = Path(__file__).resolve().parents[2] / "assets" / "web" / "index.html"
            old_bytes = old_path.read_bytes()
            self.assertEqual(len(old_bytes), 674249,
                             "HTTP-01: sealed legacy HTML byte length stays pinned")
            for legacy_path in ("/legacy/", "/legacy/index.html"):
                legacy = server.request("GET", legacy_path)
                self.assertEqual(legacy.status, 200, f"HTTP-01: {legacy_path} status")
                self.assertEqual(legacy.body, old_bytes,
                                 f"HTTP-01: {legacy_path} must keep legacy bytes")
                self.assertEqual(legacy.header("Content-Length"), str(len(old_bytes)),
                                 f"HTTP-01: {legacy_path} legacy length")
                self.assertIn("no-store", (legacy.header("Cache-Control") or "").lower(),
                              f"HTTP-01: {legacy_path} no-store")
                self.assertIsNone(legacy.header("Content-Security-Policy"),
                                  f"HTTP-01: {legacy_path} must not inherit new CSP")

        qr = server.request("GET", "/qrcode.min.js")
        self.assertEqual(qr.status, 200, "HTTP-02: qrcode.min.js must be served")
        self.assertIn("application/javascript", (qr.header("Content-Type") or "").lower(),
                      "HTTP-02: qrcode.min.js must be JavaScript")
        self.assertIn("max-age=86400", (qr.header("Cache-Control") or ""),
                      "HTTP-02: qrcode.min.js must be cached for one day")
        self.assertEqual(qr.header("Content-Length"), str(len(qr.body)),
                         "HTTP-02: qrcode.min.js Content-Length must match body")

        for path, ctype in (
            ("/empty.png", "image/png"),
            ("/brand_guangya_txt.svg", "image/svg+xml"),
            ("/brand_logo_text.png", "image/png"),
        ):
            resp = server.request("GET", path)
            self.assertEqual(resp.status, 200, f"HTTP-03: {path} must be served")
            self.assertTrue((resp.header("Content-Type") or "").startswith(ctype),
                            f"HTTP-03: {path} must use {ctype}")
            self.assertIn("max-age=86400", (resp.header("Cache-Control") or ""),
                          f"HTTP-03: {path} must be cached for one day")
            self.assertTrue(resp.body, f"HTTP-03: {path} must not be empty")

        for path in ("/icon.png", "/icon-256.png"):
            resp = server.request("GET", path)
            self.assertEqual(resp.status, 200, f"HTTP-04: {path} must be served")
            self.assertEqual(resp.header("Content-Type"), "image/png",
                             f"HTTP-04: {path} must be image/png")
            self.assertIn("no-cache", (resp.header("Cache-Control") or "").lower(),
                          f"HTTP-04: {path} must be no-cache")
            self.assertTrue(resp.body.startswith(b"\x89PNG\r\n\x1a\n"),
                            f"HTTP-04: {path} must return PNG bytes")

        fav = server.request("GET", "/favicon.ico")
        self.assertEqual(fav.status, 200, "HTTP-05: favicon.ico must be served")
        self.assertIn(fav.header("Content-Type") or "", ("image/x-icon", "image/png"),
                      "HTTP-05: favicon Content-Type must be ico or png fallback")
        self.assertTrue(fav.body, "HTTP-05: favicon must not be empty")

    def test_HTTP_06_08_head_options_unknown_404(self):
        """HTTP-06..09/19: HEAD, OPTIONS, CORS and unknown GET/POST 404 contract."""
        server = self.start()

        get_root = server.request("GET", "/")
        head_root = server.request("HEAD", "/")
        self.assertEqual(head_root.status, 200, "HTTP-06: HEAD / must answer 200")
        self.assertEqual(head_root.body, b"", "HTTP-06: HEAD / must have no body")
        self.assertEqual(head_root.header("Content-Length"), str(len(get_root.body)),
                         "HTTP-06: HEAD / must expose GET body length")
        self.assertIn("text/html", (head_root.header("Content-Type") or "").lower(),
                      "HTTP-06: HEAD / must keep HTML Content-Type")
        if _is_rust_target():
            self.assertEqual(head_root.header("Content-Security-Policy"),
                             get_root.header("Content-Security-Policy"),
                             "HTTP-06: root HEAD must mirror GET CSP")
            self.assertEqual(head_root.header("Referrer-Policy"), "no-referrer",
                             "HTTP-06: root HEAD must mirror no-referrer")
            self.assertIn("no-store",
                          (head_root.header("Cache-Control") or "").lower(),
                          "HTTP-06: root HEAD must mirror no-store")
            self.assertIn(b"/ui-v2/assets/", get_root.body,
                          "HTTP-06: GET / body is the new embedded shell")
            head_index = server.request("HEAD", "/index.html")
            self.assertEqual(head_index.status, 200, "HTTP-06: HEAD /index.html status")
            self.assertEqual(head_index.body, b"", "HTTP-06: HEAD /index.html empty")
            self.assertEqual(head_index.header("Content-Length"), str(len(get_root.body)),
                             "HTTP-06: HEAD /index.html new shell length")
            for alias_path in ("/next/", "/next/index.html"):
                head_alias = server.request("HEAD", alias_path)
                self.assertEqual(head_alias.status, 200,
                                 f"HTTP-06: HEAD {alias_path} ordinary 200")
                self.assertEqual(head_alias.body, b"",
                                 f"HTTP-06: HEAD {alias_path} empty body")
                self.assertEqual(head_alias.header("Content-Length"), "0",
                                 f"HTTP-06: HEAD {alias_path} keeps legacy 0 length")
            old_bytes_len = str((Path(__file__).resolve().parents[2]
                                 / "assets" / "web" / "index.html").stat().st_size)
            self.assertEqual(old_bytes_len, "674249",
                             "HTTP-06: legacy HTML length pinned")
            for legacy_path in ("/legacy/", "/legacy/index.html"):
                head_legacy = server.request("HEAD", legacy_path)
                self.assertEqual(head_legacy.status, 200,
                                 f"HTTP-06: HEAD {legacy_path} status")
                self.assertEqual(head_legacy.body, b"",
                                 f"HTTP-06: HEAD {legacy_path} empty body")
                self.assertEqual(head_legacy.header("Content-Length"), old_bytes_len,
                                 f"HTTP-06: HEAD {legacy_path} legacy length")

        head_other = server.request("HEAD", "/api/settings")
        self.assertEqual(head_other.status, 200, "HTTP-07: HEAD other path is empty 200")
        self.assertEqual(head_other.body, b"", "HTTP-07: HEAD other path has no body")
        self.assertEqual(head_other.header("Content-Length"), "0",
                         "HTTP-07: HEAD other path sets Content-Length 0")

        options = server.request("OPTIONS", "/api/settings")
        self.assertEqual(options.status, 200, "HTTP-08: OPTIONS must answer 200")
        self.assertEqual(options.body, b"", "HTTP-08: OPTIONS body must be empty")
        self.assertEqual(
            options.header("Access-Control-Allow-Methods"),
            "GET, POST, HEAD, OPTIONS",
            "HTTP-08: OPTIONS must advertise the exact method list",
        )
        self.assertEqual(
            options.header("Access-Control-Allow-Headers"),
            "Content-Type, Range, X-Web-Session",
            "HTTP-08: OPTIONS must advertise the exact header list",
        )
        self.assertIsNone(options.header("Access-Control-Allow-Origin"),
                          "HTTP-08: non-STRM OPTIONS must not set allow-origin")

        options_strm = server.request("OPTIONS", "/strm/f1/movie.mp4")
        self.assertEqual(options_strm.status, 200, "HTTP-08: STRM OPTIONS must answer 200")
        self.assertEqual(options_strm.header("Access-Control-Allow-Origin"), chr(42),
                         "HTTP-08: STRM OPTIONS must allow any origin")

        unknown_get = server.request("GET", "/api/definitely-not-a-route")
        self.assertEqual(unknown_get.status, 404, "HTTP-09: unknown GET must be 404")
        self.assertEqual(unknown_get.json, {"error": "Not Found"},
                         "HTTP-09: unknown GET body must be {error:'Not Found'}")
        self.assertEqual(unknown_get.header("Cache-Control"), "no-store",
                         "HTTP-12: JSON responses must carry Cache-Control: no-store")
        self.assertIn("application/json", (unknown_get.header("Content-Type") or "").lower(),
                      "HTTP-12: JSON response Content-Type must be application/json")

        unknown_post = server.request("POST", "/api/definitely-not-a-route", body={})
        self.assertEqual(unknown_post.status, 404, "HTTP-09: unknown POST must be 404")
        self.assertEqual(unknown_post.json, {"error": "Not Found"},
                         "HTTP-09: unknown POST body must be {error:'Not Found'}")
        self.assertEqual(self.guard.snapshot(), [],
                         "HTTP-06..09: HTTP basics must not call external network")

    def test_HTTP_11_12_malformed_and_non_dict_json_body(self):
        """HTTP-11: malformed JSON -> 400; list/non-dict body -> {}; JSON UTF-8 shape."""
        server = self.start()

        bad = server.request(
            "POST",
            "/api/logs/report",
            body=b"{",
            headers={"Content-Type": "application/json"},
        )
        self.assertEqual(bad.status, 400,
                         "HTTP-11: malformed JSON body must return 400")
        self.assertIn("error", bad.json or {}, "HTTP-11: 400 body must carry error")
        self.assertIn("请求格式无效", bad.json.get("error", ""),
                      "HTTP-11: malformed JSON error must be the localized message")

        non_dict = server.request(
            "POST",
            "/api/logs/report",
            body=[1, 2, 3],
            headers={"Content-Type": "application/json"},
        )
        self.assertEqual(non_dict.status, 200,
                         "HTTP-11: non-dict JSON body is treated as empty object")
        self.assertEqual(non_dict.json, {"ok": True},
                         "HTTP-11: report with non-dict body must still accept defaults")

        empty = server.request("POST", "/api/logs/report")
        self.assertEqual(empty.status, 200,
                         "HTTP-11: empty POST body is treated as empty object")
        self.assertEqual(empty.json, {"ok": True},
                         "HTTP-11: empty report body must return {ok:true}")

        logs = server.request("GET", "/api/logs?limit=100")
        messages = [item["message"] for item in logs.json["logs"]]
        self.assertTrue(any("🌐 [Web 前端] 前端运行异常" in msg for msg in messages),
                        "HTTP-11: default report message must be logged")
        self.assertEqual(self.guard.snapshot(), [],
                         "HTTP-11: body parsing must not call external network")

    # ------------------------------------------------------------------
    # Logs
    # ------------------------------------------------------------------
    def test_LOG_01_03_logs_startup_filters_and_tail(self):
        """LOG-01..03: startup logs, category/level/keyword/since_id filters, tail limit."""
        server = self.start()

        initial = server.request("GET", "/api/logs?limit=1000")
        self.assertEqual(initial.status, 200, "LOG-01: GET /api/logs must answer 200")
        data = initial.json
        self.assertIn("logs", data, "LOG-01: logs key required")
        self.assertIn("total", data, "LOG-01: total key required")
        self.assertIn("max_id", data, "LOG-01: max_id key required")
        self.assertIn("categories", data, "LOG-01: categories key required")
        self.assertGreaterEqual(len(data["logs"]), 2,
                                "LOG-07: startup must write initialization log lines")
        for key in ("all", "download", "cloud", "strm", "system"):
            self.assertIn(key, data["categories"],
                          f"LOG-03: categories must expose {key}")
        for item in data["logs"]:
            for key in ("id", "time", "ts", "level", "category", "message", "details"):
                self.assertIn(key, item, f"LOG-01: log item must contain {key}")
        self.assertTrue(any("核心引擎初始化" in item["message"] for item in data["logs"]),
                        "LOG-07: startup version line must be present")
        self.assertEqual(data["total"], len(data["logs"]),
                         "LOG-03: default total must count all returned logs")
        initial_max = data["max_id"]

        reports = [
            ("download", "INFO", "TailMarker alpha", "needle-detail"),
            ("cloud", "WARN", "Beta Cloud", ""),
            ("system", "ERROR", "GammaError", ""),
            ("strm", "SUCCESS", "DeltaStrm", ""),
        ]
        for category, level, message, details in reports:
            resp = server.request(
                "POST",
                "/api/logs/report",
                body={"category": category, "level": level,
                      "message": message, "details": details},
            )
            self.assertEqual(resp.status, 200,
                             f"LOG-06: report {message} must answer 200")
            self.assertEqual(resp.json, {"ok": True},
                             "LOG-06: report must return {ok:true}")

        all_after = server.request("GET", "/api/logs?limit=1000").json
        self.assertEqual(all_after["total"], len(all_after["logs"]),
                         "LOG-03: all logs must be returned when limit is large")
        ids = [item["id"] for item in all_after["logs"]]
        self.assertEqual(ids, sorted(ids), "LOG-01: logs must be in ascending id order")
        self.assertTrue(all_after["logs"][-1]["message"].endswith("DeltaStrm"),
                        "LOG-01: newest log must be last")

        cat_filter = server.request("GET", "/api/logs?category=cloud&level=warn").json
        self.assertTrue(cat_filter["logs"],
                        "LOG-03: category/level filter must find the cloud WARN line")
        self.assertTrue(all(item["category"] == "cloud" and item["level"] == "WARN"
                            for item in cat_filter["logs"]),
                        "LOG-03: category/level filter must be exact")

        kw_filter = server.request(
            "GET", "/api/logs?keyword=TAILMARKER"
        ).json
        self.assertEqual(kw_filter["total"], 1,
                         "LOG-03: keyword search must be case-insensitive")
        self.assertIn("🌐 [Web 前端] TailMarker alpha",
                      kw_filter["logs"][0]["message"],
                      "LOG-06: report message must carry the web-prefix marker")
        self.assertEqual(kw_filter["logs"][0]["details"], "needle-detail",
                         "LOG-06: report details must be stored")

        detail_filter = server.request(
            "GET", "/api/logs?keyword=needle-detail"
        ).json
        self.assertEqual(detail_filter["total"], 1,
                         "LOG-03: keyword must also search details")

        since = server.request(
            "GET", f"/api/logs?since_id={initial_max}&limit=100"
        ).json
        self.assertTrue(since["logs"],
                        "LOG-03: since_id must return newly appended logs")
        self.assertTrue(all(item["id"] > initial_max for item in since["logs"]),
                        "LOG-03: since_id must filter strictly greater ids")

        tail = server.request("GET", "/api/logs?limit=2").json
        self.assertEqual(len(tail["logs"]), 2,
                         "LOG-03: limit must return the tail N entries")
        self.assertEqual([item["id"] for item in tail["logs"]],
                         [all_after["logs"][-2]["id"], all_after["logs"][-1]["id"]],
                         "LOG-03: limit must take the newest entries, not oldest")

        fallback = server.request(
            "GET", "/api/logs?limit=not-int&since_id=not-int&category=all&level=ALL"
        ).json
        self.assertEqual(fallback["total"], all_after["total"],
                         "LOG-03: invalid numeric params must fall back to defaults")

        counts = all_after["categories"]
        self.assertEqual(counts["all"], len(all_after["logs"]),
                         "LOG-03: category all count must match total logs")
        for category in ("download", "cloud", "strm", "system"):
            expected = sum(1 for item in all_after["logs"]
                           if item["category"] == category)
            self.assertEqual(counts[category], expected,
                             f"LOG-03: category {category} count must match logs")
        self.assertEqual(self.guard.snapshot(), [],
                         "LOG-01..03: log reads must not call external network")

    def test_LOG_04_06_logs_report_export_clear_side_effects(self):
        """LOG-04..06: export text/plain attachment, report persistence, clear truncates."""
        server = self.start()
        log_path = os.path.join(os.path.dirname(str(server.config_path)), "app.log")

        report = server.request(
            "POST",
            "/api/logs/report",
            body={"category": "cloud", "level": "WARN",
                  "message": "unique-export-marker",
                  "details": "unique-detail-marker"},
        )
        self.assertEqual(report.status, 200, "LOG-06: report must answer 200")
        self.assertTrue(os.path.isfile(log_path),
                        "LOG-02: log file must exist beside config")
        with open(log_path, "r", encoding="utf-8", errors="replace") as handle:
            file_before = handle.read()
        self.assertIn("unique-export-marker", file_before,
                      "LOG-02: reported message must be appended to app.log")
        self.assertIn("unique-detail-marker", file_before,
                      "LOG-02: reported details must be appended to app.log")

        export = server.request("GET", "/api/logs/export")
        self.assertEqual(export.status, 200, "LOG-04: export must answer 200")
        self.assertEqual(export.header("Content-Type"), "text/plain; charset=utf-8",
                         "LOG-04: export content type must be text/plain utf-8")
        disposition = export.header("Content-Disposition") or ""
        self.assertRegex(
            disposition,
            r'^attachment; filename="guangyapan_logs_\d{8}_\d{6}\.txt"$',
            "LOG-04: export must use the timestamped attachment filename",
        )
        text = export.body.decode("utf-8")
        self.assertIn("# 光鸭网盘 fnOS 原生客户端系统运行日志", text,
                      "LOG-04: export header must be present")
        self.assertIn("# 记录条数:", text, "LOG-04: export count line must be present")
        self.assertIn("unique-export-marker", text,
                      "LOG-04: export must contain reported message")
        self.assertIn("    详情: unique-detail-marker", text,
                      "LOG-04: export must include details line")

        cleared = server.request("POST", "/api/logs/clear")
        self.assertEqual(cleared.status, 200, "LOG-05: clear must answer 200")
        self.assertEqual(cleared.json, {"success": True},
                         "LOG-05: clear must return {success:true}")

        after = server.request("GET", "/api/logs?limit=100").json
        self.assertEqual(len(after["logs"]), 1,
                         "LOG-05: clear must leave exactly the clear event")
        self.assertIn("用户清空了系统运行日志", after["logs"][0]["message"],
                      "LOG-05: clear must write its own INFO event")
        self.assertEqual(after["logs"][0]["category"], "system",
                         "LOG-05: clear event category must be system")
        self.assertEqual(after["logs"][0]["level"], "INFO",
                         "LOG-05: clear event level must be INFO")
        with open(log_path, "r", encoding="utf-8", errors="replace") as handle:
            file_after = handle.read()
        self.assertNotIn("unique-export-marker", file_after,
                         "LOG-05: clear must truncate previous app.log content")
        self.assertIn("用户清空了系统运行日志", file_after,
                      "LOG-05: clear event must be written to app.log")
        self.assertEqual(self.guard.snapshot(), [],
                         "LOG-04..06: logs endpoints must not call external network")

    # ------------------------------------------------------------------
    # Settings
    # ------------------------------------------------------------------
    def test_CFG_13_RATE_10_11_settings_get_post_clamp_and_persist(self):
        """CFG-13/19 + RATE-09/10/11: startup clamps, get shape, POST subset & persistence."""
        cfg = base_config(
            self.tmp,
            max_concurrent_downloads=99,
            max_concurrent_uploads=99,
            file_page_size=99999,
            download_limit_kbps=-5,
            upload_limit_kbps=9999999,
        )
        server = self.start(config=cfg)

        settings = server.request("GET", "/api/settings")
        self.assertEqual(settings.status, 200, "RATE-11: settings GET must answer 200")
        data = settings.json
        self.assertEqual(data["max_concurrent_downloads"], 16,
                         "CFG-13: download concurrency must clamp to 16 at startup")
        self.assertEqual(data["max_concurrent_uploads"], 8,
                         "CFG-13: upload concurrency must clamp to 8 at startup")
        self.assertEqual(data["file_page_size"], 5000,
                         "CFG-13: page size must clamp to 5000 at startup")
        self.assertEqual(data["download_limit_kbps"], 0,
                         "CFG-19: negative download limit must clamp to 0")
        self.assertEqual(data["upload_limit_kbps"], 1048576,
                         "CFG-19: oversized upload limit must clamp to 1048576")
        self.assertEqual(data["version"], APP_VERSION,
                         "RATE-11: settings must report 1.2.19")
        expected_repo_url = (
            RUST_GITHUB_REPO_URL if _is_rust_target() else LEGACY_GITHUB_REPO_URL
        )
        self.assertEqual(data["github_url"], expected_repo_url,
                         "RATE-11: settings must report the repository URL")
        self.assertEqual(data["config_path"], server.config_path.as_posix(),
                         "RATE-11: settings must report the resolved config path")
        self.assertIs(data["web_password_enabled"], False,
                      "RATE-11: default web password must be disabled")

        updated = server.request(
            "POST",
            "/api/settings",
            body={
                "max_concurrent_downloads": "99",
                "file_page_size": -1,
                "download_limit_kbps": "-5",
                "upload_limit_kbps": "99999999",
            },
        )
        self.assertEqual(updated.status, 200, "RATE-10: settings POST must answer 200")
        body = updated.json
        self.assertIs(body["success"], True, "RATE-10: POST must report success")
        self.assertEqual(body["max_concurrent_downloads"], 16,
                         "RATE-09: POST download concurrency must clamp to 16")
        self.assertEqual(body["file_page_size"], 0,
                         "RATE-09: POST page size must clamp to 0")
        self.assertEqual(body["download_limit_kbps"], 0,
                         "RATE-06: POST negative limit clamps to 0")
        self.assertEqual(body["upload_limit_kbps"], 1048576,
                         "RATE-06: POST oversized limit clamps to 1048576")
        self.assertNotIn("max_concurrent_uploads", body,
                         "RATE-10: POST response must not include upload concurrency")

        persisted = server.read_config()
        self.assertEqual(persisted["max_concurrent_downloads"], 16,
                         "RATE-09: download concurrency must persist to config")
        self.assertEqual(persisted["file_page_size"], 0,
                         "RATE-09: page size must persist to config")
        self.assertEqual(persisted["download_limit_kbps"], 0,
                         "RATE-06: download limit must persist to config")
        self.assertEqual(persisted["upload_limit_kbps"], 1048576,
                         "RATE-06: upload limit must persist to config")

        invalid = server.request(
            "POST",
            "/api/settings",
            body={"max_concurrent_downloads": "not-a-number",
                  "file_page_size": "not-a-number"},
        )
        self.assertEqual(invalid.status, 200,
                         "RATE-09: invalid numeric settings must not crash")
        self.assertEqual(invalid.json["max_concurrent_downloads"], 3,
                         "RATE-09: invalid download concurrency falls back to 3")
        self.assertEqual(invalid.json["file_page_size"], 20,
                         "RATE-09: invalid page size falls back to 20")

        reread = server.request("GET", "/api/settings").json
        self.assertEqual(reread["max_concurrent_downloads"], 3,
                         "RATE-11: GET must reflect updated values")
        self.assertEqual(reread["file_page_size"], 20,
                         "RATE-11: GET must reflect updated page size")
        self.assertEqual(self.guard.snapshot(), [],
                         "RATE-10: settings must not call external network")

    def test_CFG_15_RATE_06_settings_download_dir_and_limits(self):
        """CFG-15 + RATE-06: download_dir auto-create/persist; empty dir does not overwrite."""
        server = self.start()
        new_dir = os.path.join(self.tmp, "new-download-root").replace("\\", "/")
        self.assertFalse(os.path.exists(new_dir), "CFG-15: test dir starts absent")

        resp = server.request("POST", "/api/settings",
                              body={"download_dir": new_dir + "/"})
        self.assertEqual(resp.status, 200, "CFG-15: download_dir POST must answer 200")
        self.assertEqual(resp.json["download_dir"], new_dir,
                         "CFG-15: trailing separator must be trimmed in response")
        self.assertTrue(os.path.isdir(new_dir),
                        "CFG-15: download_dir must be created on disk")
        self.assertEqual(server.read_config()["download_dir"], new_dir,
                         "CFG-15: download_dir must persist to config")
        settings = server.request("GET", "/api/settings").json
        self.assertEqual(settings["download_dir"], new_dir,
                         "RATE-11: GET must reflect new download_dir")

        unchanged = server.request("POST", "/api/settings", body={"download_dir": ""})
        self.assertEqual(unchanged.json["download_dir"], new_dir,
                         "CFG-15: empty download_dir must not overwrite the setting")

        limits = server.request(
            "POST",
            "/api/settings",
            body={"download_limit_kbps": 1024, "upload_limit_kbps": 512},
        )
        self.assertEqual(limits.json["download_limit_kbps"], 1024,
                         "RATE-06: valid download limit must be accepted")
        self.assertEqual(limits.json["upload_limit_kbps"], 512,
                         "RATE-06: valid upload limit must be accepted")
        self.assertEqual(server.read_config()["download_limit_kbps"], 1024,
                         "RATE-06: valid download limit persists")
        self.assertEqual(server.read_config()["upload_limit_kbps"], 512,
                         "RATE-06: valid upload limit persists")
        self.assertEqual(self.guard.snapshot(), [],
                         "CFG-15: settings updates must not call external network")

    # ------------------------------------------------------------------
    # Local filesystem endpoints
    # ------------------------------------------------------------------
    def test_FILE_09_fs_browse_filters_sort_and_missing(self):
        """FILE-09: browse lists dirs/files, filters dot/@ entries, sorts, errors 400."""
        server = self.start()
        root = os.path.join(self.tmp, "browse-root")
        os.makedirs(os.path.join(root, "DirB"))
        os.makedirs(os.path.join(root, "DirA"))
        os.makedirs(os.path.join(root, "1000"))
        for name, content in (
            ("b.txt", b"bb"),
            ("A.txt", b"a"),
            (".hidden", b"h"),
            ("@eaDir", b"x"),
            ("@hidden_dir", b"x"),
        ):
            with open(os.path.join(root, name), "wb") as handle:
                handle.write(content)

        no_files = server.request(
            "GET", f"/api/fs/browse?path={root.replace(os.sep, '/')}"
        )
        self.assertEqual(no_files.status, 200, "FILE-09: browse existing dir -> 200")
        payload = no_files.json
        self.assertEqual(payload["currentPath"], root.replace("\\", "/"),
                         "FILE-09: currentPath must be normalized")
        folder_names = [item["name"] for item in payload["folders"]]
        self.assertIn("DirA", folder_names, "FILE-09: directory entries must be listed")
        self.assertIn("DirB", folder_names, "FILE-09: directory entries must be listed")
        self.assertIn("用户空间 (1000)", folder_names,
                      "FILE-09: numeric >=1000 dirs get the user-space display name")
        self.assertEqual(folder_names, sorted(folder_names, key=str.lower),
                         "FILE-09: folders must be sorted case-insensitively")
        self.assertFalse(any(name.startswith((".", "@")) for name in folder_names),
                         "FILE-09: dot/@ entries must be filtered from folders")
        self.assertEqual(payload["files"], [],
                         "FILE-09: files are omitted unless includeFiles is truthy")
        self.assertIsInstance(payload["freeBytes"], int,
                              "FILE-09: freeBytes must be an integer")
        self.assertIsInstance(payload["totalBytes"], int,
                              "FILE-09: totalBytes must be an integer")

        with_files = server.request(
            "GET", f"/api/fs/browse?path={root.replace(os.sep, '/')}&includeFiles=1"
        ).json
        file_names = [item["name"] for item in with_files["files"]]
        self.assertEqual(file_names, ["A.txt", "b.txt"],
                         "FILE-09: files filtered (dot/@ removed) and sorted case-insensitively")
        sizes = {item["name"]: item["size"] for item in with_files["files"]}
        self.assertEqual(sizes, {"A.txt": 1, "b.txt": 2},
                         "FILE-09: file sizes must be reported")
        self.assertTrue(all(item["is_dir"] is False for item in with_files["files"]),
                        "FILE-09: file entries must mark is_dir=false")

        empty = server.request("GET", "/api/fs/browse")
        self.assertEqual(empty.status, 200,
                         "FILE-09: empty path returns root choices, not 400")
        self.assertEqual(empty.json["currentPath"], "",
                         "FILE-09: empty path currentPath must be empty")
        self.assertEqual(empty.json["files"], [],
                         "FILE-09: empty path must not list files")
        self.assertTrue(empty.json["folders"],
                        "FILE-09: empty path must offer at least one root folder")

        missing = server.request(
            "GET", f"/api/fs/browse?path={os.path.join(root, 'nope').replace(os.sep, '/')}"
        )
        self.assertEqual(missing.status, 400,
                         "FILE-09: missing path must return 400")
        self.assertEqual(missing.json["error"], "Path does not exist",
                         "FILE-09: missing path error message must be stable")
        self.assertEqual(missing.json["folders"], [],
                         "FILE-09: missing path folders must be empty")
        self.assertEqual(missing.json["files"], [],
                         "FILE-09: missing path files must be empty")
        self.assertEqual(self.guard.snapshot(), [],
                         "FILE-09: fs browse must not call external network")

    def test_FILE_10_17_fs_check_file_sanitize_and_suggestions(self):
        """FILE-17: check-file target default, sanitization, suggestedName increment, no writes."""
        server = self.start()
        target = server.download_dir
        os.makedirs(target, exist_ok=True)
        for name in ("Movie.mkv", "Movie (1).mkv", "Movie (2).mkv"):
            with open(os.path.join(target, name), "wb") as handle:
                handle.write(b"x")
        before = sorted(os.listdir(target))

        conflict = server.request(
            "GET", f"/api/fs/check-file?targetDir={target.as_posix()}&fileName=Movie.mkv"
        )
        self.assertEqual(conflict.status, 200, "FILE-17: check-file must answer 200")
        self.assertIs(conflict.json["exists"], True,
                      "FILE-17: existing file must set exists=true")
        self.assertEqual(
            conflict.json["path"].replace("\\", "/"),
            (str(target) + "/Movie.mkv").replace("\\", "/"),
            "FILE-17: path must combine target dir and sanitized filename",
        )
        self.assertEqual(conflict.json["suggestedName"], "Movie (3).mkv",
                         "FILE-17: suggestion must be the first nonexistent increment")

        absent = server.request(
            "GET", f"/api/fs/check-file?targetDir={target.as_posix()}&fileName=Fresh.bin"
        ).json
        self.assertIs(absent["exists"], False,
                      "FILE-17: absent file must set exists=false")
        self.assertEqual(absent["suggestedName"], "Fresh.bin",
                         "FILE-17: no conflict keeps the original name")

        sanitized = server.request(
            "GET",
            f"/api/fs/check-file?targetDir={target.as_posix()}&fileName=a/b:c.txt",
        ).json
        self.assertEqual(sanitized["suggestedName"], "a_b_c.txt",
                         "FILE-17: / \\ : must be sanitized to _")
        self.assertEqual(
            sanitized["path"].replace("\\", "/"),
            (str(target) + "/a_b_c.txt").replace("\\", "/"),
            "FILE-17: path must use sanitized name",
        )
        self.assertIs(sanitized["exists"], False,
                      "FILE-17: sanitized absent name must not exist")

        default_dir = server.request(
            "GET", "/api/fs/check-file?fileName=Movie.mkv"
        ).json
        self.assertIs(default_dir["exists"], True,
                      "FILE-17: empty targetDir must default to app.download_dir")
        self.assertEqual(default_dir["suggestedName"], "Movie (3).mkv",
                         "FILE-17: default dir suggestion must match")

        after = sorted(os.listdir(target))
        self.assertEqual(before, after,
                         "FILE-17: check-file must never create or modify files")
        self.assertEqual(self.guard.snapshot(), [],
                         "FILE-17: check-file must not call external network")

    def test_FILE_11_fs_mkdir_contract_and_side_effects(self):
        """FILE-11: empty path 400; nested mkdir succeeds/idempotent; file conflict 500."""
        server = self.start()
        nested = os.path.join(self.tmp, "fs-mkdir", "a", "b", "c")

        empty = server.request("POST", "/api/fs/mkdir", body={"path": "   "})
        self.assertEqual(empty.status, 400, "FILE-11: empty path must return 400")
        self.assertEqual(empty.json, {"error": "Empty path"},
                         "FILE-11: empty path error message must be stable")

        created = server.request(
            "POST", "/api/fs/mkdir", body={"path": nested.replace("\\", "/")}
        )
        self.assertEqual(created.status, 200, "FILE-11: mkdir must answer 200")
        self.assertEqual(created.json, {"success": True, "path": nested.replace("\\", "/")},
                         "FILE-11: mkdir response must echo the path")
        self.assertTrue(os.path.isdir(nested),
                        "FILE-11: nested directories must be created")
        self.assertEqual(sorted(os.listdir(os.path.dirname(nested))), ["c"],
                         "FILE-11: mkdir must only create the requested tree")

        again = server.request(
            "POST", "/api/fs/mkdir", body={"path": nested.replace("\\", "/")}
        )
        self.assertEqual(again.status, 200,
                         "FILE-11: existing directory mkdir must be idempotent")
        self.assertEqual(again.json["success"], True,
                         "FILE-11: idempotent mkdir must report success")

        blocker = os.path.join(self.tmp, "not-a-dir.txt")
        with open(blocker, "wb") as handle:
            handle.write(b"file")
        conflict = server.request(
            "POST", "/api/fs/mkdir",
            body={"path": os.path.join(blocker, "child").replace("\\", "/")},
        )
        self.assertEqual(conflict.status, 500,
                         "FILE-11: mkdir under a file must fail with 500")
        self.assertIn("error", conflict.json or {},
                      "FILE-11: mkdir failure must carry error")
        self.assertEqual(self.guard.snapshot(), [],
                         "FILE-11: fs mkdir must not call external network")


if __name__ == "__main__":
    unittest.main()
