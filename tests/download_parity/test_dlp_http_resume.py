"""Library-agnostic loopback HTTP contract for resume / Range / rate / file protection.

These tests describe observable behavior only — served bytes, HTTP request
shape seen by the local file source, final file content, leftovers and time —
so they apply unchanged to the legacy builtin downloader and to any embedded
Rust download engine registered through ``DOWNLOAD_PARITY_ENGINE_CMD``
(JSON-lines adapter in ``adapters.EngineCommandTarget``).  They never depend on
argv, temp-file names or engine internals.

Behavior IDs: E-01..E-07 (see README.md).
"""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, UP031

import http.client
import os
import sys
import threading
import time
import unittest
import urllib.parse

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from adapters import EngineCommandTarget, LegacyFileDownloaderTarget, engine_command  # noqa: E402
from base import DownloadParityBase  # noqa: E402
from harness import payload  # noqa: E402


class _ResumeContractBase(DownloadParityBase):
    def targets(self, rate_bps=0):
        """Yield (label, target) for the legacy builtin path and configured engines."""
        yield "legacy-builtin", LegacyFileDownloaderTarget(use_aria2=False, rate_bps=rate_bps)
        if engine_command():
            yield "engine-command", EngineCommandTarget(rate_bps=rate_bps)

    def range_requests(self):
        reqs = self.src.requests_for("/range") + self.src.requests_for("/ignore-range") \
            + self.src.requests_for("/range-trunc")
        return [r for r in reqs if r["headers"].get("range")]

    def leftovers(self, directory):
        allowed = {"out.bin"}
        return [n for n in self.dir_listing(directory) if n not in allowed]


class HttpResumeContractTests(_ResumeContractBase):
    """E-01..E-07: Range resume, ignored Range, rate limiting, file protection."""

    def test_E01_seeded_partial_completes_with_exact_full_bytes(self):
        size = 512 * 1024
        data = payload(size, "e01")
        for label, target in self.targets():
            with self.subTest(target=label):
                case_dir = self.path("e01", label)
                os.makedirs(case_dir, exist_ok=True)
                out = os.path.join(case_dir, "out.bin")
                with open(out, "wb") as f:
                    f.write(data[:size // 2])
                before = self.src.count()

                outcome = target.download(self.src.range_url(size, seed="e01"), out, task_id="e01-" + label)

                self.assertTrue(outcome.ok, outcome.described())
                self.assertEqual(self.file_bytes(out), data,
                                 "resuming from a seeded partial must produce the exact full body")
                self.assertEqual(self.dir_listing(case_dir), ["out.bin"],
                                 "no temp/control leftovers after resume: %r" % self.dir_listing(case_dir))
                new_reqs = self.src.requests[before:]
                self.assertTrue(new_reqs, "target never requested the file source")
                range_headers = [r["headers"].get("range") for r in new_reqs if r["headers"].get("range")]
                if range_headers:
                    self.assertTrue(any(h.startswith("bytes=%d-" % (size // 2)) for h in range_headers),
                                    "Range header must resume at the existing partial size: %r" % range_headers)

    def test_E02_server_ignores_range_never_appends_corrupt_body(self):
        size = 400000
        data = payload(size, "e02")
        for label, target in self.targets():
            with self.subTest(target=label):
                case_dir = self.path("e02", label)
                os.makedirs(case_dir, exist_ok=True)
                out = os.path.join(case_dir, "out.bin")
                with open(out, "wb") as f:
                    f.write(b"\xaa" * (size // 2))  # stale partial with wrong bytes

                outcome = target.download(
                    self.src.ignore_range_url(size, seed="e02"), out, task_id="e02-" + label)

                self.assertTrue(outcome.ok, outcome.described())
                self.assertEqual(self.file_bytes(out), data,
                                 "server answered 200 full despite Range: stale partial must be discarded, "
                                 "never appended into a corrupt/mixed file")
                self.assertEqual(os.path.getsize(out), size)
                self.assertEqual(self.dir_listing(case_dir), ["out.bin"])

    def test_E03_stale_oversized_partial_with_416_is_never_published_corrupt(self):
        size = 300000
        data = payload(size, "e03")
        for label, target in self.targets():
            with self.subTest(target=label):
                case_dir = self.path("e03", label)
                os.makedirs(case_dir, exist_ok=True)
                out = os.path.join(case_dir, "out.bin")
                with open(out, "wb") as f:
                    f.write(b"\xbb" * (size + 4096))  # oversized stale partial -> Range start >= size -> 416

                outcome = target.download(self.src.range_url(size, seed="e03"), out, task_id="e03-" + label)

                if outcome.ok:
                    self.assertEqual(self.file_bytes(out), data,
                                     "a 416/oversized-partial recovery that reports success must deliver "
                                     "the exact full body")
                else:
                    published = self.file_bytes(out) if os.path.exists(out) else None
                    corrupt = published is not None and published != data and len(published) > 0 \
                        and not data.startswith(published)
                    self.assertFalse(corrupt, "failed 416 attempt published a corrupt file")

    def test_E04_rate_limit_throttles_and_still_delivers_exact_bytes(self):
        size = 512 * 1024
        data = payload(size, "e04")
        rate_bps = 256 * 1024

        limited_targets = list(self.targets(rate_bps=rate_bps))
        unlimited_targets = list(self.targets(rate_bps=0))
        for (label, limited), (_, unlimited) in zip(limited_targets, unlimited_targets, strict=True):
            with self.subTest(target=label):
                limited_dir = self.path("e04", label, "limited")
                unlimited_dir = self.path("e04", label, "unlimited")
                # Fixture setup: the process adapter launches the engine with
                # cwd=<output parent>, so the destination directory must exist
                # before the call (E01/E02/E03/E05/E06 do the same; creating
                # the directory is not what E04 asserts).
                os.makedirs(limited_dir, exist_ok=True)
                os.makedirs(unlimited_dir, exist_ok=True)
                out_limited = os.path.join(limited_dir, "out.bin")
                out_unlimited = os.path.join(unlimited_dir, "out.bin")

                t0 = time.monotonic()
                unlimited_outcome = unlimited.download(
                    self.src.file_url(size, seed="e04"), out_unlimited, task_id="e04-u-" + label)
                t_unlimited = time.monotonic() - t0
                self.assertTrue(unlimited_outcome.ok, unlimited_outcome.described())

                t0 = time.monotonic()
                limited_outcome = limited.download(
                    self.src.file_url(size, seed="e04"), out_limited, task_id="e04-l-" + label)
                t_limited = time.monotonic() - t0
                self.assertTrue(limited_outcome.ok, limited_outcome.described())

                self.assertEqual(self.file_bytes(out_limited), data)
                self.assertEqual(self.file_bytes(out_unlimited), data)
                self.assertEqual(self.dir_listing(limited_dir), ["out.bin"])
                # 512 KiB at 256 KiB/s minus the ~64 KiB burst => ~1.75s; keep a
                # conservative lower bound so slow CI machines cannot flake.
                self.assertGreaterEqual(t_limited, 0.8,
                                        "rate-limited download finished in %.2fs, expected throttling" % t_limited)
                self.assertGreater(t_limited, t_unlimited * 2,
                                   "rate-limited (%.2fs) must be clearly slower than unlimited (%.2fs)"
                                   % (t_limited, t_unlimited))

    def test_E05_existing_file_is_not_replaced_or_mixed_before_atomic_publish(self):
        old_bytes = payload(50000, "e05-old")
        size = 1024 * 1024
        new_bytes = payload(size, "e05-new")
        for label, target in self.targets():
            with self.subTest(target=label):
                case_dir = self.path("e05", label)
                os.makedirs(case_dir, exist_ok=True)
                out = os.path.join(case_dir, "out.bin")
                with open(out, "wb") as f:
                    f.write(old_bytes)

                observations = []
                done = threading.Event()
                outcome_holder = {}

                def run(target=target, out=out, label=label,
                        outcome_holder=outcome_holder, done=done):
                    try:
                        outcome_holder["outcome"] = target.download(
                            self.src.file_url(size, seed="e05-new", chunks=4, delay=0.15),
                            out, task_id="e05-" + label)
                    finally:
                        done.set()

                worker = threading.Thread(target=run, daemon=True)
                worker.start()
                while not done.is_set():
                    if os.path.exists(out):
                        with open(out, "rb") as f:
                            observations.append(f.read())
                    time.sleep(0.01)
                worker.join(timeout=10)
                self.assertFalse(worker.is_alive(), "download thread hung")

                outcome = outcome_holder["outcome"]
                self.assertTrue(outcome.ok, outcome.described())
                self.assertEqual(self.file_bytes(out), new_bytes)
                self.assertEqual(self.dir_listing(case_dir), ["out.bin"])
                self.assertTrue(observations, "no mid-download observations captured")
                for seen in observations:
                    self.assertIn(seen, (old_bytes, new_bytes),
                                  "final path exposed partial/mixed content during download "
                                  "(%d bytes)" % len(seen))
                self.assertIn(old_bytes, observations,
                              "old file disappeared before the new body was fully downloaded")

    def test_E06_failed_attempt_keeps_existing_good_file(self):
        old_bytes = payload(40000, "e06-good")
        for label, target in self.targets():
            with self.subTest(target=label):
                case_dir = self.path("e06", label)
                os.makedirs(case_dir, exist_ok=True)
                out = os.path.join(case_dir, "out.bin")
                with open(out, "wb") as f:
                    f.write(old_bytes)

                outcome = target.download(self.src.status_url(404), out, task_id="e06-" + label)

                self.assertFalse(outcome.ok, outcome.described())
                self.assertEqual(self.file_bytes(out), old_bytes,
                                 "failed attempt must keep the existing good file untouched")
                self.assertEqual(self.dir_listing(case_dir), ["out.bin"],
                                 "failed attempt left temp artifacts: %r" % self.dir_listing(case_dir))

    def test_E07_no_control_or_temp_file_leaks_after_success(self):
        size = 200000
        for label, target in self.targets():
            with self.subTest(target=label):
                case_dir = self.path("e07", label)
                # Fixture setup (same reason as E04): the engine process is
                # started with cwd=<output parent>, which must already exist;
                # E07 asserts exact bytes and no leftover artifacts, not dir
                # auto-creation.
                os.makedirs(case_dir, exist_ok=True)
                out = os.path.join(case_dir, "out.bin")
                outcome = target.download(self.src.file_url(size, seed="e07"), out, task_id="e07-" + label)
                self.assertTrue(outcome.ok, outcome.described())
                self.assertEqual(self.file_bytes(out), payload(size, "e07"))
                self.assertEqual(self.leftovers(case_dir), [],
                                 "unexpected artifacts after success: %r" % self.dir_listing(case_dir))


class MockSourceContractTests(DownloadParityBase):
    """The loopback source itself must honor the RFC 7233 surface it advertises."""

    def _raw_get(self, url, headers=None):
        parsed = urllib.parse.urlparse(url)
        conn = http.client.HTTPConnection(parsed.hostname or "127.0.0.1", parsed.port, timeout=10)
        conn.request("GET", parsed.path + ("?" + parsed.query if parsed.query else ""), headers=headers or {})
        resp = conn.getresponse()
        body = resp.read()
        status = resp.status
        hdrs = {k.lower(): v for k, v in resp.getheaders()}
        conn.close()
        return status, hdrs, body

    def test_E08_range_206_content_range_and_416_semantics(self):
        size = 10000
        data = payload(size, "e08")
        status, hdrs, body = self._raw_get(self.src.range_url(size, seed="e08"), {"Range": "bytes=4000-"})
        self.assertEqual(status, 206)
        self.assertEqual(hdrs.get("content-range"), "bytes 4000-9999/10000")
        self.assertEqual(hdrs.get("content-length"), str(size - 4000))
        self.assertEqual(hdrs.get("accept-ranges"), "bytes")
        self.assertEqual(body, data[4000:])

        status, hdrs, body = self._raw_get(self.src.range_url(size, seed="e08"), {"Range": "bytes=20000-"})
        self.assertEqual(status, 416)
        self.assertEqual(hdrs.get("content-range"), "bytes */10000")

        status, hdrs, body = self._raw_get(
            self.src.range_url(size, seed="e08"), {"Range": "bytes=4000-", "If-Range": '"stale-etag"'})
        self.assertEqual(status, 200)
        self.assertEqual(body, data)

    def test_E09_ignore_range_and_range_trunc_routes(self):
        size = 8192
        data = payload(size, "e09")
        status, hdrs, body = self._raw_get(
            self.src.ignore_range_url(size, seed="e09"), {"Range": "bytes=4096-"})
        self.assertEqual(status, 200)
        self.assertEqual(len(body), size)
        self.assertEqual(body, data)

        url = self.src.range_trunc_url(size, cut=1000, seed="e09")
        parsed = urllib.parse.urlparse(url)
        conn = http.client.HTTPConnection(parsed.hostname or "127.0.0.1", parsed.port, timeout=10)
        conn.request("GET", parsed.path + "?" + parsed.query, headers={"Range": "bytes=4096-"})
        resp = conn.getresponse()
        self.assertEqual(resp.status, 206)
        self.assertEqual(resp.getheader("Content-Range"), "bytes 4096-8191/8192")
        self.assertEqual(resp.getheader("Content-Length"), str(size - 4096))
        read_ok = False
        try:
            body = resp.read()
            read_ok = len(body) == 1000
        except http.client.IncompleteRead as exc:
            read_ok = len(exc.partial) == 1000
        finally:
            conn.close()
        self.assertTrue(read_ok, "range-trunc must deliver exactly `cut` bytes then break the body")


if __name__ == "__main__":
    unittest.main()
