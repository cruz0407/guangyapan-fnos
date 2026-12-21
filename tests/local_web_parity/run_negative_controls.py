"""Negative-control runner for the D9 local Web / STRM parity judge.

Each control works on a disposable copy of ``main.py`` + ``guangyapan/`` in a
temp dir.  The repository, tests, expected values and inputs are never changed:

  1. clean copy              -> target test passes;
  2. copy + one injected bug -> target test fails with the expected message;
  3. restored clean copy     -> target test passes again.

Run from the repository root:

    PYTHONIOENCODING=utf-8 PYTHONDONTWRITEBYTECODE=1 \\
        python tests/local_web_parity/run_negative_controls.py \\
        --json-out tests/local_web_parity/evidence/negative_control_results.json
"""

# ruff: noqa

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
TEST_PREFIX = "tests.local_web_parity."

CASES = [
    {
        "id": "NC-D9-01",
        "category": "logs tail limit",
        "file": "web_server.py",
        "mutation": "日志 limit 取最早 N 条而非最新 N 条",
        "old": "            filtered = filtered[-lim:]",
        "new": "            filtered = filtered[:lim]",
        "test": TEST_PREFIX
        + "test_local_admin_contract.LocalAdminParityTest."
        "test_logs_filters_report_export_clear_and_file_mirror",
        "expect": "limit must keep the newest entries",
    },
    {
        "id": "NC-D9-02",
        "category": "check-file suggestion format",
        "file": "web_server.py",
        "mutation": "冲突建议名格式去掉空格",
        "old": '                    candidate = f"{base} ({counter}){ext}"',
        "new": '                    candidate = f"{base}({counter}){ext}"',
        "test": TEST_PREFIX
        + "test_local_admin_contract.LocalAdminParityTest."
        "test_fs_browse_check_file_and_mkdir_contract",
        "expect": "Movie (3).mkv",
    },
    {
        "id": "NC-D9-03",
        "category": "sanitize_fs_name colon",
        "file": "web_server.py",
        "mutation": "sanitize_fs_name 不再替换冒号",
        "old": "    cleaned = re.sub(r'[/\\\\:\\x00]', '_', name).strip()",
        "new": "    cleaned = re.sub(r'[/\\\\\\x00]', '_', name).strip()",
        "test": TEST_PREFIX
        + "test_local_admin_contract.LocalAdminParityTest."
        "test_fs_browse_check_file_and_mkdir_contract",
        "expect": "a_b_c_d.txt",
    },
    {
        "id": "NC-D9-04",
        "category": "browse user-space label",
        "file": "web_server.py",
        "mutation": "数字 >=1000 目录不再显示为用户空间",
        "old": '                                    disp_name = f"用户空间 ({disp_name})"',
        "new": "                                    disp_name = disp_name",
        "test": TEST_PREFIX
        + "test_local_admin_contract.LocalAdminParityTest."
        "test_fs_browse_check_file_and_mkdir_contract",
        "expect": "用户空间 (1000)",
    },
    {
        "id": "NC-D9-05",
        "category": "auth 401 no-store",
        "file": "web_server.py",
        "mutation": "_send_json 不再输出 Cache-Control: no-store",
        "old": '            self.send_header("Cache-Control", "no-store")',
        "new": '            self.send_header("Cache-Control", "public")',
        "test": TEST_PREFIX
        + "test_local_admin_contract.LocalAdminParityTest."
        "test_auth_401_no_store_all_seven_routes_and_no_side_effects",
        "expect": "401 must carry Cache-Control no-store",
    },
    {
        "id": "NC-D9-06",
        "category": "auth bypass",
        "file": "web_server.py",
        "mutation": "_require_web_auth 恒返回 True（跳过密码校验）",
        "old": (
            "    def _require_web_auth(self, path: str, query: dict = None, "
            "is_post: bool = False, content_length: int = 0) -> bool:\n"
            "        if not self.app.is_web_password_enabled():\n"
            "            return True"
        ),
        "new": (
            "    def _require_web_auth(self, path: str, query: dict = None, "
            "is_post: bool = False, content_length: int = 0) -> bool:\n"
            "        return True\n"
            "        if not self.app.is_web_password_enabled():\n"
            "            return True"
        ),
        "test": TEST_PREFIX
        + "test_local_admin_contract.LocalAdminParityTest."
        "test_auth_401_no_store_all_seven_routes_and_no_side_effects",
        "expect": "401",
    },
    {
        "id": "NC-D9-07",
        "category": "logs report prefix",
        "file": "web_server.py",
        "mutation": "前端日志不再加 🌐 [Web 前端] 前缀",
        "old": '                self.app.log(lvl, cat, f"🌐 [Web 前端] {msg}", det)',
        "new": "                self.app.log(lvl, cat, str(msg), det)",
        "test": TEST_PREFIX
        + "test_local_admin_contract.LocalAdminParityTest."
        "test_logs_filters_report_export_clear_and_file_mirror",
        "expect": "Web 前端",
    },
    {
        "id": "NC-D9-08",
        "category": "logs export filename",
        "file": "web_server.py",
        "mutation": "导出附件文件名固定为 logs.txt",
        "old": (
            '            self.send_header("Content-Disposition", '
            'f\'attachment; filename="guangyapan_logs_{time.strftime("%Y%m%d_%H%M%S")}.txt"\')'
        ),
        "new": (
            '            self.send_header("Content-Disposition", '
            '\'attachment; filename="logs.txt"\')'
        ),
        "test": TEST_PREFIX
        + "test_local_admin_contract.LocalAdminParityTest."
        "test_logs_filters_report_export_clear_and_file_mirror",
        "expect": "guangyapan_logs_",
    },
    {
        "id": "NC-D9-09",
        "category": "check-file traversal sanitize",
        "file": "web_server.py",
        "mutation": "check-file 不再清洗 fileName（允许 ../ 拼接）",
        "old": '            file_name = sanitize_fs_name(query.get("fileName", [""])[0].strip())',
        "new": '            file_name = query.get("fileName", [""])[0].strip()',
        "test": TEST_PREFIX
        + "test_local_admin_contract.LocalAdminParityTest."
        "test_path_traversal_and_symlink_escape_behaviour",
        "expect": ".._escape.txt",
    },
    {
        "id": "NC-D9-10",
        "category": "STRM output_dir normalization",
        "file": "web_server.py",
        "mutation": "STRM 保存配置不再去掉 output_dir 尾部斜杠",
        "old": (
            '            self.strm_config["output_dir"] = '
            'str(new_cfg["output_dir"]).strip().rstrip("/\\\\").replace("\\\\", "/")'
        ),
        "new": (
            '            self.strm_config["output_dir"] = '
            'str(new_cfg["output_dir"]).strip().replace("\\\\", "/")'
        ),
        "test": TEST_PREFIX
        + "test_strm_local.StrmLocalHttpParityTest."
        "test_strm_config_status_merge_persist_and_disable_safety",
        "expect": "strm-out",
    },
    {
        "id": "NC-D9-11",
        "category": "STRM clear-files volume guard",
        "file": "web_server.py",
        "mutation": "clear-files 跳过 /volN 存储卷校验",
        "old": (
            '        if len(parts) < 3 or not parts[0].startswith("vol") or '
            "not parts[0][3:].isdigit():"
        ),
        "new": (
            '        if False and (len(parts) < 3 or not parts[0].startswith("vol") '
            "or not parts[0][3:].isdigit()):"
        ),
        "test": TEST_PREFIX
        + "test_strm_local.StrmLocalHttpParityTest."
        "test_strm_gateway_missing_fileid_clear_cache_and_volume_guard",
        "expect": "non-/volN output dir must be refused",
    },
    {
        "id": "NC-D9-12",
        "category": "mkdir empty path status",
        "file": "web_server.py",
        "mutation": "mkdir 空路径返回 200 而不是 400",
        "old": '                    self._send_json({"error": "Empty path"}, 400)',
        "new": '                    self._send_json({"error": "Empty path"}, 200)',
        "test": TEST_PREFIX
        + "test_local_admin_contract.LocalAdminParityTest."
        "test_fs_browse_check_file_and_mkdir_contract",
        "expect": "200 != 400",
    },
]


def prepare_copy():
    target = Path(tempfile.mkdtemp(prefix="gyp-d9-nc-"))
    shutil.copytree(REPO_ROOT / "guangyapan", target / "guangyapan")
    shutil.copy2(REPO_ROOT / "main.py", target / "main.py")
    return target


def run_test(test_id, copy_dir, timeout=120):
    env = os.environ.copy()
    for key in (
        "LOCAL_WEB_TARGET_EXE",
        "LOCAL_WEB_TARGET_ARGS",
        "REMAINING_TARGET_EXE",
        "REMAINING_TARGET_ARGS",
        "PARITY_TARGET_EXE",
        "PARITY_TARGET_ARGS",
    ):
        env.pop(key, None)
    env["LOCAL_WEB_TARGET_CWD"] = str(copy_dir)
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    env["PYTHONIOENCODING"] = "utf-8"
    env["PYTHONPATH"] = str(REPO_ROOT) + os.pathsep + env.get("PYTHONPATH", "")
    started = time.time()
    proc = subprocess.run(
        [sys.executable, "-m", "unittest", test_id, "-v"],
        cwd=str(REPO_ROOT),
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=timeout,
    )
    return proc.returncode, proc.stdout + proc.stderr, time.time() - started


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--json-out")
    parser.add_argument("--only", default="")
    args = parser.parse_args()
    selected = [
        case for case in CASES if not args.only or case["id"] in args.only.split(",")
    ]
    copy_dir = prepare_copy()
    original = (copy_dir / "guangyapan" / "web_server.py").read_text(encoding="utf-8")
    results = []
    ok = True
    try:
        for case in selected:
            path = copy_dir / "guangyapan" / case["file"]
            path.write_text(original, encoding="utf-8")
            clean_rc, clean_out, clean_secs = run_test(case["test"], copy_dir)
            original_text = original
            if case["old"] not in original_text:
                result = {
                    "id": case["id"],
                    "category": case["category"],
                    "mutation": case["mutation"],
                    "clean_passed": clean_rc == 0,
                    "mutated_failed": False,
                    "restored_passed": False,
                    "error": "mutation anchor not found",
                    "seconds": round(clean_secs, 2),
                }
                results.append(result)
                ok = False
                print(f"{case['id']} ERROR: mutation anchor not found")
                continue
            mutated_text = original_text.replace(case["old"], case["new"], 1)
            path.write_text(mutated_text, encoding="utf-8")
            mut_rc, mut_out, mut_secs = run_test(case["test"], copy_dir)
            hit = mut_rc != 0 and case["expect"] in mut_out
            path.write_text(original_text, encoding="utf-8")
            rest_rc, _rest_out, rest_secs = run_test(case["test"], copy_dir)
            passed = clean_rc == 0 and hit and rest_rc == 0
            ok = ok and passed
            result = {
                "id": case["id"],
                "category": case["category"],
                "mutation": case["mutation"],
                "clean_passed": clean_rc == 0,
                "mutated_failed": mut_rc != 0,
                "expected_message_hit": hit,
                "restored_passed": rest_rc == 0,
                "seconds": round(clean_secs + mut_secs + rest_secs, 2),
            }
            results.append(result)
            print(
                f"{case['id']} clean={clean_rc == 0} failed={mut_rc != 0} "
                f"hit={hit} restored={rest_rc == 0}"
            )
    finally:
        shutil.rmtree(copy_dir, ignore_errors=True)
    summary = {
        "total": len(results),
        "hit": sum(
            1
            for item in results
            if item.get("clean_passed")
            and item.get("mutated_failed")
            and item.get("expected_message_hit", True)
            and item.get("restored_passed")
        ),
        "controls": results,
        "all_passed": ok,
    }
    if args.json_out:
        out = Path(args.json_out)
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(json.dumps(summary, ensure_ascii=False, indent=2), encoding="utf-8")
    print(json.dumps({k: v for k, v in summary.items() if k != "controls"}, ensure_ascii=False))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())