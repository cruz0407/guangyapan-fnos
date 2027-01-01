# FPK packaging CI (`packaging-ci.yml`)

Independent CI workflow for the Rust FPK packager in `packaging/`. It does not
modify `rust-ci.yml`, the legacy Python archive, `build_fpk.py` or the
P1 packager sources. Formal Rust FPK releases are built and published by
`.github/workflows/release.yml`.

## Jobs

| Job | What it does |
| --- | --- |
| `packager-tests` | Runs `cargo test --offline --manifest-path packaging/fpk-packager/Cargo.toml` and the isolated verifier/compatibility tests in `tests/packaging_ci/test_verify_fpk.py` and `tests/packaging_ci/test_deploy_compat.py`. |
| `package-verify` (matrix `x86_64`, `arm64`) | Compiles the Rust server binary on `ubuntu-22.04` (Rust `1.97.1` + arm64 cross linker retained; glibc 2.35 / arm64 cross libc) for `x86_64-unknown-linux-gnu` / `aarch64-unknown-linux-gnu` via `packaging/build_fpk.sh build-rust` (D47: reads `packaging/rust/manifest` version and injects `GYP_RUNTIME_VERSION=1.4.3`), checks GLIBC symbol versions <= 2.36 with `tests/packaging_ci/check_glibc.py` (built binary + FPK payload), builds the FPK with `packaging/build_fpk.sh --profile rust`, verifies it with `tests/packaging_ci/verify_fpk.py --smoke-start`, then runs `tests/packaging_ci/debian12_smoke.sh` inside a `debian:12` container (arm64 via QEMU) for binary/FPK start/stop, `0.0.0.0` LAN bind, `BIND_ADDR=127.0.0.1` override, packaged `--version` / startup log / `/api/settings` runtime-version assertions and legacy-data isolation. |

The workflow runs on `push` to `main`, `pull_request` and `workflow_dispatch`.
It has `permissions: contents: read`, uses no secrets, detects required tools
with `command -v` and only installs missing packages through bounded,
timeout-wrapped apt commands (D65, see below), and uploads the FPK files as
short-lived Actions artifacts (no GitHub Release, no push).

## Release workflow (`release.yml`)

`release.yml` publishes the formal Rust FPK release and runs four jobs. It
triggers on `push` to `main` (auto mode: publish only when `packaging/rust/manifest`
was bumped and the target tag/Release is new; skip successfully when already
published or not bumped; fail when the tag exists without a Release) and on
`workflow_dispatch` (strict manual mode). Concurrency stays
`rust-fpk-release-main` with `cancel-in-progress: false`; the workflow-level
permission is `contents: read` and only the `publish` job raises it to
`contents: write`.

| Job | Needs / condition | What it does |
| --- | --- | --- |
| `check` | none | Read-only `.github/scripts/check_release_version.py` guard; outputs `should_release`, `target_tag`, `version`. |
| `web-contract` | `needs: check`, `if: needs.check.outputs.should_release == 'true'` | Same-SHA committed web snapshot integrity check only: `actions/setup-node` 24.16.0 with npm cache, `npm ci --no-audit --no-fund`, `npm run verify` (vite build + committed snapshot compare). Full `format:check`/`typecheck`/`npm test`/`cargo fetch`/`cargo build`/`static_assets`/`next_assets`/`legacy_entry` checks belong to PR CI and the main `web-next-ci.yml` / `rust-ci.yml` runs and are not repeated in the release workflow; `npm run verify` still fails on a stale committed snapshot so an outdated snapshot cannot be released. |
| `build` (matrix `x86_64`, `arm`, `fail-fast: false`) | `needs: [check, web-contract]`, `if: needs.check.outputs.should_release == 'true'` | Both architectures compile in parallel on `ubuntu-22.04` with Rust 1.97.1 (`targets: ${{ matrix.target }}`). Each leg installs only the tools it needs (x86_64: `readelf` + `cmake`; arm: also `aarch64-linux-gnu-gcc`/`aarch64-linux-gnu-ar` cross toolchain and libc headers) via the bounded apt pattern, runs `./packaging/build_fpk.sh build-rust --target <target>` (injects `GYP_RUNTIME_VERSION` from the manifest), builds the FPK with `./packaging/build_fpk.sh build --repo . --profile rust --arch <fpk_arch> --binary ... --scripts packaging/rust/cmd --out-dir dist`, checks GLIBC <= 2.36 with `check_glibc.py`, verifies the FPK with `verify_fpk.py` (x86_64 with `--smoke-start`, arm static layout/ELF verification), and uploads `dist/*.fpk` as artifact `fpk-<arch>`. |
| `publish` | `needs: [check, web-contract, build]`, `if: needs.check.outputs.should_release == 'true'`, `permissions: contents: write` | Downloads both matrix artifacts (`pattern: fpk-*`, `merge-multiple: true`) into `dist`, resolves and cross-checks version/tag, generates `SHA256SUMS.txt`, extracts release notes with `.github/scripts/extract_release_notes.py`, re-checks that the Release does not exist (`gh release view`), then runs `gh release create ... --target main --latest`. It installs neither Node nor Rust and never edits, uploads to or deletes an existing Release. |

Because `build` needs `web-contract` and `publish` needs the whole `build`
matrix, a stale snapshot or any failed architecture blocks publishing while the
two architecture legs still build and verify in parallel. Compared with the
previous sequential single-job release, the duplicate PR-CI test suite is gone
and the two Rust/FPK builds no longer queue behind each other.

## Bounded apt tool installation (D65, extended by D67)

`packaging-ci.yml` and `release.yml` no longer run a bare
`sudo apt-get update -qq`; D67 applies the same form to `rust-ci.yml` and
`offline-parity-ci.yml` (see the D67 section below). Each tool-install step
has a 10 minute `timeout-minutes` cap and works as follows:

1. Detect required tools with `command -v`: `readelf` (binutils) and `cmake`
   for both matrix legs, plus `aarch64-linux-gnu-gcc` and
   `aarch64-linux-gnu-ar` (package `gcc-aarch64-linux-gnu`) for the arm64 leg;
   the arm64 path also compiles a `#include <sys/types.h>` probe with
   `aarch64-linux-gnu-gcc -E` because `--no-install-recommends` does not pull
   the cross libc headers, so `libc6-dev-arm64-cross` is installed explicitly.
   `release.yml` runs the same detection per `build` matrix leg: the
   `x86_64` leg checks only `readelf` and `cmake`, while the `arm` leg also
   checks and installs the arm64 cross compiler/ar and libc headers. If
   everything is present, apt is skipped entirely.
2. For missing tools only, first try
   `sudo timeout 180s apt-get install -y -qq --no-install-recommends ...`
   using the runner's existing apt lists (no initial `update`).
3. If that fails, refresh lists with
   `sudo timeout 120s apt-get -o Acquire::http::Timeout=15 -o Acquire::https::Timeout=15 -o Acquire::Retries=2 -o Acquire::ForceIPv4=true update -qq`,
   then retry the bounded install (180 s). Failures are not hidden and still
   fail the job.
4. Print each required tool's resolved path and version at the end of the step.

`tests/packaging_ci/test_deploy_compat.py` guards all workflows against
reintroducing an unbounded `apt-get` call or dropping the step timeout.

## All-workflow bounded apt guard (D67)

The Rust CI (`rust-ci.yml`) and `offline-parity-ci.yml` still carried
plain `sudo apt-get update -qq` / `sudo apt-get install -y -qq` commands, so
the arm64 leg could hang on `Run sudo apt-get update -qq`. D67 converts every
remaining apt step to the same bounded, detection-first pattern as D65 and
adds a workflow-wide static guard:

- `rust-ci.yml` `Install arm64 cross toolchain` (arm64 matrix leg only):
  `command -v` probes for `cmake`, `aarch64-linux-gnu-gcc` and
  `aarch64-linux-gnu-ar`, plus a `#include <sys/types.h>` compile probe with
  `aarch64-linux-gnu-gcc -E`; missing pieces install
  `gcc-aarch64-linux-gnu`, `libc6-dev-arm64-cross` (and `cmake`).
- `rust-ci.yml` `Install Python cryptography` and both
  `Install python3-cryptography (throwaway CA)` steps in
  `offline-parity-ci.yml`: `python3 -c "import cryptography"` decides whether
  `python3-cryptography` is needed.
- Every apt-carrying step declares `timeout-minutes: 10`, runs under
  `set -euo pipefail`, first tries
  `sudo timeout 180s apt-get install -y -qq --no-install-recommends ...`
  against the runner's existing apt lists, and only on failure refreshes with
  `sudo timeout 120s apt-get -o Acquire::http::Timeout=15 -o Acquire::https::Timeout=15 -o Acquire::Retries=2 -o Acquire::ForceIPv4=true update -qq`
  followed by one bounded retry install. Failures still fail the job. Each
  step ends by printing the resolved paths and `--version` output of the
  required tools / Python module.
- `tests/packaging_ci/test_deploy_compat.py`
  (`test_all_workflows_guard_apt_get_in_bounded_conditional_steps`) walks
  every `.github/workflows/*.yml` and asserts that every apt-get command line
  is `sudo timeout <seconds> apt-get`, lives inside a step with
  `timeout-minutes: 10`, a tool/module detection guard, `set -euo pipefail`,
  `--no-install-recommends` and the four Acquire timeout options, and that
  only the four expected workflows (`release.yml`, `packaging-ci.yml`,
  `rust-ci.yml`, `offline-parity-ci.yml`) run apt-get at all. A new workflow
  containing apt-get fails the guard until it is converted the same way.

### D67 validation record (Windows workspace, 2026-12-24)

- All five `.github/workflows/*.yml` files parse with PyYAML 6.0.3 and every
  `run:` block passes `bash -n` (Git Bash).
- `python -m unittest -v tests.packaging_ci.test_deploy_compat`: 27 passed,
  including the new all-workflow apt guard.
- Local stubs: all tools/modules present -> zero `sudo` calls (prints
  `skipping apt-get.`); missing arm64 cross tools -> bounded install, then
  simulated failure -> bounded update with Acquire timeouts and bounded retry
  install; simulated apt failure exits non-zero (real errors are not hidden).
- Negative controls: a synthetic workflow with `sudo apt-get update -qq` or
  an inline `- run: sudo apt-get ...` is rejected by the static guard.
- On GitHub Actions: pending confirmation that all four workflows run green
  and the Rust CI arm64 leg no longer hangs on `apt-get update`.

## What `verify_fpk.py` asserts

The verifier is independent of the legacy Python builder and validates the
actual compiled ELF artifacts (never a `legacy-python` FPK):

- FPK filename is `guangyapan-<packaging/rust/manifest version>-<arch>.fpk` and
  matches the production Rust manifest (`appname=guangyapan-rust`,
  `version=1.4.3`, `service_port=8999`). The legacy root `manifest` must
  remain `guangyapan`/`1.2.19`/`8998`.
- Outer archive entries are exactly the rust contract: `cmd/`, `config/`,
  `app.tgz`, `manifest`, `cmd/*` (9 lifecycle scripts), `config/*`, and the
  three icon entries. No unexpected or missing entries.
- All outer/inner entries are owned by `0:0 root:root`; directory `cmd/`,
  `config/` are `0755`, `cmd/*` and `guangyapan-rs` are `0755`, data files are
  `0644`, and no symlink/other entry types are present.
- Manifest fields match `manifest` in the repository in fixed order with the
  arch-specific `platform` (`x86` / `arm`), `arch` (`x86_64` /
  `arm64 aarch64 arm`) and `changelog` prefix (`[X86_64 架构]` / `[ARM 架构]` followed by a space),
  LF-only and newline-terminated.
- Every text entry (`manifest`, `cmd/*`, `config/*`, `config.example.json`,
  `ui/config`) is UTF-8 and LF-only; `config.example.json` secrets are empty.
- Rust payload is exactly 32 files: no `.py`/`.sh` files, no `config.json`,
  27 `ui/images/*` entries, executable `guangyapan-rs` byte-identical to the
  compiled `--binary`.
- Launch entry: `cmd/main` and every `cmd/*` script have a bash shebang, pass
  `bash -n`, do not invoke `python`/`pip` executables, and `cmd/main`
  references and `nohup`-launches the `guangyapan-rs` entrypoint. The packaged
  `guangyapan-rs` is a little-endian ELF64 executable with a non-zero entry
  point, program headers, and the expected ELF machine (`EM_X86_64` = 62 or
  `EM_AARCH64` = 183), checked against the built binary and target triple.
- `--smoke-start` runs the packaged `cmd/main start` / `status` / `stop` flow
  in an isolated temp `TRIM_APPDEST`/`TRIM_PKGVAR` when the runner host matches
  the target architecture, verifies default `0.0.0.0` bind via `/proc/net/tcp`
  plus a non-loopback IPv4 connect when available, then verifies the explicit
  `BIND_ADDR=127.0.0.1` loopback override. D47: it also runs the packaged
  `guangyapan-rs --version` (with any ambient `GYP_RUNTIME_VERSION` removed so a
  missing build injection cannot be masked) and checks the startup init log line
  and `GET /api/settings.version` equal the manifest version
  (`1.4.3`) with no legacy `1.2.19`. The Debian 12 container smoke gate
  (`debian12_smoke.sh`) repeats binary execution, FPK lifecycle, runtime-version
  assertions, bind checks and a legacy `@appdata/guangyapan` sentinel on both
  matrix legs (arm64 via QEMU).

## Local validation of the workflow

```sh
# YAML syntax (PyYAML required; not used in CI)
python -c "import yaml; yaml.safe_load(open('.github/workflows/packaging-ci.yml', encoding='utf-8'))"

# Verifier negative controls + packager crate tests
cargo test --offline --manifest-path packaging/fpk-packager/Cargo.toml
python -m unittest -v tests.packaging_ci.test_verify_fpk
```

The workflow commands themselves (`cargo build --locked --release --target ...`,
`packaging/build_fpk.sh`, `verify_fpk.py`, `check_glibc.py`, `debian12_smoke.sh`)
can only be fully exercised on the GitHub Actions `ubuntu-22.04` runners; local
Windows runs use synthetic ELF headers, skip `--smoke-start`, and cannot run the
Debian 12 Docker container gate.

### Local validation record (Windows workspace, 2026-12-21)

- YAML parses with PyYAML 6.0.3; all shell `run:` bodies pass `bash -n`; every
  `packaging/` and `tests/` path referenced by the workflow exists and
  `packaging/build_fpk.sh` is executable (`100755`).
- `cargo test --offline --manifest-path packaging/fpk-packager/Cargo.toml`:
  12 passed.
- `python -m unittest -v tests.packaging_ci.test_verify_fpk`: 12 passed
  (both arch packages pass; 10 negative controls catch CRLF, bad mode, bad
  owner, manifest mismatch, missing `cmd/main`, Python tooling call,
  `config.json` leak, wrong binary bytes, wrong ELF machine, wrong filename).
- `python tests/packaging_ci/verify_fpk.py` against locally built x86_64/arm
  FPKs with synthetic ELF64 headers: both PASS; smoke start skipped on Windows
  as designed.

Not runnable locally (left for GitHub Actions):

- `dtolnay/rust-toolchain` setup on `ubuntu-latest` and `cargo build --locked
  --release --target x86_64-unknown-linux-gnu / aarch64-unknown-linux-gnu`
  (host only has the `x86_64-pc-windows-msvc` target and no Linux cross linker).
- Real apt-get install/update execution and timeout behavior on the arm64 leg
  (the bounded install branches are covered statically and with local stubs).
- Linux `--smoke-start` execution of `cmd/main` against the real ELF binary
  (native x86_64 leg); the AArch64 ELF is checked statically only.
- `actions/checkout`, `actions/upload-artifact` and actual workflow scheduling.

### D65 validation record (Windows workspace, 2026-12-24)

- Both workflows parse with PyYAML; the install step `run:` blocks pass
  `bash -n` (Git Bash).
- `python -m unittest -v tests.packaging_ci.test_deploy_compat`: 26 passed,
  including the new D65 check that neither workflow has a bare `apt-get` or an
  unbounded install/update call and that each install step has
  `timeout-minutes: 10`.
- Local stub run of the install logic confirmed: all tools present -> apt
  skipped; missing packages -> bounded install first, then (on simulated
  failure) bounded update with Acquire timeouts and bounded retry install;
  x86_64 leg does not require the arm64 cross tools.
- First GitHub Actions run (4a99ec2) showed the arm64 leg installing
  `gcc-aarch64-linux-gnu` with `--no-install-recommends` but failing on
  missing `sys/types.h`; fixed by explicitly installing
  `libc6-dev-arm64-cross` and probing the cross libc headers before skipping
  apt.
- Still to confirm on GitHub Actions: real runner apt network behavior and the
  arm64 / x86_64 package legs.

## Release validation boundaries

- Device-specific fnOS installation, upgrade (including the `10236` app-center
  update flow), rollback, uninstall, multi-NIC firewall policy and app-center
  signing are handled by the fnOS package manager; CI covers the packaged ELF,
  FPK lifecycle on Debian 12, bind behavior and legacy-data isolation.
- `ui/config` (`guangyapan-rust.Application`, port 8999) desktop micro-app
  window presentation and multi-NIC LAN reachability beyond the CI `0.0.0.0`
  socket and container IPv4 connect are environment-specific device checks.
- AArch64 ELF execution is covered by the QEMU `debian:12` container smoke gate
  in CI; additional arm64 hardware validation happens on target devices.
- `packaging-ci.yml` keeps `contents: read` and only uploads short-lived Actions
  artifacts; formal publishing is performed separately by `release.yml`
  (`push` to `main` plus `workflow_dispatch`; workflow-level `contents: read`,
  only the `publish` job gets `contents: write`). On pushes to `main`, a
  read-only `check` job runs `.github/scripts/check_release_version.py` first:
  when `packaging/rust/manifest` is strictly newer than every existing release
  and the target tag/Release do not exist, the `web-contract` snapshot check
  runs, the two-architecture `build` matrix builds and verifies x86_64 + arm
  FPKs in parallel, and `publish` creates the new tag/Release (Latest,
  x86_64 + arm FPK + `SHA256SUMS.txt`); when that Release already exists or the
  version is not bumped, the release is skipped successfully (ordinary
  non-bumping pushes stay green); when the tag exists without a matching
  Release the workflow fails and asks for manual handling (a published tag is
  never reused or moved). Manual `workflow_dispatch` stays strict and fails on
  any existing tag/Release or unbumped version. No step ever overwrites assets
  or notes of an existing Release.
- gzip compression optimisation (stored-block gzip is larger than the legacy
  zlib output) and the legacy node frontend syntax gate, both unchanged from
  the P1 packager scope.
