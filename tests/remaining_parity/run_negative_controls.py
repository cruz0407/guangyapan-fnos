"""Negative-control runner for the remaining-interface parity judge (D5).

Every control works on a disposable copy of ``main.py`` + ``guangyapan/`` in
the system temp directory.  The repository, tests, expected values and inputs
are never modified.  Three steps per control:

  1. clean copy             -> the matching test passes;
  2. copy + one injected bug -> the matching test fails (AssertionError);
  3. restored clean copy    -> the matching test passes again.

Run from the repository root:

    PYTHONIOENCODING=utf-8 PYTHONDONTWRITEBYTECODE=1 \\
        python tests/remaining_parity/run_negative_controls.py \\
        --json-out tests/remaining_parity/evidence/negative_control_results.json
"""

# ruff: noqa

import argparse
import datetime as dt
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]

CASES = [
    {
        "id": "NC-REM-01",
        "category": "LOG-03 tail limit",
        "file": "web_server.py",
        "mutation": "返回最早 N 条而非最新 N 条日志",
        "old": "            filtered = filtered[-lim:]",
        "new": "            filtered = filtered[:lim]",
        "test": ("tests.remaining_parity.test_local_http_contract."
                 "LocalHttpParityTest.test_LOG_01_03_logs_startup_filters_and_tail"),
        "expect": "LOG-03: limit must take the newest entries",
    },
    {
        "id": "NC-REM-02",
        "category": "FILE-17 suggestedName",
        "file": "web_server.py",
        "mutation": "冲突建议名从 (2) 开始而不是 (1)",
        "old": '                    candidate = f"{base} ({counter}){ext}"',
        "new": '                    candidate = f"{base}({counter}){ext}"',
        "test": ("tests.remaining_parity.test_local_http_contract."
                 "LocalHttpParityTest."
                 "test_FILE_10_17_fs_check_file_sanitize_and_suggestions"),
        "expect": "FILE-17: suggestion must be the first nonexistent increment",
    },
    {
        "id": "NC-REM-03",
        "category": "RATE-09 clamp",
        "file": "web_server.py",
        "mutation": "下载并发上限误钳制到 8",
        "old": "            val = max(1, min(16, int(limit)))",
        "new": "            val = max(1, min(8, int(limit)))",
        "test": ("tests.remaining_parity.test_local_http_contract."
                 "LocalHttpParityTest."
                 "test_CFG_13_RATE_10_11_settings_get_post_clamp_and_persist"),
        "expect": "RATE-09: POST download concurrency must clamp to 16",
    },
    {
        "id": "NC-REM-04",
        "category": "FILE-09 sort",
        "file": "web_server.py",
        "mutation": "目录列表降序排序",
        "old": '                folders.sort(key=lambda x: x["name"].lower())',
        "new": ('                folders.sort(key=lambda x: x["name"].lower(), '
                "reverse=True)"),
        "test": ("tests.remaining_parity.test_local_http_contract."
                 "LocalHttpParityTest."
                 "test_FILE_09_fs_browse_filters_sort_and_missing"),
        "expect": "FILE-09: folders must be sorted",
    },
    {
        "id": "NC-REM-05",
        "category": "OFF-05 deleteFile bool",
        "file": "client.py",
        "mutation": "delete_task 的 deleteFile 布尔值取反",
        "old": (
            '        return self._post("/cloudcollection/v2/delete_task", {\n'
            '            "taskIds": [task_id],\n'
            '            "deleteFile": bool(delete_file)\n'
            "        })"
        ),
        "new": (
            '        return self._post("/cloudcollection/v2/delete_task", {\n'
            '            "taskIds": [task_id],\n'
            '            "deleteFile": not bool(delete_file)\n'
            "        })"
        ),
        "test": ("tests.remaining_parity.test_cloud_file_offline_contract."
                 "CloudFileOfflineParityTest."
                 "test_OFF_02_04_resolve_magnet_torrent_controls"),
        "expect": "OFF-05: delete body must use taskIds list + deleteFile bool",
    },
    {
        "id": "NC-REM-06",
        "category": "OFF-11 excludeIndices",
        "file": "web_server.py",
        "mutation": "selected 标志把 excludeIndices 反向",
        "old": (
            '                                    "selected": (idx not in exclude_indices) if subfiles else True\n'
            "                                })\n"
            '                            title = bt_info.get("fileName") or bt_info.get("title") or "离线下载任务"'
        ),
        "new": (
            '                                    "selected": (idx in exclude_indices) if subfiles else True\n'
            "                                })\n"
            '                            title = bt_info.get("fileName") or bt_info.get("title") or "离线下载任务"'
        ),
        "test": ("tests.remaining_parity.test_cloud_file_offline_contract."
                 "CloudFileOfflineParityTest."
                 "test_OFF_02_04_resolve_magnet_torrent_controls"),
        "expect": "OFF-11: excludeIndices must clear selected flag",
    },
    {
        "id": "NC-REM-07",
        "category": "HTTP-13 gateway cache",
        "file": "web_server.py",
        "mutation": "STRM 直链缓存命中逻辑被禁用",
        "old": '            if entry and now < entry["expires_at"] and entry.get("url"):',
        "new": '            if False and entry and now < entry["expires_at"] and entry.get("url"):',
        "test": ("tests.remaining_parity.test_strm_contract.StrmParityTest."
                 "test_HTTP_13_14_16_STRM_gateway_redirect_cache_and_errors"),
        "expect": "HTTP-13: second request must hit the in-memory cache",
    },
    {
        "id": "NC-REM-09",
        "category": "HTTP-18 version cache",
        "file": "web_server.py",
        "mutation": "版本检查成功缓存命中逻辑失效",
        "old": "                if not force_refresh and cached_data and (now - cached_ts < ttl):",
        "new": "                if False and not force_refresh and cached_data and (now - cached_ts < ttl):",
        "test": ("tests.remaining_parity.test_version_upload_contract."
                 "VersionUploadParityTest."
                 "test_HTTP_18_version_check_update_fields_and_force_cache"),
        "expect": "HTTP-18: non-forced call must use the cached result",
    },
    {
        "id": "NC-REM-10",
        "category": "UP-01 upload token capacity",
        "file": "client.py",
        "mutation": "上传令牌请求 capacity 30 -> 20",
        "old": '            "capacity": 30,',
        "new": '            "capacity": 20,',
        "test": ("tests.remaining_parity.test_version_upload_contract."
                 "VersionUploadParityTest."
                 "test_UP_01_06_upload_nas_json_task_lifecycle_and_errors"),
        "expect": "UP-01: token request must use capacity 30",
    },
    {
        "id": "NC-REM-08",
        "category": "STRM-04 .strm content",
        "file": "web_server.py",
        "mutation": ".strm URL 误把 id/name 顺序对调",
        "old": '                    stream_url = f"{base_url}/strm/{enc_fid}/{enc_name}{proxy_q}"',
        "new": '                    stream_url = f"{base_url}/strm/{enc_name}/{enc_fid}{proxy_q}"',
        "test": ("tests.remaining_parity.test_strm_contract.StrmParityTest."
                 "test_STRM_03_04_05_sync_writes_strm_subtitles_and_clean_orphans"),
        "expect": "STRM-04: .strm content must be base_url/strm/id/name",
    },
]


def prepare_copy(root):
    target = Path(tempfile.mkdtemp(prefix="gyp-remaining-nc-"))
    shutil.copytree(REPO_ROOT / "guangyapan", target / "guangyapan")
    shutil.copy2(REPO_ROOT / "main.py", target / "main.py")
    os.makedirs(root, exist_ok=True)
    return target


def run_test(test_id, copy_dir, timeout=120):
    env = os.environ.copy()
    env.pop("REMAINING_TARGET_EXE", None)
    env.pop("REMAINING_TARGET_ARGS", None)
    env.pop("PARITY_TARGET_EXE", None)
    env.pop("PARITY_TARGET_ARGS", None)
    env["REMAINING_TARGET_CWD"] = str(copy_dir)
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
    return {
        "returncode": proc.returncode,
        "duration_ms": int((time.time() - started) * 1000),
        "output": proc.stdout + proc.stderr,
    }


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--json-out", default="")
    parser.add_argument("--only", default="", help="comma separated control ids")
    args = parser.parse_args()
    only = {item.strip() for item in args.only.split(",") if item.strip()}

    work_root = Path(tempfile.mkdtemp(prefix="gyp-remaining-nc-root-"))
    copy_dir = prepare_copy(work_root)
    results = []
    try:
        for case in CASES:
            if only and case["id"] not in only:
                continue
            path = copy_dir / "guangyapan" / case["file"]
            original = path.read_text(encoding="utf-8")
            occurrences = original.count(case["old"])
            use_first = bool(case.get("use_first"))
            record = {
                "id": case["id"],
                "category": case["category"],
                "mutation": case["mutation"],
                "file": case["file"],
                "test": case["test"],
                "expect": case["expect"],
                "occurrences": occurrences,
                "steps": [],
                "hit": False,
            }
            if (use_first and occurrences < 1) or (not use_first and occurrences != 1):
                record["error"] = f"mutation target matched {occurrences} times"
                results.append(record)
                continue
            try:
                clean1 = run_test(case["test"], copy_dir)
                record["steps"].append({"step": "clean_before",
                                        "returncode": clean1["returncode"],
                                        "duration_ms": clean1["duration_ms"]})
                mutated = original.replace(
                    case["old"], case["new"], 1 if use_first else -1
                )
                path.write_text(mutated, encoding="utf-8")
                broken = run_test(case["test"], copy_dir)
                record["steps"].append({"step": "injected",
                                        "returncode": broken["returncode"],
                                        "duration_ms": broken["duration_ms"]})
                path.write_text(original, encoding="utf-8")
                clean2 = run_test(case["test"], copy_dir)
                record["steps"].append({"step": "restored",
                                        "returncode": clean2["returncode"],
                                        "duration_ms": clean2["duration_ms"]})
                hit = (
                    clean1["returncode"] == 0
                    and broken["returncode"] != 0
                    and case["expect"] in broken["output"]
                    and clean2["returncode"] == 0
                )
                record["hit"] = hit
                if not hit:
                    record["failure_tail"] = broken["output"][-1200:]
            finally:
                path.write_text(original, encoding="utf-8")
            results.append(record)
    finally:
        shutil.rmtree(work_root, ignore_errors=True)
        shutil.rmtree(copy_dir, ignore_errors=True)

    summary = {
        "generated_at": dt.datetime.now(dt.timezone.utc).isoformat(),
        "total": len(results),
        "hits": sum(1 for item in results if item["hit"]),
        "all_hit": all(item["hit"] for item in results) and bool(results),
        "isolation": (
            "disposable temp copy of main.py+guangyapan/ only; "
            "repository/tests/expected values untouched; no real cloud/NAS"
        ),
        "results": results,
    }
    text = json.dumps(summary, ensure_ascii=False, indent=2)
    if args.json_out:
        out = Path(args.json_out)
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(text + "\n", encoding="utf-8")
    print(f"negative controls: {summary['hits']}/{summary['total']} hit")
    for item in results:
        print(f"  {item['id']}: {'HIT' if item['hit'] else 'MISS'} "
              f"({item['category']})")
    return 0 if summary["all_hit"] else 1


if __name__ == "__main__":
    raise SystemExit(main())