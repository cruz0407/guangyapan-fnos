#!/usr/bin/env python3
"""TEST ONLY: real download-engine performance matrix for GitHub Actions.

This script is a temporary test harness added on the test branch
`cruz0407/test-download-auto-dispatch-20261230`. It is NOT product code and
must not be merged into a release branch.

It builds the unmodified download engine from three commits on the same
GitHub Actions runner (with a test-only probe patched into the old baseline),
then runs `src/download/d76_tests.rs::auto_dispatch_probe` in fresh processes
for each matrix cell and reports real loopback download throughput, RSS, CPU,
writes, checkpoint saves and DispatchStats. No production assertion is
weakened or skipped; every probe run still verifies final bytes and progress.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

COMMIT_NEW = "09c56bb"  # new adaptive auto dispatch (four-lane start + overlap)
COMMIT_PREV = "deca67f"  # previous adaptive version (029a834 + docs)
COMMIT_OLD = "6ef0961"  # v1.3.37 original fixed 4-lane baseline

# (name, env, description)
MAIN_SCENARIOS = [
    ("fast", {}, "unlimited loopback source, 256 MiB + 13 B"),
    ("cap100", {"AUTO_PACE": "100"}, "100 ms per MiB per connection, 256 MiB + 13 B"),
    (
        "straggler",
        {"AUTO_FIRST": "130", "AUTO_PACE": "16"},
        "first range 130 ms/MiB, other ranges 16 ms/MiB, 256 MiB + 13 B",
    ),
    (
        "shaped",
        {"AUTO_KIB": "45000", "AUTO_SYNC": "120", "AUTO_MIB": "640"},
        "45000 KiB/s aggregate limit + 120 ms injected checkpoint save delay, 640 MiB + 13 B",
    ),
    ("rtt70", {"AUTO_RTT": "70"}, "70 ms request setup latency per GET, 256 MiB + 13 B"),
    ("disk10", {"AUTO_WRITE": "10"}, "10 ms injected delay per write call, 256 MiB + 13 B"),
]

# variant -> build key / env / description
VARIANTS = {
    "old_fixed4": {
        "build": "old_6ef0961",
        "env": {"AUTO_LANES": "0"},
        "label": "6ef0961 old fixed-4 (auto=4 lanes; test-only probe patch)",
    },
    "prev_auto": {
        "build": "prev_deca67f",
        "env": {},
        "label": "deca67f previous adaptive (auto)",
    },
    "new_fixed4": {
        "build": "new_09c56bb",
        "env": {"AUTO_LANES": "4"},
        "label": "09c56bb manual fixed 4 lanes",
    },
    "new_auto": {
        "build": "new_09c56bb",
        "env": {},
        "label": "09c56bb new adaptive auto",
    },
}

BASE_ORDER = ["old_fixed4", "prev_auto", "new_fixed4", "new_auto"]

BUILD_COMMITS = {
    "old_6ef0961": COMMIT_OLD,
    "prev_deca67f": COMMIT_PREV,
    "new_09c56bb": COMMIT_NEW,
}


def sh(cmd, cwd=None, env=None, check=False):
    result = subprocess.run(
        cmd,
        cwd=str(cwd) if cwd else None,
        env=env,
        text=True,
        capture_output=True,
    )
    if check and result.returncode != 0:
        raise RuntimeError(
            f"command failed ({result.returncode}): {' '.join(map(str, cmd))}\n"
            f"stdout:\n{result.stdout[-4000:]}\nstderr:\n{result.stderr[-4000:]}"
        )
    return result


def runner_info(repo: Path) -> str:
    lines = []
    lines.append(f"utc={time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime())}")
    for label, cmd in [
        ("uname", ["uname", "-a"]),
        ("nproc", ["nproc"]),
        ("rustc", ["rustc", "--version"]),
        ("cargo", ["cargo", "--version"]),
        ("python", ["python3", "--version"]),
    ]:
        r = sh(cmd)
        lines.append(f"{label}: {(r.stdout or r.stderr).strip()}")
    try:
        cpuinfo = Path("/proc/cpuinfo").read_text(encoding="utf-8", errors="replace")
        models = sorted(
            {
                m.strip()
                for m in re.findall(r"^model name\s*:\s*(.+)$", cpuinfo, re.M)
            }
        )
        lines.append(f"cpu_model: {'; '.join(models) if models else 'unknown'}")
        lines.append(f"cpu_logical: {cpuinfo.count('processor\t:')}")
    except OSError as exc:
        lines.append(f"cpu_model: unavailable ({exc})")
    try:
        meminfo = Path("/proc/meminfo").read_text(encoding="utf-8", errors="replace")
        for key in ("MemTotal", "MemAvailable"):
            m = re.search(rf"^{key}:\s*(.+)$", meminfo, re.M)
            if m:
                lines.append(f"{key}: {m.group(1).strip()}")
    except OSError as exc:
        lines.append(f"meminfo: unavailable ({exc})")
    if shutil.which("df"):
        r = sh(["df", "-h", tempfile.gettempdir(), str(repo)])
        lines.append("df:\n" + r.stdout.strip())
    for key, commit in BUILD_COMMITS.items():
        r = sh(["git", "-C", str(repo), "rev-parse", commit])
        lines.append(f"commit {key} ({commit}): {r.stdout.strip() or r.stderr.strip()}")
    r = sh(["git", "-C", str(repo), "rev-parse", "HEAD"])
    lines.append(f"repository HEAD: {r.stdout.strip()}")
    return "\n".join(lines) + "\n"


def prepare_worktree(repo: Path, workdir: Path, name: str, commit: str, patch: Path | None) -> Path:
    wt = workdir / f"src-{name}"
    if wt.exists():
        shutil.rmtree(wt)
    r = sh(["git", "-C", str(repo), "worktree", "add", "--detach", str(wt), commit], check=True)
    (workdir / f"worktree-{name}.log").write_text(
        (r.stdout or "") + (r.stderr or ""), encoding="utf-8"
    )
    if patch is not None:
        if not patch.is_file():
            raise RuntimeError(f"missing old-baseline probe patch: {patch}")
        sh(["git", "-C", str(wt), "apply", "--check", str(patch)], check=True)
        sh(["git", "-C", str(wt), "apply", str(patch)], check=True)
    return wt


def build_probe(workdir: Path, name: str, wt: Path, target_dir: Path, log_dir: Path) -> Path:
    env = os.environ.copy()
    env["CARGO_TARGET_DIR"] = str(target_dir)
    env.setdefault("CARGO_TERM_COLOR", "never")
    cmd = [
        "cargo",
        "test",
        "--release",
        "--locked",
        "--lib",
        "--no-run",
        "--message-format=json",
    ]
    print(f"[build] {name}: {' '.join(cmd)} (cwd={wt})", flush=True)
    started = time.monotonic()
    proc = subprocess.run(
        cmd, cwd=str(wt), env=env, text=True, capture_output=True
    )
    elapsed = time.monotonic() - started
    (log_dir / f"build-{name}.stdout.jsonl").write_text(proc.stdout, encoding="utf-8")
    (log_dir / f"build-{name}.stderr.log").write_text(proc.stderr, encoding="utf-8")
    if proc.returncode != 0:
        raise RuntimeError(
            f"cargo build failed for {name} ({elapsed:.1f}s); see {log_dir}/build-{name}.stderr.log"
        )
    executable = None
    for line in proc.stdout.splitlines():
        try:
            msg = json.loads(line)
        except json.JSONDecodeError:
            continue
        if msg.get("reason") != "compiler-artifact" or not msg.get("executable"):
            continue
        target = msg.get("target") or {}
        if target.get("name") == "guangyapan_hash":
            executable = msg["executable"]
    if not executable or not Path(executable).is_file():
        raise RuntimeError(f"cannot locate guangyapan_hash test binary for {name}")
    bins = workdir / "bins"
    bins.mkdir(parents=True, exist_ok=True)
    dest = bins / name
    shutil.copy2(executable, dest)
    if not os.access(dest, os.X_OK):
        dest.chmod(0o700)
    print(f"[build] {name}: ok in {elapsed:.1f}s -> {dest}", flush=True)
    return dest


def run_with_rusage(cmd, env, log_path: Path, timeout_s: float):
    started = time.monotonic()
    timed_out = False
    rss_kib = None
    cpu_s = None
    with open(log_path, "w", encoding="utf-8") as log_file:
        proc = subprocess.Popen(
            cmd,
            cwd=str(log_path.parent),
            env=env,
            stdout=log_file,
            stderr=subprocess.STDOUT,
            text=True,
        )
        wait4 = getattr(os, "wait4", None)
        if wait4 is not None:
            wnohang = getattr(os, "WNOHANG", 0)
            deadline = time.monotonic() + timeout_s
            status = None
            rusage = None
            while True:
                pid, st, ru = wait4(proc.pid, wnohang)
                if pid == proc.pid:
                    status, rusage = st, ru
                    break
                if time.monotonic() > deadline:
                    timed_out = True
                    proc.kill()
                    _, status, rusage = wait4(proc.pid, 0)
                    break
                time.sleep(0.05)
            exit_code = os.waitstatus_to_exitcode(status)
            proc.returncode = exit_code
            if rusage is not None:
                rss_kib = rusage.ru_maxrss
                cpu_s = rusage.ru_utime + rusage.ru_stime
        else:  # pragma: no cover - local Windows dry-run only
            try:
                exit_code = proc.wait(timeout=timeout_s)
            except subprocess.TimeoutExpired:
                timed_out = True
                proc.kill()
                exit_code = proc.wait()
    elapsed = time.monotonic() - started
    return {
        "exit_code": exit_code,
        "timed_out": timed_out,
        "wall_s": elapsed,
        "rss_kib": rss_kib,
        "cpu_s": cpu_s,
    }


def parse_auto_line(line: str):
    fields = {}
    for key in (
        "seconds",
        "mibps",
        "peak",
        "pieces",
        "writes",
        "saves",
        "json",
        "max_gap_ms",
        "pace",
        "first",
        "rate",
        "n",
    ):
        m = re.search(rf"\b{re.escape(key)}=([0-9]+(?:\.[0-9]+)?)", line)
        if m:
            value = float(m.group(1))
            fields[key] = int(value) if value.is_integer() and key in {
                "peak",
                "pieces",
                "writes",
                "saves",
                "json",
                "max_gap_ms",
                "pace",
                "first",
                "rate",
                "n",
            } else value
    stats_raw = None
    m = re.search(r"stats=(.*?)\s+pace=", line)
    if m:
        stats_raw = m.group(1)
        if stats_raw != "None":
            for key in ("target", "peak", "probes", "reductions", "pending", "grouped"):
                sm = re.search(rf"\b{key}:\s*([0-9]+)", stats_raw)
                if sm:
                    fields[f"stats_{key}"] = int(sm.group(1))
    bins = []
    bm = re.search(r"bins=\[([0-9,\s]*)\]", line)
    if bm:
        bins = [int(x) for x in re.findall(r"\d+", bm.group(1))]
    fields["stats_raw"] = stats_raw
    fields["bins"] = bins
    return fields


def median_or_none(values):
    values = [v for v in values if v is not None]
    return statistics.median(values) if values else None


def fmt(value, digits=2):
    if value is None:
        return "n/a"
    if isinstance(value, int):
        return str(value)
    return f"{value:.{digits}f}"


def pct(new, old):
    if new is None or old in (None, 0):
        return None
    return (new / old - 1.0) * 100.0


def summarize(records, scenarios, variants, order_key="variant"):
    groups = {}
    for rec in records:
        groups.setdefault((rec["scenario"], rec["variant"]), []).append(rec)
    summary = {}
    for (scenario, variant), recs in groups.items():
        outcomes = {}
        for key in (
            "mibps",
            "seconds",
            "rss_mib",
            "cpu_s",
            "writes",
            "saves",
            "json",
            "max_gap_ms",
            "peak",
            "pieces",
            "stats_target",
            "stats_peak",
        ):
            vals = [r.get(key) for r in recs if r.get(key) is not None]
            outcomes[key] = {
                "n": len(vals),
                "median": median_or_none(vals),
                "min": min(vals) if vals else None,
                "max": max(vals) if vals else None,
                "raw": vals,
            }
        outcomes["ok"] = all(r["ok"] for r in recs)
        outcomes["records"] = len(recs)
        summary[(scenario, variant)] = outcomes
    return summary


def write_summary(summary, records, info_text, out_dir: Path, workdir: Path, args):
    lines = []
    lines.append("# Download engine perf matrix (TEST ONLY, GitHub Actions)\n")
    lines.append(f"- workflow_run: {os.environ.get('GITHUB_SERVER_URL','https://github.com')}/"
                 f"{os.environ.get('GITHUB_REPOSITORY','cruz0407/guangyapan-fnos')}/actions/runs/"
                 f"{os.environ.get('GITHUB_RUN_ID','unknown')}")
    lines.append("- scope: real loopback download via `src/download/d76_tests.rs::auto_dispatch_probe` "
                 "(full library download: Range scheduling + network HTTP 206 + disk writes + checkpoint saves + byte verification), one fresh process per sample.")
    lines.append("- build profile: `cargo test --release --locked --lib --no-run` (Linux release test binary).")
    lines.append("- local Windows debug numbers from earlier Astra reports are NOT mixed into this table; these are GitHub Actions Linux release numbers.")
    lines.append("")
    lines.append("## Runner\n")
    lines.append("```\n" + info_text.strip() + "\n```\n")
    lines.append("## Variants and 口径\n")
    lines.append("| variant | commit | env | meaning |")
    lines.append("| --- | --- | --- | --- |")
    for name, meta in VARIANTS.items():
        lines.append(
            f"| {name} | {meta['build']} | {json.dumps(meta['env'])} | {meta['label']} |"
        )
    lines.append(
        '| new_hint4 | new_09c56bb | {"AUTO_HINT": "4"} | 09c56bb auto with AUTO_HINT=4 (compact fallback, rtt70 only) |'
    )
    lines.append(
        "| old_manual16 | old_6ef0961 | {\"AUTO_LANES\": \"16\"} | 6ef0961 manual 16 lanes (patched probe) |"
    )
    lines.append("| new_manual16 | new_09c56bb | {\"AUTO_LANES\": \"16\"} | 09c56bb manual 16 lanes |")
    lines.append("")
    lines.append(
        "Probe parameters: `AUTO_MIB=256` (+13 B) default; shaped uses `AUTO_MIB=640`; "
        "env vars map to `AUTO_PACE` (ms per MiB per connection), `AUTO_FIRST` (first range ms/MiB), "
        "`AUTO_KIB` (aggregate KiB/s client rate limit), `AUTO_SYNC` (ms per checkpoint save), "
        "`AUTO_WRITE` (ms per write), `AUTO_RTT` (ms per GET setup), `AUTO_LANES` (0=auto, 4/16=manual). "
        f"Rounds per main cell: {args.rounds}; order is rotated/reversed each round to reduce ordering bias."
    )
    lines.append("")
    for scenario, _, desc in MAIN_SCENARIOS:
        lines.append(f"## Scenario `{scenario}` — {desc}\n")
        lines.append("| variant | n | median MiB/s | min..max MiB/s | RSS MiB (median) | CPU s (median) | writes | saves | json B | max_gap ms | HTTP peak | DispatchStats target/peak | raw MiB/s |")
        lines.append("| --- | ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- | --- |")
        for variant in ("old_fixed4", "prev_auto", "new_fixed4", "new_auto", "new_hint4"):
            entry = summary.get((scenario, variant))
            if not entry:
                continue
            m = entry["mibps"]
            raw = ", ".join(f"{v:.2f}" for v in m["raw"])
            stats = (
                f"{fmt(entry['stats_target']['median'],0)}/{fmt(entry['stats_peak']['median'],0)}"
                if entry["stats_target"]["n"]
                else ("n/a (old)" if variant == "old_fixed4" else "n/a (compact/static)")
            )
            lines.append(
                f"| {variant} | {entry['records']} | {fmt(m['median'])} | "
                f"{fmt(m['min'])}..{fmt(m['max'])} | {fmt(entry['rss_mib']['median'])} | "
                f"{fmt(entry['cpu_s']['median'],3)} | {fmt(entry['writes']['median'],0)} | "
                f"{fmt(entry['saves']['median'],0)} | {fmt(entry['json']['median'],0)} | "
                f"{fmt(entry['max_gap_ms']['median'],0)} | {fmt(entry['peak']['median'],0)} | "
                f"{stats} | {raw} |"
            )
        lines.append("")
        old_m = summary.get((scenario, "old_fixed4"), {}).get("mibps", {}).get("median")
        new_m = summary.get((scenario, "new_auto"), {}).get("mibps", {}).get("median")
        fixed_m = summary.get((scenario, "new_fixed4"), {}).get("mibps", {}).get("median")
        prev_m = summary.get((scenario, "prev_auto"), {}).get("mibps", {}).get("median")
        def _p(v):
            return "n/a" if v is None else f"{v:+.1f}%"
        lines.append(
            f"Comparison (medians): new_auto={fmt(new_m)} MiB/s; "
            f"vs old_fixed4(6ef0961)={_p(pct(new_m, old_m))}; "
            f"vs new_fixed4(manual4)= {_p(pct(new_m, fixed_m))}; "
            f"vs prev_auto(deca67f)={_p(pct(new_m, prev_m))}.\n"
        )
    # rtt extra hint and manual16
    lines.append("## Extra: rtt70 AUTO_HINT=4 and manual16 (cap100)\n")
    lines.append("| scenario | variant | n | median MiB/s | min..max | raw MiB/s |")
    lines.append("| --- | --- | ---: | ---: | --- | --- |")
    for (scenario, variant), entry in sorted(summary.items()):
        if scenario == "rtt70" and variant == "new_hint4":
            pass
        elif scenario == "manual16_cap":
            pass
        else:
            continue
        m = entry["mibps"]
        lines.append(
            f"| {scenario} | {variant} | {entry['records']} | {fmt(m['median'])} | "
            f"{fmt(m['min'])}..{fmt(m['max'])} | {', '.join(f'{v:.2f}' for v in m['raw'])} |"
        )
    lines.append("")
    lines.append("## Pass/fail\n")
    failed = [r for r in records if not r["ok"]]
    lines.append(f"- samples: {len(records)}, failed: {len(failed)}")
    if failed:
        for rec in failed:
            lines.append(f"  - FAIL {rec['scenario']} {rec['variant']} round={rec['round']} log={rec['log']}")
    lines.append("")
    lines.append("## Notes\n")
    lines.append("- `mibps` is total download bytes / wall time for the library call, including disk writes and checkpoint saves; it excludes later final MD5/file publication and does not include cloud APIs.")
    lines.append("- `old_fixed4` is commit `6ef0961` (v1.3.37 original engine, auto=4 equal long ranges) built with a test-only probe added. Patch file: `.github/scripts/old_6ef0961_probe.patch`; product code of `6ef0961` is unchanged.")
    lines.append("- `new_fixed4` is commit `09c56bb` with `AUTO_LANES=4` (manual 4 fixed lanes, user-visible fallback). It should be close to `old_fixed4`; differences reflect shared-code changes in 029a834/09c56bb, not assertions being relaxed.")
    lines.append("- All samples are kept, including outliers; medians are reported with raw values. Runner VM CPU can vary between GitHub hosted runs; comparisons are within the same job/runner.")
    text = "\n".join(lines) + "\n"
    (out_dir / "summary.md").write_text(text, encoding="utf-8")
    print("\n" + text, flush=True)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--repo", default=".")
    ap.add_argument("--work-dir", default=None)
    ap.add_argument("--out-dir", default="download-perf-results")
    ap.add_argument("--rounds", type=int, default=3)
    ap.add_argument("--old-patch", default=".github/scripts/old_6ef0961_probe.patch")
    args = ap.parse_args()

    repo = Path(args.repo).resolve()
    workdir = Path(args.work_dir or os.environ.get("RUNNER_TEMP") or tempfile.gettempdir()) / "download-perf"
    workdir.mkdir(parents=True, exist_ok=True)
    out_dir = (repo / args.out_dir) if not Path(args.out_dir).is_absolute() else Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    runs_dir = out_dir / "runs"
    runs_dir.mkdir(parents=True, exist_ok=True)
    patch_path = Path(args.old_patch)
    if not patch_path.is_absolute():
        patch_path = repo / patch_path

    info_text = runner_info(repo)
    (out_dir / "runner-info.txt").write_text(info_text, encoding="utf-8")
    print(info_text, flush=True)

    target_dir = workdir / "target"
    target_dir.mkdir(parents=True, exist_ok=True)
    bins = {}
    # Prepare worktrees and build in a deterministic order (old, prev, new).
    worktrees = {}
    for build_name in ("old_6ef0961", "prev_deca67f", "new_09c56bb"):
        patch = patch_path if build_name == "old_6ef0961" else None
        wt = prepare_worktree(repo, workdir, build_name, BUILD_COMMITS[build_name], patch)
        worktrees[build_name] = wt
        if build_name == "old_6ef0961":
            diff = sh(["git", "-C", str(wt), "diff", "--stat"])
            (out_dir / "old-patch-applied.diffstat").write_text(diff.stdout, encoding="utf-8")
        bins[build_name] = build_probe(workdir, build_name, wt, target_dir, out_dir)

    records = []
    base_env = os.environ.copy()
    base_env["RUST_BACKTRACE"] = "1"
    base_env["RUST_TEST_THREADS"] = "1"

    def sample(scenario_name, variant_name, build_name, extra_env, round_index, order_index):
        bin_path = bins[build_name]
        env = base_env.copy()
        env.update(VARIANTS[variant_name]["env"] if variant_name in VARIANTS else {})
        env.update(extra_env)
        log_name = f"{scenario_name}__{variant_name}__r{round_index}.log"
        log_path = runs_dir / log_name
        cmd = [str(bin_path), "auto_dispatch_probe", "--ignored", "--nocapture", "--test-threads=1"]
        started = time.time()
        proc = run_with_rusage(cmd, env, log_path, timeout_s=240)
        text = log_path.read_text(encoding="utf-8", errors="replace")
        # The Rust test harness may print `test <name> ... ` without a newline
        # before stderr eprintln! output, so match the probe line anywhere.
        auto_lines = [
            m.strip()
            for m in re.findall(r"(?:^|\s)(auto stats=.*?bins=\[[0-9,\s]*\])", text, re.M)
        ]
        passed_marker = "test result: ok. 1 passed; 0 failed" in text
        parsed = parse_auto_line(auto_lines[-1]) if auto_lines else {}
        ok = proc["exit_code"] == 0 and not proc["timed_out"] and passed_marker and "mibps" in parsed
        rec = {
            "scenario": scenario_name,
            "variant": variant_name,
            "build": build_name,
            "commit": BUILD_COMMITS[build_name],
            "env": {k: v for k, v in env.items() if k.startswith("AUTO_")},
            "round": round_index,
            "order_index": order_index,
            "ok": ok,
            "exit_code": proc["exit_code"],
            "timed_out": proc["timed_out"],
            "wall_s": proc["wall_s"],
            "rss_kib": proc["rss_kib"],
            "rss_mib": (proc["rss_kib"] / 1024.0) if proc["rss_kib"] else None,
            "cpu_s": proc["cpu_s"],
            "seconds": parsed.get("seconds"),
            "mibps": parsed.get("mibps"),
            "peak": parsed.get("peak"),
            "pieces": parsed.get("pieces"),
            "writes": parsed.get("writes"),
            "saves": parsed.get("saves"),
            "json": parsed.get("json"),
            "max_gap_ms": parsed.get("max_gap_ms"),
            "pace": parsed.get("pace"),
            "first": parsed.get("first"),
            "rate": parsed.get("rate"),
            "n": parsed.get("n"),
            "stats_raw": parsed.get("stats_raw"),
            "stats_target": parsed.get("stats_target"),
            "stats_peak": parsed.get("stats_peak"),
            "stats_probes": parsed.get("stats_probes"),
            "stats_reductions": parsed.get("stats_reductions"),
            "stats_pending": parsed.get("stats_pending"),
            "stats_grouped": parsed.get("stats_grouped"),
            "bins": parsed.get("bins", []),
            "raw_auto_line": auto_lines[-1] if auto_lines else None,
            "log": str(log_path.relative_to(out_dir)),
            "timestamp": started,
        }
        records.append(rec)
        print(
            f"[run] {scenario_name:10s} {variant_name:12s} round={round_index} "
            f"{'OK' if ok else 'FAIL'} median_sample_mibps={fmt(rec['mibps'])} "
            f"seconds={fmt(rec['seconds'],3)} rss_mib={fmt(rec['rss_mib'])} cpu_s={fmt(rec['cpu_s'],3)} "
            f"writes={fmt(rec['writes'],0)} saves={fmt(rec['saves'],0)} stats={rec['stats_raw']}",
            flush=True,
        )
        if not ok:
            print("---- failure log tail ----", flush=True)
            print("\n".join(text.splitlines()[-40:]), flush=True)
            print("---- end failure log ----", flush=True)
        return rec

    # Main matrix: per scenario, per round, rotated order.
    orders = [BASE_ORDER[:], list(reversed(BASE_ORDER)), BASE_ORDER[2:] + BASE_ORDER[:2]]
    for scenario_name, scenario_env, desc in MAIN_SCENARIOS:
        print(f"\n=== scenario {scenario_name}: {desc} ===", flush=True)
        for round_index in range(args.rounds):
            order = orders[round_index % len(orders)]
            for order_index, variant_name in enumerate(order):
                sample(
                    scenario_name,
                    variant_name,
                    VARIANTS[variant_name]["build"],
                    scenario_env,
                    round_index,
                    order_index,
                )
            if scenario_name == "rtt70":
                sample(
                    scenario_name,
                    "new_hint4",
                    "new_09c56bb",
                    {"AUTO_RTT": "70", "AUTO_HINT": "4"},
                    round_index,
                    len(order),
                )

    # Optional manual16 check on cap100.
    print("\n=== scenario manual16_cap: manual 16 lanes, 100 ms/MiB per connection ===", flush=True)
    manual_variants = [("old_manual16", "old_6ef0961", {"AUTO_LANES": "16"}),
                       ("new_manual16", "new_09c56bb", {"AUTO_LANES": "16"})]
    for round_index in range(args.rounds):
        ordered = manual_variants if round_index % 2 == 0 else list(reversed(manual_variants))
        for order_index, (variant_name, build_name, env) in enumerate(ordered):
            sample(
                "manual16_cap",
                variant_name,
                build_name,
                {"AUTO_PACE": "100", **env},
                round_index,
                order_index,
            )

    (out_dir / "results.json").write_text(
        json.dumps(records, indent=2, ensure_ascii=False), encoding="utf-8"
    )
    summary = summarize(records, MAIN_SCENARIOS, VARIANTS)
    write_summary(summary, records, info_text, out_dir, workdir, args)
    failed = [r for r in records if not r["ok"]]
    print(f"\n[done] samples={len(records)} failed={len(failed)} results={out_dir}", flush=True)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
