#!/usr/bin/env python3
"""D23 hash workload for the sealed legacy Python hash_utils (a422a06).

Loads ``guangyapan.hash_utils`` from an explicit ``--legacy-root`` export,
warms up, then times only the legacy hash call for N repeats. Prints one JSON
object on stdout; nothing is written outside the requested paths.

This is a benchmark helper only. It does not modify or wrap production
semantics: the timed call is the legacy function itself.
"""

import argparse
import contextlib
import importlib
import json
import pathlib
import sys
import time

OPS = ("all", "gcid_cid", "md5")


def load_legacy_module(legacy_root: str):
    root = pathlib.Path(legacy_root).resolve()
    root_text = str(root)
    for name in list(sys.modules):
        if name == "guangyapan" or name.startswith("guangyapan."):
            del sys.modules[name]
    sys.path.insert(0, root_text)
    try:
        module = importlib.import_module("guangyapan.hash_utils")
    finally:
        with contextlib.suppress(ValueError):
            sys.path.remove(root_text)
    module_file_text = getattr(module, "__file__", None)
    if not module_file_text:
        raise SystemExit("legacy hash_utils has no __file__ path")
    module_file = pathlib.Path(module_file_text).resolve()
    try:
        module_file.relative_to(root)
    except ValueError as exc:
        raise SystemExit(
            "legacy hash_utils resolved outside --legacy-root: "
            f"{module_file} not under {root}"
        ) from exc
    return module, module_file


def run_once(module, op: str, path: str):
    if op == "all":
        return module.calculate_all_hashes(path)
    if op == "gcid_cid":
        return module.calculate_gcid_cid(path)
    if op == "md5":
        return {"md5": module.calculate_file_md5(path)}
    raise SystemExit(f"unknown op: {op}")


def main() -> int:
    parser = argparse.ArgumentParser(description="Time legacy hash_utils ops")
    parser.add_argument("--legacy-root", required=True)
    parser.add_argument("--op", required=True, choices=OPS)
    parser.add_argument("--path", required=True)
    parser.add_argument("--repeats", type=int, default=5)
    parser.add_argument("--warmup", type=int, default=1)
    args = parser.parse_args()
    if args.repeats < 1:
        parser.error("--repeats must be >= 1")
    if args.warmup < 0:
        parser.error("--warmup must be >= 0")

    module, module_file = load_legacy_module(args.legacy_root)
    last_result = None
    for _ in range(args.warmup):
        last_result = run_once(module, args.op, args.path)
    samples = []
    for _ in range(args.repeats):
        started = time.perf_counter()
        result = run_once(module, args.op, args.path)
        elapsed = time.perf_counter() - started
        samples.append(elapsed)
        last_result = result

    payload = {
        "op": args.op,
        "repeats": args.repeats,
        "warmup": args.warmup,
        "samples_seconds": samples,
        "result": last_result,
        "module_file": str(module_file),
    }
    print(json.dumps(payload, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
