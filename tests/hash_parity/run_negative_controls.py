"""Negative-control runner for the B7 hash-kernel parity judge.

Each control runs three steps on disposable copies of ``guangyapan/`` under the
system temp directory (repository, tests, vectors and expectations are never
modified):

  1. clean copy            -> the assertion passes;
  2. copy + injected error -> the matching assertion fails (real behavior
                              error, never a precondition/import failure);
  3. restored clean copy   -> the assertion passes again.

Run from the repository root:

    PYTHONDONTWRITEBYTECODE=1 PYTHONIOENCODING=utf-8 \\
        python tests/hash_parity/run_negative_controls.py \\
        --json-out tests/hash_parity/evidence/negative_control_results.json
"""

# ruff: noqa: S104, S108, S110, SIM105, SIM117, BLE001, S603, S324, UP031

import argparse
import datetime as dt
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parents[2]
PY = sys.executable

CASES = [
    {
        "id": "NC-B7-01",
        "category": "MD5 大小写/格式",
        "mutation": "md5 输出改为大写 hex",
        "old": '        "md5": md5_hasher.hexdigest(),',
        "new": '        "md5": md5_hasher.hexdigest().upper(),',
        "test": "tests.hash_parity.test_hash_vectors.HashVectorTests.test_B7_01_empty_file_fixed_vector",
        "expect": "md5 must be lowercase hex",
    },
    {
        "id": "NC-B7-02",
        "category": "GCID 大小写/格式",
        "mutation": "gcid 输出去掉 .upper()",
        "old": '        "gcid": gcid_hasher.hexdigest().upper(),',
        "new": '        "gcid": gcid_hasher.hexdigest(),',
        "test": "tests.hash_parity.test_hash_vectors.HashVectorTests.test_B7_01_empty_file_fixed_vector",
        "expect": "gcid must be uppercase hex",
    },
    {
        "id": "NC-B7-03",
        "category": "CID 大小写/格式",
        "mutation": "cid 输出去掉 .upper()",
        "old": '        "cid": cid_hasher.hexdigest().upper(),',
        "new": '        "cid": cid_hasher.hexdigest(),',
        "test": "tests.hash_parity.test_hash_vectors.HashVectorTests.test_B7_01_empty_file_fixed_vector",
        "expect": "cid must be uppercase hex",
    },
    {
        "id": "NC-B7-04",
        "category": "GCID 分块大小",
        "mutation": "<=128MiB 分块由 262144 改为 131072",
        "old": "        return 262144                # 256KB",
        "new": "        return 131072                # 256KB",
        "test": "tests.hash_parity.test_hash_vectors.HashVectorTests.test_B7_03_gcid_block_boundary_vectors",
        "expect": "gcid mismatch",
    },
    {
        "id": "NC-B7-05",
        "category": "GCID 内层摘要原料",
        "mutation": "内层 SHA1 喂 hexdigest 字符串而不是原始 20 字节摘要",
        "old": "            gcid_hasher.update(hashlib.sha1(chunk).digest())",
        "new": "            gcid_hasher.update(hashlib.sha1(chunk).hexdigest().encode())",
        "test": "tests.hash_parity.test_hash_vectors.HashVectorTests.test_B7_03_gcid_block_boundary_vectors",
        "expect": "gcid mismatch",
    },
    {
        "id": "NC-B7-06",
        "category": "CID 中段偏移",
        "mutation": "mid 由 file_size // 3 改为 file_size // 4",
        "old": "    mid = file_size // 3",
        "new": "    mid = file_size // 4",
        "test": "tests.hash_parity.test_hash_vectors.HashVectorTests.test_B7_02_small_and_segment_vectors",
        "expect": "cid mismatch",
    },
    {
        "id": "NC-B7-07",
        "category": "CID 阈值边界",
        "mutation": "单段阈值由 <61440 改为 <61439（61439 走三段）",
        "old": "    if file_size < 61440:",
        "new": "    if file_size < 61439:",
        "test": "tests.hash_parity.test_hash_vectors.HashVectorTests.test_B7_02_small_and_segment_vectors",
        "expect": "cid mismatch",
    },
    {
        "id": "NC-B7-08",
        "category": "CID 分段长度",
        "mutation": "头段长度由 20480 改为 20481",
        "old": "        (0, 20480),",
        "new": "        (0, 20481),",
        "test": "tests.hash_parity.test_hash_vectors.HashVectorTests.test_B7_02_small_and_segment_vectors",
        "expect": "cid mismatch",
    },
    {
        "id": "NC-B7-09",
        "category": "进度回调节奏",
        "mutation": "进度回调窗口由 16MiB 改为 8MiB",
        "old": "            if progress_callback and (offset - last_cb_offset >= 16 * 1024 * 1024 or offset == file_size):",
        "new": "            if progress_callback and (offset - last_cb_offset >= 8 * 1024 * 1024 or offset == file_size):",
        "test": "tests.hash_parity.test_hash_vectors.HashVectorTests.test_B7_04_streaming_large_file_vector_and_progress",
        "expect": "progress callback semantics mismatch",
    },
    {
        "id": "NC-B7-10",
        "category": "GCID 层级阈值",
        "mutation": "128MiB 阈值由 <= 改为 <（边界文件换到 512KiB 分块）",
        "old": "    if file_size <= 0x8000000:       # <= 128MB",
        "new": "    if file_size < 0x8000000:       # <= 128MB",
        "test": "tests.hash_parity.test_hash_vectors.HashVectorTests.test_B7_05_gcid_tier_boundary_vectors_zeros",
        "expect": "gcid mismatch (block tier boundary)",
    },
    {
        "id": "NC-B7-11",
        "category": "取消语义",
        "mutation": "循环内取消检查失效",
        "old": ("            if cancel_event is not None and cancel_event.is_set():\n"
                "                raise InterruptedError("),
        "new": ("            if False and cancel_event is not None and cancel_event.is_set():\n"
                "                raise InterruptedError("),
        "test": "tests.hash_parity.test_hash_vectors.HashVectorTests.test_B7_08_cancel_semantics",
        "expect": "cancel before start must fail",
    },
]


def make_copy() -> Path:
    root = Path(tempfile.mkdtemp(prefix="hp_nc_"))
    shutil.copytree(
        REPO_ROOT / "guangyapan", root / "guangyapan",
        ignore=shutil.ignore_patterns("__pycache__", "*.pyc"),
    )
    return root


def patch_file(root: Path, old: str, new: str):
    path = root / "guangyapan" / "hash_utils.py"
    text = path.read_text(encoding="utf-8")
    count = text.count(old)
    if count != 1:
        raise RuntimeError("mutation anchor must occur once, found %d: %r" % (count, old[:80]))
    path.write_text(text.replace(old, new), encoding="utf-8")


def run_unittest(test_path: str, module_root: Path | None, timeout: int = 300):
    env = dict(os.environ)
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    env["PYTHONIOENCODING"] = "utf-8"
    if module_root is not None:
        env["HASH_PARITY_MODULE_ROOT"] = str(module_root)
    else:
        env.pop("HASH_PARITY_MODULE_ROOT", None)
    proc = subprocess.run(
        [PY, "-m", "unittest", "-v", test_path],
        cwd=str(REPO_ROOT), env=env, capture_output=True, timeout=timeout,
    )
    output = (proc.stdout or b"").decode("utf-8", "replace") + (proc.stderr or b"").decode("utf-8", "replace")
    return proc.returncode, output


def failed_test_names(output: str):
    names = []
    for line in output.splitlines():
        if line.startswith(("FAIL: ", "ERROR: ")):
            names.append(line.split(" ", 1)[1].split(" ")[0])
    return names


def run_case(case: dict) -> dict[str, Any]:
    record: dict[str, Any] = {
        "id": case["id"],
        "category": case["category"],
        "file": "guangyapan/hash_utils.py",
        "mutation": case["mutation"],
        "test": case["test"],
        "expected_assertion": case["expect"],
    }
    clean_root = make_copy()
    try:
        rc_clean, out_clean = run_unittest(case["test"], clean_root)
        record["clean"] = {"returncode": rc_clean, "passed": rc_clean == 0}
        if rc_clean != 0:
            record["clean_tail"] = out_clean[-1500:]

        mutated_root = make_copy()
        try:
            patch_file(mutated_root, case["old"], case["new"])
            rc_mut, out_mut = run_unittest(case["test"], mutated_root)
        finally:
            shutil.rmtree(mutated_root, ignore_errors=True)
        record["mutated"] = {
            "returncode": rc_mut,
            "failed_tests": failed_test_names(out_mut),
            "expected_fragment_found": case["expect"] in out_mut,
            "matches_real_assertion": "AssertionError" in out_mut and "FAIL:" in out_mut,
        }
        record["mutated_tail"] = out_mut[-1500:]

        restored_root = make_copy()
        try:
            rc_rest, out_rest = run_unittest(case["test"], restored_root)
        finally:
            shutil.rmtree(restored_root, ignore_errors=True)
        record["restored"] = {"returncode": rc_rest, "passed": rc_rest == 0}
        record["hit"] = bool(
            rc_clean == 0 and rc_mut != 0
            and record["mutated"]["expected_fragment_found"]
            and record["mutated"]["matches_real_assertion"]
            and rc_rest == 0
        )
    finally:
        shutil.rmtree(clean_root, ignore_errors=True)
    return record


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--json-out", default=None)
    parser.add_argument("--only", default=None)
    args = parser.parse_args()

    controls = []
    for case in CASES:
        if args.only and args.only not in ("all", case["id"]):
            continue
        result = run_case(case)
        controls.append(result)
        print("%-10s %-16s hit=%s" % (result["id"], result["category"], result["hit"]), flush=True)

    doc = {
        "baseline_commit": subprocess.run(
            ["git", "rev-parse", "HEAD"], cwd=str(REPO_ROOT), capture_output=True, text=True
        ).stdout.strip(),
        "generated_at_utc": dt.datetime.now(dt.UTC).isoformat(),
        "python": sys.version.split()[0],
        "platform": sys.platform,
        "controls": controls,
        "summary": {"hit": sum(1 for c in controls if c.get("hit")), "total": len(controls)},
    }
    if args.json_out:
        out_path = Path(args.json_out)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(json.dumps(doc, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        print("wrote %s" % out_path)
    ok = doc["summary"]["hit"] == doc["summary"]["total"]
    print("negative controls hit %d/%d" % (doc["summary"]["hit"], doc["summary"]["total"]))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
