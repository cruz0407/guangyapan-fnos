"""B7 Rust-target hash contract audit (library-agnostic, hard assertions).

Runs against the configured target command (``HASH_PARITY_TARGET_CMD``); the
same fixed vectors and independent expectations as the legacy test group.
Not named ``test_*.py`` so the default discover run stays focused on the legacy
baseline; run explicitly after wiring a target:

    HASH_PARITY_TARGET_CMD="<exe> {op} {path}" \\
        PYTHONDONTWRITEBYTECODE=1 python -m unittest tests.hash_parity.audit_hash_target_contract -v

Without ``HASH_PARITY_TARGET_CMD`` every test reports UNVERIFIED (skip), never
a pass.  Optional capabilities (progress callback, cancellation) run only when
the target declares them in ``HASH_PARITY_TARGET_CAPS`` (e.g. "progress,cancel");
otherwise they are reported as UNVERIFIED with the reason.
"""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, S324, UP031

import os
import shutil
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from harness import (  # noqa: E402
    CommandHashTarget,
    build_file,
    cleanup_dir,
    target_caps,
    target_command,
    temp_dir,
)
from reference import reference_hashes, reference_hashes_declared  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
VECTORS_PATH = os.path.join(HERE, "vectors.json")
HEX_LOWER = set("0123456789abcdef")
HEX_UPPER = set("0123456789ABCDEF")


class TargetContractAudit(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        import json

        with open(VECTORS_PATH, encoding="utf-8") as f:
            doc = json.load(f)
        cls.vectors = {v["id"]: v for v in doc["vectors"]}
        cls.rule_version = doc["ruleVersion"]

    def setUp(self):
        if not target_command():
            self.skipTest("UNVERIFIED: 未配置 HASH_PARITY_TARGET_CMD，Rust/引擎哈希目标未接入")
        self.tmp = temp_dir("hp_audit_")
        self.addCleanup(cleanup_dir, self.tmp)
        self.target = CommandHashTarget()
        self.caps = target_caps()

    def make(self, vector_id):
        spec = self.vectors[vector_id]
        path = os.path.join(self.tmp, vector_id + ".bin")
        build_file(path, spec["size"], spec["kind"], spec.get("seed", vector_id))
        return spec, path

    def check_all(self, vector_id):
        spec, path = self.make(vector_id)
        outcome = self.target.all(path)
        self.assertTrue(outcome.ok, "%s: target all() failed: %s" % (vector_id, outcome.described()))
        result = outcome.result
        self.assertEqual(set(result.keys()), {"md5", "gcid", "cid", "fileSize"},
                         "%s: result keys mismatch: %r" % (vector_id, result))
        self.assertEqual(result["fileSize"], spec["size"], "%s: fileSize mismatch" % vector_id)
        self.assertEqual(len(result["md5"]), 32, "%s: md5 length" % vector_id)
        self.assertTrue(set(result["md5"]) <= HEX_LOWER, "%s: md5 must be lowercase hex" % vector_id)
        for field in ("gcid", "cid"):
            self.assertEqual(len(result[field]), 40, "%s: %s length" % (vector_id, field))
            self.assertTrue(set(result[field]) <= HEX_UPPER,
                            "%s: %s must be uppercase hex" % (vector_id, field))
        self.assertEqual(result["md5"], spec["md5"], "%s: md5 mismatch" % vector_id)
        self.assertEqual(result["gcid"], spec["gcid"], "%s: gcid mismatch" % vector_id)
        self.assertEqual(result["cid"], spec["cid"], "%s: cid mismatch" % vector_id)
        os.remove(path)
        return spec, outcome

    def test_AB7_01_empty_small_and_segment_vectors(self):
        for vector_id in ("V01", "V02", "V03", "V04", "V05", "V06", "V07", "V08", "V09", "V13", "V16", "V17"):
            with self.subTest(vector=vector_id):
                self.check_all(vector_id)

    def test_AB7_02_gcid_block_boundary_vectors(self):
        for vector_id in ("V10", "V11", "V12", "V14", "V15", "V18", "V19"):
            with self.subTest(vector=vector_id):
                self.check_all(vector_id)

    def test_AB7_03_streaming_vectors_and_missing_file(self):
        with self.subTest(vector="V20"):
            self.check_all("V20")
        with self.subTest(case="missing-file"):
            missing = os.path.join(self.tmp, "does-not-exist.bin")
            outcome = self.target.all(missing)
            self.assertFalse(outcome.ok, "missing file must fail, got %s" % outcome.described())
            self.assertIsNotNone(outcome.raised, "missing file must surface an error")

    def test_AB7_04_helpers_consistency_and_repeated_runs(self):
        for vector_id in ("V01", "V07", "V09", "V17"):
            spec, path = self.make(vector_id)
            with self.subTest(vector=vector_id):
                first = self.target.all(path)
                second = self.target.all(path)
                gc = self.target.gcid_cid(path)
                md5 = self.target.md5(path)
                self.assertTrue(first.ok and second.ok and gc.ok and md5.ok,
                                "%s: helper failure: %s | %s | %s | %s"
                                % (vector_id, first.described(), second.described(), gc.described(), md5.described()))
                self.assertEqual(first.result, second.result, "%s: repeated run differs" % vector_id)
                self.assertEqual(first.result["md5"], spec["md5"], "%s: md5 mismatch" % vector_id)
                self.assertEqual(first.result["gcid"], spec["gcid"], "%s: gcid mismatch" % vector_id)
                self.assertEqual(first.result["cid"], spec["cid"], "%s: cid mismatch" % vector_id)
                self.assertEqual(set(gc.result.keys()), {"gcid", "cid", "fileSize"},
                                 "%s: gcid_cid keys mismatch" % vector_id)
                self.assertEqual(gc.result, {k: first.result[k] for k in ("gcid", "cid", "fileSize")},
                                 "%s: gcid_cid mismatch" % vector_id)
                self.assertEqual(md5.result, first.result["md5"], "%s: md5 helper mismatch" % vector_id)
            os.remove(path)

    def test_AB7_05_gcid_tier_boundary_vectors_zeros(self):
        if os.environ.get("HASH_PARITY_SKIP_LARGE") == "1":
            self.skipTest("UNVERIFIED: HASH_PARITY_SKIP_LARGE=1 跳过 128/256/512MiB 层级边界向量")
        for vector_id in ("Z01", "Z02", "Z03", "Z04", "Z05", "Z06"):
            spec = self.vectors[vector_id]
            free = shutil.disk_usage(self.tmp).free
            if free < spec["size"] + 256 * 1024 * 1024:
                self.skipTest("UNVERIFIED: 磁盘剩余 %d 字节不足以创建 %s" % (free, vector_id))
            with self.subTest(vector=vector_id):
                self.check_all(vector_id)

    def test_AB7_06_progress_capability(self):
        if "progress" not in self.caps:
            self.skipTest(
                "UNVERIFIED: 目标未声明 progress 能力（HASH_PARITY_TARGET_CAPS 未含 progress）；"
                "旧版进度节奏见 test_B7_04/B7_08")
        spec, path = self.make("V20")
        outcome = self.target.all(path, record_progress=True)
        self.assertTrue(outcome.ok, outcome.described())
        self.assertEqual(outcome.result, {k: spec[k] for k in ("md5", "gcid", "cid", "fileSize")},
                         "V20 streaming vector mismatch with progress enabled")
        expected_progress = [(16 * 1024 * 1024, spec["size"]), (spec["size"], spec["size"])]
        self.assertEqual(outcome.progress, expected_progress,
                         "progress events must match legacy 16 MiB/EOF cadence for V20: got %r"
                         % (outcome.progress,))
        os.remove(path)

        # Exact 16 MiB boundary: single EOF progress event at (size, size).
        p16 = os.path.join(self.tmp, "m16.bin")
        build_file(p16, 16 * 1024 * 1024, "zeros")
        expected16 = reference_hashes(p16)
        out16 = self.target.all(p16, record_progress=True)
        self.assertTrue(out16.ok, out16.described())
        self.assertEqual(out16.result, expected16, "16 MiB exact boundary hashes mismatch")
        self.assertEqual(out16.progress, [(16 * 1024 * 1024, 16 * 1024 * 1024)],
                         "16 MiB exact file must emit exactly one EOF progress event: %r" % (out16.progress,))
        os.remove(p16)

    def test_AB7_07_cancel_capability(self):
        if "cancel" not in self.caps:
            self.skipTest(
                "UNVERIFIED: 目标未声明 cancel 能力（HASH_PARITY_TARGET_CAPS 未含 cancel）；"
                "旧版取消语义（InterruptedError）见 test_B7_08")
        spec, path = self.make("V09")
        outcome = self.target.all(path, cancel_when="before", record_progress=True)
        self.assertFalse(outcome.ok, "cancel_before must fail, got %s" % outcome.described())
        self.assertIsNotNone(outcome.raised, "cancel_before must surface an error")
        self.assertIn("上传任务已取消", str(outcome.raised),
                      "cancel error message must carry legacy text: %r" % (outcome.raised,))
        self.assertEqual(outcome.progress, [],
                         "cancel_before must not emit any progress event: %r" % (outcome.progress,))
        os.remove(path)

        # Legacy quirk: a pre-cancelled EMPTY file never enters the loop -> completes.
        empty_spec, empty_path = self.make("V01")
        empty = self.target.all(empty_path, cancel_when="before", record_progress=True)
        self.assertTrue(empty.ok, "pre-cancelled empty file must complete like legacy: %s" % empty.described())
        self.assertEqual(empty.result, {k: empty_spec[k] for k in ("md5", "gcid", "cid", "fileSize")},
                         "pre-cancelled empty file result mismatch")
        self.assertEqual(empty.progress, [])
        os.remove(empty_path)

    def test_AB7_08_cancel_timing(self):
        if "timing" not in self.caps:
            self.skipTest(
                "UNVERIFIED: 目标未声明 timing 能力（HASH_PARITY_TARGET_CAPS 未含 timing）；"
                "旧版取消时点见 test_B7_09")
        # Cancel inside the first 16 MiB progress callback of a 16 MiB+1 file:
        # exactly one progress event, then Interrupted("上传任务已取消").
        spec, path = self.make("V20")
        outcome = self.target.all(path, cancel_when="first_progress", record_progress=True)
        self.assertFalse(outcome.ok, "first_progress cancel must fail, got %s" % outcome.described())
        self.assertIsNotNone(outcome.raised, "first_progress cancel must surface an error")
        self.assertIn("上传任务已取消", str(outcome.raised),
                      "first_progress cancel message mismatch: %r" % (outcome.raised,))
        self.assertEqual(outcome.progress, [(16 * 1024 * 1024, spec["size"])],
                         "first_progress cancel must stop after exactly the 16 MiB progress event: %r"
                         % (outcome.progress,))
        os.remove(path)

        # Cancel inside the final EOF callback must NOT discard the result (legacy behavior).
        spec09, path09 = self.make("V09")
        final = self.target.all(path09, cancel_when="final_progress", record_progress=True)
        self.assertTrue(final.ok, "final EOF cancel must still return hashes: %s" % final.described())
        self.assertEqual(final.result, {k: spec09[k] for k in ("md5", "gcid", "cid", "fileSize")},
                         "final EOF cancel result mismatch")
        self.assertEqual(final.progress, [(spec09["size"], spec09["size"])],
                         "V09 final EOF progress event mismatch: %r" % (final.progress,))
        os.remove(path09)

        # Same final-callback rule at the exact 16 MiB boundary.
        p16 = os.path.join(self.tmp, "m16c.bin")
        build_file(p16, 16 * 1024 * 1024, "zeros")
        expected16 = reference_hashes(p16)
        out16 = self.target.all(p16, cancel_when="final_progress", record_progress=True)
        self.assertTrue(out16.ok, "16 MiB final EOF cancel must still return hashes: %s" % out16.described())
        self.assertEqual(out16.result, expected16, "16 MiB final EOF cancel hashes mismatch")
        self.assertEqual(out16.progress, [(16 * 1024 * 1024, 16 * 1024 * 1024)])
        os.remove(p16)

    def test_AB7_09_reader_short_reads(self):
        if "reader" not in self.caps:
            self.skipTest("UNVERIFIED: 目标未声明 reader 能力（HASH_PARITY_TARGET_CAPS 未含 reader）")
        for vector_id in ("V09", "V11"):
            spec, path = self.make(vector_id)
            with self.subTest(vector=vector_id):
                outcome = self.target.reader(
                    "reader-short", path, declared_size=spec["size"],
                    available_bytes=spec["size"], short_read=7)
                self.assertTrue(outcome.ok, "%s reader-short(7) failed: %s" % (vector_id, outcome.described()))
                self.assertEqual(outcome.result, {k: spec[k] for k in ("md5", "gcid", "cid", "fileSize")},
                                 "%s: 7-byte short reads must hash identically to normal reads" % vector_id)
            os.remove(path)

    def test_AB7_10_reader_shrink_and_grow(self):
        if "reader" not in self.caps:
            self.skipTest("UNVERIFIED: 目标未声明 reader 能力（HASH_PARITY_TARGET_CAPS 未含 reader）")
        # Shrink: declared 1,000,000, stream provides only 750,000 bytes.
        shrink_path = os.path.join(self.tmp, "shrink.bin")
        build_file(shrink_path, 750000, "pattern", "b7-shrink")
        expected_shrink = reference_hashes_declared(shrink_path, 1000000)
        shrink = self.target.reader(
            "reader-shrink", shrink_path, declared_size=1000000, available_bytes=750000)
        self.assertTrue(shrink.ok, "reader-shrink failed: %s" % shrink.described())
        self.assertEqual(shrink.result, expected_shrink,
                         "shortened stream must hash only bytes read under declared size/range rules")
        self.assertEqual(shrink.result.get("fileSize"), 1000000,
                         "declared fileSize must be reported even when the stream ends early")
        os.remove(shrink_path)

        # Grow: declared 1,000,000, stream holds 1,200,000 bytes; extra bytes ignored.
        grow_path = os.path.join(self.tmp, "grow.bin")
        build_file(grow_path, 1200000, "pattern", "b7-grow")
        expected_grow = reference_hashes_declared(grow_path, 1000000)
        grow = self.target.reader(
            "reader-grow", grow_path, declared_size=1000000, available_bytes=1200000)
        self.assertTrue(grow.ok, "reader-grow failed: %s" % grow.described())
        self.assertEqual(grow.result, expected_grow,
                         "grown stream must ignore bytes beyond the declared size")
        self.assertEqual(grow.result.get("fileSize"), 1000000)
        os.remove(grow_path)


if __name__ == "__main__":
    unittest.main()
