# Hash kernel notes (legacy `guangyapan/hash_utils.py` @ a422a06)

## Current full-file scheduling

The upload path keeps one GCID block and never reads ahead. On multicore
systems a lone file of at least 16 MiB may start one SHA-1 helper after a
2 MiB serial prefix. The reader owns MD5, CID, the GCID outer hash and all
callbacks. `overlap.rs` hands the helper a read-only `Arc` for the current
block and receives its digest before the next read. Competing large files or
three late replies retire the helper. The registration is released only after
join, including on cancellation, I/O error and unwinding. Earlier performance
notes below describe historical implementations. See the
[measurements and trade-offs](../../docs/reports/hash-throughput-1.3.23.md).

## Contract

- **MD5**: standard MD5 over all file bytes, lowercase hex (`calculate_file_md5`
  reads 1 MiB chunks; `calculate_all_hashes` updates it during the single pass).
- **GCID**: SHA-1 over the concatenation of raw 20-byte SHA-1 digests of each
  GCID block, uppercase hex. Block sizes (inclusive thresholds, integer only):
  - `size <= 0x0800_0000` (128 MiB): `262144` (256 KiB)
  - `size <= 0x1000_0000` (256 MiB): `524288` (512 KiB)
  - `size <= 0x2000_0000` (512 MiB): `1048576` (1 MiB)
  - otherwise: `2097152` (2 MiB)
- **CID**: SHA-1 over selected slices, uppercase hex:
  - `size < 61440`: whole file `(0, size)`
  - otherwise three 20480-byte slices `(0, 20480)`,
    `(mid, mid + 20480)`, `(size - 20480, size)` where `mid = size / 3`
    is integer floor (never floating-point).
- **Empty file**: MD5 = `d41d8cd98f00b204e9800998ecf8427e`; GCID/CID =
  uppercase SHA-1 of empty input `DA39A3EE...` (no inner chunk is produced).
- **Short reads / shrinking file**: chunk reads loop until the requested chunk
  length or EOF; partial/zero reads follow the legacy `_read_exact` behavior.

## Public file-level progress and cancellation API

- `CancelToken` (`new`, `cancel`, `is_cancelled`, cloneable/`Arc<AtomicBool>`).
- `calculate_all_hashes_with_progress_and_cancel(path, cancel: Option<&CancelToken>, progress: FnMut(u64, u64))`
  stats before opening (legacy `getsize` order), then runs the legacy progress
  cadence. Cancellation returns `io::ErrorKind::Interrupted` with message
  `CANCELLED_MESSAGE` (`"上传任务已取消"`, via `cancelled_error()`).
- `calculate_all_hashes_reader_with_control(reader, file_size, cancel, progress)`
  exposes the same contract for streams/short-read tests; existing
  `calculate_all_hashes`, `calculate_gcid_cid`, `calculate_file_md5` and helper
  signatures/results are unchanged.
- Cancellation is checked **before each chunk read** (not inside the short-read
  loop). It is also not checked inside the final EOF loop exit:
  - pre-cancelled non-empty file -> error before first read;
  - pre-cancelled empty file -> completes (loop never runs, legacy behavior);
  - callback cancel at the 16 MiB window of a >16 MiB file -> next loop
    iteration fails with `Interrupted` after exactly one progress event;
  - cancel set on the final EOF progress callback -> result is still returned;
  - `File` is dropped on every return path, closing the handle on cancel/error.
- Legacy Python edge evidence (isolated temp script against a422a06
  `hash_utils.py`):
  - empty pre-cancel: `EMPTY_PRE_CANCEL 0 d41d8cd98f00b204e9800998ecf8427e`
  - exact 16 MiB final-progress cancel:
    `EXACT16_FINAL_CANCEL_OK 16777216 [(16777216, 16777216)] 2c7ab85a893283e98c931e9511add182`
  - 16 MiB+1 first-progress cancel: raises `InterruptedError` at
    `[(16777216, 16777217)]`.

## Stat-to-read length changes

The declared size is fixed before opening, matching legacy `getsize` then
`open` + `_read_exact`:

- shortened stream: bytes actually read are hashed; `fileSize` and CID ranges
  stay based on the declared size, no progress event fires unless a qualifying
  chunk offset was reached, and EOF breaks the loop;
- grown stream: reads never exceed the declared size, extra bytes are ignored.
- Reader-level tests cover both cases deterministically; racing a real file
  mutation between `stat` and read is not black-box deterministic and remains
  covered by source-level semantics/unit readers.

## Memory boundary

`calculate_all_hashes_reader` allocates only the selected block-size buffer
(at most 2 MiB) and hashes streams; `calculate_file_md5` uses up to two 1 MiB buffers.
Tests include a declared 4 GiB stream that fails after 1.5 MB and asserts the
first/read request never exceeds the 2 MiB block for that size.

## Legacy ambiguities preserved (not new protocol decisions)

- For `size == 61440` the three 20480 slices cover the entire file; the
  discontinuity appears at `61441`, where byte 20480 is skipped.
- GCID uses inclusive `<=` block thresholds and hashes the SHA-1 **digest**
  bytes of each block (not the raw chunk).
- File-size mismatches (file grows/shrinks between `stat` and read) follow the
  declared size passed to the reader; shrinking files hash only bytes read.
- Progress callback cadence (`>= 16 MiB` or EOF) and cooperative cancellation
  are exposed in the public API above; upload/秒传 callers are intentionally
  not wired in this round.

## Deterministic evidence

Isolated samples are bytes `i -> (31*i + 7) & 0xff` for sizes 0, 1, 61439,
61440, 61441, 100000, 262144, 262145, 524288, 600000, 1048576. Expected
MD5/GCID/CID values were generated by legacy a422a06 `hash_utils.py` and are
asserted in `src/hash/tests.rs`.

Independent isolated comparison (legacy Python vs a temporary rustc -O harness
using this module) produced identical rows for all 11 samples:
`VECTOR_COMPARE_ALL_OK True`.

GCID 128 MiB threshold boundary also matched legacy on isolated zero samples
(removed after the run):

- `134217728` bytes: md5 `fde9e0818281836e4fc0edfede2b8762`,
  gcid `239FE6CB403FF3498686FC3172EF958499B161F2`,
  cid `D2258CFECEFDE0E3AD67DD5B9883A2BBC60890E8`
- `134217729` bytes: md5 `5f690ef42abb96cadfdaef8d15d72148`,
  gcid `07A062B60C0BCCDEBA1F220FD6D1B28326AFF01B`,
  cid `D2258CFECEFDE0E3AD67DD5B9883A2BBC60890E8`
  (`BIG_THRESHOLD_COMPARE_ALL_OK True`)

Failure cases covered by tests: missing file (`NotFound`), reader error
propagation (`PermissionDenied`), intentional stop on a declared 4 GiB stream
after 1.5 MB while asserting every read buffer stays `<= 2 MiB`, and short
reads (7 bytes per call) matching the legacy vector.

## B7 progress/cancel audit evidence

Against read-only `tests/hash_parity` (commit 0d15b32) with a temporary
JSON-lines adapter calling the new public API:

- `HASH_PARITY_TARGET_CAPS=progress,cancel`: `audit_hash_target_contract`
  **7/7 OK** (AB7-01..07 including progress events and cancel_before) and
  `discover -s tests/hash_parity` **8/8 OK** (legacy + command target).
- 26 fixed vectors remain 0-diff; `cargo test --offline --lib` has 13 hash tests
  (deterministic vectors + thresholds + cancellation timing + resource close +
  short reads + stat-size shrink/grow + bounded 2 MiB request for 4 GiB stream).
- Remaining unverified: real concurrent `stat`/file-length race on actual disks,
  OS permission/symlink failures beyond reader `PermissionDenied`, >512 MiB+1
  actual payload sampling (threshold function covered), and upload/秒传 wiring.

## D24 throughput work (no contract change)

### What was slow (measured, D23 helper, same runner)

`benchmarks/hash_bench.rs` → public `guangyapan_hash` API on the deterministic
64 MiB file: the kernel was a pure scalar Rust build with a per-step `match`
dispatch, an 80-word stack schedule rebuilt per block, and a per-block
`copy_from_slice` into a temporary `[u8; 64]`; the legacy side used OpenSSL
(`hashlib`), which reaches SHA-NI/asm speed. Result: Rust ≈0.63x (`all`),
≈0.59x (`gcid_cid`), ≈0.73x (`md5`) of legacy on the local Windows box (CI
artifact reported `all` ≈0.39x, `md5` ≈0.64x).

### Changes (only `src/hash`, `Cargo.toml` feature flag, `tests.rs`, this doc)

1. **MD5 (`md5.rs`, scalar, always used):** the 16 message words are loaded
   once into registers, the 64 steps are unrolled with literal word indices and
   constants, the rotate/add order is grouped for a shorter critical path, and
   round 2's `(x & z) | (y & !z)` is evaluated as `(c & !d) + (d & b)` (disjoint
   bit masks, so the sum is bit-identical to the OR) so both halves issue in
   parallel. `update` compresses full 64-byte blocks straight from the caller's
   slice (`slice::as_chunks::<64>()`), copying only the trailing partial block.
   No `unsafe`, no new dependency. MD5 has no hardware-accelerated counterpart
   on x86_64/aarch64 (SHA-NI is SHA-1/SHA-2 only), and the optimized scalar
   kernel now matches OpenSSL's MD5 throughput (see numbers below), so
   `md5-asm`/an `openssl` crate was rejected: it would add unsafe asm/cross-
   compile risk for no gain.
2. **SHA-1 (`sha1.rs`, scalar fallback):** all 80 schedule words and 80 rounds
   are unrolled at constant indices; same no-copy block handling. No `unsafe`,
   no dependency. Kept as the dependency-free path (see 3).
3. **SHA-1 hardware acceleration (`sha1_accel.rs`, Cargo feature `hash-accel`,
   default on):** uses `aws_lc_rs::digest::SHA1_FOR_LEGACY_USE_ONLY`
   (AWS-LC SHA-1 with SHA-NI/AVX assembly on x86_64 and the aarch64 crypto
   extensions) for GCID's per-block digests, the outer GCID digest and CID.
   - **No new dependency, license or system library:** `aws-lc-rs` 1.20 is
     already a direct dependency (`src/upload/oss_http.rs` HMAC, plus `rustls`
     via `reqwest`), `aws-lc-sys` builds AWS-LC statically from source, and the
     release artifacts therefore still need no external `libssl` on fnOS,
     x86_64/aarch64 Linux or Windows. No `openssl` crate (that would require
     system `libssl` or a heavy vendored OpenSSL cross-build).
   - `aws-lc-rs` exposes SHA-1 but **not** MD5, hence the split above.
   - The feature only selects the `Sha1` type re-exported by `mod.rs`; the
     public API (`new/update/finalize/digest`, `Clone`, `Default`), the
     streaming contract, the 2 MiB block buffer bound, progress cadence and
     cancellation are unchanged. `tests.rs` asserts both backends produce
     identical digests across block/padding boundaries.
   - A bare `rustc --edition 2024 -O` build of `src/hash` (what
     `tests/hash_parity/run_c8_isolated.py` does) has no `--cfg
     feature="hash-accel"`, so it compiles the in-tree scalar `sha1.rs`; the
     D24 commit therefore passes the isolated 26-vector/progress/cancel/short-
     read/large-file judge unchanged.

### Results (local Windows Ryzen 5 5600, D23 `benchmarks/run_benchmarks.py`, 64 MiB, repeats 5)

| Op | legacy a422a06 | before (main `abe2d4c`) | after D24 | after vs legacy |
| --- | ---: | ---: | ---: | ---: |
| `all` | 144.9 ms / 441.7 MiB/s | 268.2 ms / 238.6 MiB/s (0.63x) | 118.8 ms / 538.7 MiB/s | 1.220x |
| `gcid_cid` | 149.2 ms / 429.1 MiB/s | 268.0 ms / 238.8 MiB/s (0.59x) | 118.0 ms / 542.5 MiB/s | 1.264x |
| `md5` | 86.5 ms / 740.1 MiB/s | 115.8 ms / 552.5 MiB/s (0.73x) | 88.6 ms / 722.1 MiB/s | 0.976x |

Hash results match exactly on all three ops; the D23 script, thresholds and data
are untouched. `md5` is at parity (within run-to-run noise of a few percent):
MD5 is inherently serial and legacy already uses OpenSSL assembly for it.

### Verification run for D24

- `cargo fmt --all -- --check`, `cargo clippy --locked --all-targets -- -D
  warnings` (default and `--no-default-features`), `cargo test --locked`
  (89 lib + 88 bin tests), `cargo test --locked --lib --no-default-features
  hash` (13 scalar-path hash tests).
- Isolated judge (`tests/hash_parity/run_c8_isolated.py` build, then
  `audit_hash_target_contract` 10/10 + `unittest discover tests/hash_parity`
  11/11 with `HASH_PARITY_TARGET_CAPS=progress,cancel,timing,reader`, i.e. the
  26 fixed vectors, progress/cancel timing, 7-byte short reads, shrink/grow and
  the large-file vectors): all OK on the scalar (bare `rustc`) path; the
  accelerated path is covered by the identical-digest cross-check test plus the
  legacy vectors/MD5-SHA1 standard vectors in `cargo test`.
- Not verified here: GitHub Actions Linux runner numbers (SHA-NI/AVX there
  should widen the SHA-1 gain), aarch64 build of the `hash-accel` path (no
  cross target installed locally; `aws-lc-rs` is already compiled for both
  architectures in the existing release matrix), and >2 GiB real payloads.

## D24 continuation: MD5 acceleration + fine-grained profile

The first D24 pass left `md5` at ~0.98x of legacy OpenSSL locally (the user's
question: why is MD5 still slower than OpenSSL). Breakdown on the same box
(`target/d24work/profile.rs`-style timing against the public API, 64 MiB, warm
page cache):

| Stage | Time | Notes |
| --- | ---: | --- |
| MD5, preloaded buffer only (scalar) | 80.4 ms (796 MiB/s) | in-tree scalar ceiling; OpenSSL asm is ~4.2-4.4 c/byte |
| read only, 1 MiB chunks | 7.2 ms (8.9 GiB/s) | page-cache copy, fully serialized before hashing |
| read + MD5 (old `calculate_file_md5`) | 88.2 ms | = 80.4 + 7.8, no overlap |
| SHA-1 (AWS-LC, one-shot / 256 KiB inner blocks) | 27.4 ms (2335 MiB/s) | per-block `Context`/`digest` call overhead is below noise |
| `calculate_gcid_cid` | 116.8 ms | = MD5 88 + SHA-1 27 + 1 (legacy `calculate_gcid_cid` also runs MD5) |
| `calculate_all_hashes` | 115.9 ms | same single pass |
| legacy Python `md5` / `all` | 84.3 / 148.6 ms | OpenSSL MD5 + SHA-NI, plus Python chunk loop |

So `hash-accel` was already active in the benchmark build (SHA-1 at 2335 MiB/s
= SHA-NI speed), and the remaining gap was **MD5**: the scalar kernel was at
parity with OpenSSL's assembly, and the serialized 7-8 ms read copy plus the
~17% higher cycle count pushed `md5` below 1.0x.

### Changes in this pass

1. **MD5 via the already-linked AWS-LC (`md5_accel.rs`, Cargo feature
   `hash-accel`, default on).** `aws-lc-rs` has no MD5 wrapper, but the
   `aws-lc-sys` 0.48 static library it builds **does** ship MD5 (`MD5_Init` /
   `MD5_Update` / `MD5_Final` plus the `md5-x86_64.pl` / `md5-armv8.pl`
   assembly backends) for x86_64 and aarch64 on Linux and Windows.
   - **Dependency/license/build impact:** `aws-lc-sys = "0.48"` is added as a
     direct dependency, but it was already in `Cargo.lock` as `aws-lc-rs`'s
     dependency (one line added to the root package's dependency list in
     `Cargo.lock`); no new crate, license (ISC/Apache-2.0/OpenSSL, same as
     `aws-lc-rs`) or build input, and it is statically linked exactly as before,
     so the FPK still needs no system `libssl` on fnOS and both architectures
     and Windows keep building.
   - This is the only `unsafe` in `src/hash`: `mod.rs` changed from
     `#![forbid(unsafe_code)]` to `#![deny(unsafe_code)]` with
     `#[allow(unsafe_code)]` on the FFI shim alone (five pointer calls into
     `MD5_*`; `MD5_CTX` is a POD struct, `Clone` is a bitwise copy of it). The
     scalar kernels remain safe Rust.
   - Measured: MD5 hash-only 80.4 ms -> ~66 ms (1008 MiB/s), i.e. ~17% faster
     than the system OpenSSL MD5 on the same machine (`masm` scheduling).
2. **`calculate_file_md5` read/hash pipelining.** A scoped reader thread
   refills two 1 MiB buffers while the calling thread hashes, hiding the 7-8 ms
   page-cache copy: 88.2 ms -> 66.6 ms for `md5` (which is now hash-bound).
   Memory for this entry point is 2 x 1 MiB = 2 MiB (the same cap as the
   largest streaming block); files up to one 1 MiB chunk stay on the
   thread-free path. No progress/cancel/reader contract exists for
   `calculate_file_md5`, and the streaming kernel's reader/cancel/progress
   semantics and single-buffer bound are untouched.
3. **Cross-checks (`tests.rs`).** `accelerated_md5_matches_scalar_backend_across_boundaries`
   (plus the existing SHA-1 one) compares the AWS-LC and in-tree scalar
   backends byte for byte at block/padding boundaries and streamed in 7-byte
   pieces; `pipelined_file_md5_matches_scalar_over_multiple_chunks` covers
   0/1/1 MiB-1/1 MiB/1 MiB+1/3 MiB+7 byte files.

### Rejected alternatives (with reasons)

- **RustCrypto `md-5` soft backend:** portable scalar, no faster than the
  in-tree scalar (measured 730-796 MiB/s family); adds a dependency for no gain.
- **`md5-asm` 0.5.2 (MIT, RustCrypto `asm-hashes`):** x86/x86_64 only and
  contains `compile_error!("crate does not support Windows targets")`; its
  `build.rs` invokes `cc` on a GNU `.S` file, so the Windows release build and
  aarch64 would fall back to scalar, and the crate cannot be built or measured
  on this Windows host (gain unverifiable, and it only matches OpenSSL asm).
- **`openssl` crate (vendored):** requires either a system `libssl` (breaks the
  fnOS package's independence) or a full vendored OpenSSL cross-build for Linux
  x86_64/arm64 + Windows (large build/compile-time cost) - while AWS-LC already
  provides the same OpenSSL-derived assembly statically with no new inputs.
- **Threading inside `calculate_all_hashes`:** would violate the documented
  "cancellation checked before each chunk read" ordering and the
  single-block-buffer bound, so it was left out; `all`/`gcid_cid` are already
  1.38x/1.52x.

### Results (same D23 runner, 64 MiB, repeats 5, local Windows Ryzen 5 5600)

| Op | legacy a422a06 | D24 first pass | D24 continuation | vs legacy |
| --- | ---: | ---: | ---: | ---: |
| `all` | 148.6 ms / 430.6 MiB/s | 118.8 ms (1.220x) | 107.4 ms / 596.0 MiB/s | 1.384x |
| `gcid_cid` | 153.6 ms / 416.6 MiB/s | 118.0 ms (1.264x) | 101.0 ms / 633.8 MiB/s | 1.522x |
| `md5` | 84.3 ms / 759.5 MiB/s | 88.6 ms (0.976x) | 66.6 ms / 961.3 MiB/s | 1.266x |

All three ops match legacy hashes exactly; benchmark data, thresholds, legacy
code and CI files are unchanged. Verification: `cargo fmt --all -- --check`,
`cargo clippy --locked --all-targets -- -D warnings` (default and
`--no-default-features`), `cargo test --locked` (91 lib + 88 bin),
`cargo test --locked --lib --no-default-features hash` (14 scalar-path tests),
and the bare-`rustc` isolated `tests/hash_parity` judge (10/10 audit + 11/11
discover) still pass. Still unverified: GitHub Actions Linux numbers (AWS-LC
MD5/SHA-1 assembly there should be at least as good), an aarch64 compile of the
`hash-accel` FFI path (the `aws-lc-sys` symbols exist for
`aarch64-unknown-linux-gnu` in the vendored bindings and the existing release
matrix already builds `aws-lc-sys` for it), and >2 GiB payloads.
