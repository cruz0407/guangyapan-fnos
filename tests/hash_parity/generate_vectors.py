"""Generate the frozen hash vectors (tests/hash_parity/vectors.json).

Expectations come from ``reference.py`` (independent implementation of the
recorded MD5/GCID/CID rules).  With ``--verify-legacy`` the legacy module is
also executed on the same isolated temp files and any mismatch fails the run;
with ``--verify-target-cmd`` the configured Rust kernel adapter is checked too.

Run from the repository root:

    PYTHONDONTWRITEBYTECODE=1 python tests/hash_parity/generate_vectors.py \\
        --out tests/hash_parity/vectors.json --verify-legacy
"""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, S324, UP031

import argparse
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from harness import (  # noqa: E402
    CommandHashTarget,
    LegacyHashTarget,
    build_file,
    cleanup_dir,
    target_command,
    temp_dir,
)
from reference import cid_ranges, gcid_block_size, reference_hashes  # noqa: E402
from vector_specs import VECTOR_SPECS  # noqa: E402

RULE_VERSION = "B7-hash-rules-1"


def build_vector(spec: dict, verify_legacy: bool, verify_command: bool) -> dict:
    tmp = temp_dir("hp_gen_")
    path = os.path.join(tmp, spec["id"] + ".bin")
    try:
        build_file(path, spec["size"], spec["kind"], spec.get("seed", spec["id"]))
        expected = reference_hashes(path)
        record = {
            **spec,
            "fileSize": spec["size"],
            "gcidBlockSize": gcid_block_size(spec["size"]),
            "cidRanges": cid_ranges(spec["size"]),
            "md5": expected["md5"],
            "gcid": expected["gcid"],
            "cid": expected["cid"],
        }
        if verify_legacy:
            target = LegacyHashTarget()
            all_out = target.all(path)
            if not all_out.ok or all_out.result != expected:
                raise SystemExit(
                    "legacy mismatch for %s: expected=%r legacy=%r raised=%r"
                    % (spec["id"], expected, all_out.result, all_out.raised))
            gc = target.gcid_cid(path)
            want_gc = {k: expected[k] for k in ("gcid", "cid", "fileSize")}
            if not gc.ok or gc.result != want_gc:
                raise SystemExit("legacy calculate_gcid_cid mismatch for %s: %r vs %r"
                                 % (spec["id"], gc.result, want_gc))
            md5_out = target.md5(path)
            if not md5_out.ok or md5_out.result != expected["md5"]:
                raise SystemExit("legacy calculate_file_md5 mismatch for %s: %r vs %r"
                                 % (spec["id"], md5_out.result, expected["md5"]))
        if verify_command and target_command():
            cmd = CommandHashTarget()
            cmd_all = cmd.all(path)
            if not cmd_all.ok or cmd_all.result != expected:
                raise SystemExit(
                    "target-command mismatch for %s: expected=%r target=%r raised=%r"
                    % (spec["id"], expected, cmd_all.result, cmd_all.raised))
        record["legacyVerified"] = verify_legacy
        record["commandVerified"] = bool(verify_command and target_command())
        return record
    finally:
        cleanup_dir(tmp)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", default=os.path.join(os.path.dirname(os.path.abspath(__file__)), "vectors.json"))
    parser.add_argument("--verify-legacy", action="store_true")
    parser.add_argument("--verify-target-cmd", action="store_true")
    parser.add_argument("--only", default=None, help="comma separated vector ids")
    parser.add_argument("--no-write", action="store_true")
    args = parser.parse_args()

    wanted = set(args.only.split(",")) if args.only else None
    started = time.monotonic()
    vectors = []
    for spec in VECTOR_SPECS:
        if wanted and spec["id"] not in wanted:
            continue
        record = build_vector(spec, args.verify_legacy, args.verify_target_cmd)
        vectors.append(record)
        print("%-4s size=%-10d md5=%s gcid=%s cid=%s" % (
            record["id"], record["size"], record["md5"][:12], record["gcid"][:12], record["cid"][:12]),
            flush=True)

    doc = {
        "ruleVersion": RULE_VERSION,
        "generatedBy": "tests/hash_parity/generate_vectors.py",
        "legacyBaseline": "a422a06",
        "verifyLegacy": bool(args.verify_legacy),
        "verifyTargetCmd": bool(args.verify_target_cmd and target_command()),
        "vectorCount": len(vectors),
        "vectors": vectors,
    }
    if not args.no_write and not wanted:
        with open(args.out, "w", encoding="utf-8", newline="\n") as f:
            json.dump(doc, f, ensure_ascii=False, indent=2)
            f.write("\n")
        print("wrote %s (%d vectors, %.1fs)" % (args.out, len(vectors), time.monotonic() - started))
    return 0


if __name__ == "__main__":
    sys.exit(main())
