import threading
import time
import unittest

from guangyapan.ratelimit import TokenBucket


class TokenBucketTests(unittest.TestCase):
    def test_unlimited_returns_immediately(self):
        bucket = TokenBucket(0)
        started = time.monotonic()
        self.assertTrue(bucket.consume(64 * 1024 * 1024))
        self.assertLess(time.monotonic() - started, 0.2)

    def test_limits_sustained_rate(self):
        bucket = TokenBucket(100 * 1024)  # 100 KB/s, 25 KB burst
        started = time.monotonic()
        for _ in range(4):
            self.assertTrue(bucket.consume(25 * 1024))
        elapsed = time.monotonic() - started
        # First chunk comes from the initial burst; the other three need ~0.75s.
        self.assertGreaterEqual(elapsed, 0.55)
        self.assertLess(elapsed, 2.0)

    def test_set_rate_zero_unblocks_waiters(self):
        bucket = TokenBucket(10 * 1024)
        bucket.consume(10 * 1024)
        finished = []

        def worker():
            bucket.consume(1024 * 1024)
            finished.append(time.monotonic())

        thread = threading.Thread(target=worker)
        thread.start()
        time.sleep(0.2)
        self.assertTrue(thread.is_alive())
        bucket.set_rate_bps(0)
        thread.join(1.0)
        self.assertFalse(thread.is_alive())
        self.assertEqual(len(finished), 1)

    def test_cancellation_stops_waiter(self):
        bucket = TokenBucket(1024)
        cancel = threading.Event()
        threading.Timer(0.1, cancel.set).start()
        started = time.monotonic()
        self.assertFalse(bucket.consume(1024 * 1024, cancel.is_set))
        self.assertLess(time.monotonic() - started, 1.0)

    def test_rate_kbps_roundtrip(self):
        bucket = TokenBucket(0)
        bucket.set_rate_kbps(512)
        self.assertEqual(bucket.rate_bps, 512 * 1024)
        self.assertTrue(bucket.active)
        bucket.set_rate_bps(0)
        self.assertFalse(bucket.active)


if __name__ == "__main__":
    unittest.main()
