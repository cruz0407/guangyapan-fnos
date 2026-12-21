"""Isolated packaging parity runner.

Runs legacy Python build_fpk.py and the Rust fpk-packager in separate temp
directories, diffs app.tgz/FPK entries, content, permissions and manifest,
then executes comparator + packager negative controls and prints a sanitised
report (temp/home/repo paths replaced by placeholders).

Usage:
    python -m tests.packaging_parity.run_parity [--report out.json]
"""

from __future__ import annotations

import argparse
import json
import sys
import tempfile
from pathlib import Path
from typing import Any

from . import contract, harness
from .run_negative_controls import run_all as run_negative_controls


def run_matrix(work: Path) -> dict[str, Any]:
    fixture = harness.make_fixture(work / "fixture")
    results: dict[str, Any] = {"arch": {}, "checks": {}}

    for arch in ("x86_64", "arm"):
        results["arch"][arch] = contract.check_legacy_arch(
            fixture, arch, work / f"legacy_{arch}"
        )

    results["checks"]["crlf_lf_normalization"] = contract.check_crlf_parity(
        fixture, work / "crlf"
    )
    results["checks"]["rust_profile_x86_64"] = contract.check_rust_profile(
        fixture, "x86_64", work / "rust_x86"
    )
    results["checks"]["rust_profile_arm"] = contract.check_rust_profile(
        fixture, "arm", work / "rust_arm"
    )
    results["checks"]["determinism_x86_64"] = contract.check_determinism(
        fixture, "x86_64", work / "determinism"
    )
    results["checks"]["config_json_absent"] = contract.check_config_json_absent(
        fixture, work / "secrets"
    )
    results["checks"]["arch_all"] = contract.check_arch_all(fixture, work / "all")
    results["checks"]["negative_controls"] = run_negative_controls(
        work / "negative_controls"
    )
    return results


def _all_ok(results: dict[str, Any]) -> bool:
    return all(entry.get("ok") for entry in results["arch"].values()) and all(
        entry.get("ok") for entry in results["checks"].values()
    )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--report",
        help="Optional path to write the sanitised JSON report",
    )
    args = parser.parse_args(argv)

    with tempfile.TemporaryDirectory(prefix="gyp_pkg_parity_run_") as temp_dir:
        temp_root = Path(temp_dir)
        results = run_matrix(temp_root)

    ok = _all_ok(results)
    payload = {
        "ok": ok,
        "summary": {
            "arches": {
                arch: {
                    "ok": entry.get("ok"),
                    "errors": entry.get("errors"),
                    "outer_entries": entry.get("outer_entries"),
                    "app_entries": entry.get("app_entries"),
                    "manifest_platform": entry.get("manifest_fields", {}).get(
                        "platform"
                    ),
                    "manifest_arch": entry.get("manifest_fields", {}).get("arch"),
                }
                for arch, entry in results["arch"].items()
            },
            "checks": {
                name: {
                    "ok": entry.get("ok"),
                    "errors": entry.get("errors"),
                }
                for name, entry in results["checks"].items()
            },
        },
    }

    raw = json.dumps(payload, ensure_ascii=False, indent=2)
    sanitised = harness.sanitize_report(raw, temp_dir)
    print(sanitised)
    if args.report:
        Path(args.report).write_text(sanitised + "\n", encoding="utf-8")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
