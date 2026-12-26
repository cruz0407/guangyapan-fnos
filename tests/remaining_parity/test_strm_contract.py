"""STRM config, gateway, proxy and sync public contract parity judge (D5).

Uses the loopback TLS fake cloud plus a loopback Range-capable upstream; no
real CDN, cloud, NAS or /vol path is touched.  Behavior IDs map to the frozen
A matrix:
  GYP-STRM-01..06, GYP-HTTP-13..17, GYP-AUTH-22, GYP-STRM-13.
"""

# ruff: noqa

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
    wait_until,
)
from fake_cloud_remaining import (  # noqa: E402
    RangeDownloadServer,
    RemainingFakeCloud,
)

SYNTH_TOKEN = "access-synth-remaining-strm"


def _is_rust_target():
    """True when the parity target is the Rust binary, not sealed legacy."""
    exe = (
        os.environ.get("REMAINING_TARGET_EXE")
        or os.environ.get("PARITY_TARGET_EXE")
        or ""
    )
    return bool(exe) and "python" not in os.path.basename(exe).lower()
STRM_DEFAULT_KEYS = {
    "enabled",
    "base_url",
    "output_dir",
    "cloud_parent_id",
    "cloud_folder_path",
    "download_subtitles",
    "download_metadata",
    "overwrite",
    "clean_orphans",
    "auto_sync_offline",
    "schedule_interval_min",
    "use_proxy",
}


class StrmParityTest(unittest.TestCase):
    def setUp(self):
        self.tmp = make_temp_dir(self, prefix="gyp-remaining-strm-")
        self.cloud = RemainingFakeCloud()
        self.addCleanup(self.cloud.stop)

    def start(self, **strm_overrides):
        cfg = base_config(
            self.tmp,
            access_token=SYNTH_TOKEN,
            refresh_token="",
            expires_at=time.time() + 3600,
        )
        cfg["strm_config"].update(strm_overrides)
        return start_server(self, self.tmp, cloud=self.cloud, config=cfg)

    def _reqs(self, suffix):
        return [item for item in self.cloud.snapshot()
                if item["path"].endswith(suffix)]

    # ------------------------------------------------------------------
    # STRM config/status
    # ------------------------------------------------------------------
    def test_STRM_01_02_06_config_status_save_and_disable_safety(self):
        """STRM-01/02 + HTTP-15: GET shape, POST merge/clamp/persist, disable blocks."""
        new_out = os.path.join(self.tmp, "strm-new-out").replace("\\", "/")
        server = self.start()

        cfg_resp = server.request("GET", "/api/strm/config")
        status_resp = server.request("GET", "/api/strm/status")
        self.assertEqual(cfg_resp.status, 200, "STRM-02: config GET -> 200")
        self.assertEqual(status_resp.status, 200, "STRM-02: status GET -> 200")
        payload = cfg_resp.json
        for key in ("config", "detected_ip", "cache_count", "total_hits", "status"):
            self.assertIn(key, payload, f"STRM-02: payload must contain {key}")
        self.assertEqual(cfg_resp.json["config"], status_resp.json["config"],
                         "STRM-02: config/status must expose the same config")
        self.assertEqual(set(payload["config"].keys()), STRM_DEFAULT_KEYS,
                         "STRM-02: config key set must match the legacy schema")
        expected_default = not _is_rust_target()
        self.assertIs(payload["config"]["enabled"], expected_default,
                      "STRM-02: enabled defaults to false on Rust, legacy true baseline")
        self.assertEqual(payload["config"]["cloud_folder_path"], "全部文件",
                         "STRM-02: default cloud folder display must be 全部文件")
        self.assertEqual(payload["status"]["status"], "idle",
                         "STRM-02: initial sync status must be idle")
        self.assertIs(payload["status"]["running"], False,
                      "STRM-02: initial running flag must be false")

        saved = server.request(
            "POST",
            "/api/strm/config",
            body={
                "base_url": "http://nas.test:8998/",
                "output_dir": new_out + "/",
                "cloud_parent_id": "croot",
                "cloud_folder_path": "",
                "download_subtitles": False,
                "download_metadata": True,
                "overwrite": False,
                "clean_orphans": True,
                "auto_sync_offline": False,
                "schedule_interval_min": -5,
                "use_proxy": True,
            },
        )
        self.assertEqual(saved.status, 200, "STRM-01: config POST -> 200")
        self.assertIs(saved.json.get("success"), True,
                      "STRM-01: config POST must report success")
        conf = saved.json["config"]
        self.assertEqual(conf["base_url"], "http://nas.test:8998",
                         "STRM-01: base_url trailing slash must be trimmed")
        self.assertEqual(conf["output_dir"], new_out,
                         "STRM-01: output_dir separator must normalize")
        self.assertTrue(os.path.isdir(new_out),
                        "STRM-01: output_dir must be created on disk")
        self.assertEqual(conf["cloud_parent_id"], "croot",
                         "STRM-01: cloud_parent_id must persist")
        self.assertEqual(conf["cloud_folder_path"], "全部文件",
                         "STRM-01: empty cloud_folder_path falls back to 全部文件")
        self.assertIs(conf["download_subtitles"], False,
                      "STRM-01: boolean fields must be stored")
        self.assertIs(conf["download_metadata"], True,
                      "STRM-01: boolean fields must be stored")
        self.assertIs(conf["overwrite"], False, "STRM-01: overwrite must persist")
        self.assertIs(conf["clean_orphans"], True,
                      "STRM-01: clean_orphans must persist")
        self.assertIs(conf["auto_sync_offline"], False,
                      "STRM-01: auto_sync_offline must persist")
        self.assertEqual(conf["schedule_interval_min"], 0,
                         "STRM-01: negative interval must clamp to 0")
        self.assertIs(conf["use_proxy"], True,
                      "STRM-01: use_proxy must persist")
        persisted = server.read_config()["strm_config"]
        self.assertEqual(persisted["base_url"], "http://nas.test:8998",
                         "STRM-01: config must be written to config.json")
        self.assertEqual(persisted["output_dir"], new_out,
                         "STRM-01: output_dir must be written to config.json")

        refreshed = server.request("GET", "/api/strm/config").json
        self.assertEqual(refreshed["config"], conf,
                         "STRM-02: GET must reflect saved config")

        disabled = server.request("POST", "/api/strm/config",
                                  body={"enabled": False})
        self.assertEqual(disabled.status, 200, "STRM-01: disabling -> 200")
        self.assertIs(disabled.json["config"]["enabled"], False,
                      "STRM-01: enabled=false must persist")

        sync_blocked = server.request("POST", "/api/strm/sync", body={})
        self.assertEqual(sync_blocked.status, 200,
                         "STRM-03: sync while disabled -> 200 body")
        self.assertIs(sync_blocked.json.get("started"), False,
                      "STRM-03: sync must not start when disabled")
        self.assertIn("已关闭", sync_blocked.json.get("error", ""),
                      "STRM-03: disabled sync error must explain the switch")

        gw = server.request("GET", "/strm/f1/Movie.mp4")
        self.assertEqual(gw.status, 403, "HTTP-15: disabled gateway GET -> 403")
        self.assertEqual(gw.json, {"error": "STRM 影视库与 302 网关已关闭"},
                         "HTTP-15: disabled gateway error message must be stable")
        self.assertEqual(gw.header("Access-Control-Allow-Origin"), chr(42),
                         "HTTP-15: disabled gateway GET must keep CORS header")
        head_gw = server.request("HEAD", "/strm/f1/Movie.mp4")
        self.assertEqual(head_gw.status, 403,
                         "HTTP-15: disabled gateway HEAD -> 403")
        self.assertEqual(head_gw.body, b"",
                         "HTTP-15: disabled gateway HEAD must be empty")
        self.assertEqual(head_gw.header("Access-Control-Allow-Origin"), chr(42),
                         "HTTP-15: disabled gateway HEAD must keep CORS header")

        cleared = server.request("POST", "/api/strm/clear-cache")
        self.assertEqual(cleared.status, 200, "STRM-08: clear-cache -> 200")
        self.assertEqual(cleared.json, {"success": True, "cleared": 0},
                         "STRM-08: empty cache clear must report 0")
        self.assertEqual(self._reqs("/userres/v1/get_res_download_url"), [],
                         "STRM-01/02: config and disabled gateway must not call cloud")

    # ------------------------------------------------------------------
    # HTTP-13/14/15/16: redirect gateway, cache, errors
    # ------------------------------------------------------------------
    def test_HTTP_13_14_16_STRM_gateway_redirect_cache_and_errors(self):
        """HTTP-13/14/16 + STRM-08: 302 redirect, cache hits, clear, missing/502."""
        server = self.start(base_url="http://nas.test:8998", enabled=True)

        first = server.request("GET", "/strm/f1/ABC%20Movie.mp4")
        self.assertEqual(first.status, 302, "HTTP-13: gateway must return 302")
        self.assertEqual(first.header("Location"),
                         f"{self.cloud.download_base}/download/f1",
                         "HTTP-13: Location must be the cloud signedURL")
        self.assertEqual(first.header("Cache-Control"), "no-cache",
                         "HTTP-13: redirect must not be cached")
        self.assertEqual(first.header("Access-Control-Allow-Origin"), chr(42),
                         "HTTP-13: redirect must set CORS wildcard")
        self.assertEqual(first.body, b"", "HTTP-13: redirect must have empty body")
        self.assertEqual(len(self._reqs("/userres/v1/get_res_download_url")), 1,
                         "HTTP-13: first request must resolve the signed URL once")

        second = server.request("GET", "/strm/f1/ABC%20Movie.mp4")
        self.assertEqual(second.status, 302, "HTTP-13: cached redirect -> 302")
        self.assertEqual(second.header("Location"), first.header("Location"),
                         "HTTP-13: cached redirect must reuse Location")
        self.assertEqual(len(self._reqs("/userres/v1/get_res_download_url")), 1,
                         "HTTP-13: second request must hit the in-memory cache")
        state = server.request("GET", "/api/strm/config").json
        self.assertEqual(state["cache_count"], 1,
                         "HTTP-13: cache_count must report one cached file")
        self.assertEqual(state["total_hits"], 1,
                         "HTTP-13: total_hits must count cache hits")

        head = server.request("HEAD", "/strm/f1/ABC%20Movie.mp4")
        self.assertEqual(head.status, 302, "HTTP-13: HEAD gateway must also redirect")
        self.assertEqual(head.body, b"", "HTTP-13: HEAD redirect has no body")
        self.assertEqual(head.header("Location"), first.header("Location"),
                         "HTTP-13: HEAD redirect must reuse the signed URL")

        api_stream = server.request("GET", "/api/strm/stream?fileId=f2")
        self.assertEqual(api_stream.status, 302,
                         "HTTP-13: /api/strm/stream?fileId= must redirect")
        self.assertEqual(api_stream.header("Location"),
                         f"{self.cloud.download_base}/download/f2",
                         "HTTP-13: api stream must resolve the query fileId")

        missing = server.request("GET", "/strm/")
        self.assertEqual(missing.status, 400, "HTTP-14: /strm/ without id -> 400")
        self.assertEqual(missing.json, {"error": "Missing fileId for STRM stream"},
                         "HTTP-14: missing fileId message must be stable")
        missing_api = server.request("GET", "/api/strm/stream")
        self.assertEqual(missing_api.status, 400,
                         "HTTP-14: /api/strm/stream without id -> 400")

        cleared = server.request("POST", "/api/strm/clear-cache")
        self.assertEqual(cleared.json, {"success": True, "cleared": 2},
                         "STRM-08: clear-cache must return the cleared count")
        after_clear = server.request("GET", "/api/strm/config").json
        self.assertEqual(after_clear["cache_count"], 0,
                         "STRM-08: cache_count must be 0 after clear")

        self.cloud.download_url_error = "resolver-down"
        failed = server.request("GET", "/strm/f3/Movie.mp4")
        self.assertEqual(failed.status, 502,
                         "HTTP-16: signed URL resolution failure -> 502")
        self.assertIn("Failed to resolve Guangyapan signed URL:",
                      failed.json.get("error", ""),
                      "HTTP-16: 502 error must carry the legacy prefix")
        self.assertIn("resolver-down", failed.json.get("error", ""),
                      "HTTP-16: 502 error must include the root cause")
        self.assertEqual(failed.header("Access-Control-Allow-Origin"), chr(42),
                         "HTTP-16: 502 must keep CORS header")
        after_fail = server.request("GET", "/api/strm/config").json
        self.assertEqual(after_fail["cache_count"], 0,
                         "HTTP-16: failed resolution must not pollute the cache")
        strm_logs = server.request("GET", "/api/logs?category=strm&limit=100").json
        self.assertTrue(any("STRM 获取直链失败" in item["message"]
                            for item in strm_logs["logs"]),
                        "HTTP-16: failed resolution must write a STRM ERROR log")

    # ------------------------------------------------------------------
    # HTTP-17: proxy streaming with Range/HEAD/upstream errors
    # ------------------------------------------------------------------
    def test_HTTP_17_STRM_proxy_range_headers_and_upstream_error(self):
        """HTTP-17: proxy mode forwards Range and upstream headers/status."""
        upstream = RangeDownloadServer(payload=b"0123456789abcdef")
        self.addCleanup(upstream.stop)
        self.cloud.download_url_override = lambda file_id: f"{upstream.base}/media/{file_id}.mp4"
        server = self.start(base_url="http://nas.test:8998", enabled=True)

        ranged = server.request(
            "GET", "/strm/f1/movie.mp4?proxy=1",
            headers={"Range": "bytes=2-5"},
        )
        self.assertEqual(ranged.status, 206,
                         "HTTP-17: proxy must pass through upstream 206")
        self.assertEqual(ranged.body, b"2345",
                         "HTTP-17: proxy must return the exact requested byte range")
        self.assertEqual(ranged.header("Content-Type"), "video/mp4",
                         "HTTP-17: proxy must pass through Content-Type")
        self.assertEqual(ranged.header("Content-Length"), "4",
                         "HTTP-17: proxy must pass through Content-Length")
        self.assertEqual(ranged.header("Content-Range"), "bytes 2-5/16",
                         "HTTP-17: proxy must pass through Content-Range")
        self.assertEqual(ranged.header("Accept-Ranges"), "bytes",
                         "HTTP-17: proxy must pass through Accept-Ranges")
        self.assertEqual(ranged.header("ETag"), '"synthetic-etag-1"',
                         "HTTP-17: proxy must pass through ETag")
        self.assertEqual(ranged.header("Last-Modified"),
                         "Mon, 01 Dec 2025 00:00:00 GMT",
                         "HTTP-17: proxy must pass through Last-Modified")
        self.assertEqual(ranged.header("Access-Control-Allow-Origin"), chr(42),
                         "HTTP-17: proxy responses must allow any origin")
        upstream_req = upstream.requests[-1]
        self.assertEqual(upstream_req["method"], "GET",
                         "HTTP-17: upstream request must be GET")
        self.assertEqual(upstream_req["path"], "/media/f1.mp4",
                         "HTTP-17: proxy must fetch the signed upstream path")
        self.assertEqual(upstream_req["range"], "bytes=2-5",
                         "HTTP-17: proxy must forward the Range header")

        head = server.request("HEAD", "/strm/f1/movie.mp4?proxy=1")
        self.assertEqual(head.status, 200,
                         "HTTP-17: proxy HEAD must pass through upstream 200")
        self.assertEqual(head.body, b"", "HTTP-17: proxy HEAD body must be empty")
        self.assertEqual(head.header("Content-Length"), "16",
                         "HTTP-17: proxy HEAD must expose upstream Content-Length")
        self.assertEqual(upstream.requests[-1]["method"], "HEAD",
                         "HTTP-17: proxy HEAD must use upstream HEAD")

        bad_range = server.request(
            "GET", "/strm/f1/movie.mp4?proxy=1",
            headers={"Range": "bytes=50-60"},
        )
        self.assertEqual(bad_range.status, 416,
                         "HTTP-17: upstream 416 must pass through as 416")
        self.assertEqual(bad_range.body, b"",
                         "HTTP-17: upstream 4xx must return empty body")
        self.assertEqual(bad_range.header("Access-Control-Allow-Origin"), chr(42),
                         "HTTP-17: upstream 4xx must keep CORS header")

        server.request("POST", "/api/strm/config", body={"use_proxy": True})
        default_proxy = server.request(
            "GET", "/strm/f1/movie.mp4",
            headers={"Range": "bytes=0-3"},
        )
        self.assertEqual(default_proxy.status, 206,
                         "HTTP-17: config use_proxy=true must engage proxy without ?proxy=1")
        self.assertEqual(default_proxy.body, b"0123",
                         "HTTP-17: default proxy must return the requested range")

    # ------------------------------------------------------------------
    # STRM-03/04/05/06: sync generation, subtitle download, orphan cleanup
    # ------------------------------------------------------------------
    def test_STRM_03_04_05_sync_writes_strm_subtitles_and_clean_orphans(self):
        """STRM-03/04/05/06: scan -> .strm, subtitle download, clean orphans, clear-files refusal."""
        out_dir = os.path.join(self.tmp, "strm-sync-out").replace("\\", "/")
        os.makedirs(os.path.join(out_dir, "Movies"), exist_ok=True)
        with open(os.path.join(out_dir, "Old.strm"), "w", encoding="utf-8") as handle:
            handle.write("orphan")
        with open(os.path.join(out_dir, "Keep.mp4"), "wb") as handle:
            handle.write(b"keep-video")
        with open(os.path.join(out_dir, "Keep.srt"), "wb") as handle:
            handle.write(b"keep-sub")

        f1 = {"fileId": "f1", "fileName": "Movie.mp4", "fileSize": 100, "resType": 1}
        s1 = {"fileId": "s1", "fileName": "Movie.srt", "fileSize": 10, "resType": 1}
        r1 = {"fileId": "r1", "fileName": "readme.txt", "fileSize": 5, "resType": 1}
        d1 = {"fileId": "d1", "fileName": "Movies", "resType": 2}
        f2 = {"fileId": "f2", "fileName": "Show.mkv", "fileSize": 200, "resType": 1}
        m1 = {"fileId": "m1", "fileName": "cover.jpg", "fileSize": 3, "resType": 1}
        self.cloud.file_pages[""] = [f1, s1, r1, d1]
        self.cloud.file_pages["d1"] = [f2, m1]
        self.cloud.download_files["s1"] = b"subtitle-bytes"

        server = self.start(
            enabled=True,
            base_url="http://nas.test:8998",
            output_dir=out_dir,
            cloud_parent_id="",
            cloud_folder_path="全部文件",
            download_subtitles=True,
            download_metadata=False,
            overwrite=True,
            clean_orphans=True,
            auto_sync_offline=False,
        )

        started = server.request(
            "POST", "/api/strm/sync",
            body={"cloudParentId": "", "cloudFolderPath": "全部文件",
                  "outputDir": out_dir},
        )
        self.assertEqual(started.status, 200, "STRM-03: sync start -> 200")
        self.assertIs(started.json.get("started"), True,
                      "STRM-03: sync must start when enabled")
        self.assertTrue(started.json.get("taskId"),
                        "STRM-03: sync start must return a taskId")

        def _finished():
            state = server.request("GET", "/api/strm/config").json["status"]
            return None if state.get("running") else state

        status = wait_until(_finished, timeout=15.0, interval=0.1)
        self.assertIsNotNone(status, "STRM-03: sync must finish within timeout")
        assert status is not None
        self.assertEqual(status["status"], "completed",
                         "STRM-03: sync status must become completed")
        self.assertEqual(status["failedCount"], 0,
                         "STRM-03: clean sync must have no failed items")
        self.assertEqual(status["scannedDirs"], 2,
                         "STRM-03: sync must scan root and nested folder")
        self.assertEqual(status["scannedFiles"], 5,
                         "STRM-03: sync must count all scanned files")
        self.assertEqual(status["createdStrm"], 2,
                         "STRM-03/04: sync must create one .strm per video")
        self.assertEqual(status["downloadedSubs"], 1,
                         "STRM-05: subtitle must be downloaded once")
        self.assertEqual(status["cleanedFiles"], 1,
                         "STRM-06: clean_orphans must remove exactly the stale .strm")

        movie_strm = os.path.join(out_dir, "Movie.strm")
        show_strm = os.path.join(out_dir, "Movies", "Show.strm")
        self.assertTrue(os.path.isfile(movie_strm),
                        "STRM-04: root video must produce Movie.strm")
        self.assertTrue(os.path.isfile(show_strm),
                        "STRM-04: nested video must produce Movies/Show.strm")
        with open(movie_strm, "r", encoding="utf-8") as handle:
            movie_content = handle.read().strip()
        with open(show_strm, "r", encoding="utf-8") as handle:
            show_content = handle.read().strip()
        self.assertEqual(movie_content,
                         "http://nas.test:8998/strm/f1/Movie.mp4",
                         "STRM-04: .strm content must be base_url/strm/id/name")
        self.assertEqual(show_content,
                         "http://nas.test:8998/strm/f2/Show.mkv",
                         "STRM-04: nested .strm content must use the same format")
        self.assertFalse(os.path.exists(os.path.join(out_dir, "Movies", "cover.jpg")),
                         "STRM-05: metadata disabled must not download jpg")
        self.assertFalse(os.path.exists(os.path.join(out_dir, "Old.strm")),
                         "STRM-06: orphan .strm must be removed")
        self.assertTrue(os.path.isfile(os.path.join(out_dir, "Keep.mp4")),
                        "STRM-06: non-.strm media must never be removed")
        self.assertTrue(os.path.isfile(os.path.join(out_dir, "Keep.srt")),
                        "STRM-06: non-.strm subtitles must never be removed")
        sub_path = os.path.join(out_dir, "Movie.srt")
        self.assertTrue(os.path.isfile(sub_path),
                        "STRM-05: subtitle must be written beside the .strm")
        with open(sub_path, "rb") as handle:
            self.assertEqual(handle.read(), b"subtitle-bytes",
                             "STRM-05: subtitle bytes must match the signed URL")

        # Second pass must be idempotent: existing .strm skipped, subtitle kept.
        again = server.request(
            "POST", "/api/strm/sync",
            body={"cloudParentId": "", "cloudFolderPath": "全部文件",
                  "outputDir": out_dir},
        )
        self.assertIs(again.json.get("started"), True,
                      "STRM-03: second sync must start")
        status2 = wait_until(_finished, timeout=15.0, interval=0.1)
        assert status2 is not None
        self.assertEqual(status2["status"], "completed",
                         "STRM-03: second sync must complete")
        self.assertEqual(status2["createdStrm"], 0,
                         "STRM-04: second pass must not recreate existing .strm")
        self.assertEqual(status2["updatedStrm"], 0,
                         "STRM-04: identical .strm must not be updated")
        self.assertEqual(status2["skippedStrm"], 2,
                         "STRM-04: identical .strm must be counted as skipped")
        self.assertEqual(status2["downloadedSubs"], 0,
                         "STRM-05: existing non-empty subtitle must not be re-downloaded")
        self.assertEqual(status2["cleanedFiles"], 0,
                         "STRM-06: second pass has no orphan to remove")

        # clear-files must refuse anything outside /volN/... (safety contract).
        strm_before = sorted(
            os.path.join(root, name)
            for root, _dirs, files in os.walk(out_dir)
            for name in files if name.lower().endswith(".strm")
        )
        refused = server.request("POST", "/api/strm/clear-files")
        self.assertEqual(refused.status, 400,
                         "STRM-06: clear-files outside /volN must be refused")
        self.assertIs(refused.json.get("ok"), False,
                      "STRM-06: refusal must set ok=false")
        self.assertIn("不在 NAS 存储卷内", refused.json.get("error", ""),
                      "STRM-06: refusal must explain the storage-volume guard")
        strm_after = sorted(
            os.path.join(root, name)
            for root, _dirs, files in os.walk(out_dir)
            for name in files if name.lower().endswith(".strm")
        )
        self.assertEqual(strm_after, strm_before,
                         "STRM-06: refused clear-files must delete nothing")


    @unittest.skipUnless(_is_rust_target(), "Rust STRM default-off regression")
    def test_STRM_rust_default_off_explicit_enable_and_disable_keeps_files(self):
        """Rust: missing enabled defaults off; explicit true persists; disable keeps .strm."""
        out_dir = os.path.join(self.tmp, "strm-default-off").replace("\\", "/")
        os.makedirs(out_dir, exist_ok=True)
        keep = os.path.join(out_dir, "Existing.strm")
        with open(keep, "w", encoding="utf-8") as handle:
            handle.write("http://nas.test:8998/strm/f1/Existing.mp4\n")
        server = self.start(output_dir=out_dir)

        initial = server.request("GET", "/api/strm/config")
        self.assertEqual(initial.status, 200)
        self.assertIs(initial.json["config"]["enabled"], False,
                      "missing enabled must default off on Rust")
        gw = server.request("GET", "/strm/f1/Movie.mp4")
        self.assertEqual(gw.status, 403)
        self.assertEqual(gw.json, {"error": "STRM 影视库与 302 网关已关闭"})
        sync = server.request("POST", "/api/strm/sync", body={})
        self.assertIs(sync.json.get("started"), False)

        enabled = server.request("POST", "/api/strm/config", body={"enabled": True})
        self.assertEqual(enabled.status, 200)
        self.assertIs(enabled.json["config"]["enabled"], True)
        self.assertIs(server.read_config()["strm_config"]["enabled"], True)
        open_gw = server.request("GET", "/strm/")
        self.assertEqual(open_gw.status, 400,
                         "enabled gateway must reach normal fileId validation")

        disabled = server.request("POST", "/api/strm/config", body={"enabled": False})
        self.assertIs(disabled.json["config"]["enabled"], False)
        closed = server.request("GET", "/strm/f1/Movie.mp4")
        self.assertEqual(closed.status, 403)
        self.assertTrue(os.path.isfile(keep),
                        "disabling STRM must not delete generated .strm files")


if __name__ == "__main__":
    unittest.main()