import threading
import unittest

from guangyapan.web_server import GuangyapanApp


class GlobalSpeedTests(unittest.TestCase):
    def test_sums_active_downloads_and_uploads_only(self):
        app = GuangyapanApp.__new__(GuangyapanApp)
        app.downloads = {
            "a": {"status": "downloading", "speedBytes": 1024.0},
            "b": {"status": "completed", "speedBytes": 999.0},
            "c": {"status": "pending"},
        }
        app.upload_tasks = {
            "u": {"status": "running", "stage": "uploading", "speedBytes": 2048.0},
            "h": {"status": "running", "stage": "hashing", "speedBytes": 100.0},
        }
        app.folder_upload_tasks = {
            "f": {"status": "running", "speedBytes": 512.0},
            "g": {"status": "completed", "speedBytes": 700.0},
        }
        app.download_queue_lock = threading.Lock()
        app.upload_lock = threading.Lock()
        app.folder_upload_lock = threading.Lock()

        down, up = app.get_global_speeds()
        self.assertEqual(down, 1024.0)
        self.assertEqual(up, 2560.0)


if __name__ == "__main__":
    unittest.main()
