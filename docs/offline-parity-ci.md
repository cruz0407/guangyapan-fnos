# Offline parity CI (`offline-parity-ci.yml`)

Independent read-only CI workflow for the offline, loopback-only differential
suites already on `main`. It adds a new workflow file, one minimal baseline
reporting script (`.github/scripts/check_oss_safety_baseline.py`) and this
document; it does not modify `rust-ci.yml`, `packaging-ci.yml`, `release.yml`,
Rust business code, the sealed legacy package, archived evidence or any judge
assertion.

## Boundary and guarantees

- `permissions: contents: read`; no `secrets`, no token, no write scope.
- No release, no GitHub Release, no `git push`, no NAS/system service access.
- Targets are the sealed legacy checkout (`a422a06` materialized by
  `tests/packaging_audit` via `git archive`) or synthetic vectors; every cloud
  exchange goes through a loopback fake cloud / loopback OSS endpoint and fake
  credentials. No real cloud, OSS, NAS or system trust store is touched.
- Every job has an explicit `timeout-minutes`; the workflow uses
  `concurrency` with `cancel-in-progress: true`.
- Dependencies are fixed: `python3` from the runner (no `pip install`), one apt
  package `python3-cryptography` only for the loopback CA, Rust `1.97.1` via the
  SHA-pinned `dtolnay/rust-toolchain`, Node.js `20` for the legacy
  `build_fpk.py` frontend gate. All `uses:` refs are pinned to commit SHAs.
- Known legacy failures are never skipped or relaxed: they are reported
  separately (see "Known legacy failure baseline").

## Jobs

| Job | Suite | Cases | Local result (Windows) | Est. Actions time | Timeout |
| --- | --- | --- | --- | --- | --- |
| `upgrade-parity` | `tests.upgrade_parity.test_upgrade_parity` (D4 legacy `cmd/*` sandbox) | 58 | OK, 31.1 s | 0.5-1.5 min | 15 min |
| `remaining-parity` | `tests.remaining_parity` discover (D5 HTTP interfaces vs legacy target) | 23 | OK, 61.6 s | 1.5-3 min (incl. apt) | 20 min |
| `remaining-negative-controls` | `tests/remaining_parity/run_negative_controls.py` (temp copy) | 10 controls | 10/10 hit, 90.5 s | 2-4 min | 20 min |
| `oss-parity` | `tests.oss_parity` discover (B13 legacy upload contract, fake `oss2`) | 39 | OK, 5.4 s | 0.3-1 min | 10 min |
| `oss-negative-controls` | `tests/oss_parity/run_negative_controls.py` (temp copy) | 24 controls | 24/24 hit, 49.6 s | 1-2 min | 15 min |
| `oss-safety-known-legacy-baseline` | `.github/scripts/check_oss_safety_baseline.py` (runs unmodified safety contract) | 4 | baseline locked, 1.3 s | 0.3-1 min | 10 min |
| `packaging-parity` | `tests.packaging_parity.test_packaging_parity` + `LifecycleStaticTests` | 12 + 3 | 12 OK 10.0 s; static LF checks fail locally only because Windows checkout is CRLF | 1-2 min | 20 min |
| `packaging-audit` | `tests.packaging_audit.test_packaging_audit` (B12 legacy vs Rust) | 1 (38+10 controls) | OK, 222.4 s | 4-8 min | 25 min |
| `legacy-python-unit` | `tests.test_cloud_clear`, `test_global_speed`, `test_ratelimit`, `test_transfer_eta`, `test_transfer_limit`, `test_integration_jobs` | 33 | OK, 19 tests 6.0 s + 14 tests 2.2 s | 0.5-1.5 min | 10 min |

All nine jobs are independent and run in parallel on `ubuntu-latest` for
`push` to `main`, `pull_request` and `workflow_dispatch`.

### Already covered elsewhere (not duplicated)

- `rust-ci.yml`: `tests.parity` POSIX/auth/transfer and integration HTTP parity
  against the Rust binary; `tests/download_parity/run_c7_isolated.py` (C7);
  `tests/hash_parity/run_c8_isolated.py` (C8); cargo fmt/clippy/test/build.
- `packaging-ci.yml`: `packaging/fpk-packager` crate tests,
  `tests.packaging_ci.test_verify_fpk`, and per-arch FPK build/verify.
- `release.yml`: FPK release build/publish on `main` (unchanged).

## Known legacy failure baseline (reported separately, not green)

These are sealed-legacy risks recorded by the judges; the workflow does not
skip them or weaken any assertion:

1. `SAFE-OSS-01` (`test_SAFE_OSS_01_156_without_fileid_must_not_report_success`):
   **FAIL on sealed legacy** — `code=156` without `data.fileId` still reports
   instant success with `fileId: null`.
2. `SAFE-OSS-02` (`test_SAFE_OSS_02_flash_completed_event_must_wait_for_poll_confirmation`):
   **FAIL on sealed legacy** — `completed` is emitted before the poll confirms
   `fileId`.
3. `SAFE-OSS-03` (`test_SAFE_OSS_03_flash_poll_timeout_must_not_have_emitted_completed`):
   **FAIL on sealed legacy** — flash poll timeout has already emitted
   `completed`.
4. `SAFE-OSS-04` (`test_SAFE_OSS_04_physical_timeout_raises_without_completed_success_event`):
   **ok** — positive legacy control; physical upload success is decided by the
   polled `fileId`.

`oss-safety-known-legacy-baseline` runs the unmodified
`tests.oss_parity.audit_safety_contract` through
`.github/scripts/check_oss_safety_baseline.py`, prints each item's expected vs
actual result, and exits 0 only when the classification is exactly items 1-3
`FAIL` and item 4 `ok`. A changed baseline fails the job; the three failures are
reported as legacy risks and are **never counted as passing**.

Pre-existing known legacy defect already handled by the existing C7 job in
`rust-ci.yml` (not duplicated here): `E-R2 legacy-builtin` fails
(`LEGACY-DEFECT-01`), and `run_c7_isolated.py` asserts that exact expected
failure as an observation rather than counting it as a pass.

## Not in CI yet (unstable or unverified on Linux)

- `tests.packaging_parity.test_lifecycle_stop.LifecycleBehaviorTests`: the
  Windows local run skips it (requires a built target binary);
  `test_packager_normalizes_crlf_lifecycle_scripts` fails on Windows only
  because the local checkout has CRLF. Its Linux mock mode has not been run
  locally, so it is left out until a first Actions verification; behavior
  coverage overlaps `packaging_audit`'s `lifecycle_behavior.sh` (51 checks),
  which does run in `packaging-audit`.
- `OSS_PARITY_SAFE_DELIVERY=1` mode on legacy Python: this mode is for the Rust
  adapter with external read-only adapters, not the sealed legacy target; it
  is not applicable to this workflow and must not be forced green on legacy.
- `tests/parity` cloud/login modules require the Rust server built by
  `rust-ci.yml`; already covered there.
- `tests/packaging_parity/run_parity.py` and `run_negative_controls.py` as
  standalone commands are subsumed by the unittest suite (which runs those
  controls).

## Risks and platform notes

- `packaging-audit` needs full git history (`fetch-depth: 0`) so
  `git archive a422a06` works, plus `origin/main` metadata and Node.js for
  `build_fpk.py`'s frontend syntax gate. The workflow ensures `origin/main` and
  installs Node.js 20.
- `remaining-parity` and `remaining-negative-controls` install
  `python3-cryptography` via apt for the throwaway loopback CA; this is the
  only runtime package installation and requires runner apt network access.
- `packaging-audit`'s lifecycle behavior checks bind `127.0.0.1:8998` in an
  isolated temp `TRIM_*` sandbox and skip if the port is busy (runner has no
  service on 8998). Other suites use ephemeral loopback ports.
- `legacy-python-unit` includes existing rate/timing assertions with wide
  margins; a heavily loaded runner could affect them, but local runs took
  about 8 s total.
- Local Windows runs cannot validate: Linux native bash behavior, LF checkout
  for `packaging/rust/cmd/*` static assertions, cargo build on Linux, apt
  `python3-cryptography`, `actions/checkout`/`setup-node`/`rust-toolchain`
  setup, Node.js 20 gate, and actual workflow scheduling/artifacts.
- D64 (Windows local testing): besides D61's `BIND_ADDR=127.0.0.1` harness
  default, `cargo test` on Windows no longer binds `0.0.0.0` at all. The
  `main.rs` unspecified-listener acceptance test is `#[cfg(not(windows))]`
  (Linux CI/fnOS still runs it) while Windows only asserts the pure
  `bind_ip(None)` default and a loopback listener; `host_env::detect_local_ip`
  keeps the legacy UDP probe on Unix/fnOS but uses hostname → `127.0.0.1` on
  Windows so local tests never trigger Windows Firewall prompts. Production
  fnOS default `0.0.0.0` listening and packaging are unchanged.

## Local validation record (Windows workspace, this branch)

- YAML parses with PyYAML 6.0.3; 9 jobs, `permissions: {contents: read}`, every
  job has `timeout-minutes`, referenced `tests/*.py` and
  `.github/scripts/*.py` paths exist.
- `python .github/scripts/check_oss_safety_baseline.py`: exit 0, exact baseline
  (SAFE-OSS-01..03 expected FAIL, SAFE-OSS-04 expected ok).
- `python -m unittest tests.upgrade_parity.test_upgrade_parity`: 58 passed.
- `python -m unittest discover -s tests/remaining_parity -p "test_*.py"`:
  23 passed.
- `python tests/remaining_parity/run_negative_controls.py`: 10/10 hit.
- `python -m unittest discover -s tests/oss_parity -p "test_*.py"`:
  39 passed.
- `python tests/oss_parity/run_negative_controls.py`: 24/24 hit.
- `python -m unittest tests.packaging_parity.test_packaging_parity`:
  12 passed.
- `python -m unittest tests.packaging_parity.test_lifecycle_stop.LifecycleStaticTests`:
  fails locally on CRLF checkout (9 LF subtest failures) — expected Windows
  checkout artifact, to be confirmed on Linux Actions.
- `python -m unittest tests.packaging_audit.test_packaging_audit`:
  1 passed (222.4 s).
- Legacy unit tests: 19 passed (6.0 s) and 14 passed (2.2 s).

Left for GitHub Actions to confirm: Linux native bash and `/proc` behavior,
LF checkout static lifecycle checks, cargo builds on Linux, apt cryptography,
action setup steps, and the `packaging-audit` Linux `lifecycle_behavior.sh`
port 8998 smoke path.