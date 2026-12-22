//! Guangyapan/Xunlei upload hash kernel extracted from legacy `hash_utils.py`.
//!
//! The API mirrors the legacy inputs and thresholds without reading a whole
//! file into memory: MD5 covers all bytes, GCID is SHA1 over per-block SHA1
//! digests, and CID is SHA1 over selected 20 KiB slices (or the whole file
//! below 60 KiB). All offsets use integer arithmetic.

#![forbid(unsafe_code)]

mod md5;
// In-tree scalar SHA-1: the dependency-free default when `hash-accel` is off
// (including the bare `rustc` build of this directory used by
// `tests/hash_parity`) and the reference implementation for the accelerated
// backend's cross-checks in `tests.rs`.
#[cfg_attr(feature = "hash-accel", allow(dead_code))]
mod sha1;
#[cfg(feature = "hash-accel")]
mod sha1_accel;

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub use md5::Md5;
#[cfg(not(feature = "hash-accel"))]
pub use sha1::Sha1;
#[cfg(feature = "hash-accel")]
pub use sha1_accel::Sha1;

pub const GCID_BLOCK_256K: u64 = 262_144;
pub const GCID_BLOCK_512K: u64 = 524_288;
pub const GCID_BLOCK_1M: u64 = 1_048_576;
pub const GCID_BLOCK_2M: u64 = 2_097_152;
pub const CID_SLICE: u64 = 20_480;
pub const CID_THRESHOLD: u64 = 61_440;
pub const MD5_CHUNK_SIZE: usize = 1_048_576;
pub const PROGRESS_INTERVAL: u64 = 16 * 1024 * 1024;
pub const CANCELLED_MESSAGE: &str = "上传任务已取消";

/// Cooperative cancellation flag matching legacy `cancel_event.is_set()`.
/// Cloneable handle shared between the caller and a progress callback.
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    cancelled: Arc<AtomicBool>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// Error raised when a cancelled hash operation stops before returning hashes.
/// Mirrors legacy `InterruptedError("上传任务已取消")`.
pub fn cancelled_error() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, CANCELLED_MESSAGE)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllHashes {
    pub md5: String,
    pub gcid: String,
    pub cid: String,
    pub file_size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GcidCid {
    pub gcid: String,
    pub cid: String,
    pub file_size: u64,
}

/// Legacy inclusive GCID block-size thresholds (`_get_gcid_block_size`).
pub fn gcid_block_size(file_size: u64) -> u64 {
    if file_size <= 0x0800_0000 {
        GCID_BLOCK_256K
    } else if file_size <= 0x1000_0000 {
        GCID_BLOCK_512K
    } else if file_size <= 0x2000_0000 {
        GCID_BLOCK_1M
    } else {
        GCID_BLOCK_2M
    }
}

/// Legacy CID slices (`_get_cid_ranges`). `file_size / 3` is integer floor.
pub fn cid_ranges(file_size: u64) -> Vec<(u64, u64)> {
    if file_size < CID_THRESHOLD {
        return vec![(0, file_size)];
    }
    let mid = file_size / 3;
    vec![
        (0, CID_SLICE),
        (mid, mid + CID_SLICE),
        (file_size - CID_SLICE, file_size),
    ]
}

/// Single-pass streaming calculation matching `calculate_all_hashes`.
pub fn calculate_all_hashes_reader<R: Read>(
    reader: &mut R,
    file_size: u64,
) -> io::Result<AllHashes> {
    calculate_all_hashes_reader_with_progress(reader, file_size, |_, _| {})
}

/// Same as [`calculate_all_hashes_reader`] with the legacy progress cadence
/// (every >=16 MiB and on reaching EOF).
pub fn calculate_all_hashes_reader_with_progress<R: Read, F: FnMut(u64, u64)>(
    reader: &mut R,
    file_size: u64,
    progress: F,
) -> io::Result<AllHashes> {
    calculate_all_hashes_reader_with_control(reader, file_size, None, progress)
}

/// Reader-level streaming calculation with cooperative cancellation.
///
/// Cancellation is checked before each chunk read (not inside a short-read
/// loop), matching legacy `cancel_event.is_set()` placement. Progress follows
/// the legacy cadence. If the stream ends early, hashing stops with the bytes
/// actually read while `file_size` remains the declared size.
pub fn calculate_all_hashes_reader_with_control<R: Read, F: FnMut(u64, u64)>(
    reader: &mut R,
    file_size: u64,
    cancel: Option<&CancelToken>,
    mut progress: F,
) -> io::Result<AllHashes> {
    let block_size = gcid_block_size(file_size);
    let ranges = cid_ranges(file_size);
    let mut md5 = Md5::new();
    let mut gcid_outer = Sha1::new();
    let mut cid = Sha1::new();
    let mut buffer = vec![0u8; block_size as usize];
    let mut offset = 0u64;
    let mut last_progress = 0u64;
    while offset < file_size {
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err(cancelled_error());
        }
        let chunk_len = block_size.min(file_size - offset) as usize;
        let read = read_exact_up_to(reader, &mut buffer[..chunk_len])?;
        if read == 0 {
            break;
        }
        let chunk = &buffer[..read];
        md5.update(chunk);
        let inner = Sha1::digest(chunk);
        gcid_outer.update(&inner);
        let chunk_end = offset + read as u64;
        for &(range_start, range_end) in &ranges {
            let overlap_start = offset.max(range_start);
            let overlap_end = chunk_end.min(range_end);
            if overlap_start < overlap_end {
                let start = (overlap_start - offset) as usize;
                let end = (overlap_end - offset) as usize;
                cid.update(&chunk[start..end]);
            }
        }
        offset = chunk_end;
        if offset - last_progress >= PROGRESS_INTERVAL || offset == file_size {
            last_progress = offset;
            progress(offset, file_size);
        }
    }
    Ok(AllHashes {
        md5: hex_lower(&md5.finalize()),
        gcid: hex_upper(&gcid_outer.finalize()),
        cid: hex_upper(&cid.finalize()),
        file_size,
    })
}

/// Public file-level MD5/GCID/CID entry with legacy progress and cancellation.
///
/// Stat happens before opening, matching legacy `os.path.getsize` ordering.
/// Cancellation is checked before each block; a pre-cancelled non-empty file
/// returns an `Interrupted` error with [`CANCELLED_MESSAGE`], while an empty
/// file completes without entering the loop (legacy behavior). Progress is
/// invoked after each qualifying block; cancelling inside the final EOF
/// callback does not retroactively discard the result, matching legacy code.
pub fn calculate_all_hashes_with_progress_and_cancel<P: AsRef<Path>, F: FnMut(u64, u64)>(
    path: P,
    cancel: Option<&CancelToken>,
    progress: F,
) -> io::Result<AllHashes> {
    let path = path.as_ref();
    let file_size = fs::metadata(path)?.len();
    let mut file = File::open(path)?;
    calculate_all_hashes_reader_with_control(&mut file, file_size, cancel, progress)
}

pub fn calculate_all_hashes<P: AsRef<Path>>(path: P) -> io::Result<AllHashes> {
    calculate_all_hashes_with_progress_and_cancel(path, None, |_, _| {})
}

pub fn calculate_gcid_cid<P: AsRef<Path>>(path: P) -> io::Result<GcidCid> {
    let hashes = calculate_all_hashes(path)?;
    Ok(GcidCid {
        gcid: hashes.gcid,
        cid: hashes.cid,
        file_size: hashes.file_size,
    })
}

pub fn calculate_file_md5<P: AsRef<Path>>(path: P) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Md5::new();
    let mut buffer = vec![0u8; MD5_CHUNK_SIZE];
    loop {
        let read = read_exact_up_to(&mut file, &mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

fn read_exact_up_to<R: Read>(reader: &mut R, buffer: &mut [u8]) -> io::Result<usize> {
    let mut total = 0;
    while total < buffer.len() {
        match reader.read(&mut buffer[total..]) {
            Ok(0) => break,
            Ok(read) => total += read,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(total)
}

pub fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

pub fn hex_upper(bytes: &[u8]) -> String {
    hex_lower(bytes).to_ascii_uppercase()
}

#[cfg(test)]
mod tests;
