"""Engine HTTP contract audit (library-agnostic, hard assertions).

Targets the embedded download engine (``DOWNLOAD_PARITY_ENGINE_CMD``) or the
legacy entry acting as reference.  Not named ``test_*.py`` so the default
unittest discover run stays the legacy-parity group (green on sealed legacy);
run this module explicitly:

    python -m unittest tests.download_parity.audit_engine_http_contract -v

E-R1 requires a configured engine adapter; without one it is reported as
UNVERIFIED (skip), never as a pass.  E-R2 is a hard safety assertion: on the
sealed legacy build it fails (same defect family as LEGACY-DEFECT-01).
"""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, UP031

import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from adapters import EngineCommandTarget, LegacyFileDownloaderTarget, engine_command  # noqa: E402
from base import DownloadParityBase  # noqa: E402
from harness import payload  # noqa: E402


class EngineHttpContractAudit(DownloadParityBase):
    def _targets(self):
        if engine_command():
            yield "engine-command", EngineCommandTarget()
        yield "legacy-builtin", LegacyFileDownloaderTarget(use_aria2=False)

    def test_ER1_engine_resumes_with_range_from_existing_partial(self):
        if not engine_command():
            self.skipTest(
                "UNVERIFIED: 未配置 DOWNLOAD_PARITY_ENGINE_CMD；Range 续传契约需在嵌入引擎接入后运行")
        size = 512 * 1024
        data = payload(size, "er1")
        half = size // 2
        case_dir = self.path("er1", "engine")
        os.makedirs(case_dir, exist_ok=True)
        out = os.path.join(case_dir, "out.bin")
        with open(out, "wb") as f:
            f.write(data[:half])

        target = EngineCommandTarget()
        outcome = target.download(self.src.range_url(size, seed="er1"), out, task_id="er1")
        self.assertTrue(outcome.ok, outcome.described())
        self.assertEqual(self.file_bytes(out), data)
        self.assertEqual(self.dir_listing(case_dir), ["out.bin"])

        reqs = self.src.requests_for("/range")
        range_headers = [r["headers"].get("range") for r in reqs if r["headers"].get("range")]
        self.assertTrue(range_headers, "embedded engine must resume with a Range request, none observed")
        self.assertTrue(any(h.startswith("bytes=%d-" % half) for h in range_headers),
                        "Range must start at existing partial size %d: %r" % (half, range_headers))
        self.assertEqual(self.src.bytes_served.get("/range"), size - half,
                         "resumed download must only fetch the remaining bytes (206), not the full body")

    def test_ER2_short_206_must_fail_and_never_publish_corrupt_completion(self):
        size = 200000
        data = payload(size, "er2")
        half = size // 2
        for label, target in self._targets():
            with self.subTest(target=label):
                case_dir = self.path("er2", label)
                os.makedirs(case_dir, exist_ok=True)
                out = os.path.join(case_dir, "out.bin")
                with open(out, "wb") as f:
                    f.write(data[:half])

                outcome = target.download(
                    self.src.range_trunc_url(size, cut=1000, seed="er2"), out, task_id="er2-" + label)

                self.assertFalse(
                    outcome.ok,
                    "206 with a full Content-Range but a short body (known length %d) must not be reported "
                    "as success" % size)
                if os.path.exists(out):
                    current = self.file_bytes(out)
                    self.assertTrue(data.startswith(current),
                                    "after a failed short-206 attempt the on-disk file must be either the "
                                    "untouched consistent partial or absent, got %d bytes" % len(current))
                premature = [e for e in outcome.events if isinstance(e, dict) and e.get("percent", 0) >= 100]
                self.assertEqual(premature, [], "no 100%% progress claim for a short 206 body")
                self.assertEqual(self.dir_listing(case_dir), ["out.bin"],
                                 "no temp/control leftovers after short-206 failure")


if __name__ == "__main__":
    unittest.main()
