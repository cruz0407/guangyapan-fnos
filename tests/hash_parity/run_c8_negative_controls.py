"""Negative controls on the C8 public progress/cancel interface (disposable copies).

For each control the exported commit is copied to a fresh temp directory, one
deliberate behavior error is injected into the disposable copy of
``src/hash/mod.rs``, the judge-owned wrapper is rebuilt and the matching audit
assertion must fail; clean and restored fresh copies must pass.  The source
repository/commit is never modified.

Run from the repository root:

    PYTHONDONTWRITEBYTECODE=1 PYTHONIOENCODING=utf-8 \\
        python tests/hash_parity/run_c8_negative_controls.py \\
        --repo ../sweetlips --commit 374d665 \\
        --json-out tests/hash_parity/evidence/c8_374d665_negative_controls.json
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
from collections.abc import Callable
from pathlib import Path
from typing import Any

HERE = Path(__file__).resolve().parent
REPO_ROOT = HERE.parents[1]
PY = sys.executable
sys.path.insert(0, str(HERE))

import run_c8_isolated as c8  # noqa: E402

CANCEL_CHECK_OLD = (
    "        if cancel.is_some_and(CancelToken::is_cancelled) {\n"
    "            return Err(cancelled_error());\n"
    "        }"
)
PROGRESS_LINE_OLD = "        if offset - last_progress >= PROGRESS_INTERVAL || offset == file_size {"

CASES = [
    {
        "id": "NC-C8-01",
        "category": "进度节奏",
        "mutation": "16 MiB 进度窗口改为 8 MiB",
        "old": PROGRESS_LINE_OLD,
        "new": "        if offset - last_progress >= PROGRESS_INTERVAL / 2 || offset == file_size {",
        "test": ("tests.hash_parity.audit_hash_target_contract.TargetContractAudit."
                 "test_AB7_06_progress_capability"),
        "expect": "progress events must match legacy 16 MiB/EOF cadence",
    },
    {
        "id": "NC-C8-02",
        "category": "EOF 进度事件",
        "mutation": "去掉 offset==file_size 的 EOF 进度事件",
        "old": PROGRESS_LINE_OLD,
        "new": "        if offset - last_progress >= PROGRESS_INTERVAL || (false && offset == file_size) {",
        "test": ("tests.hash_parity.audit_hash_target_contract.TargetContractAudit."
                 "test_AB7_06_progress_capability"),
        "expect": "progress events must match legacy 16 MiB/EOF cadence",
    },
    {
        "id": "NC-C8-03",
        "category": "取消生效",
        "mutation": "块前取消检查失效（cancel 被忽略）",
        "old": CANCEL_CHECK_OLD,
        "new": ("        if false && cancel.is_some_and(CancelToken::is_cancelled) {\n"
                "            return Err(cancelled_error());\n"
                "        }"),
        "test": ("tests.hash_parity.audit_hash_target_contract.TargetContractAudit."
                 "test_AB7_07_cancel_capability"),
        "expect": "cancel_before must fail",
    },
    {
        "id": "NC-C8-04",
        "category": "取消文案",
        "mutation": "CANCELLED_MESSAGE 改为 cancelled（不再含旧版文案）",
        "old": 'pub const CANCELLED_MESSAGE: &str = "上传任务已取消";',
        "new": 'pub const CANCELLED_MESSAGE: &str = "cancelled";',
        "test": ("tests.hash_parity.audit_hash_target_contract.TargetContractAudit."
                 "test_AB7_07_cancel_capability"),
        "expect": "cancel error message must carry legacy text",
    },
    {
        "id": "NC-C8-05",
        "category": "取消时点",
        "mutation": "取消检查只在 offset==0 生效（首个 16MiB 回调取消不再生效）",
        "old": CANCEL_CHECK_OLD,
        "new": ("        if offset == 0 && cancel.is_some_and(CancelToken::is_cancelled) {\n"
                "            return Err(cancelled_error());\n"
                "        }"),
        "test": ("tests.hash_parity.audit_hash_target_contract.TargetContractAudit."
                 "test_AB7_08_cancel_timing"),
        "expect": "first_progress cancel must fail",
    },
]

CAPS = "progress,cancel,timing,reader"


def run_audit(exe: Path, test_path: str):
    env = dict(os.environ)
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    env["PYTHONIOENCODING"] = "utf-8"
    env["HASH_PARITY_TARGET_CMD"] = c8.target_cmd_string(exe)
    env["HASH_PARITY_TARGET_CAPS"] = CAPS
    proc = subprocess.run(
        [PY, "-m", "unittest", "-v", test_path],
        cwd=str(REPO_ROOT), env=env, capture_output=True, timeout=600,
    )
    output = (proc.stdout or b"").decode("utf-8", "replace") + (proc.stderr or b"").decode("utf-8", "replace")
    return proc.returncode, output


def build_and_test(archive_dir: Path, work: Path, test_path: str,
                   mutation: dict[str, Any] | None = None):
    mutate: Callable[[str], str] | None = None
    if mutation is not None:
        old = str(mutation["old"])
        new = str(mutation["new"])

        def do_mutate(text: str) -> str:
            count = text.count(old)
            if count != 1:
                raise RuntimeError("mutation anchor must occur once, found %d: %r" % (count, old[:80]))
            return text.replace(old, new)

        mutate = do_mutate
    exe, _rustc, _attempts = c8.build_kernel(archive_dir, work, mutate=mutate)
    return run_audit(exe, test_path)


def failed_names(output: str):
    return [line.split(" ", 1)[1].split(" ")[0] for line in output.splitlines()
            if line.startswith(("FAIL: ", "ERROR: "))]


def run_case(archive_dir: Path, case: dict) -> dict[str, Any]:
    record: dict[str, Any] = {
        "id": case["id"],
        "category": case["category"],
        "mutation": case["mutation"],
        "test": case["test"],
        "expected_assertion": case["expect"],
    }
    root = Path(tempfile.mkdtemp(prefix="hp_c8nc_"))
    try:
        rc_clean, out_clean = build_and_test(archive_dir, root / "clean", case["test"])
        record["clean"] = {"returncode": rc_clean, "passed": rc_clean == 0}
        if rc_clean != 0:
            record["clean_tail"] = out_clean[-1500:]

        rc_mut, out_mut = build_and_test(archive_dir, root / "mutated", case["test"], mutation=case)
        record["mutated"] = {
            "returncode": rc_mut,
            "failed_tests": failed_names(out_mut),
            "expected_fragment_found": case["expect"] in out_mut,
            "matches_real_assertion": "AssertionError" in out_mut and "FAIL:" in out_mut,
        }
        record["mutated_tail"] = out_mut[-1500:]

        rc_rest, out_rest = build_and_test(archive_dir, root / "restored", case["test"])
        record["restored"] = {"returncode": rc_rest, "passed": rc_rest == 0}
        record["hit"] = bool(
            rc_clean == 0 and rc_mut != 0
            and record["mutated"]["expected_fragment_found"]
            and record["mutated"]["matches_real_assertion"]
            and rc_rest == 0
        )
    finally:
        shutil.rmtree(root, ignore_errors=True)
    return record


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--repo", default=str(REPO_ROOT.parent / "sweetlips"))
    parser.add_argument("--commit", default="374d665")
    parser.add_argument("--json-out", default=str(HERE / "evidence" / "c8_negative_controls.json"))
    args = parser.parse_args()

    repo = Path(args.repo).resolve()
    work = Path(tempfile.mkdtemp(prefix="hp_c8nc_base_"))
    try:
        archive_dir = work / "archive"
        resolved = c8.export_commit(repo, args.commit, archive_dir)
        # Compile the clean kernel once as a sanity gate: all five target tests
        # must pass before any mutation result is meaningful.
        clean_exe, rustc_ver, _ = c8.build_kernel(archive_dir, work / "sanity")
        sanity = {}
        for case in CASES:
            rc, out = run_audit(clean_exe, case["test"])
            sanity[case["test"]] = {"returncode": rc, "passed": rc == 0}
            if rc != 0:
                out_tail = out[-1500:]
                sanity[case["test"]]["tail"] = out_tail

        controls = []
        for case in CASES:
            record = run_case(archive_dir, case)
            controls.append(record)
            print("%-10s %-8s hit=%s" % (record["id"], record["category"], record["hit"]), flush=True)

        doc = {
            "kind": "B7-C8-negative-controls",
            "generated_at_utc": dt.datetime.now(dt.UTC).isoformat(),
            "repo": str(repo),
            "resolved_commit": resolved,
            "rustc": rustc_ver,
            "caps": CAPS,
            "sanity_clean_runs": sanity,
            "controls": controls,
            "summary": {"hit": sum(1 for c in controls if c.get("hit")), "total": len(controls)},
        }
        out_path = Path(args.json_out)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(json.dumps(doc, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        print("wrote %s" % out_path)
        ok = doc["summary"]["hit"] == doc["summary"]["total"] and all(
            v["passed"] for v in sanity.values())
        print("C8 interface negative controls hit %d/%d (sanity_clean=%s)"
              % (doc["summary"]["hit"], doc["summary"]["total"],
                 all(v["passed"] for v in sanity.values())))
        return 0 if ok else 1
    finally:
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
