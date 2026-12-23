# D23 Benchmark: sealed Python v1.2.19 (`a422a06`) vs Rust main

Independent benchmark workflow and runner comparing the sealed legacy Python
implementation (commit `a422a06`, exported read-only with `git archive`) and
the current Rust main binary on the **same** GitHub Actions runner, serially.

It adds only `benchmarks/` plus `.github/workflows/benchmark-ci.yml`. It does
not modify the legacy Python code, archived evidence, business code, existing
judge assertions, other branches/workflows, or CI semantics. It never pushes,
publishes a release, touches a real cloud/OSS/NAS/system service, or reads
secrets; the workflow uses `permissions: contents: read` and no `secrets`.

## Files

| Path | Purpose |
| --- | --- |
| `benchmarks/run_benchmarks.py` | Orchestrator: read-only legacy export, isolated server runs, cold start / RSS / HTTP load / hash / CLI / footprint measurements, JSON + Markdown output, `GITHUB_STEP_SUMMARY` append. |
| `benchmarks/hash_workload.py` | Times the sealed legacy `guangyapan/hash_utils.py` for `all` (MD5+GCID+CID) and `md5`. |
| `benchmarks/hash_bench.rs` | Benchmark-only Rust helper linking the public `guangyapan_hash` library API. |
| `.github/workflows/benchmark-ci.yml` | Independent workflow on `ubuntu-latest` with full history (`fetch-depth: 0`) for the `a422a06` export. |
| `benchmarks/README.md` | This document. |

## What is measured

All measurements run sequentially on one runner, in isolated temporary
directories with an ephemeral loopback port for every server start. A fresh
synthetic `config.json` (no tokens, no password, integration disabled, STRM
disabled, download/STRM dirs inside the temp dir, fixed dummy
`web_session_secret`) is written per run; no user/NAS config is read or
written. Proxy environment variables are cleared and loopback is added to
`NO_PROXY`. Both servers are started with explicit `-p <port> -c <config>` and
`BIND_ADDR=127.0.0.1` (D61: loopback-only on Windows/dev hosts so local runs do
not trigger Windows Firewall prompts; explicit `extra` overrides still win, and
the production fnOS default remains `0.0.0.0`):

- legacy: `python3 <read-only a422a06 export>/cli.py server -p PORT -c CONFIG`
- Rust: `target/release/guangyapan-rs server -p PORT -c CONFIG`

1. **Cold start to HTTP ready** — `time.perf_counter()` from just before
   `Popen` until `GET /api/web-auth/status` returns HTTP 200 with
   `{"enabled": false, "authenticated": true}`. Fresh isolated config per run,
   2 ms poll interval, alternating legacy/Rust order across repeats, process
   terminated after each run. Reports all samples, median, min, max, stdev and
   relative spread; also reads RSS immediately at readiness when `/proc`
   exists (Linux).
2. **Idle RSS and RSS under loopback HTTP load** — after readiness and a
   0.3 s settle, idle `VmRSS` is sampled 5 times 0.1 s apart; then 3 warmup
   GETs, followed by repeated concurrent GET rounds over
   `/api/web-auth/status`, `/api/settings` and `/api/transfers` with fresh
   HTTP/1.1 connections per request. Conditions: concurrency/tasks
   `1/20`, `4/40`, `8/80`, repeated `--load-repeats` (default 3). `VmRSS` is
   sampled every 10 ms during each round (peak + median per round, median/max
   across rounds, plus median throughput and elapsed time).
3. **MD5/GCID/CID hash throughput** — one deterministic pseudo-random file
   (SHAKE-256 seed chunks; default 64 MiB, SHA-256 recorded). Each process
   performs warmup iterations then times only the hash call
   (`perf_counter` / `Instant`) for `--hash-repeats` (default 5). Ops:
   `all` (legacy `calculate_all_hashes`: single-pass MD5 + GCID + CID),
   `gcid_cid` (`calculate_gcid_cid`; both implementations compute the
   single-pass kernel internally) and `md5` (`calculate_file_md5`). Legacy runs from the read-only `a422a06`
   export; Rust calls only public `guangyapan_hash` API through
   `benchmarks/hash_bench.rs`. Hash results must match exactly; a mismatch
   fails the job. Reports median throughput (MiB/s), spread and speedup.
4. **Loopback HTTP download queue** — **N/A**, see below.
5. **CLI / footprint reference** — wall-clock `<legacy python> cli.py --help`
   vs `<rust binary> --help` (alternating order, repeated, median); reference
   sizes for the `a422a06` export tree and the Rust release binary.

Every series stores its raw samples and summary statistics; no single run is
used as a benchmark result. If `/proc/<pid>/status` is unavailable (e.g.
Windows), RSS fields are explicitly `N/A` rather than estimated.

## Outputs

- `benchmark-results/benchmark.json` — full structured results, environment,
  inputs, raw samples, per-run errors (if any), N/A reasons.
- `benchmark-results/benchmark.md` — Markdown tables.
- Appended to `$GITHUB_STEP_SUMMARY` when that environment variable is set.
- Uploaded as the `benchmark-results` Actions artifact (retention 14 days,
  never a GitHub Release).

Environment metadata records runner OS/arch/image, platform/kernel, CPU model,
logical CPU count, total memory (Linux `/proc/meminfo`), Python/Rust/Cargo
versions, repo `HEAD`/branch, legacy commit, and manifest/crate versions.

## Downloads queue: explicit N/A

The loopback HTTP download-queue throughput / peak RSS / completion-time item
is **N/A** for both implementations in this offline CI. The sealed legacy
`a422a06` download queue and Rust main both obtain signed download URLs through
the real Guangyapan cloud client using server-side credentials; production
routes expose no injectable base URL or fake-cloud hook, so a local loopback
download queue cannot be driven without touching real cloud or changing
business code. No numbers were measured or estimated for this item.

The HTTP load item above is a **simulated loopback** static/API workload only.
Real downloads, real cloud signed URLs, real fnOS installation behavior, NAS
storage I/O and WAN performance are **not verified** by this benchmark.

## Build and run

```sh
# 1. Build Rust release binary + library, then the benchmark-only helper.
cargo build --locked --release --bin guangyapan-rs --lib
rustc --edition 2024 -O benchmarks/hash_bench.rs \
  --extern guangyapan_hash=target/release/libguangyapan_hash.rlib \
  -L dependency=target/release/deps \
  -o target/release/hash_bench

# 2. Run the full benchmark (requires git history containing a422a06).
python3 benchmarks/run_benchmarks.py \
  --repo . \
  --legacy-commit a422a06 \
  --rust-bin target/release/guangyapan-rs \
  --rust-hash-bench target/release/hash_bench \
  --output-dir benchmark-results \
  --hash-mib 64 \
  --hash-repeats 5 \
  --cold-start-repeats 5 \
  --load-repeats 3 \
  --cli-repeats 5
```

Optional flags: `--legacy-root <dir>` (use a pre-existing export for local
validation only; workflow never passes it), `--hash-mib`, `--hash-repeats`,
`--hash-warmup`, `--cold-start-repeats`, `--load-repeats`, `--cli-repeats`,
`--server-timeout`.

The workflow job has `timeout-minutes: 35`. Expected Actions time on a cold
cache: about 4-8 min for `cargo build --locked --release --bin ... --lib` plus
helper compile, and about 1-3 min for the benchmark itself (5 cold starts per
implementation, 64 MiB hash repeats, 3 load rounds per condition, 5 CLI
repeats). No apt/pip packages are installed.

## Local validation (Windows workspace)

Local benchmark server subprocesses are forced to `BIND_ADDR=127.0.0.1`, so a
Windows local run only listens on loopback; the Rust binary's production
default (`0.0.0.0`) is unchanged. Local commands can validate script syntax, YAML, the legacy read-only export,
the Rust helper link/build, and a full local run. What still needs GitHub
Actions Linux (`ubuntu-latest`): Linux `/proc/<pid>/status` RSS sampling,
POSIX read-only export enforcement, runner image/OS/CPU metadata,
`actions/checkout`/`upload-artifact`/`dtolnay/rust-toolchain`, and real
workflow scheduling/artifact publication. Windows local runs report RSS as
`N/A`, do not enforce POSIX read-only export, and are much lower confidence
for cold-start/throughput numbers than the Linux runner.

Local Windows validation performed on this branch (non-authoritative):

- `cargo build --locked --release --bin guangyapan-rs --lib` and the `rustc`
  helper link both succeed with Rust 1.97.1.
- `python benchmarks/run_benchmarks.py --output-dir <temp> ...` with the
  default repeat counts exited 0 and produced JSON + Markdown containing all
  sections (cold start, idle/load, hash, CLI, footprint, N/A download queue);
  `all`, `gcid_cid` and `md5` hash results matched exactly; RSS fields were `N/A` on
  Windows; `GITHUB_STEP_SUMMARY` append was verified with a temporary file.
- YAML parses with PyYAML 6.0.3, workflow `run:` steps pass Git Bash `bash -n`,
  and all referenced paths exist.
