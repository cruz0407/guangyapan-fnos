// Hardware-accelerated streaming MD5 backed by the AWS-LC C implementation
// that is already built and statically linked through `aws-lc-rs`.
//
// Why FFI instead of `aws-lc-rs`'s safe API: `aws-lc-rs` exposes SHA-1/SHA-2/
// SHA-3 (`digest::*`) but has no MD5 wrapper, while the underlying
// `aws-lc-sys` static library does ship MD5 (`MD5_Init`/`MD5_Update`/
// `MD5_Final` plus the `md5-x86_64`/`md5-armv8` assembly backends). Calling it
// therefore adds **no** new dependency, license or system library: `aws-lc-sys`
// 0.48 is already in `Cargo.lock` as the dependency of `aws-lc-rs`, and its
// build already covers x86_64/aarch64 Linux and Windows with static linking, so
// the fnOS package keeps no external `libssl` requirement.
//
// This is the only module in `src/hash` allowed to contain `unsafe` (narrow
// FFI calls); the scalar `md5.rs`/`sha1.rs` kernels stay safe Rust and are what
// a bare `rustc` build of this directory (the `tests/hash_parity` judge)
// compiles, because `hash-accel` is only set by Cargo.
//
// Results are byte-identical to `md5.rs` (RFC 1321); `tests.rs` cross-checks
// both backends across block/padding boundaries.

use std::mem::MaybeUninit;
use std::ptr;

pub struct Md5 {
    ctx: aws_lc_sys::MD5_CTX,
}

impl Default for Md5 {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for Md5 {
    fn clone(&self) -> Self {
        // `MD5_CTX` (aws_lc_sys::md5_state_st) is a plain POD struct: four
        // state words, the length counter, the 64-byte block and its fill. It
        // has no pointers and no `Drop`, so a bitwise copy is an independent
        // hasher state (same as the scalar `Md5` clone).
        Self {
            ctx: unsafe { ptr::read(&self.ctx) },
        }
    }
}

impl Md5 {
    pub fn new() -> Self {
        let mut ctx = MaybeUninit::<aws_lc_sys::MD5_CTX>::uninit();
        // SAFETY: `MD5_Init` initialises the whole context; it is only read
        // after the call reports success.
        let ok = unsafe { aws_lc_sys::MD5_Init(ctx.as_mut_ptr()) };
        assert_eq!(ok, 1, "AWS-LC MD5_Init failed");
        // SAFETY: initialised by the successful `MD5_Init` above.
        Self {
            ctx: unsafe { ctx.assume_init() },
        }
    }

    pub fn update(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        // SAFETY: `self.ctx` is an initialised MD5 context and `data` is a
        // valid readable slice for its whole length.
        let ok = unsafe { aws_lc_sys::MD5_Update(&mut self.ctx, data.as_ptr().cast(), data.len()) };
        assert_eq!(ok, 1, "AWS-LC MD5_Update failed");
    }

    pub fn finalize(mut self) -> [u8; 16] {
        let mut out = [0u8; 16];
        // SAFETY: `out` is 16 writable bytes and `self.ctx` is initialised.
        let ok = unsafe { aws_lc_sys::MD5_Final(out.as_mut_ptr(), &mut self.ctx) };
        assert_eq!(ok, 1, "AWS-LC MD5_Final failed");
        out
    }

    pub fn digest(data: &[u8]) -> [u8; 16] {
        let mut hasher = Self::new();
        hasher.update(data);
        hasher.finalize()
    }
}
