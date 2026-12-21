"""B7 progress/cancel timing and stream-size edge cases.

Covers the 16 MiB progress boundary, cancellation points (pre-cancel, cancel at
the first 16 MiB window, cancel in the final EOF callback, pre-cancelled empty
file) and — when the target declares ``reader`` capability — 7-byte short
reads plus stream shrink/grow after the declared size is fixed.

Legacy has no reader-level public API, so short-read/shrink/grow cannot be
reproduced deterministically through the legacy file entry; those cases are
reported as UNVERIFIED there instead of being faked, and are verified through
the target adapter's public reader API (see audit_hash_target_contract.py).
"""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, S324, UP031

import json
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from harness import (  # noqa: E402
    all_targets,
    build_file,
    cleanup_dir,
    target_caps,
    temp_dir,
)
from reference import reference_hashes, reference_hashes_declared  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
VECTORS_PATH = os.path.join(HERE, "vectors.json")
M16 = 16 * 1024 * 1024
CANCEL_TEXT = "上传任务已取消"


class HashProgressCancelTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        with open(VECTORS_PATH, encoding="utf-8") as f:
            doc = json.load(f)
        cls.vectors = {v["id"]: v for v in doc["vectors"]}

    def setUp(self):
        self.tmp = temp_dir("hp_edge_")
        self.addCleanup(cleanup_dir, self.tmp)

    def make(self, vector_id):
        spec = self.vectors[vector_id]
        path = os.path.join(self.tmp, vector_id + ".bin")
        build_file(path, spec["size"], spec["kind"], spec.get("seed", vector_id))
        return spec, path

    def targets(self):
        return all_targets(include_command=True)

    def _assert_cancel_error(self, label, outcome):
        self.assertFalse(outcome.ok, "%s: cancel must fail: %s" % (label, outcome.described()))
        self.assertIsNotNone(outcome.raised, "%s: cancel must surface an error" % label)
        if label == "legacy":
            self.assertIsInstance(outcome.raised, InterruptedError,
                                  "%s: cancel must raise InterruptedError, got %r" % (label, outcome.raised))
        self.assertIn(CANCEL_TEXT, str(outcome.raised),
                      "%s: cancel message must match legacy text: %r" % (label, outcome.raised))

    def test_B7_09_cancel_points(self):
        v09_spec, v09_path = self.make("V09")
        v20_spec, v20_path = self.make("V20")
        v01_spec, v01_path = self.make("V01")
        p16 = os.path.join(self.tmp, "m16.bin")
        build_file(p16, M16, "zeros")
        expected16 = reference_hashes(p16)

        for label, target in self.targets():
            if label != "legacy":
                needed = {"cancel", "progress", "timing"}
                if not needed <= target_caps():
                    with self.subTest(target=label, stage="all"):
                        self.skipTest("UNVERIFIED: 目标未声明 %s 能力（HASH_PARITY_TARGET_CAPS=%r）"
                                      % (sorted(needed), sorted(target_caps())))
            # 1) pre-cancelled non-empty file -> error before any read/progress
            with self.subTest(target=label, stage="pre_cancel_nonempty"):
                outcome = target.all(v09_path, cancel_when="before", record_progress=True)
                self._assert_cancel_error(label, outcome)
                self.assertEqual(outcome.progress, [],
                                 "%s: pre-cancel must not emit progress: %r" % (label, outcome.progress))
            # 2) legacy quirk: pre-cancelled empty file completes (loop never runs)
            with self.subTest(target=label, stage="pre_cancel_empty"):
                empty = target.all(v01_path, cancel_when="before", record_progress=True)
                self.assertTrue(empty.ok, "%s: pre-cancelled empty file must complete: %s"
                                % (label, empty.described()))
                self.assertEqual(empty.result, {k: v01_spec[k] for k in ("md5", "gcid", "cid", "fileSize")},
                                 "%s: pre-cancelled empty file hashes mismatch" % label)
                self.assertEqual(empty.progress, [])
            # 3) cancel inside the first 16 MiB window of a 16 MiB+1 stream
            with self.subTest(target=label, stage="first_progress_cancel"):
                earliest = target.all(v20_path, cancel_when="first_progress", record_progress=True)
                self._assert_cancel_error(label, earliest)
                self.assertEqual(earliest.progress, [(M16, v20_spec["size"])],
                                 "%s: first_progress cancel must stop after exactly one event: %r"
                                 % (label, earliest.progress))
            # 4) cancel in the final EOF callback of V09 -> result still returned
            with self.subTest(target=label, stage="final_progress_v09"):
                final = target.all(v09_path, cancel_when="final_progress", record_progress=True)
                self.assertTrue(final.ok, "%s: final EOF cancel must still return hashes: %s"
                                % (label, final.described()))
                self.assertEqual(final.result, {k: v09_spec[k] for k in ("md5", "gcid", "cid", "fileSize")})
                self.assertEqual(final.progress, [(v09_spec["size"], v09_spec["size"])])
            # 5) same final-callback rule at the exact 16 MiB boundary
            with self.subTest(target=label, stage="final_progress_16mib"):
                out16 = target.all(p16, cancel_when="final_progress", record_progress=True)
                self.assertTrue(out16.ok, "%s: 16 MiB final EOF cancel must still return hashes: %s"
                                % (label, out16.described()))
                self.assertEqual(out16.result, expected16, "%s: 16 MiB final cancel hashes mismatch" % label)
                self.assertEqual(out16.progress, [(M16, M16)],
                                 "%s: 16 MiB final EOF event mismatch: %r" % (label, out16.progress))

    def test_B7_10_progress_cadence_at_16mib_boundary(self):
        p16 = os.path.join(self.tmp, "p16.bin")
        build_file(p16, M16, "zeros")
        expected16 = reference_hashes(p16)
        p16p1 = os.path.join(self.tmp, "p16p1.bin")
        build_file(p16p1, M16 + 1, "zeros")
        expected16p1 = reference_hashes(p16p1)

        for label, target in self.targets():
            if label != "legacy" and "progress" not in target_caps():
                with self.subTest(target=label):
                    self.skipTest("UNVERIFIED: 目标未声明 progress 能力（HASH_PARITY_TARGET_CAPS=%r）"
                                  % sorted(target_caps()))
            with self.subTest(target=label, file="16MiB"):
                out = target.all(p16, record_progress=True)
                self.assertTrue(out.ok, out.described())
                self.assertEqual(out.result, expected16)
                self.assertEqual(out.progress, [(M16, M16)],
                                 "%s: 16 MiB exact event mismatch: %r" % (label, out.progress))
            with self.subTest(target=label, file="16MiB+1"):
                out = target.all(p16p1, record_progress=True)
                self.assertTrue(out.ok, out.described())
                self.assertEqual(out.result, expected16p1)
                self.assertEqual(out.progress, [(M16, M16 + 1), (M16 + 1, M16 + 1)],
                                 "%s: 16 MiB+1 events mismatch: %r" % (label, out.progress))

    def test_B7_11_short_reads_and_size_change_after_declared(self):
        """Reader-level cases (7-byte short reads, shrink, grow).

        Legacy a422a06 only exposes file-level functions that `stat` the file
        and read it directly, so a 7-byte short-read stream or a file that
        shrinks/grows between stat and read cannot be produced deterministically
        through the legacy public entry; that is reported as UNVERIFIED rather
        than faked.  The target adapter's public reader op verifies the rules.
        """
        command_targets = [(label, t) for label, t in self.targets() if label != "legacy"]
        if not command_targets:
            self.skipTest(
                "UNVERIFIED: 未配置 HASH_PARITY_TARGET_CMD；旧版无 reader 级公开 API，"
                "7 字节短读与 stat 后文件缩短/增长无法在旧版文件入口确定性黑盒复现")
        for label, target in command_targets:
            if "reader" not in target_caps():
                with self.subTest(target=label):
                    self.skipTest("UNVERIFIED: 目标未声明 reader 能力（HASH_PARITY_TARGET_CAPS=%r）"
                                  % sorted(target_caps()))
            for vector_id in ("V09", "V11"):
                spec, path = self.make(vector_id)
                with self.subTest(target=label, case="short-read-7", vector=vector_id):
                    out = target.reader("reader-short", path, spec["size"], spec["size"], short_read=7)
                    self.assertTrue(out.ok, out.described())
                    self.assertEqual(out.result, {k: spec[k] for k in ("md5", "gcid", "cid", "fileSize")},
                                     "%s/%s: 7-byte short reads mismatch" % (label, vector_id))
                os.remove(path)

            shrink_path = os.path.join(self.tmp, "shrink.bin")
            build_file(shrink_path, 750000, "pattern", "b7-shrink")
            with self.subTest(target=label, case="shrink"):
                out = target.reader("reader-shrink", shrink_path, 1000000, 750000)
                self.assertTrue(out.ok, out.described())
                self.assertEqual(out.result, reference_hashes_declared(shrink_path, 1000000))
                self.assertEqual(out.result.get("fileSize"), 1000000)
            os.remove(shrink_path)

            grow_path = os.path.join(self.tmp, "grow.bin")
            build_file(grow_path, 1200000, "pattern", "b7-grow")
            with self.subTest(target=label, case="grow"):
                out = target.reader("reader-grow", grow_path, 1000000, 1200000)
                self.assertTrue(out.ok, out.described())
                self.assertEqual(out.result, reference_hashes_declared(grow_path, 1000000))
                self.assertEqual(out.result.get("fileSize"), 1000000)
            os.remove(grow_path)


if __name__ == "__main__":
    unittest.main()
