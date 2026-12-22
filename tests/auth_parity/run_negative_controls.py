"""Negative controls for the AUTH-01..04 implementation.

Each control injects one observable defect into a temporary in-place copy of
src/cloud/auth_flows.rs, rebuilds the Rust binary, runs the targeted existing
unittest, and verifies the previously green test fails. The original source is
always restored and a clean binary is rebuilt before exit. Evidence contains
only control ids, short defect descriptions, exit codes, hit flags and elapsed
seconds; no tokens, credentials or absolute paths.
"""

# ruff: noqa: S603

import json
import os
import subprocess
import sys
import time
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
SOURCES = {
    "auth_flows": REPO_ROOT / "src" / "cloud" / "auth_flows.rs",
    "account": REPO_ROOT / "src" / "cloud" / "account.rs",
}
EVIDENCE = REPO_ROOT / "tests" / "auth_parity" / "evidence" / "negative_control_results.json"

CONTROLS = [
    {
        "id": "NC-AUTH-01",
        "description": "valid_phone rejects the legacy 1-prefixed mobile format",
        "old": "digits.len() == 11 && digits.starts_with('1')",
        "new": "digits.len() == 11 && digits.starts_with('2')",
        "test": "tests.auth_parity.test_auth_contract.AuthContractTest.test_AUTH_03_send_sms_validation_and_slider_captcha",
        "covers": "AUTH-03 phone validation",
    },
    {
        "id": "NC-AUTH-02",
        "description": "poll authorization_pending maps to a terminal failed status",
        "old": '"authorization_pending" => Ok(json!({"status": "pending"})),',
        "new": '"authorization_pending" => Ok(failed("pending")),',
        "test": "tests.auth_parity.test_auth_contract.AuthContractTest.test_AUTH_02_poll_login_status_mapping",
        "covers": "AUTH-02 pending polling status",
    },
    {
        "id": "NC-AUTH-03",
        "description": "too-frequent account error loses the legacy Chinese message",
        "old": 'return "操作过于频繁，请稍后再试".to_owned();',
        "new": 'return "rate limited".to_owned();',
        "test": "tests.auth_parity.test_auth_contract.AuthContractTest.test_AUTH_03_send_sms_success_and_error_mapping",
        "covers": "AUTH-03 localized error mapping",
    },
    {
        "id": "NC-AUTH-04",
        "description": "error masking disabled and raw upstream text returned",
        "old": "        return HIDDEN.to_owned();\n    }\n    trimmed.chars().take(MAX_TEXT).collect()",
        "new": "        return trimmed.to_owned();\n    }\n    trimmed.chars().take(MAX_TEXT).collect()",
        "test": "tests.auth_parity.test_auth_hardening.AuthHardeningTest.test_HARD_03_error_messages_never_echo_secrets_or_urls",
        "covers": "sensitive field redaction",
    },
    {
        "id": "NC-AUTH-05",
        "description": "device poll commits candidate token without profile validation",
        "old": """        let user = match self.validate(&next).await {
            Err(CloudError::Unauthorized) if !next.refresh.is_empty() => {
                next = self.rotated(&next).await?;
                self.validate(&next).await?
            }
            other => other?,
        };""",
        "new": """        let user = json!({"is_logged_in": true});""",
        "test": "tests.auth_parity.test_auth_hardening.AuthHardeningTest.test_HARD_02_unvalidated_profile_rolls_back_old_session",
        "covers": "token validation rollback",
        "file": "account",
    },
]


def run(cmd, env=None):
    return subprocess.run(
        cmd,
        cwd=str(REPO_ROOT),
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )


def build_env():
    env = dict(os.environ)
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    env["PYTHONIOENCODING"] = "utf-8"
    return env


def binary_path():
    suffix = ".exe" if os.name == "nt" else ""
    return Path(REPO_ROOT) / "target" / "debug" / f"guangyapan-rs{suffix}"


def main():
    originals = {name: path.read_text(encoding="utf-8") for name, path in SOURCES.items()}
    results = []
    all_hit = True
    env = build_env()
    rebuild = None
    try:
        for control in CONTROLS:
            source_key = control.get("file", "auth_flows")
            source_path = SOURCES[source_key]
            original = originals[source_key]
            if control["old"] not in original:
                raise SystemExit(f"{control['id']}: injection anchor not found")
            mutated = original.replace(control["old"], control["new"], 1)
            if mutated == original:
                raise SystemExit(f"{control['id']}: injection had no effect")
            source_path.write_text(mutated, encoding="utf-8", newline="\n")
            started = time.time()
            build = run(["cargo", "build", "--offline", "--bin", "guangyapan-rs"], env)
            if build.returncode != 0:
                results.append({
                    "id": control["id"],
                    "description": control["description"],
                    "covers": control["covers"],
                    "build_rc": build.returncode,
                    "test_rc": None,
                    "hit": False,
                    "seconds": round(time.time() - started, 2),
                })
                all_hit = False
                continue
            test_env = dict(env)
            test_env["AUTH_TARGET_EXE"] = str(binary_path())
            test_env["AUTH_TARGET_ARGS"] = ""
            test = run([sys.executable, "-m", "unittest", control["test"]], test_env)
            hit = test.returncode != 0
            all_hit = all_hit and hit
            results.append({
                "id": control["id"],
                "description": control["description"],
                "covers": control["covers"],
                "build_rc": build.returncode,
                "test_rc": test.returncode,
                "hit": hit,
                "seconds": round(time.time() - started, 2),
            })
    finally:
        for name, path in SOURCES.items():
            path.write_text(originals[name], encoding="utf-8", newline="\n")
        rebuild = run(["cargo", "build", "--offline", "--bin", "guangyapan-rs"], env)
    if rebuild is None or rebuild.returncode != 0:
        print("clean rebuild failed:\n" + (rebuild.stderr[-2000:] if rebuild else ""), file=sys.stderr)
        return 2
    EVIDENCE.parent.mkdir(parents=True, exist_ok=True)
    summary = {
        "suite": "D20 AUTH-01..04 negative controls",
        "controls": results,
        "all_hit": all_hit,
        "clean_rebuild_rc": 0,
    }
    EVIDENCE.write_text(
        json.dumps(summary, ensure_ascii=False, indent=2) + "\n",
        encoding="utf-8",
        newline="\n",
    )
    for item in results:
        state = "HIT" if item["hit"] else "MISS"
        print(f"{item['id']}: {state} (test_rc={item['test_rc']}, {item['seconds']}s) {item['description']}")
    print(f"negative controls: {sum(1 for r in results if r['hit'])}/{len(results)} hit")
    return 0 if all_hit else 1


if __name__ == "__main__":
    raise SystemExit(main())
