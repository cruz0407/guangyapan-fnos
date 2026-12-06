import sys
import tempfile
import threading
import time
import types
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from os import path, unlink

from guangyapan.client import GuangyapanClient
from guangyapan.downloader import FileDownloader
from guangyapan.ratelimit import TokenBucket


class _PartInfo:
    def __init__(self, part_number, etag, size=None):
        self.part_number = part_number
        self.etag = etag
        self.size = size


class _PartResult:
    def __init__(self, etag):
        self.etag = etag


class _InitResult:
    upload_id = "upload-xyz"


class FakeBucket:
    def __init__(self):
        self.parts = []
        self.completed = None
        self.aborted = False

    def init_multipart_upload(self, key):
        return _InitResult()

    def upload_part(self, key, upload_id, part_number, data):
        self.parts.append((part_number, len(data)))
        return _PartResult("etag-%d" % part_number)

    def complete_multipart_upload(self, key, upload_id, parts):
        self.completed = parts

    def abort_multipart_upload(self, key, upload_id):
        self.aborted = True


class ThrottledUploadTests(unittest.TestCase):
    def setUp(self):
        # client.py imports oss2 lazily; inject a stub so this test runs without
        # the real SDK installed.
        fake = types.ModuleType("oss2")
        fake.models = types.SimpleNamespace(PartInfo=_PartInfo)
        sys.modules["oss2"] = fake
        self.addCleanup(sys.modules.pop, "oss2", None)
        self.client = GuangyapanClient.__new__(GuangyapanClient)

    def _temp_file(self, size):
        tmp = tempfile.NamedTemporaryFile(delete=False)
        tmp.write(b"x" * size)
        tmp.close()
        self.addCleanup(lambda: path.exists(tmp.name) and unlink(tmp.name))
        return tmp.name

    def test_parts_are_split_and_throttled(self):
        file_path = self._temp_file(2 * 1024 * 1024)
        bucket = FakeBucket()
        limiter = TokenBucket(2 * 1024 * 1024)  # 2 MB/s
        progress = []
        started = time.monotonic()
        self.client._oss_upload_limited(
            bucket, "key", file_path, limiter, lambda c, t: progress.append((c, t))
        )
        elapsed = time.monotonic() - started

        self.assertEqual(len(bucket.parts), 2)
        self.assertEqual(sum(size for _, size in bucket.parts), 2 * 1024 * 1024)
        self.assertEqual(len(bucket.completed), 2)
        self.assertEqual(progress[-1][0], 2 * 1024 * 1024)
        self.assertGreaterEqual(elapsed, 0.6)
        self.assertLess(elapsed, 10)

    def test_cancel_aborts_multipart(self):
        file_path = self._temp_file(1024 * 1024)
        bucket = FakeBucket()
        cancel = threading.Event()
        cancel.set()
        with self.assertRaises(InterruptedError):
            self.client._oss_upload_limited(
                bucket, "key", file_path, TokenBucket(1024 * 1024), None, cancel
            )
        self.assertTrue(bucket.aborted)


class _PayloadHandler(BaseHTTPRequestHandler):
    payload = b"y" * (1024 * 1024)

    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Length", str(len(self.payload)))
        self.end_headers()
        self.wfile.write(self.payload)

    def log_message(self, *args):
        pass


class ThrottledDownloadTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = ThreadingHTTPServer(("127.0.0.1", 0), _PayloadHandler)
        cls.url = "http://127.0.0.1:%d/file.bin" % cls.server.server_address[1]
        cls.thread = threading.Thread(target=cls.server.serve_forever, daemon=True)
        cls.thread.start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()

    def test_limited_download_respects_rate(self):
        out = tempfile.mktemp(suffix=".bin")
        self.addCleanup(lambda: path.exists(out) and unlink(out))
        downloader = FileDownloader(use_aria2=False, rate_limiter=TokenBucket(512 * 1024))
        started = time.monotonic()
        self.assertTrue(downloader.download(self.url, out))
        elapsed = time.monotonic() - started
        # 1 MiB at 512 KiB/s, minus the initial burst.
        self.assertGreaterEqual(elapsed, 1.0)
        self.assertEqual(path.getsize(out), len(_PayloadHandler.payload))

    def test_unlimited_download_is_fast(self):
        out = tempfile.mktemp(suffix=".bin")
        self.addCleanup(lambda: path.exists(out) and unlink(out))
        downloader = FileDownloader(use_aria2=False, rate_limiter=TokenBucket(0))
        started = time.monotonic()
        self.assertTrue(downloader.download(self.url, out))
        self.assertLess(time.monotonic() - started, 3.0)


if __name__ == "__main__":
    unittest.main()
