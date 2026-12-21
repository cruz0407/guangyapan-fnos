"""D10 audit runner: Rust CLI suite, sealed legacy baseline, negative controls."""

# ruff: noqa: S104, S108, S110, SIM105, SIM117, BLE001, S603

import argparse
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
AUDIT_DIR = REPO_ROOT / "tests" / "cli_audit"

TEST_IDS = {
    "AUDIT-HELP-02": "tests.cli_audit.test_public.PublicEntryAuditTest.test_AUDIT_HELP_02_all_subcommands",
    "AUDIT-ARG-01": "tests.cli_audit.test_public.PublicEntryAuditTest.test_AUDIT_ARG_01_unknown_subcommand",
    "AUDIT-CFG-01": "tests.cli_audit.test_public.PublicEntryAuditTest.test_AUDIT_CFG_01_explicit_config_wins_over_env",
    "AUDIT-EXT-02": "tests.cli_audit.test_external.ExternalCommandAuditTest.test_AUDIT_EXT_02_list",
    "AUDIT-EXT-03": "tests.cli_audit.test_external.ExternalCommandAuditTest.test_AUDIT_EXT_03_tasks",
    "AUDIT-EXT-04": "tests.cli_audit.test_external.ExternalCommandAuditTest.test_AUDIT_EXT_04_magnet",
    "AUDIT-EXT-05": "tests.cli_audit.test_external.ExternalCommandAuditTest.test_AUDIT_EXT_05_torrent",
    "AUDIT-EXT-06": "tests.cli_audit.test_external.ExternalCommandAuditTest.test_AUDIT_EXT_06_download_success_and_missing_url",
    "AUDIT-EXT-07": "tests.cli_audit.test_external.ExternalCommandAuditTest.test_AUDIT_EXT_07_upload_flash_missing_and_non_flash",
    "AUDIT-EXT-08": "tests.cli_audit.test_external.ExternalCommandAuditTest.test_AUDIT_EXT_08_mkdir",
}


def mutate_help(root):
    path = root / "cli.py"
    text = path.read_text(encoding="utf-8")
    old = '    p_server.add_argument("-p", "--port", type=int, default=8998, help="监听端口 (默认 8998)")'
    new = '    p_server.add_argument("--listen", type=int, default=8998)'
    if old not in text:
        raise RuntimeError("help anchor missing")
    path.write_text(text.replace(old, new, 1), encoding="utf-8")


def mutate_arg_errors(root):
    path = root / "cli.py"
    text = path.read_text(encoding="utf-8")
    old = "def main():\n    parser = argparse.ArgumentParser("
    new = (
        "def main():\n"
        "    argparse.ArgumentParser.error = lambda self, message: sys.exit(0)\n"
        "    parser = argparse.ArgumentParser("
    )
    if old not in text:
        raise RuntimeError("arg anchor missing")
    path.write_text(text.replace(old, new, 1), encoding="utf-8")


def mutate_list_empty(root):
    path = root / "cli.py"
    text = path.read_text(encoding="utf-8")
    old = '        files = res.get("list", [])\n'
    if old not in text:
        raise RuntimeError("list anchor missing")
    path.write_text(text.replace(old, "        files = []\n", 1), encoding="utf-8")


def mutate_tasks_empty(root):
    path = root / "cli.py"
    text = path.read_text(encoding="utf-8")
    old = '        tasks = res.get("list", [])\n'
    if old not in text:
        raise RuntimeError("tasks anchor missing")
    path.write_text(text.replace(old, "        tasks = []\n", 1), encoding="utf-8")


def mutate_magnet_output(root):
    path = root / "cli.py"
    text = path.read_text(encoding="utf-8")
    old = '            print(f"✅ 磁链任务已创建! TaskID: {res[\'data\'][\'taskId\']}")'
    if old not in text:
        raise RuntimeError("magnet anchor missing")
    path.write_text(text.replace(old, '            print("MUTATED-MAGNET")', 1), encoding="utf-8")


def mutate_torrent_output(root):
    path = root / "cli.py"
    text = path.read_text(encoding="utf-8")
    old = '            print(f"✅ BT种子任务已创建! TaskID: {res[\'data\'][\'taskId\']}")'
    if old not in text:
        raise RuntimeError("torrent anchor missing")
    path.write_text(text.replace(old, '            print("MUTATED-TORRENT")', 1), encoding="utf-8")


def mutate_skip_download(root):
    path = root / "cli.py"
    text = path.read_text(encoding="utf-8")
    old = '        ok = downloader.download(signed_url, out, lambda p: print("进度:", p))'
    if old not in text:
        raise RuntimeError("download anchor missing")
    path.write_text(text.replace(old, "        ok = True", 1), encoding="utf-8")


def mutate_upload_progress(root):
    path = root / "cli.py"
    text = path.read_text(encoding="utf-8")
    old = '                print(f"[1/3] 哈希计算完成 (GCID/CID)")'
    if old not in text:
        raise RuntimeError("upload anchor missing")
    path.write_text(text.replace(old, '                print("MUTATED-UPLOAD")', 1), encoding="utf-8")


def mutate_mkdir_success(root):
    path = root / "cli.py"
    text = path.read_text(encoding="utf-8")
    old = '        if code == 0 or res.get("msg") == "success":'
    if old not in text:
        raise RuntimeError("mkdir anchor missing")
    path.write_text(text.replace(old, "        if False:", 1), encoding="utf-8")


def mutate_config_priority(root):
    path = root / "cli.py"
    text = path.read_text(encoding="utf-8")
    old = '        config = getattr(args, "config", "config.json")\n'
    if old not in text:
        raise RuntimeError("config anchor missing")
    path.write_text(text.replace(old, '        config = "config.json"\n', 1), encoding="utf-8")


CONTROLS = [
    ("help", "AUDIT-HELP-02", mutate_help, "AUDIT-HELP-02: server missing -p"),
    ("argument-errors", "AUDIT-ARG-01", mutate_arg_errors, "AUDIT-ARG-01: must exit 2"),
    (
        "config-priority",
        "AUDIT-CFG-01",
        mutate_config_priority,
        "AUDIT-CFG-01: explicit -c config path must win over CONFIG_PATH",
    ),
    ("list", "AUDIT-EXT-02", mutate_list_empty, "AUDIT-EXT-02: stdout missing '文件总数: 2'"),
    ("tasks", "AUDIT-EXT-03", mutate_tasks_empty, "AUDIT-EXT-03: stdout missing 'ct-9'"),
    ("magnet", "AUDIT-EXT-04", mutate_magnet_output, "AUDIT-EXT-04: missing TaskID"),
    ("torrent", "AUDIT-EXT-05", mutate_torrent_output, "AUDIT-EXT-05: missing TaskID"),
    ("download", "AUDIT-EXT-06", mutate_skip_download, "AUDIT-EXT-06: output file missing"),
    (
        "upload",
        "AUDIT-EXT-07",
        mutate_upload_progress,
        "AUDIT-EXT-07: stdout missing '[1/3] 哈希计算完成 (GCID/CID)'",
    ),
    ("mkdir", "AUDIT-EXT-08", mutate_mkdir_success, "AUDIT-EXT-08: missing success line"),
]


def run(cmd, env=None, timeout=240):
    proc = subprocess.run(
        cmd,
        cwd=REPO_ROOT,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=timeout,
    )
    return proc.returncode, proc.stdout


def sanitize(text, extra=()):
    text = str(text).replace(str(REPO_ROOT), "<REPO>").replace(REPO_ROOT.as_posix(), "<REPO>")
    text = re.sub(
        r"C:[\\/]+Users[\\/]+CRUZ[\\/]+AppData[\\/]+Local[\\/]+Temp[\\/]+gyp-d10-[A-Za-z0-9_-]+",
        "<TMP>",
        text,
        flags=re.IGNORECASE,
    )
    text = re.sub(
        r"C:[\\/]+Users[\\/]+CRUZ[\\/]+AppData[\\/]+Local[\\/]+Programs[\\/]+Python[^\s\"']*",
        "<PYTHON>",
        text,
        flags=re.IGNORECASE,
    )
    text = re.sub(r"C:[\\/]+Users[\\/]+CRUZ", "<HOME>", text, flags=re.IGNORECASE)
    text = text.replace("SECRET-CLI-ACCESS-TOKEN-XYZ", "<TEST-ACCESS-TOKEN>")
    text = text.replace("SECRET-CLI-REFRESH-TOKEN-XYZ", "<TEST-REFRESH-TOKEN>")
    for value in extra:
        if value:
            text = text.replace(str(value), "<TMP>")
            text = text.replace(str(value).replace("\\", "/"), "<TMP>")
    return text

def git(*args):
    code, out = run(["git", *args])
    if code != 0:
        raise RuntimeError(f"git {' '.join(args)} failed: {out}")
    return out.strip()


def export_baseline(dest):
    proc = subprocess.run(
        ["git", "archive", "a422a06"], cwd=REPO_ROOT, capture_output=True, check=True
    )
    with tarfile.open(fileobj=io.BytesIO(proc.stdout)) as archive:
        archive.extractall(dest, filter="data")


def run_suite(target, legacy_dir=None):
    env = os.environ.copy()
    env["AUDIT_TARGET"] = target
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    env["PYTHONIOENCODING"] = "utf-8"
    if legacy_dir:
        env["AUDIT_LEGACY_DIR"] = str(legacy_dir)
    else:
        env.pop("AUDIT_LEGACY_DIR", None)
    code, out = run(
        [sys.executable, "-m", "unittest", "discover", "-s", "tests/cli_audit", "-p", "test_*.py", "-v"],
        env=env,
        timeout=300,
    )
    match = re.search(r"Ran (\d+) tests?", out)
    count = int(match.group(1)) if match else 0
    passed = code == 0
    return {"returncode": code, "tests": count, "passed": passed, "output": out}


def run_single(test_id, legacy_dir):
    env = os.environ.copy()
    env["AUDIT_TARGET"] = "legacy"
    env["AUDIT_LEGACY_DIR"] = str(legacy_dir)
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    env["PYTHONIOENCODING"] = "utf-8"
    return run([sys.executable, "-m", "unittest", TEST_IDS[test_id], "-v"], env=env, timeout=120)


def run_probe(target, legacy_dir, out_path):
    env = os.environ.copy()
    env["AUDIT_TARGET"] = target
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    env["PYTHONIOENCODING"] = "utf-8"
    if legacy_dir:
        env["AUDIT_LEGACY_DIR"] = str(legacy_dir)
    else:
        env.pop("AUDIT_LEGACY_DIR", None)
    code, out = run(
        [sys.executable, "tests/cli_audit/probe_findings.py", "--json-out", str(out_path)],
        env=env,
        timeout=180,
    )
    return {"returncode": code, "output": out}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--json-out", required=True)
    parser.add_argument("--evidence-dir", default=str(AUDIT_DIR / "evidence"))
    parser.add_argument("--skip-build", action="store_true")
    args = parser.parse_args()
    evidence = Path(args.evidence_dir)
    evidence.mkdir(parents=True, exist_ok=True)

    shas = {
        "head": git("rev-parse", "HEAD"),
        "origin_main": git("rev-parse", "origin/main"),
        "legacy_baseline": git("rev-parse", "a422a06"),
        "c14": git("rev-parse", "4a81fc9"),
        "b8_first": git("rev-parse", "02fd08d"),
        "b8_external": git("rev-parse", "be5b5e1"),
        "branch": git("branch", "--show-current"),
        "status": git("status", "--porcelain"),
    }
    build = {"skipped": args.skip_build}
    if not args.skip_build:
        code, out = run(["cargo", "build", "--locked"], timeout=300)
        build = {"returncode": code, "ok": code == 0, "tail": sanitize(out[-2000:])}
        if code != 0:
            raise RuntimeError("cargo build failed")

    baseline_root = Path(tempfile.mkdtemp(prefix="gyp-d10-baseline-"))
    try:
        export_baseline(baseline_root)
        rust = run_suite("rust")
        legacy = run_suite("legacy", baseline_root)
        (evidence / "rust_suite.out").write_text(
            sanitize(rust.pop("output"), [baseline_root]) + "\n", encoding="utf-8"
        )
        (evidence / "legacy_suite.out").write_text(
            sanitize(legacy.pop("output"), [baseline_root]) + "\n", encoding="utf-8"
        )

        rust_probe = run_probe("rust", None, evidence / "probe_rust.json")
        legacy_probe = run_probe("legacy", baseline_root, evidence / "probe_legacy.json")
        for probe_path in (evidence / "probe_rust.json", evidence / "probe_legacy.json"):
            probe_path.write_text(
                sanitize(probe_path.read_text(encoding="utf-8"), [baseline_root]) + "\n",
                encoding="utf-8",
            )
        probes = {
            "rust": {k: v for k, v in rust_probe.items() if k != "output"},
            "legacy": {k: v for k, v in legacy_probe.items() if k != "output"},
        }

        control_results = []
        for category, test_id, mutator, expected in CONTROLS:
            copy_root = Path(tempfile.mkdtemp(prefix="gyp-d10-control-"))
            try:
                shutil.copytree(baseline_root, copy_root, dirs_exist_ok=True)
                original = (copy_root / "cli.py").read_bytes()
                mutator(copy_root)
                code, out = run_single(test_id, copy_root)
                mutated_failed = code != 0
                hit = expected in out
                (copy_root / "cli.py").write_bytes(original)
                restore_code, restore_out = run_single(test_id, copy_root)
                restored = restore_code == 0
                control_results.append(
                    {
                        "category": category,
                        "behavior": test_id,
                        "mutation": mutator.__name__,
                        "expected_assertion_hit": hit,
                        "expected_substring": expected,
                        "mutated_returncode": code,
                        "mutated_failed": mutated_failed,
                        "restored_passed": restored,
                        "verdict": "CAUGHT" if mutated_failed and hit and restored else "MISSED",
                        "mutated_output_tail": sanitize(out[-1200:], [copy_root, baseline_root]),
                        "restore_output_tail": sanitize(restore_out[-400:], [copy_root, baseline_root]),
                    }
                )
            finally:
                shutil.rmtree(copy_root, ignore_errors=True)

        controls_summary = {
            "total": len(control_results),
            "caught": sum(1 for c in control_results if c["verdict"] == "CAUGHT"),
            "missed": sum(1 for c in control_results if c["verdict"] != "CAUGHT"),
            "controls": control_results,
        }
        (evidence / "negative_controls.json").write_text(
            json.dumps(controls_summary, ensure_ascii=False, indent=2) + "\n",
            encoding="utf-8",
        )

        summary = {
            "shas": shas,
            "build": build,
            "rust_suite": rust,
            "legacy_suite": legacy,
            "probes": probes,
            "negative_controls": {
                "total": controls_summary["total"],
                "caught": controls_summary["caught"],
                "missed": controls_summary["missed"],
            },
        }
        summary_text = json.dumps(summary, ensure_ascii=False, indent=2) + "\n"
        Path(args.json_out).write_text(summary_text, encoding="utf-8")
        (evidence / "summary.json").write_text(sanitize(summary_text), encoding="utf-8")
        print(json.dumps(summary, ensure_ascii=False, indent=2))
        if not rust["passed"] or not legacy["passed"] or controls_summary["missed"]:
            sys.exit(1)
    finally:
        shutil.rmtree(baseline_root, ignore_errors=True)


if __name__ == "__main__":
    main()
