"""Run the B4 frozen download judge against the C7 Rust download module.

The C7 module (``src/download/mod.rs``) is read from a git commit with
``git archive`` into a throw-away temp crate; the repository/branch is never
modified.  The judge's OWN minimal JSON-lines bridge (``BRIDGE_RS`` below) is
compiled in release mode against ``gosh-dl 0.7.0`` and exposed through
``DOWNLOAD_PARITY_ENGINE_CMD`` (JSON-lines stdin protocol of
``adapters.EngineCommandTarget``).

Run from the repository root:

    PYTHONDONTWRITEBYTECODE=1 python tests/download_parity/run_c7_isolated.py \\
        --repo ../molly --commit c67dbf2 \\
        --out tests/download_parity/evidence/c7_c67dbf2_verification.out \\
        --json-out tests/download_parity/evidence/c7_c67dbf2_summary.json

Expected verdict: E-01..E09, E-R1, Q-01..Q08 pass; E-R2 engine-command passes
while E-R2 legacy-builtin fails (LEGACY-DEFECT-01, known legacy baseline).
Every other failure/skip is a real deviation and is reported as such.
"""

# ruff: noqa: S104, S108, S110, SIM105, SIM117, BLE001, S603, S324, UP031

import argparse
import datetime as dt
import hashlib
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
from typing import Any

HERE = Path(__file__).resolve().parent
REPO_ROOT = HERE.parents[1]
PY = sys.executable

CRATE_TOML = """[package]
name = "c7-bridge-crate"
version = "0.1.0"
edition = "2024"
publish = false

[lib]
name = "gp_c7"
path = "src/lib.rs"

[[bin]]
name = "c7-bridge"
path = "src/main.rs"

[dependencies]
gosh-dl = { version = "=0.7.0", default-features = false, features = ["http"] }
reqwest = { version = "0.13.5", default-features = false, features = ["rustls", "stream"] }
tokio = { version = "1", features = ["full"] }
tokio-util = "0.7"
thiserror = "2"
tempfile = "3"
serde_json = "1"
getrandom = "0.3"
httpdate = "1"
"""

LIB_RS = "pub mod download;\n"

BRIDGE_RS = r'''
//! Judge-owned minimal JSON-lines bridge over the exported C7 `download` module.
//! Never touches non-loopback URLs; no real cloud/NAS access.
use gp_c7::download::{run, Options};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

fn fail(msg: &str) -> ! {
    eprintln!("{msg}");
    std::process::exit(2);
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mut input = String::new();
    if let Err(e) = std::io::stdin().read_to_string(&mut input) {
        fail(&format!("read stdin: {e}"));
    }
    let req: Value = match serde_json::from_str(&input) {
        Ok(v) => v,
        Err(e) => fail(&format!("bad request json: {e}")),
    };
    let url = match req.get("url").and_then(Value::as_str) {
        Some(u) => u.to_string(),
        None => fail("missing url"),
    };
    let out_path = match req.get("output_path").and_then(Value::as_str) {
        Some(p) => p.to_string(),
        None => fail("missing output_path"),
    };
    let op = req.get("op").and_then(Value::as_str).unwrap_or("download");
    if op != "download" {
        fail(&format!("unsupported op: {op}"));
    }
    let is_loopback = [
        "http://127.0.0.1:",
        "https://127.0.0.1:",
        "http://localhost:",
        "https://localhost:",
    ]
    .iter()
    .any(|p| url.starts_with(p));
    if !is_loopback {
        fail("refusing non-loopback url");
    }
    let resume = req.get("resume").and_then(Value::as_bool).unwrap_or(false);
    let rate_bps = req
        .get("rate_limit_bps")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0);
    let timeout_secs = req.get("limit_secs").and_then(Value::as_u64).unwrap_or(40);
    let mut stdout = std::io::stdout();
    let result = run(
        &url,
        Path::new(&out_path),
        Options {
            expected: None,
            replace: true,
            resume_verified_prefix: resume,
            rate_bps,
        },
        Default::default(),
        Duration::from_secs(timeout_secs),
        |p| {
            let _ = writeln!(
                stdout,
                "{}",
                json!({"event": "progress", "downloaded": p.downloaded, "percent": p.percent})
            );
            let _ = stdout.flush();
        },
    )
    .await;
    let line = match &result {
        Ok(n) => json!({"event": "result", "ok": true, "error": null, "downloaded": n}),
        Err(e) => json!({"event": "result", "ok": false, "error": e.to_string()}),
    };
    let _ = writeln!(stdout, "{line}");
    let _ = stdout.flush();
}
'''


def run(cmd, cwd=None, env=None, timeout=900):
    proc = subprocess.run(
        cmd, cwd=str(cwd) if cwd else None, env=env, capture_output=True, timeout=timeout
    )
    return (
        proc.returncode,
        (proc.stdout or b"").decode("utf-8", "replace"),
        (proc.stderr or b"").decode("utf-8", "replace"),
    )


def run_bytes(cmd, timeout=300):
    proc = subprocess.run(cmd, capture_output=True, timeout=timeout)
    return proc.returncode, (proc.stdout or b""), (proc.stderr or b"").decode("utf-8", "replace")


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def export_module(repo: Path, commit: str, dest: Path) -> tuple[str, str]:
    """Extract the whole ``src/download`` module tree from ``commit``.

    The module keeps growing nested files (``segments/storage.rs``,
    ``pressure.rs`` ...), so every non-test source file under
    ``src/download/`` is exported instead of a fixed file list; otherwise
    ``mod`` declarations inside the module fail to resolve in the bridge
    crate.  Test-only modules (``*tests.rs`` and files inside a ``tests/``
    directory) are skipped because the bridge crate is built without
    ``cfg(test)``.
    """
    rc, out, err = run(["git", "-C", str(repo), "rev-parse", commit + "^{commit}"])
    if rc != 0:
        raise SystemExit("cannot resolve commit %s in %s: %s" % (commit, repo, err.strip()))
    resolved = out.strip()
    rc, tar_bytes, err = run_bytes(["git", "-C", str(repo), "archive", "--format=tar", resolved])
    if rc != 0:
        raise SystemExit("git archive failed: %s" % err.strip()[:400])
    module_dest = dest / "src" / "download" / "mod.rs"
    module_dest.parent.mkdir(parents=True, exist_ok=True)
    mod_data: bytes | None = None
    with tarfile.open(fileobj=io.BytesIO(tar_bytes), mode="r:") as tf:
        for info in tf.getmembers():
            if not info.isfile():
                continue
            name = info.name.lstrip("./")
            if not name.startswith("src/download/") or not name.endswith(".rs"):
                continue
            rel = name[len("src/download/") :]
            parts = rel.split("/")
            if parts[-1].endswith("tests.rs") or "tests" in parts[:-1]:
                continue
            extracted = tf.extractfile(info)
            if extracted is None:
                continue
            payload = extracted.read()
            target = dest / "src" / "download" / rel
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(payload)
            if name == "src/download/mod.rs":
                mod_data = payload
    if mod_data is None:
        raise SystemExit("commit %s has no src/download/mod.rs" % resolved)
    return resolved, hashlib.sha256(mod_data).hexdigest()


def build_bridge(crate: Path, target_dir: Path) -> tuple[Path, str]:
    (crate / "src" / "lib.rs").write_text(LIB_RS, encoding="utf-8")
    (crate / "src" / "main.rs").write_text(BRIDGE_RS, encoding="utf-8")
    (crate / "Cargo.toml").write_text(CRATE_TOML, encoding="utf-8")

    env = dict(os.environ)
    env["CARGO_TARGET_DIR"] = str(target_dir)
    rc, cargo_ver, _ = run(["cargo", "--version"])
    if rc != 0:
        raise SystemExit("cargo not available")
    attempts: list[dict[str, Any]] = []
    for offline in (True, False):
        cmd = ["cargo", "build", "--release"] + (["--offline"] if offline else [])
        rc, out, err = run(cmd, cwd=crate, env=env, timeout=1200)
        attempts.append({"cmd": cmd, "offline": offline, "returncode": rc, "tail": (out + err)[-2000:]})
        exe = target_dir / "release" / ("c7-bridge" + (".exe" if os.name == "nt" else ""))
        if rc == 0 and exe.exists():
            return exe, cargo_ver.strip()
    raise SystemExit("cargo build failed: %s" % json.dumps(attempts, ensure_ascii=False, indent=2))


def cargo_lock_info(lock_path: Path, crate_name: str) -> str | None:
    if not lock_path.exists():
        return None
    text = lock_path.read_text(encoding="utf-8", errors="replace")
    m = re.search(r'name = "%s"\nversion = "([^"]+)"' % re.escape(crate_name), text)
    return m.group(1) if m else None


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--repo", default=str(REPO_ROOT.parent / "molly"))
    parser.add_argument("--commit", default="c67dbf2")
    parser.add_argument("--out", default=str(HERE / "evidence" / "c7_isolated_verification.out"))
    parser.add_argument("--json-out", default=None)
    parser.add_argument("--keep-work", action="store_true")
    args = parser.parse_args()

    repo = Path(args.repo).resolve()
    work = Path(tempfile.mkdtemp(prefix="b10_c7_"))
    started = dt.datetime.now(dt.UTC)
    summary: dict[str, Any] = {
        "kind": "B10-C7-isolated-verification",
        "generated_at_utc": started.isoformat(),
        "repo": str(repo),
        "requested_commit": args.commit,
        "bridge_sha256": hashlib.sha256(BRIDGE_RS.encode("utf-8")).hexdigest(),
        "crates": {},
        "runs": [],
        "checks": {},
    }
    log_parts: list[str] = []
    try:
        crate = work / "crate"
        resolved, mod_sha = export_module(repo, args.commit, crate)
        summary["resolved_commit"] = resolved
        summary["module_mod_rs_sha256"] = mod_sha
        log_parts.append("resolved commit: %s" % resolved)
        log_parts.append("exported src/download/mod.rs sha256: %s" % mod_sha)

        exe, cargo_ver = build_bridge(crate, work / "target")
        summary["cargo"] = cargo_ver
        summary["binary_path_note"] = "temp build dir removed after run"
        summary["binary_sha256"] = sha256_file(exe)
        summary["crates"]["gosh-dl"] = cargo_lock_info(crate / "Cargo.lock", "gosh-dl")
        summary["crates"]["tokio-util"] = cargo_lock_info(crate / "Cargo.lock", "tokio-util")
        summary["crates"]["thiserror"] = cargo_lock_info(crate / "Cargo.lock", "thiserror")
        log_parts.append("cargo: %s" % cargo_ver)
        log_parts.append("bridge binary sha256: %s" % summary["binary_sha256"])
        log_parts.append("gosh-dl lock version: %s" % summary["crates"]["gosh-dl"])

        env = dict(os.environ)
        env["PYTHONDONTWRITEBYTECODE"] = "1"
        env["PYTHONIOENCODING"] = "utf-8"
        env["DOWNLOAD_PARITY_ENGINE_CMD"] = '"%s"' % exe.as_posix()

        suites = [
            ("http_resume", [PY, "-m", "unittest", "tests.download_parity.test_dlp_http_resume", "-v"]),
            ("engine_audit", [PY, "-m", "unittest", "tests.download_parity.audit_engine_http_contract", "-v"]),
            ("queue", [PY, "-m", "unittest", "tests.download_parity.test_dlp_queue", "-v"]),
            ("discover_all", [PY, "-m", "unittest", "discover", "-s", "tests/download_parity",
                              "-p", "test_*.py", "-v"]),
        ]
        outputs: dict[str, str] = {}
        for name, cmd in suites:
            rc, out, err = run(cmd, cwd=REPO_ROOT, env=env, timeout=1800)
            text = out + err
            outputs[name] = text
            summary["runs"].append({
                "suite": name,
                "command": cmd,
                "returncode": rc,
                "tail": text[-4000:],
            })
            log_parts.append("\n===== %s (rc=%s) =====\n%s" % (name, rc, text))

        audit_text = outputs["engine_audit"]
        er1_ok = bool(re.search(r"test_ER1_engine_resumes_with_range_from_existing_partial .*\.\.\. ok", audit_text))
        er2_engine_fail = "(target='engine-command') ... FAIL" in audit_text
        er2_legacy_fail = "(target='legacy-builtin') ... FAIL" in audit_text
        audit_fail_names = failed_test_names(audit_text)
        checks = {
            "http_resume_all_pass": summary["runs"][0]["returncode"] == 0,
            "ER1_engine_resumes_with_range_pass": er1_ok,
            "ER2_engine_short_206_pass": not er2_engine_fail and summary["runs"][1]["returncode"] != 2,
            "ER2_legacy_builtin_known_defect_fail": er2_legacy_fail,
            "engine_audit_only_known_defect_fails": (
                audit_fail_names == ["test_ER2_short_206_must_fail_and_never_publish_corrupt_completion"]
                and er2_legacy_fail and not er2_engine_fail
            ),
            "queue_all_pass": summary["runs"][2]["returncode"] == 0,
            "discover_all_pass": summary["runs"][3]["returncode"] == 0,
        }
        summary["checks"] = checks
        summary["all_expected_observations"] = all(checks.values())
        summary["diffs"] = [] if summary["all_expected_observations"] else [
            {"note": "see suite logs; any check False is an unexpected deviation"}]

        out_path = Path(args.out)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        header = [
            "B10: C7 Rust download module vs frozen B4 judge",
            "commit: %s" % resolved,
            "exported src/download/mod.rs sha256: %s" % mod_sha,
            "bridge binary sha256: %s" % summary["binary_sha256"],
            "gosh-dl: %s" % summary["crates"]["gosh-dl"],
            "engine cmd: \"<tmp>/c7-bridge\" (JSON-lines stdin; bridge source in tests/download_parity/run_c7_isolated.py)",
        ]
        out_path.write_text("\n".join(header) + "\n" + "\n".join(log_parts) + "\n", encoding="utf-8")
        if args.json_out:
            jp = Path(args.json_out)
            jp.parent.mkdir(parents=True, exist_ok=True)
            jp.write_text(json.dumps(summary, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        print("commit=%s all_expected_observations=%s out=%s"
              % (resolved, summary["all_expected_observations"], out_path))
        for key, value in checks.items():
            print("  %-45s %s" % (key, value))
        return 0 if summary["all_expected_observations"] else 1
    finally:
        if not args.keep_work:
            shutil.rmtree(work, ignore_errors=True)


def failed_test_names(output: str) -> list[str]:
    names = []
    for line in output.splitlines():
        if line.startswith(("FAIL: ", "ERROR: ")):
            names.append(line.split(" ", 1)[1].split(" ")[0])
    return names


if __name__ == "__main__":
    sys.exit(main())
