import threading
import time
import unittest

from guangyapan.web_server import GuangyapanApp


def make_app():
    app = GuangyapanApp.__new__(GuangyapanApp)
    app.downloads = {}
    app.upload_tasks = {}
    app.folder_upload_tasks = {}
    app.download_queue_lock = threading.Lock()
    app.upload_lock = threading.Lock()
    app.folder_upload_lock = threading.Lock()
    app._eta_ema = {"total": 0.0, "ts": time.time() - 10, "primed": False}
    app._eta_lock = threading.Lock()
    return app


class TransferEtaTests(unittest.TestCase):
    def test_idle_shows_no_tasks(self):
        eta = make_app().get_transfer_eta()
        self.assertEqual(eta["remainingBytes"], 0)
        self.assertIsNone(eta["etaSeconds"])
        self.assertIn("无进行中的任务", eta["etaText"])

    def test_single_download_eta(self):
        app = make_app()
        app.downloads = {
            "a": {"status": "downloading", "fileSize": 1000, "percent": 50, "speedBytes": 100.0}
        }
        eta = app.get_transfer_eta()
        self.assertEqual(eta["remainingBytes"], 500)
        self.assertEqual(eta["etaSeconds"], 5)
        self.assertIn("预计 5 秒", eta["etaText"])

    def test_queued_and_upload_bytes_are_counted(self):
        app = make_app()
        app.downloads = {
            "a": {"status": "downloading", "fileSize": 1000, "percent": 50, "speedBytes": 100.0},
            "b": {"status": "pending", "fileSize": 2000, "percent": 0},
        }
        app.upload_tasks = {
            "u": {"status": "running", "totalBytes": 1000, "uploadedBytes": 400, "speedBytes": 50.0}
        }
        eta = app.get_transfer_eta()
        # 500 download bytes left + 2000 queued + 600 upload bytes left
        self.assertEqual(eta["remainingBytes"], 3100)
        # aggregate instantaneous speed 150 B/s, EMA primes on the first call
        self.assertEqual(eta["etaSeconds"], 20)

    def test_folder_upload_counts_partial_file(self):
        app = make_app()
        app.folder_upload_tasks = {
            "f": {"status": "running", "totalBytes": 1000, "finishedBytes": 200,
                  "currentFileUploaded": 300, "speedBytes": 100.0}
        }
        eta = app.get_transfer_eta()
        self.assertEqual(eta["remainingBytes"], 500)

    def test_format_eta(self):
        self.assertEqual(GuangyapanApp._format_eta(45), "45 秒")
        self.assertEqual(GuangyapanApp._format_eta(90), "1 分 30 秒")
        self.assertEqual(GuangyapanApp._format_eta(3600), "1 小时")
        self.assertEqual(GuangyapanApp._format_eta(3661), "1 小时 1 分")


if __name__ == "__main__":
    unittest.main()


class CloudFolderNameTests(unittest.TestCase):
    def test_sanitizes_invalid_characters(self):
        self.assertEqual(GuangyapanApp._sanitize_cloud_folder_name('a/b:c*?"<>|d'), "a_b_c_d")
        self.assertEqual(GuangyapanApp._sanitize_cloud_folder_name("   "), "云添加任务")
