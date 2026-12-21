"""Negative-control runner for the OSS physical-upload parity judge.

Every control works on a disposable copy of ``guangyapan/`` under the system
temp directory; the repository, assertions, expected values and inputs are
never modified.  Three steps per control:

  1. clean copy            -> the target assertion passes;
  2. copy + injected error -> the matching assertion fails (real behavioral
                              failure, never a startup/precondition error);
  3. restored clean copy   -> the target assertion passes again.

Run from the repository root:

    PYTHONIOENCODING=utf-8 PYTHONDONTWRITEBYTECODE=1 \\
        python tests/oss_parity/run_negative_controls.py \\
        --json-out tests/oss_parity/evidence/negative_control_results.json
"""

# ruff: noqa: S101, S105, S106, S108, S110, S603, S607, UP031
# pyright: reportAttributeAccessIssue=false, reportOptionalCall=false, reportGeneralTypeIssues=false

import argparse
import datetime as dt
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
PY = sys.executable
BASELINE_COMMIT = "a422a06a8f88b00b39f58ba5dd1643ad2b129e35"


# --------------------------------------------------------------------------- #
# mutation anchors (only ever applied to a disposable copy)
# --------------------------------------------------------------------------- #
CONTROLS = [
    {
        "id": "NC-OSS-01",
        "category": "真实字节/漏传",
        "behavior": "OSS-01",
        "mutation": "非秒传 put_object 只传入 file_size-1 字节（进度仍沿用原文件大小）",
        "old": '''                else:
                    with open(file_path, "rb") as f:
                        bucket.put_object(token_data["objectPath"], f, progress_callback=oss_progress)''',
        "new": '''                else:
                    with open(file_path, "rb") as f:
                        bucket.put_object(token_data["objectPath"], f.read(max(0, file_size - 1)), progress_callback=oss_progress)''',
        "test": "tests.oss_parity.test_oss_direct.DirectUploadTests."
                "test_OSS_01_non_instant_put_object_real_bytes_progress_and_cloud_order",
        "expect": "OSS-01: put_object size mismatch",
    },
    {
        "id": "NC-OSS-02",
        "category": "分片截断",
        "behavior": "OSS-20",
        "mutation": "限速分片每片少传 1 字节（uploaded 计数仍按原片长累计）",
        "old": "                    part_res = bucket.upload_part(object_path, upload_id, part_number, data)",
        "new": "                    part_res = bucket.upload_part(object_path, upload_id, part_number, data[:-1])",
        "test": "tests.oss_parity.test_oss_multipart.MultipartUploadTests."
                "test_OSS_20_limited_multipart_real_bytes_parts_etags_progress",
        "expect": "OSS-20: 2MiB+123 must split into 1MiB/1MiB/123 byte parts",
    },
    {
        "id": "NC-OSS-03",
        "category": "分片顺序",
        "behavior": "OSS-20",
        "mutation": "part_number 每次 +2，分片编号变为 1,3,5 而非 1,2,3",
        "old": "                    part_number += 1",
        "new": "                    part_number += 2",
        "test": "tests.oss_parity.test_oss_multipart.MultipartUploadTests."
                "test_OSS_20_limited_multipart_real_bytes_parts_etags_progress",
        "expect": "OSS-20: part numbers must be sequential from 1",
    },
    {
        "id": "NC-OSS-04",
        "category": "PartInfo/ETag 列表顺序",
        "behavior": "OSS-20",
        "mutation": "complete_multipart_upload 收到逆序 PartInfo 列表",
        "old": "            bucket.complete_multipart_upload(object_path, upload_id, parts)",
        "new": "            bucket.complete_multipart_upload(object_path, upload_id, list(reversed(parts)))",
        "test": "tests.oss_parity.test_oss_multipart.MultipartUploadTests."
                "test_OSS_20_limited_multipart_real_bytes_parts_etags_progress",
        "expect": "OSS-20: complete must pass PartInfo list with part_number/etag/size",
    },
    {
        "id": "NC-OSS-05",
        "category": "PartInfo 元数据",
        "behavior": "OSS-20",
        "mutation": "PartInfo 的 size 置 0，丢失每片实际大小",
        "old": "                    parts.append(oss2.models.PartInfo(part_number, part_res.etag, size=len(data)))",
        "new": "                    parts.append(oss2.models.PartInfo(part_number, part_res.etag, size=0))",
        "test": "tests.oss_parity.test_oss_multipart.MultipartUploadTests."
                "test_OSS_20_limited_multipart_real_bytes_parts_etags_progress",
        "expect": "OSS-20: PartInfo sizes must match each uploaded part",
    },
    {
        "id": "NC-OSS-06",
        "category": "失败后 abort",
        "behavior": "OSS-22",
        "mutation": "上传失败后不再调用 abort_multipart_upload",
        "old": "                    bucket.abort_multipart_upload(object_path, upload_id)",
        "new": "                    pass",
        "test": "tests.oss_parity.test_oss_multipart.MultipartUploadTests."
                "test_OSS_22_multipart_part_failure_aborts_and_never_completes",
        "expect": "OSS-22: part 2 failure must abort the multipart upload without completing",
    },
    {
        "id": "NC-OSS-07",
        "category": "取消后 abort",
        "behavior": "OSS-25",
        "mutation": "取消后不再调用 abort_multipart_upload",
        "old": "                    bucket.abort_multipart_upload(object_path, upload_id)",
        "new": "                    pass",
        "test": "tests.oss_parity.test_oss_multipart.MultipartUploadTests."
                "test_OSS_25_cancel_mid_multipart_aborts_remaining_parts",
        "expect": "OSS-25: cancel after part 1 must abort before part 2 and never complete",
    },
    {
        "id": "NC-OSS-08",
        "category": "取消检测（直接上传进度）",
        "behavior": "OSS-36",
        "mutation": "oss_progress 内忽略 cancel_event 取消标记（取消延后到轮询前才生效）",
        "old": '''                def oss_progress(consumed_bytes, total_bytes):
                    if cancel_event is not None and cancel_event.is_set():
                        raise InterruptedError("上传任务已取消")''',
        "new": '''                def oss_progress(consumed_bytes, total_bytes):
                    if False and cancel_event is not None and cancel_event.is_set():
                        raise InterruptedError("上传任务已取消")''',
        "test": "tests.oss_parity.test_oss_direct.DirectUploadTests."
                "test_OSS_36_cancel_inside_put_object_progress_stops_before_poll",
        "expect": "OSS-36: cancelled upload must not send a completed OSS PUT through the fake SDK",
    },
    {
        "id": "NC-OSS-09",
        "category": "轮询超时误报成功",
        "behavior": "OSS-15",
        "mutation": "轮询 30 次超时后返回成功结果而非 TimeoutError",
        "old": '        raise TimeoutError(f"Timed out polling upload completion for task {task_id}")',
        "new": '        return {"fileId": "fake-timeout-success"}',
        "test": "tests.oss_parity.test_oss_poll.PollContractTests."
                "test_OSS_15_poll_timeout_after_exactly_30_attempts",
        "expect": "TimeoutError not raised",
    },
    {
        "id": "NC-OSS-10",
        "category": "156 缺 fileId",
        "behavior": "OSS-04",
        "mutation": "code=156 且 data 无 fileId 时伪造 fallback-file-id 并继续 instant",
        "old": '            return {"fileId": token_data.get("fileId"), "instant": True}',
        "new": '            return {"fileId": token_data.get("fileId") or "fallback-file-id", "instant": True}',
        "test": "tests.oss_parity.test_oss_direct.DirectUploadTests."
                "test_OSS_04_token_code_156_without_fileid_still_reports_instant",
        "expect": "OSS-04: legacy code 156 without data.fileId still returns instant with fileId None",
    },
    {
        "id": "NC-OSS-11",
        "category": "限速阈值边界",
        "behavior": "OSS-21",
        "mutation": "限速分片阈值 >=100KiB 改为 >100KiB",
        "old": "                if limited and file_size >= 100 * 1024:",
        "new": "                if limited and file_size > 100 * 1024:",
        "test": "tests.oss_parity.test_oss_multipart.MultipartUploadTests."
                "test_OSS_21_limited_threshold_100kib_boundary_and_inactive_limiter",
        "expect": "OSS-21: exactly 100KiB with active limiter must use multipart with one part",
    },
    {
        "id": "NC-OSS-12",
        "category": "限速扣桶",
        "behavior": "OSS-20",
        "mutation": "限速分片跳过 rate_limiter.consume 令牌桶",
        "old": "                    if not rate_limiter.consume(len(data), is_cancelled):",
        "new": "                    if False and not rate_limiter.consume(len(data), is_cancelled):",
        "test": "tests.oss_parity.test_oss_multipart.MultipartUploadTests."
                "test_OSS_20_limited_multipart_real_bytes_parts_etags_progress",
        "expect": "OSS-20: every part must pay the rate limiter before upload_part",
    },
    {
        "id": "NC-OSS-13",
        "category": "大文件回退漏字节",
        "behavior": "OSS-31",
        "mutation": ">50MiB resumable 失败回退 put_object 时改传空字节",
        "old": '''                        with open(file_path, "rb") as f:
                            bucket.put_object(token_data["objectPath"], f, progress_callback=oss_progress)''',
        "new": '''                        with open(file_path, "rb") as f:
                            bucket.put_object(token_data["objectPath"], b"", progress_callback=oss_progress)''',
        "test": "tests.oss_parity.test_oss_resumable.ResumableBranchTests."
                "test_OSS_31_over_50mib_resumable_exception_falls_back_to_put_object",
        "expect": "OSS-31: fallback put_object must send full file size",
    },
    {
        "id": "NC-OSS-14",
        "category": "进度 completing 字段",
        "behavior": "OSS-01",
        "mutation": "verifying 进度百分比 99 改为 100",
        "old": '            progress_callback({"stage": "verifying", "percent": 99, "file": file_name})',
        "new": '            progress_callback({"stage": "verifying", "percent": 100, "file": file_name})',
        "test": "tests.oss_parity.test_oss_direct.DirectUploadTests."
                "test_OSS_01_non_instant_put_object_real_bytes_progress_and_cloud_order",
        "expect": "OSS-01: verifying progress must be percent 99",
    },
    {
        "id": "NC-OSS-15",
        "category": "失败文案/缺 SDK",
        "behavior": "OSS-09",
        "mutation": "缺少 oss2 的 RuntimeError 安装提示文案漂移",
        "old": '                raise RuntimeError("检测到未安装阿里云 OSS SDK (oss2)。非秒传文件需要物理上传至对象存储，请在 NAS 终端执行: pip install oss2 -i https://pypi.tuna.tsinghua.edu.cn/simple --break-system-packages")',
        "new": '                raise RuntimeError("missing oss2")',
        "test": "tests.oss_parity.test_oss_direct.DirectUploadTests."
                "test_OSS_09_missing_oss2_raises_install_hint",
        "expect": "OSS-09: missing oss2 must raise the exact legacy install-hint RuntimeError",
    },
    {
        "id": "NC-OSS-16",
        "category": "秒传提前 completed",
        "behavior": "OSS-05",
        "mutation": "秒传命中分支在轮询前不再发出 completed 进度事件",
        "old": '''        if flash_data.get("canFlashUpload"):
            if progress_callback:
                progress_callback({"stage": "completed", "percent": 100, "file": file_name, "instant": True})''',
        "new": '''        if flash_data.get("canFlashUpload"):
            if False and progress_callback:
                progress_callback({"stage": "completed", "percent": 100, "file": file_name, "instant": True})''',
        "test": "tests.oss_parity.test_oss_direct.DirectUploadTests."
                "test_OSS_05_flash_hit_emits_completed_before_poll_confirmation",
        "expect": "OSS-05: legacy emits completed before the poll confirms fileId",
    },
    {
        "id": "NC-OSS-17",
        "category": "147 待完成误报完成",
        "behavior": "OSS-13",
        "mutation": "轮询 code=147 待处理直接当作完成返回 fake fileId",
        "old": '''            if res.get("code") == 147:
                continue''',
        "new": '''            if res.get("code") == 147:
                return {"fileId": "premature-147"}''',
        "test": "tests.oss_parity.test_oss_poll.PollContractTests."
                "test_OSS_13_poll_code_147_and_empty_data_retry_until_fileid",
        "expect": "OSS-13: poll must retry code 147 and missing fileId until fileId appears",
    },
]

# Approved safe-delivery target patch (disposable copies only): mirrors the
# B13-approved Rust safety behavior on top of the disposable legacy Python copy
# so the updated safe-delivery assertions and their negative controls can be
# exercised without touching the repository implementation.
SAFE_156_BLOCK_OLD = """        if token_res.get("code") == 156:
            if progress_callback:
                progress_callback({"stage": "completed", "percent": 100, "file": file_name, "instant": True})
            return {"fileId": token_data.get("fileId"), "instant": True}"""
SAFE_156_BLOCK_NEW = """        if token_res.get("code") == 156:
            if not token_data.get("fileId"):
                raise RuntimeError("invalid response at 156 fileId")
            if progress_callback:
                progress_callback({"stage": "completed", "percent": 100, "file": file_name, "instant": True})
            return {"fileId": token_data.get("fileId"), "instant": True}"""
SAFE_FLASH_BLOCK_OLD = """        if flash_data.get("canFlashUpload"):
            if progress_callback:
                progress_callback({"stage": "completed", "percent": 100, "file": file_name, "instant": True})
            return self._poll_uploaded_file(task_id, file_size, cancel_event=cancel_event)"""
SAFE_FLASH_BLOCK_NEW = """        if flash_data.get("canFlashUpload"):
            data = self._poll_uploaded_file(task_id, file_size, cancel_event=cancel_event)
            if progress_callback:
                progress_callback({"stage": "completed", "percent": 100, "file": file_name, "instant": True})
            return data"""
SAFE_156_BLOCK_BAD_COMPLETED = """        if token_res.get("code") == 156:
            if not token_data.get("fileId"):
                if progress_callback:
                    progress_callback({"stage": "completed", "percent": 100, "file": file_name, "instant": True})
                raise RuntimeError("invalid response at 156 fileId")
            if progress_callback:
                progress_callback({"stage": "completed", "percent": 100, "file": file_name, "instant": True})
            return {"fileId": token_data.get("fileId"), "instant": True}"""
MISSING_OSS2_OLD = '                raise RuntimeError("检测到未安装阿里云 OSS SDK (oss2)。非秒传文件需要物理上传至对象存储，请在 NAS 终端执行: pip install oss2 -i https://pypi.tuna.tsinghua.edu.cn/simple --break-system-packages")'
MISSING_OSS2_NEW = '                raise RuntimeError("boom")'

SAFE_CONTROLS = [
    {
        "id": "NC-SAFE-01",
        "safe": True,
        "category": "安全差异/156 缺 fileId",
        "behavior": "OSS-04",
        "mutation": "safe 副本移除 156 缺 fileId 拒绝守卫，回退旧版成功+completed",
        "old": SAFE_156_BLOCK_NEW,
        "new": SAFE_156_BLOCK_OLD,
        "test": "tests.oss_parity.test_oss_direct.DirectUploadTests."
                "test_OSS_04_token_code_156_without_fileid_still_reports_instant",
        "expect": "OSS-04: safe delivery must not return success for 156 without fileId",
    },
    {
        "id": "NC-SAFE-02",
        "safe": True,
        "category": "安全差异/秒传提前 completed",
        "behavior": "OSS-05",
        "mutation": "safe 副本把秒传 completed 事件挪回 poll 确认之前",
        "old": SAFE_FLASH_BLOCK_NEW,
        "new": SAFE_FLASH_BLOCK_OLD,
        "test": "tests.oss_parity.test_oss_direct.DirectUploadTests."
                "test_OSS_05_flash_hit_emits_completed_before_poll_confirmation",
        "expect": "OSS-05: safe delivery must not emit completed before poll confirms fileId",
    },
    {
        "id": "NC-SAFE-03",
        "safe": True,
        "category": "安全差异/超时提前 completed",
        "behavior": "OSS-06",
        "mutation": "safe 副本在 poll 超时前先发 completed 事件",
        "old": SAFE_FLASH_BLOCK_NEW,
        "new": SAFE_FLASH_BLOCK_OLD,
        "test": "tests.oss_parity.test_oss_direct.DirectUploadTests."
                "test_OSS_06_flash_hit_times_out_after_premature_completed",
        "expect": "OSS-06: safe delivery timeout must not have emitted completed",
    },
    {
        "id": "NC-SAFE-04",
        "safe": True,
        "category": "安全交付/SAFE-01 缺 ID 成功",
        "behavior": "SAFE-OSS-01",
        "mutation": "safe 副本移除 156 缺 ID 拒绝守卫，返回旧版成功+completed",
        "old": SAFE_156_BLOCK_NEW,
        "new": SAFE_156_BLOCK_OLD,
        "test": "tests.oss_parity.audit_safety_contract.SafetyContractTests."
                "test_SAFE_OSS_01_156_without_fileid_must_not_report_success",
        "expect": "SAFE-OSS-01: code 156 without data.fileId must not report success without a fileId",
    },
    {
        "id": "NC-SAFE-05",
        "safe": True,
        "category": "安全交付/SAFE-01 拒绝时发 completed",
        "behavior": "SAFE-OSS-01",
        "mutation": "safe 副本拒绝 156 缺 ID 前先发 completed 事件",
        "old": SAFE_156_BLOCK_NEW,
        "new": SAFE_156_BLOCK_BAD_COMPLETED,
        "test": "tests.oss_parity.audit_safety_contract.SafetyContractTests."
                "test_SAFE_OSS_01_156_without_fileid_must_not_report_success",
        "expect": "SAFE-OSS-01: rejected 156 must not emit completed",
    },
    {
        "id": "NC-SAFE-06",
        "safe": True,
        "category": "环境差异归一化/缺传输仍 poll",
        "behavior": "OSS-09",
        "mutation": "safe 副本缺 OSS 传输时吞掉 ImportError 继续 poll 并报成功",
        "old": MISSING_OSS2_OLD,
        "new": "                pass",
        "test": "tests.oss_parity.test_oss_direct.DirectUploadTests."
                "test_OSS_09_missing_oss2_raises_install_hint",
        "expect": "OSS-09: missing OSS transport must not report success",
    },
    {
        "id": "NC-SAFE-07",
        "safe": True,
        "category": "环境差异归一化/错误文案失真",
        "behavior": "OSS-09",
        "mutation": "safe 副本缺 OSS 传输错误文案改为无关的 boom",
        "old": MISSING_OSS2_OLD,
        "new": MISSING_OSS2_NEW,
        "test": "tests.oss_parity.test_oss_direct.DirectUploadTests."
                "test_OSS_09_missing_oss2_raises_install_hint",
        "expect": "OSS-09: error must indicate missing OSS transport/SDK",
    },
]


# --------------------------------------------------------------------------- #
# copy + run helpers
# --------------------------------------------------------------------------- #
def make_copy() -> Path:
    root = Path(tempfile.mkdtemp(prefix="oss_parity_nc_"))
    shutil.copytree(
        REPO_ROOT / "guangyapan",
        root / "guangyapan",
        ignore=shutil.ignore_patterns("__pycache__", "*.pyc"),
    )
    return root


def patch_file(root: Path, filename: str, old: str, new: str):
    path = root / "guangyapan" / filename
    text = path.read_text(encoding="utf-8")
    count = text.count(old)
    if count != 1:
        raise RuntimeError(
            "mutation anchor must occur exactly once in %s, found %d: %r"
            % (filename, count, old[:120])
        )
    path.write_text(text.replace(old, new), encoding="utf-8")


def apply_safe_delivery(root: Path):
    patch_file(root, "client.py", SAFE_156_BLOCK_OLD, SAFE_156_BLOCK_NEW)
    patch_file(root, "client.py", SAFE_FLASH_BLOCK_OLD, SAFE_FLASH_BLOCK_NEW)


def run_unittest(test_path: str, module_root: Path | None, timeout: int = 180, safe: bool = False):
    env = dict(os.environ)
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    env["PYTHONIOENCODING"] = "utf-8"
    if module_root is not None:
        env["OSS_PARITY_MODULE_ROOT"] = str(module_root)
    else:
        env.pop("OSS_PARITY_MODULE_ROOT", None)
    if safe:
        env["OSS_PARITY_SAFE_DELIVERY"] = "1"
    else:
        env.pop("OSS_PARITY_SAFE_DELIVERY", None)
    proc = subprocess.run(
        [PY, "-m", "unittest", "-v", test_path],
        cwd=str(REPO_ROOT),
        env=env,
        capture_output=True,
        timeout=timeout,
    )
    output = (proc.stdout or b"").decode("utf-8", "replace") + (
        proc.stderr or b""
    ).decode("utf-8", "replace")
    return proc.returncode, output


def failed_test_names(output: str):
    names = []
    for line in output.splitlines():
        if line.startswith(("FAIL: ", "ERROR: ")):
            names.append(line.split(" ", 1)[1].split(" ")[0])
    return names


def run_control(case: dict):
    safe = bool(case.get("safe", False))
    record = {
        "id": case["id"],
        "category": case["category"],
        "behavior": case["behavior"],
        "mutation": case["mutation"],
        "test": case["test"],
        "expected_assertion": case["expect"],
        "target_mode": "safe-delivery" if safe else "legacy",
    }
    clean_root = make_copy()
    if safe:
        apply_safe_delivery(clean_root)
    try:
        rc_clean, out_clean = run_unittest(case["test"], clean_root, safe=safe)
        record["clean"] = {"returncode": rc_clean, "passed": rc_clean == 0}
        if rc_clean != 0:
            record["clean_tail"] = out_clean[-2000:]

        mutated_root = make_copy()
        try:
            if safe:
                apply_safe_delivery(mutated_root)
            patch_file(mutated_root, "client.py", case["old"], case["new"])
            rc_mut, out_mut = run_unittest(case["test"], mutated_root, safe=safe)
        finally:
            shutil.rmtree(mutated_root, ignore_errors=True)
        record["mutated"] = {
            "returncode": rc_mut,
            "failed_tests": failed_test_names(out_mut),
            "expected_fragment_found": case["expect"] in out_mut,
            "assertion_failure": "AssertionError" in out_mut and "FAIL:" in out_mut,
        }
        record["mutated_tail"] = out_mut[-2000:]

        restored_root = make_copy()
        if safe:
            apply_safe_delivery(restored_root)
        try:
            rc_rest, out_rest = run_unittest(case["test"], restored_root, safe=safe)
        finally:
            shutil.rmtree(restored_root, ignore_errors=True)
        record["restored"] = {"returncode": rc_rest, "passed": rc_rest == 0}
        if rc_rest != 0:
            record["restored_tail"] = out_rest[-2000:]
        record["hit"] = bool(
            rc_clean == 0
            and rc_mut != 0
            and record["mutated"]["expected_fragment_found"]
            and record["mutated"]["assertion_failure"]
            and rc_rest == 0
        )
    finally:
        shutil.rmtree(clean_root, ignore_errors=True)
    return record


def sha256_file(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--json-out", default=None)
    parser.add_argument("--only", default=None, help="single control id (e.g. NC-OSS-01)")
    args = parser.parse_args()

    controls = []
    for case in CONTROLS + SAFE_CONTROLS:
        if args.only and args.only not in ("all", case["id"]):
            continue
        result = run_control(case)
        controls.append(result)
        print(
            "%-12s %-24s hit=%s"
            % (result["id"], result["category"], result["hit"]),
            flush=True,
        )

    summary = {
        "hit": sum(1 for c in controls if c.get("hit")),
        "total": len(controls),
    }
    doc = {
        "baseline_commit": BASELINE_COMMIT,
        "approved_judge_base_commit": "ea99a052843a0e19ced299f93952ceddd186ba3e",
        "judge_update": "B13-approved safe-delivery/legacy-defect normalization",
        "working_head": subprocess.run(
            ["git", "rev-parse", "HEAD"], cwd=str(REPO_ROOT), capture_output=True, text=True
        ).stdout.strip(),
        "client_sha256": sha256_file(REPO_ROOT / "guangyapan" / "client.py"),
        "cli_sha256": sha256_file(REPO_ROOT / "cli.py"),
        "generated_at_utc": dt.datetime.now(dt.UTC).isoformat(),
        "python": sys.version.split()[0],
        "platform": sys.platform,
        "controls": controls,
        "summary": summary,
        "verdict": "ALL_CONTROLS_CAUGHT" if summary["hit"] == summary["total"] else "MISSED",
    }
    if args.json_out:
        out_path = Path(args.json_out)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(json.dumps(doc, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        print("wrote %s" % out_path)
    print("negative controls hit %d/%d" % (summary["hit"], summary["total"]))
    return 0 if summary["hit"] == summary["total"] else 1


if __name__ == "__main__":
    sys.exit(main())
