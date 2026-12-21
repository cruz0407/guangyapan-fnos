"""Exploratory probes for D10 findings not covered by the parity assertions."""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, S105, S603

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from harness import (  # noqa: E402
    AuditFakeCloud,
    ProxyGuard,
    cloud_env,
    free_port,
    run_cli,
    target_kind,
)

TOKEN = "SECRET-CLI-ACCESS-TOKEN-XYZ"
REFRESH = "SECRET-CLI-REFRESH-TOKEN-XYZ"


def new_tmp():
    return tempfile.mkdtemp(prefix="gyp-d10-probe-")


def write_config(tmp):
    path = os.path.join(tmp, "config.json")
    with open(path, "w", encoding="utf-8") as handle:
        json.dump(
            {
                "access_token": TOKEN,
                "refresh_token": REFRESH,
                "sub": "user-1",
                "expires_at": 4102444800,
                "download_dir": os.path.join(tmp, "downloads").replace("\\", "/"),
            },
            handle,
        )
    return path


def clean(result):
    return {
        "returncode": result.returncode,
        "stdout": result.stdout[:2000],
        "stderr": result.stderr[:2000],
    }


def probe_no_ca_error_text():
    tmp = new_tmp()
    guard = ProxyGuard().start()
    try:
        result = run_cli(
            ["list"], tmp, guard, extra_env={"CONFIG_PATH": write_config(tmp)}
        )
        return {
            "result": clean(result),
            "guard_requests": guard.snapshot(),
            "config_created": os.path.isfile(os.path.join(tmp, "config.json")),
        }
    finally:
        guard.stop()
        shutil.rmtree(tmp, ignore_errors=True)


def probe_error_secret_echo():
    tmp = new_tmp()
    cloud = AuditFakeCloud()
    try:
        cloud.file_list_error = f"upstream echoed {TOKEN} and {REFRESH}"
        env = cloud_env(cloud)
        env["CONFIG_PATH"] = write_config(tmp)
        result = run_cli(["list"], tmp, guard=None, extra_env=env)
        leaked = TOKEN in result.stdout or TOKEN in result.stderr or REFRESH in result.stderr
        return {"result": clean(result), "secret_leaked_in_output": leaked}
    finally:
        cloud.stop()
        shutil.rmtree(tmp, ignore_errors=True)


def probe_float_json_numbers():
    tmp = new_tmp()
    cloud = AuditFakeCloud()
    try:
        cloud.tasks = [
            {"taskId": "ct-float", "status": 2, "progress": 100.0, "fileName": "FloatDone.mp4"}
        ]
        cloud.folders = {
            "": [{"fileId": "d-float", "fileName": "FloatDir", "resType": 2.0, "fileSize": 0}]
        }
        env = cloud_env(cloud)
        env["CONFIG_PATH"] = write_config(tmp)
        tasks = run_cli(["tasks"], tmp, guard=None, extra_env=env)
        listed = run_cli(["list"], tmp, guard=None, extra_env=env)
        return {
            "tasks": clean(tasks),
            "list": clean(listed),
            "tasks_reports_completed": "已完成" in tasks.stdout,
            "list_reports_directory": "目录" in listed.stdout,
        }
    finally:
        cloud.stop()
        shutil.rmtree(tmp, ignore_errors=True)


def probe_download_existing_and_default():
    tmp = new_tmp()
    work = os.path.join(tmp, "work")
    os.makedirs(work)
    cloud = AuditFakeCloud()
    try:
        cloud.download_files = {"f1": b"NEW-BYTES"}
        env = cloud_env(cloud)
        env["CONFIG_PATH"] = write_config(tmp)
        existing = os.path.join(work, "existing.bin")
        with open(existing, "wb") as handle:
            handle.write(b"OLD-BYTES-LONGER")
        replaced = run_cli(
            ["download", "f1", "-o", existing], tmp, guard=None, extra_env=env, cwd=work
        )
        with open(existing, "rb") as handle:
            after = handle.read()
        default = run_cli(["download", "f1"], tmp, guard=None, extra_env=env, cwd=work)
        default_path = os.path.join(work, "download_f1")
        return {
            "existing_result": clean(replaced),
            "existing_after": after.decode("ascii", "replace"),
            "default_result": clean(default),
            "default_file_exists": os.path.isfile(default_path),
        }
    finally:
        cloud.stop()
        shutil.rmtree(tmp, ignore_errors=True)


def probe_download_http_404():
    tmp = new_tmp()
    work = os.path.join(tmp, "work")
    os.makedirs(work)
    cloud = AuditFakeCloud()
    try:
        cloud.download_files = {}
        env = cloud_env(cloud)
        env["CONFIG_PATH"] = write_config(tmp)
        outdir = os.path.join(work, "dl")
        os.makedirs(outdir)
        result = run_cli(
            ["download", "f1", "-o", outdir], tmp, guard=None, extra_env=env, cwd=work
        )
        leftovers = sorted(os.listdir(outdir))
        return {
            "result": clean(result),
            "output_dir_entries": leftovers,
            "download_requests": len(cloud.download_requests),
        }
    finally:
        cloud.stop()
        shutil.rmtree(tmp, ignore_errors=True)


def probe_torrent_directory():
    tmp = new_tmp()
    work = os.path.join(tmp, "work")
    os.makedirs(work)
    cloud = AuditFakeCloud()
    try:
        env = cloud_env(cloud)
        env["CONFIG_PATH"] = write_config(tmp)
        folder = os.path.join(work, "adir")
        os.makedirs(folder)
        result = run_cli(["torrent", folder], tmp, guard=None, extra_env=env, cwd=work)
        return {"result": clean(result), "cloud_requests": len(cloud.snapshot())}
    finally:
        cloud.stop()
        shutil.rmtree(tmp, ignore_errors=True)


def probe_invalid_port_range():
    tmp = new_tmp()
    guard = ProxyGuard().start()
    try:
        result = run_cli(
            ["server", "-p", "65536"],
            tmp,
            guard,
            extra_env={"CONFIG_PATH": write_config(tmp)},
            timeout=8,
        )
        return {"result": clean(result)}
    except subprocess.TimeoutExpired:
        return {"result": {"timeout": True}}
    finally:
        guard.stop()
        shutil.rmtree(tmp, ignore_errors=True)


def probe_invalid_port_env_rust_only():
    if target_kind() != "rust":
        return {"skipped": "legacy no-subcommand server would listen on 8998"}
    tmp = new_tmp()
    guard = ProxyGuard().start()
    try:
        port = free_port()
        result = run_cli(
            [],
            tmp,
            guard,
            extra_env={
                "PORT": "not-a-number",
                "CONFIG_PATH": write_config(tmp),
            },
            timeout=8,
        )
        return {"result": clean(result), "port": port}
    finally:
        guard.stop()
        shutil.rmtree(tmp, ignore_errors=True)


def probe_upload_token_error():
    tmp = new_tmp()
    work = os.path.join(tmp, "work")
    os.makedirs(work)
    cloud = AuditFakeCloud()
    try:
        local = os.path.join(work, "f.bin")
        with open(local, "wb") as handle:
            handle.write(b"abc")
        cloud.upload_token_code = 401
        cloud.upload_token_msg = "token denied"
        env = cloud_env(cloud)
        env["CONFIG_PATH"] = write_config(tmp)
        result = run_cli(["upload", local], tmp, guard=None, extra_env=env, cwd=work)
        return {
            "result": clean(result),
            "cloud_requests": len(cloud.snapshot()),
        }
    finally:
        cloud.stop()
        shutil.rmtree(tmp, ignore_errors=True)


PROBES = {
    "ERR-DEBUG-01": probe_no_ca_error_text,
    "SEC-SECRET-01": probe_error_secret_echo,
    "NUM-FLOAT-01": probe_float_json_numbers,
    "DL-EXISTING-01": probe_download_existing_and_default,
    "DL-HTTP404-01": probe_download_http_404,
    "TORRENT-DIR-01": probe_torrent_directory,
    "PORT-RANGE-01": probe_invalid_port_range,
    "PORT-ENV-01": probe_invalid_port_env_rust_only,
    "UPLOAD-TOKEN-ERR-01": probe_upload_token_error,
}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--json-out", required=True)
    args = parser.parse_args()
    report = {"target": target_kind(), "probes": {}}
    for key, fn in PROBES.items():
        try:
            report["probes"][key] = fn()
        except Exception as exc:  # noqa: BLE001
            report["probes"][key] = {"probe_error": repr(exc)}
    Path(args.json_out).write_text(
        json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )
    print(json.dumps(report, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
