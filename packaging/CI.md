# FPK packaging CI (`packaging-ci.yml`)

Independent CI workflow for the Rust FPK packager in `packaging/`. It does not
modify `rust-ci.yml`, the legacy Python release workflow, `build_fpk.py` or the
P1 packager sources.

## Jobs

| Job | What it does |
| --- | --- |
| `packager-tests` | Runs `cargo test --offline --manifest-path packaging/fpk-packager/Cargo.toml` and the verifier negative-control unit tests in `tests/packaging_ci/test_verify_fpk.py`. |
| `package-verify` (matrix `x86_64`, `arm64`) | Compiles the current Rust server binary for `x86_64-unknown-linux-gnu` / `aarch64-unknown-linux-gnu` (same Rust `1.97.1` toolchain and arm64 cross-linker setup as `rust-ci.yml`), builds the FPK with `packaging/build_fpk.sh --profile rust`, then verifies the produced FPK with `tests/packaging_ci/verify_fpk.py`. |

The workflow runs on `push` to `main`, `pull_request` and `workflow_dispatch`.
It has `permissions: contents: read`, uses no secrets, installs only
`gcc-aarch64-linux-gnu` and `cmake` on the arm64 matrix leg, and uploads the
FPK files as short-lived Actions artifacts (no GitHub Release, no push).

## What `verify_fpk.py` asserts

The verifier is independent of the legacy Python builder and validates the
actual compiled ELF artifacts (never a `legacy-python` FPK):

- FPK filename is `guangyapan-<manifest version>-<arch>.fpk` and matches the
  repository `manifest` version.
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
  the target architecture (the x86_64 matrix leg on `ubuntu-latest`). The arm64
  cross-built ELF is validated statically only; no qemu is installed.

## Local validation of the workflow

```sh
# YAML syntax (PyYAML required; not used in CI)
python -c "import yaml; yaml.safe_load(open('.github/workflows/packaging-ci.yml', encoding='utf-8'))"

# Verifier negative controls + packager crate tests
cargo test --offline --manifest-path packaging/fpk-packager/Cargo.toml
python -m unittest -v tests.packaging_ci.test_verify_fpk
```

The workflow commands themselves (`cargo build --locked --release --target ...`,
`packaging/build_fpk.sh`, `verify_fpk.py`) can only be fully exercised on the
GitHub Actions `ubuntu-latest` runners; local Windows runs use synthetic ELF
headers and skip the `--smoke-start` execution.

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
- `apt-get install gcc-aarch64-linux-gnu cmake` on the arm64 leg.
- Linux `--smoke-start` execution of `cmd/main` against the real ELF binary
  (native x86_64 leg); the AArch64 ELF is checked statically only.
- `actions/checkout`, `actions/upload-artifact` and actual workflow scheduling.

## Still unverified / explicitly out of scope

- Real fnOS installation, upgrade (including the `10236` app-center update
  flow), rollback and uninstall. `cmd/*` behavior on a real fnOS device
  (`useradd`, `fuser`, `pkill`, `chown`, `TRIM_*`, app-center signing) is not
  exercised by this CI.
- `ui/config` micro-app window startup against `guangyapan-rs` on the fnOS
  desktop, and the Rust server binding `127.0.0.1` instead of `0.0.0.0`.
- Executing the cross-compiled AArch64 ELF on a real arm64 Linux host/fnOS
  (cross-build is compiled and statically validated here only).
- Publishing the produced FPKs to GitHub Releases or deploying them to a NAS;
  the workflow only uploads Actions artifacts with `contents: read`.
- gzip compression optimisation (stored-block gzip is larger than the legacy
  zlib output) and the legacy node frontend syntax gate, both unchanged from
  the P1 packager scope.
