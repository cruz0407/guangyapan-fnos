"""D10 external-subcommand audit against a loopback TLS fake cloud."""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, S105, S603

import json
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from harness import AuditFakeCloud, cloud_env, make_temp_dir, run_cli, target_kind  # noqa: E402

MAGNET = "magnet:?xt=urn:btih:0123456789ABCDEF0123456789ABCDEF01234567"
SESSION_TOKEN = "SECRET-CLI-ACCESS-TOKEN-XYZ"
REFRESH_TOKEN = "SECRET-CLI-REFRESH-TOKEN-XYZ"


class ExternalCommandAuditTest(unittest.TestCase):
    def setUp(self):
        self.tmp = make_temp_dir(self)
        self.cloud = AuditFakeCloud()
        self.addCleanup(self.cloud.stop)
        self.work = os.path.join(self.tmp, "work")
        os.makedirs(self.work)
        self.config_path = os.path.join(self.tmp, "config.json")
        cfg = {
            "access_token": SESSION_TOKEN,
            "refresh_token": REFRESH_TOKEN,
            "sub": "user-1",
            "expires_at": 4102444800,
            "download_dir": os.path.join(self.work, "downloads").replace("\\", "/"),
        }
        with open(self.config_path, "w", encoding="utf-8") as handle:
            json.dump(cfg, handle)

    def run_ext(self, args, extra=None, timeout=40):
        env = cloud_env(self.cloud)
        env["CONFIG_PATH"] = self.config_path
        if extra:
            env.update(extra)
        return run_cli(args, self.tmp, guard=None, extra_env=env, timeout=timeout, cwd=self.work)

    def assert_sanitized(self, result, label):
        for secret in (SESSION_TOKEN, REFRESH_TOKEN):
            self.assertNotIn(secret, result.stdout, f"{label}: stdout leaked secret")
            self.assertNotIn(secret, result.stderr, f"{label}: stderr leaked secret")

    def assert_only_cloud_host(self, label):
        for item in self.cloud.snapshot():
            self.assertIn("guangyapan.com", item.get("connect", ""), f"{label}: {item}")

    def test_AUDIT_EXT_02_list(self):
        self.cloud.folders = {
            "": [
                {"fileId": "f1", "fileName": "Movie.mp4", "resType": 1, "fileSize": 1048576},
                {"fileId": "d1", "fileName": "Folder", "resType": 2, "fileSize": 0},
            ],
            "p1": [{"fileId": "f2", "fileName": "Sub.mkv", "resType": 1, "fileSize": 2097152}],
        }
        result = self.run_ext(["list"])
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stderr, "")
        for token in ("文件总数: 2", "f1", "Movie.mp4", "1.0MB", "目录", "Folder"):
            self.assertIn(token, result.stdout, f"AUDIT-EXT-02: stdout missing {token!r}")
        self.assert_sanitized(result, "AUDIT-EXT-02")
        self.assert_only_cloud_host("AUDIT-EXT-02")
        calls = self.cloud.snapshot()
        self.assertEqual(len(calls), 1)
        self.assertTrue(calls[0]["path"].endswith("/userres/v1/file/get_file_list"))
        body = calls[0]["body"] or {}
        self.assertEqual(body.get("parentId"), "")
        self.assertEqual(body.get("pageSize"), 100)
        self.assertEqual(body.get("page"), 0)
        self.assertEqual(body.get("orderBy"), 3)
        self.assertEqual(body.get("sortType"), 1)

        self.cloud.requests.clear()
        child = self.run_ext(["list", "p1"])
        self.assertEqual(child.returncode, 0)
        self.assertIn("Sub.mkv", child.stdout)
        body = self.cloud.snapshot()[0]["body"] or {}
        self.assertEqual(body.get("parentId"), "p1")

        self.cloud.requests.clear()
        self.cloud.file_list_error = "mock list failure"
        bad = self.run_ext(["list"])
        self.assertEqual(bad.returncode, 1)
        self.assertEqual(bad.stdout, "")
        self.assertIn("mock list failure", bad.stderr)
        self.assert_sanitized(bad, "AUDIT-EXT-02-error")

    def test_AUDIT_EXT_03_tasks(self):
        self.cloud.tasks = [
            {"taskId": "ct-9", "status": 2, "progress": 100, "fileName": "Done.mp4"},
            {"taskId": "ct-10", "status": 1, "progress": 40, "fileName": "Run.mp4"},
            {"taskId": "ct-11", "status": 3, "progress": 0, "fileName": "Fail.mp4"},
        ]
        result = self.run_ext(["tasks"])
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stderr, "")
        for token in ("离线任务总数: 3", "ct-9", "Done.mp4", "已完成",
                      "ct-10", "Run.mp4", "进行中", "ct-11", "Fail.mp4", "失败"):
            self.assertIn(token, result.stdout, f"AUDIT-EXT-03: stdout missing {token!r}")
        self.assert_sanitized(result, "AUDIT-EXT-03")
        calls = self.cloud.snapshot()
        self.assertEqual(len(calls), 1)
        self.assertTrue(calls[0]["path"].endswith("/cloudcollection/v1/list_task"))
        body = calls[0]["body"] or {}
        self.assertEqual(body.get("page"), 0)
        self.assertEqual(body.get("pageSize"), 20)
        self.assertEqual(body.get("type"), 0)

        self.cloud.requests.clear()
        self.cloud.list_error = "mock tasks failure"
        bad = self.run_ext(["tasks"])
        self.assertEqual(bad.returncode, 1)
        self.assertEqual(bad.stdout, "")
        self.assertIn("mock tasks failure", bad.stderr)
        self.assert_sanitized(bad, "AUDIT-EXT-03-error")

    def test_AUDIT_EXT_04_magnet(self):
        result = self.run_ext(["magnet", MAGNET, "-d", "parent-1", "-n", "Renamed"])
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stderr, "")
        self.assertIn("✅ 磁链任务已创建! TaskID: ct-1", result.stdout, "AUDIT-EXT-04: missing TaskID")
        self.assert_sanitized(result, "AUDIT-EXT-04")
        calls = self.cloud.snapshot()
        self.assertEqual(len(calls), 1)
        self.assertTrue(calls[0]["path"].endswith("/cloudcollection/v1/create_task"))
        body = calls[0]["body"] or {}
        self.assertEqual(body.get("url"), MAGNET)
        self.assertEqual(body.get("parentId"), "parent-1")
        self.assertEqual(body.get("newName"), "Renamed")

        self.cloud.requests.clear()
        self.cloud.create_error = "quota exceeded"
        bad = self.run_ext(["magnet", MAGNET])
        self.assertEqual(bad.returncode, 0, "AUDIT-EXT-04: legacy logical failure exits 0")
        self.assertEqual(bad.stderr, "")
        self.assertIn("❌ 任务创建失败:", bad.stdout)
        self.assertNotIn("✅ 磁链任务已创建", bad.stdout)
        self.assertIn("quota exceeded", bad.stdout)
        self.assert_sanitized(bad, "AUDIT-EXT-04-error")

    def test_AUDIT_EXT_05_torrent(self):
        torrent = os.path.join(self.work, "sample.torrent")
        with open(torrent, "wb") as handle:
            handle.write(b"d4:infod4:name4:Packee")
        result = self.run_ext(["torrent", torrent, "-d", "p-1"])
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stderr, "")
        self.assertIn("✅ BT种子任务已创建! TaskID: ct-1", result.stdout, "AUDIT-EXT-05: missing TaskID")
        self.assert_sanitized(result, "AUDIT-EXT-05")
        calls = self.cloud.snapshot()
        self.assertEqual(len(calls), 2)
        self.assertTrue(calls[0]["path"].endswith("/cloudcollection/v1/resolve_torrent"))
        upload_text = str(calls[0]["body"])
        self.assertIn("sample.torrent", upload_text)
        self.assertIn("d4:infod4:name4:Packee", upload_text)
        self.assertTrue(calls[1]["path"].endswith("/cloudcollection/v1/create_task"))
        body = calls[1]["body"] or {}
        self.assertIn("0123456789ABCDEF0123456789ABCDEF01234567", body.get("url", ""))
        self.assertEqual(body.get("parentId"), "p-1")
        self.assertEqual(body.get("newName"), "Pack")

        self.cloud.requests.clear()
        missing = self.run_ext(["torrent", os.path.join(self.work, "missing.torrent")])
        self.assertEqual(missing.returncode, 1)
        self.assertEqual(missing.stdout, "")
        self.assertIn("FileNotFoundError", missing.stderr)
        self.assertEqual(self.cloud.snapshot(), [])

        self.cloud.create_error = "quota exceeded"
        bad = self.run_ext(["torrent", torrent])
        self.assertEqual(bad.returncode, 0, "AUDIT-EXT-05: legacy logical failure exits 0")
        self.assertIn("❌ BT任务创建失败:", bad.stdout)
        self.assertNotIn("✅ BT种子任务已创建", bad.stdout)
        self.assert_sanitized(bad, "AUDIT-EXT-05-error")

    def test_AUDIT_EXT_06_download_success_and_missing_url(self):
        self.cloud.download_files = {"f1": b"SYNTHETIC-BYTES-123"}
        outdir = os.path.join(self.work, "dl")
        os.makedirs(outdir)
        result = self.run_ext(["download", "f1", "-o", outdir], timeout=60)
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stderr, "")
        self.assertIn("⬇️ 开始下载:", result.stdout)
        self.assertIn("✅ 下载完成:", result.stdout)
        self.assertIn("download_f1", result.stdout)
        self.assert_sanitized(result, "AUDIT-EXT-06")
        calls = self.cloud.snapshot()
        self.assertEqual(len(calls), 1)
        self.assertTrue(calls[0]["path"].endswith("/userres/v1/get_res_download_url"))
        self.assertEqual((calls[0]["body"] or {}).get("fileId"), "f1")
        out_path = os.path.join(outdir, "download_f1")
        self.assertTrue(os.path.isfile(out_path), "AUDIT-EXT-06: output file missing")
        with open(out_path, "rb") as handle:
            self.assertEqual(handle.read(), b"SYNTHETIC-BYTES-123")
        self.assertEqual([item["file_id"] for item in self.cloud.download_requests], ["f1"])

        # Explicit file path.
        self.cloud.requests.clear()
        self.cloud.download_requests.clear()
        explicit_dir = os.path.join(self.work, "dl2")
        os.makedirs(explicit_dir)
        explicit = os.path.join(explicit_dir, "custom.bin")
        exact = self.run_ext(["download", "f1", "-o", explicit], timeout=60)
        self.assertEqual(exact.returncode, 0)
        with open(explicit, "rb") as handle:
            self.assertEqual(handle.read(), b"SYNTHETIC-BYTES-123")
        self.assertEqual(len(self.cloud.download_requests), 1)

        # Missing signedURL: recorded legacy exit 0 vs Rust exit 1 difference.
        self.cloud.requests.clear()
        self.cloud.download_requests.clear()
        self.cloud.download_no_url = True
        outdir2 = os.path.join(self.work, "dl-none")
        os.makedirs(outdir2)
        bad = self.run_ext(["download", "f1", "-o", outdir2], timeout=60)
        self.assertEqual(len(self.cloud.snapshot()), 1)
        self.assertEqual(self.cloud.download_requests, [])
        self.assertFalse(os.path.exists(os.path.join(outdir2, "download_f1")))
        self.assert_sanitized(bad, "AUDIT-EXT-06-missing-url")
        if target_kind() == "rust":
            self.assertEqual(bad.returncode, 1, "AUDIT-EXT-06: C14 missing URL exits 1")
            self.assertIn("⬇️ 开始下载:", bad.stdout)
            self.assertNotIn("✅ 下载完成", bad.stdout)
            self.assertIn("未能获取到下载直链", bad.stderr)
        else:
            self.assertEqual(bad.returncode, 0, "AUDIT-EXT-06: legacy missing URL exits 0")
            self.assertIn("❌ 获取下载直链失败:", bad.stdout)
            self.assertNotIn("✅ 下载完成", bad.stdout)

    def test_AUDIT_EXT_07_upload_flash_missing_and_non_flash(self):
        local = os.path.join(self.work, "upload.txt")
        with open(local, "wb") as handle:
            handle.write(b"hello world")
        result = self.run_ext(["upload", local, "-d", "up-dir", "-n", "Uploaded.txt"],
                              timeout=60)
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stderr, "")
        for token in ("⬆️ 开始上传:", "[1/3] 哈希计算完成 (GCID/CID)",
                      "✅ 秒传命中! 100%", "✅ 上传成功!"):
            self.assertIn(token, result.stdout, f"AUDIT-EXT-07: stdout missing {token!r}")
        self.assert_sanitized(result, "AUDIT-EXT-07")
        self.assert_only_cloud_host("AUDIT-EXT-07")
        calls = self.cloud.snapshot()
        self.assertEqual(len(calls), 3)
        self.assertTrue(calls[0]["path"].endswith("/userres/v2/get_res_center_token"))
        token_body = calls[0]["body"] or {}
        self.assertEqual(token_body.get("name"), "Uploaded.txt")
        self.assertEqual(token_body.get("parentId"), "up-dir")
        self.assertEqual((token_body.get("res") or {}).get("fileSize"), 11)
        self.assertTrue(calls[1]["path"].endswith("/userres/v1/check_can_flash_upload"))
        self.assertEqual((calls[1]["body"] or {}).get("taskId"), "ut-1")
        self.assertTrue(calls[2]["path"].endswith("/userres/v1/file/get_info_by_task_id"))
        self.assertEqual((calls[2]["body"] or {}).get("taskId"), "ut-1")

        self.cloud.requests.clear()
        missing = self.run_ext(["upload", os.path.join(self.work, "missing.bin")])
        self.assertEqual(missing.returncode, 1)
        self.assertIn("⬆️ 开始上传:", missing.stdout)
        self.assertNotIn("✅ 上传成功", missing.stdout)
        self.assertIn("FileNotFoundError", missing.stderr)
        self.assertEqual(self.cloud.snapshot(), [])
        self.assert_sanitized(missing, "AUDIT-EXT-07-missing")

        self.cloud.requests.clear()
        self.cloud.flash_upload = False
        self.cloud.upload_token_provider = 0
        non_flash = self.run_ext(["upload", local], timeout=60)
        self.assertEqual(non_flash.returncode, 1)
        self.assertIn("⬆️ 开始上传:", non_flash.stdout)
        self.assertIn("[1/3] 哈希计算完成 (GCID/CID)", non_flash.stdout)
        self.assertNotIn("✅ 秒传命中", non_flash.stdout)
        self.assertNotIn("✅ 上传成功", non_flash.stdout)
        self.assertIn("Unsupported storage provider: 0", non_flash.stderr)
        self.assertEqual(len(self.cloud.snapshot()), 2)
        self.assert_sanitized(non_flash, "AUDIT-EXT-07-nonflash")

    def test_AUDIT_EXT_07B_upload_instant_156(self):
        local = os.path.join(self.work, "instant.txt")
        with open(local, "wb") as handle:
            handle.write(b"instant")
        self.cloud.upload_token_code = 156
        result = self.run_ext(["upload", local], timeout=40)
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stderr, "")
        self.assertIn("✅ 秒传命中! 100%", result.stdout)
        self.assertIn("✅ 上传成功!", result.stdout)
        self.assertIn("instant-1", result.stdout)
        self.assertIn("instant", result.stdout)
        self.assertEqual(len(self.cloud.snapshot()), 1)
        self.assert_sanitized(result, "AUDIT-EXT-07B")

    def test_AUDIT_EXT_08_mkdir(self):
        result = self.run_ext(["mkdir", "NewFolder", "-d", "parent-1"])
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stderr, "")
        self.assertIn("✅ 文件夹创建成功: NewFolder", result.stdout, "AUDIT-EXT-08: missing success line")
        self.assertIn("📁 文件夹 ID: dir-1", result.stdout)
        calls = self.cloud.snapshot()
        self.assertEqual(len(calls), 1)
        self.assertTrue(calls[0]["path"].endswith("/userres/v1/file/create_dir"))
        body = calls[0]["body"] or {}
        self.assertEqual(body.get("dirName"), "NewFolder")
        self.assertEqual(body.get("name"), "NewFolder")
        self.assertEqual(body.get("parentId"), "parent-1")

        self.cloud.requests.clear()
        trimmed = self.run_ext(["mkdir", "  Spaced  "])
        self.assertEqual(trimmed.returncode, 0)
        body = self.cloud.snapshot()[0]["body"] or {}
        self.assertEqual(body.get("dirName"), "Spaced")
        self.assertEqual(body.get("name"), "Spaced")

        self.cloud.requests.clear()
        empty = self.run_ext(["mkdir", ""])
        self.assertEqual(empty.returncode, 0)
        self.assertEqual(empty.stderr, "")
        self.assertIn("❌ 文件夹创建失败: 文件夹名称不能为空", empty.stdout)
        self.assertNotIn("✅ 文件夹创建成功", empty.stdout)
        self.assertEqual(self.cloud.snapshot(), [], "AUDIT-EXT-08: empty name needs no cloud call")

        self.cloud.requests.clear()
        self.cloud.create_dir_response = {"code": 400, "msg": "already exists"}
        bad = self.run_ext(["mkdir", "NewFolder"])
        self.assertEqual(bad.returncode, 0, "AUDIT-EXT-08: legacy logical failure exits 0")
        self.assertEqual(bad.stderr, "")
        self.assertIn("❌ 文件夹创建失败: already exists (代码: 400)", bad.stdout)
        self.assertNotIn("✅ 文件夹创建成功", bad.stdout)


if __name__ == "__main__":
    unittest.main()
