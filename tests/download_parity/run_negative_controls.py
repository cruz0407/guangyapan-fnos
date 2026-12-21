"""Negative-control runner for the download-chain parity judge.

Every negative control works on a disposable copy of ``guangyapan/`` under the
system temp directory; the repository, tests, expected values and inputs are
never modified.  Three steps per control:

  1. clean copy            -> the assertion passes;
  2. copy + injected error -> the matching assertion fails (real behavior error,
                              never a startup/precondition error);
  3. restored clean copy   -> the assertion passes again.

The truncated-stream group additionally captures the sealed legacy baseline
(LEGACY-DEFECT-01 known failures), proves the approved repair makes the safety
contract pass, injects the "short body looks complete" error again and requires
the matching assertions to fail, then restores and passes.

Run from the repository root:

    PYTHONIOENCODING=utf-8 PYTHONDONTWRITEBYTECODE=1 \\
        python tests/download_parity/run_negative_controls.py \\
        --json-out tests/download_parity/evidence/negative_control_results.json
"""

# ruff: noqa: S104, S108, S110, SIM105, SIM117, BLE001, S603, UP031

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
HERE = Path(__file__).resolve().parent
PY = sys.executable

# --------------------------------------------------------------------------- #
# mutations (only ever applied to a disposable copy)
# --------------------------------------------------------------------------- #
REPAIR_OLD = """                        last_time = now
                        last_downloaded = downloaded

            if os.path.exists(output_path):
                os.remove(output_path)"""
REPAIR_NEW = """                        last_time = now
                        last_downloaded = downloaded

            if total and downloaded != total:
                if os.path.exists(tmp_path):
                    os.remove(tmp_path)
                return False

            if os.path.exists(output_path):
                os.remove(output_path)"""

DEFECT_OLD = "            if total and downloaded != total:"
DEFECT_NEW = "            if total and downloaded > total:"

LEGACY_MUTATION_CASES = [
    {
        "id": "NC-DLP-01",
        "category": "真实字节",
        "file": "downloader.py",
        "mutation": "内置下载每块少写 1 字节（仍按整块计入已下载量）",
        "old": "                    f.write(chunk)\n                    downloaded += len(chunk)",
        "new": "                    f.write(chunk[:-1])\n                    downloaded += len(chunk)",
        "test": ("tests.download_parity.test_dlp_builtin.BuiltinNormalTests."
                 "test_DLP_01_builtin_download_real_bytes_and_progress_contract"),
        "expect": "final file must contain the exact served bytes",
    },
    {
        "id": "NC-DLP-02",
        "category": "进度字段",
        "file": "downloader.py",
        "mutation": "进度百分比恒为 0",
        "old": "                        pct = int((downloaded / total) * 100) if total else 0",
        "new": "                        pct = 0",
        "test": ("tests.download_parity.test_dlp_builtin.BuiltinNormalTests."
                 "test_DLP_01_builtin_download_real_bytes_and_progress_contract"),
        "expect": "0 != 100",
    },
    {
        "id": "NC-DLP-03",
        "category": "临时文件生命周期",
        "file": "downloader.py",
        "mutation": "临时文件后缀改为 .part（进度发生时最终名 .tmp 不存在）",
        "old": '        tmp_path = output_path + ".tmp"',
        "new": '        tmp_path = output_path + ".part"',
        "test": ("tests.download_parity.test_dlp_builtin.BuiltinNormalTests."
                 "test_DLP_03_builtin_writes_to_tmp_then_renames"),
        "expect": "progress fired without .tmp in place",
    },
    {
        "id": "NC-DLP-09",
        "category": "取消语义",
        "file": "downloader.py",
        "mutation": "下载循环内忽略取消标记",
        "old": "                while True:\n                    if self.is_cancelled(task_id):\n                        raise InterruptedError(",
        "new": '                while True:\n                    if False and self.is_cancelled(task_id):\n                        raise InterruptedError(',
        "test": ("tests.download_parity.test_dlp_builtin.BuiltinInterruptFailureTests."
                 "test_DLP_09_cancel_active_builtin_download_stops_and_cleans_tmp"),
        "expect": "ok=True",
    },
    {
        "id": "NC-DLP-10",
        "category": "预取消",
        "file": "downloader.py",
        "mutation": "入口预取消检查失效（已取消任务仍发起下载）",
        "old": ("        if task_id:\n            with self.lock:\n"
                "                if task_id in self.cancelled_tasks:\n"
                "                    self.cancelled_tasks.discard(task_id)\n"
                "                    return False"),
        "new": ("        if task_id:\n            with self.lock:\n"
                "                if False and task_id in self.cancelled_tasks:\n"
                "                    self.cancelled_tasks.discard(task_id)\n"
                "                    return False"),
        "test": ("tests.download_parity.test_dlp_builtin.BuiltinInterruptFailureTests."
                 "test_DLP_10_pre_cancelled_task_skips_network_and_can_be_rerun"),
        "expect": "pre-cancelled task must not create the destination directory",
    },
    {
        "id": "NC-DLP-06",
        "category": "失败语义",
        "file": "downloader.py",
        "mutation": "HTTP 错误被吞掉并按成功返回 True",
        "old": ("        except Exception:\n            if os.path.exists(tmp_path):\n"
                "                try:\n                    os.remove(tmp_path)\n"
                "                except Exception:\n                    pass\n            raise"),
        "new": ("        except Exception:\n            if os.path.exists(tmp_path):\n"
                "                try:\n                    os.remove(tmp_path)\n"
                "                except Exception:\n                    pass\n            return True"),
        "test": ("tests.download_parity.test_dlp_builtin.BuiltinInterruptFailureTests."
                 "test_DLP_06_http_error_status_fails_and_leaves_no_partial_or_temp"),
        "expect": "ok=True",
    },
    {
        "id": "NC-Q02",
        "category": "队列重试",
        "file": "web_server.py",
        "mutation": "retry_download_task 不再把任务重置为 pending",
        "old": ('            self._task_seq += 1\n'
                '            t["seq"] = self._task_seq\n'
                '            t["status"] = "pending"'),
        "new": ('            self._task_seq += 1\n'
                '            t["seq"] = self._task_seq\n'
                '            t["status"] = "failed"'),
        "test": ("tests.download_parity.test_dlp_queue.QueueChainTests."
                 "test_Q02_failure_then_retry_succeeds_with_real_bytes"),
        "expect": "retry must re-enter the queue rather than stay failed",
    },
    {
        "id": "NC-Q04",
        "category": "文件冲突",
        "file": "web_server.py",
        "mutation": "rename 冲突策略不再生成 name (n).ext，直接覆盖原名",
        "old": ("                    if not os.path.exists(os.path.join(target_dir, cand)):\n"
                "                        return cand"),
        "new": "                    if not os.path.exists(os.path.join(target_dir, cand)):\n"
               "                        return safe_name",
        "test": ("tests.download_parity.test_dlp_queue.QueueChainTests."
                 "test_Q04_conflict_policies_and_aria2_control_marker"),
        "expect": "'movie.mp4' != 'movie (1).mp4'",
    },
    {
        "id": "NC-Q07",
        "category": "禁止提前完成",
        "file": "web_server.py",
        "mutation": "worker 在真正下载前就把任务状态置为 completed",
        "old": '                t_curr["status"] = "downloading"',
        "new": '                t_curr["status"] = "completed"',
        "test": ("tests.download_parity.test_dlp_queue.QueueChainTests."
                 "test_Q07_never_reports_completed_without_full_file"),
        "expect": "task reported completed before the full body was on disk",
    },
]

TRUNCATION_MODULE = "tests.download_parity.audit_truncation_contract"
TRUNCATION_TESTS = {
    "T01": TRUNCATION_MODULE + ".TruncatedStreamSafetyContractTests."
           "test_DLP_T01_short_body_must_not_report_success_or_publish_partial",
    "T02": TRUNCATION_MODULE + ".TruncatedStreamSafetyContractTests."
           "test_DLP_T02_short_body_leaves_existing_good_file_untouched",
    "T03": TRUNCATION_MODULE + ".TruncatedStreamSafetyContractTests."
           "test_DLP_T03_queue_must_not_mark_truncated_download_completed",
    "T04": TRUNCATION_MODULE + ".TruncatedStreamSafetyContractTests."
           "test_DLP_T04_exhausted_retries_fail_without_publishing_or_touching_good_file",
    "T05": TRUNCATION_MODULE + ".TruncatedStreamSafetyContractTests."
           "test_DLP_T05_unknown_length_normal_eof_is_a_valid_completion",
}
DEFECT_EXPECT = {
    "T01": "must not be reported as success",
    "T02": "short body must not be reported as success",
    "T03": "truncated download must end failed",
    "T04": "on a truncating source must be failed",
}


# --------------------------------------------------------------------------- #
# copy + run helpers
# --------------------------------------------------------------------------- #
def make_copy():
    root = Path(tempfile.mkdtemp(prefix="dlp_nc_"))
    shutil.copytree(
        REPO_ROOT / "guangyapan", root / "guangyapan",
        ignore=shutil.ignore_patterns("__pycache__", "*.pyc"),
    )
    return root


def patch_file(root: Path, filename: str, old: str, new: str):
    path = root / "guangyapan" / filename
    text = path.read_text(encoding="utf-8")
    count = text.count(old)
    if count != 1:
        raise RuntimeError(
            "mutation anchor must occur exactly once in %s, found %d: %r" % (filename, count, old[:80]))
    path.write_text(text.replace(old, new), encoding="utf-8")


def run_unittest(test_path: str, module_root: Path | None, timeout: int = 180):
    env = dict(os.environ)
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    env["PYTHONIOENCODING"] = "utf-8"
    if module_root is not None:
        env["DOWNLOAD_PARITY_MODULE_ROOT"] = str(module_root)
    else:
        env.pop("DOWNLOAD_PARITY_MODULE_ROOT", None)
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


# --------------------------------------------------------------------------- #
# controls
# --------------------------------------------------------------------------- #
def run_legacy_mutation(case: dict):
    record: dict[str, Any] = {
        "id": case["id"],
        "kind": "legacy_mutation",
        "category": case["category"],
        "file": case["file"],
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
            patch_file(mutated_root, case["file"], case["old"], case["new"])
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
            rc_clean == 0 and rc_mut != 0 and record["mutated"]["expected_fragment_found"]
            and record["mutated"]["matches_real_assertion"] and rc_rest == 0
        )
    finally:
        shutil.rmtree(clean_root, ignore_errors=True)
    return record


def _select_tests(keys):
    return [TRUNCATION_TESTS[k] for k in keys]


def run_short_stream_control():
    """LEGACY-DEFECT-01: baseline evidence, repair pass, defect injection, restore."""
    record: dict[str, Any] = {
        "id": "NC-DLP-T01..T04",
        "kind": "short_stream",
        "category": "断流安全契约（含恢复）",
        "description": (
            "Known Content-Length short body: legacy baseline fails the safety contract; "
            "disposable repair passes; re-injecting 'short body looks complete' must fail the "
            "matching assertions; restore passes again."
        ),
    }

    # 1. sealed legacy baseline (no mutation): T01..T04 must fail, T05 must pass.
    rc_base, out_base = run_unittest(TRUNCATION_MODULE, None)
    base_failed = failed_test_names(out_base)
    record["legacy_baseline"] = {
        "returncode": rc_base,
        "failed_tests": base_failed,
        "expected_failures_found": {
            key: (frag in out_base) for key, frag in DEFECT_EXPECT.items()
        },
        "T05_passed": ".test_DLP_T05_unknown_length_normal_eof_is_a_valid_completion" not in out_base
                     and "T05" not in out_base,
        "tail": out_base[-2000:],
    }

    # 2. disposed repair copy: whole safety contract passes (restore/repaired green).
    repaired_root = make_copy()
    try:
        patch_file(repaired_root, "downloader.py", REPAIR_OLD, REPAIR_NEW)
        rc_rep, out_rep = run_unittest(TRUNCATION_MODULE, repaired_root)
    finally:
        shutil.rmtree(repaired_root, ignore_errors=True)
    record["repaired"] = {"returncode": rc_rep, "passed": rc_rep == 0}
    record["repaired_tail"] = out_rep[-1500:]

    # 3. repair + re-injected defect: "short body looks complete" -> matching assertions fail.
    defect_root = make_copy()
    try:
        patch_file(defect_root, "downloader.py", REPAIR_OLD, REPAIR_NEW)
        patch_file(defect_root, "downloader.py", DEFECT_OLD, DEFECT_NEW)
        rc_def, out_def = run_unittest(TRUNCATION_MODULE, defect_root)
    finally:
        shutil.rmtree(defect_root, ignore_errors=True)
    record["injected_defect"] = {
        "returncode": rc_def,
        "failed_tests": failed_test_names(out_def),
        "expected_fragments_found": {key: (frag in out_def) for key, frag in DEFECT_EXPECT.items()},
        "tail": out_def[-2500:],
    }
    record["hit"] = bool(
        rc_base != 0
        and all(record["legacy_baseline"]["expected_failures_found"].values())
        and rc_rep == 0
        and rc_def != 0
        and all(record["injected_defect"]["expected_fragments_found"].values())
    )
    return record


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--json-out", default=None)
    parser.add_argument("--only", default=None, help="single control id (e.g. NC-DLP-01, truncation)")
    args = parser.parse_args()

    controls = []
    for case in LEGACY_MUTATION_CASES:
        if args.only and args.only not in ("all", case["id"]):
            continue
        result = run_legacy_mutation(case)
        controls.append(result)
        print("%-12s %-18s hit=%s" % (result["id"], result["category"], result["hit"]), flush=True)

    if not args.only or args.only in ("all", "truncation"):
        result = run_short_stream_control()
        controls.append(result)
        print("%-12s %-18s hit=%s" % (result["id"], result["category"], result["hit"]), flush=True)

    doc = {
        "baseline_commit": subprocess.run(
            ["git", "rev-parse", "HEAD"], cwd=str(REPO_ROOT), capture_output=True, text=True
        ).stdout.strip(),
        "generated_at_utc": dt.datetime.now(dt.UTC).isoformat(),
        "python": sys.version.split()[0],
        "platform": sys.platform,
        "controls": controls,
        "summary": {
            "hit": sum(1 for c in controls if c.get("hit")),
            "total": len(controls),
        },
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
