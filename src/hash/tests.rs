use super::*;
use std::io::{self, Read};
use std::sync::atomic::{AtomicU64, Ordering};

// Deterministic sample: byte i = (31 * i + 7) & 0xff.
fn sample(len: usize) -> Vec<u8> {
    (0..len)
        .map(|index| ((index as u64).wrapping_mul(31).wrapping_add(7) & 0xff) as u8)
        .collect()
}

// Expected values produced by legacy a422a06 guangyapan/hash_utils.py on the
// same deterministic samples (isolated temp files).
const LEGACY_VECTORS: &[(usize, &str, &str, &str)] = &[
    (
        0,
        "d41d8cd98f00b204e9800998ecf8427e",
        "DA39A3EE5E6B4B0D3255BFEF95601890AFD80709",
        "DA39A3EE5E6B4B0D3255BFEF95601890AFD80709",
    ),
    (
        1,
        "89e74e640b8c46257a29de0616794d5d",
        "8AACFDE27B33A25EA9797815353FA580F744B3CB",
        "5D1BE7E9DDA1EE8896BE5B7E34A85EE16452A7B4",
    ),
    (
        61_439,
        "29454917b5b7c55c4389e8cc06e35350",
        "162BE26D80B0893F3BFD441112C39E40DD3B8EEC",
        "E87C5BBF844DBE09F648841472F0E571B1B63EF0",
    ),
    (
        61_440,
        "2bb0dfdf98b52b5009545f67077bc234",
        "4350868C4C99D82AAC09FA64AF95A1C886915429",
        "A4EA69BD9EC2ED4FDD1C29B56754018C14C79796",
    ),
    (
        61_441,
        "cead941ed3b67c2c6cd956098ad05d07",
        "A1021955FB88F3373FC9EF199209264AACA3ABF1",
        "E44DCD9C0BC0DB47083E70DE45C7AE2313E88937",
    ),
    (
        100_000,
        "7354f16d06a013232daa23cfa7a092df",
        "3FE2340AC7E23FD86007003BDE0D794D7F83D79E",
        "9B3FECA1693C5176D850FF694DD579680B2962E5",
    ),
    (
        262_144,
        "7c9bf00fd6836f46b8d3b6f4d18e9298",
        "96C09F7EDBDED8C0081C3CA005ED0FE2A12074C6",
        "B8383AD06B453957DD4853DFD21E6FB9C61D4A10",
    ),
    (
        262_145,
        "305921415f32f913327d109c602f3e62",
        "BEA4CDB9F63971DD6F4E5359E6C508ED23DD6C53",
        "A33722FA472823B900EC71980BABEBF4C17BD4C7",
    ),
    (
        524_288,
        "f161f3c7e5988ed42e3db7b5b2497f0e",
        "DD91A51676F41DB935119E81AB6090A5D8322BF3",
        "5AB6C18B9A9AD5784CAB2F35DD39C4DA4F5B318E",
    ),
    (
        600_000,
        "834b3e9873ab662d77f4b0164cb63203",
        "67B922C8052DF79B7AA22F2EAAB6B700F84EFEC4",
        "5B609DBE837CBF5B1508128C9777F8696D8BF12E",
    ),
    (
        1_048_576,
        "3f2c8bd9cfde6550fdff4b36617c3261",
        "3B5A30EBED6DD19DB7C53ECFF5653AF945E54046",
        "B8383AD06B453957DD4853DFD21E6FB9C61D4A10",
    ),
];

#[test]
fn md5_and_sha1_match_standard_vectors() {
    assert_eq!(
        hex_lower(&Md5::digest(b"")),
        "d41d8cd98f00b204e9800998ecf8427e"
    );
    assert_eq!(
        hex_lower(&Md5::digest(b"abc")),
        "900150983cd24fb0d6963f7d28e17f72"
    );
    assert_eq!(
        hex_lower(&Sha1::digest(b"")),
        "da39a3ee5e6b4b0d3255bfef95601890afd80709"
    );
    assert_eq!(
        hex_lower(&Sha1::digest(b"abc")),
        "a9993e364706816aba3e25717850c26c9cd0d89d"
    );
    let million_a = vec![b'a'; 1_000_000];
    assert_eq!(
        hex_lower(&Sha1::digest(&million_a)),
        "34aa973cd4c4daa4f61eeb2bdbad27316534016f"
    );
}

// D24: when the `hash-accel` feature is enabled the public `Sha1` is the
// AWS-LC backend (`sha1_accel.rs`); the in-tree scalar kernel must agree with
// it byte for byte across block/padding boundaries so the two backends stay
// interchangeable (the isolated `tests/hash_parity` judge compiles the scalar
// one with a bare `rustc`, while release builds use the accelerated one).
#[cfg(feature = "hash-accel")]
#[test]
fn accelerated_sha1_matches_scalar_backend_across_boundaries() {
    let sizes = [
        0usize, 1, 55, 56, 57, 63, 64, 65, 119, 120, 127, 128, 129, 1000, 20_480, 61_440, 100_000,
        262_144, 262_145,
    ];
    for len in sizes {
        let data = sample(len);
        assert_eq!(
            Sha1::digest(&data),
            sha1::Sha1::digest(&data),
            "one-shot mismatch at len {len}"
        );
        // Streaming in 7-byte pieces exercises the internal buffer boundary.
        let mut accel = Sha1::new();
        let mut scalar = sha1::Sha1::new();
        for piece in data.chunks(7) {
            accel.update(piece);
            scalar.update(piece);
        }
        assert_eq!(
            accel.finalize(),
            scalar.finalize(),
            "stream mismatch at len {len}"
        );
    }
    // Clone must preserve independent state in both backends.
    let mut accel = Sha1::new();
    accel.update(b"guangyapan");
    let mut cloned = accel.clone();
    accel.update(b"-accel");
    cloned.update(b"-accel");
    assert_eq!(accel.clone().finalize(), cloned.finalize());
    assert_eq!(accel.finalize(), sha1::Sha1::digest(b"guangyapan-accel"));
}

// D24: when `hash-accel` is enabled the public `Md5` is the AWS-LC FFI backend
// (`md5_accel.rs`); the in-tree scalar kernel must agree byte for byte across
// block/padding boundaries so the two backends stay interchangeable.
#[cfg(feature = "hash-accel")]
#[test]
fn accelerated_md5_matches_scalar_backend_across_boundaries() {
    let sizes = [
        0usize, 1, 55, 56, 57, 63, 64, 65, 119, 120, 127, 128, 129, 1000, 20_480, 61_440, 100_000,
        262_144, 262_145,
    ];
    for len in sizes {
        let data = sample(len);
        assert_eq!(
            Md5::digest(&data),
            md5::Md5::digest(&data),
            "one-shot mismatch at len {len}"
        );
        let mut accel = Md5::new();
        let mut scalar = md5::Md5::new();
        for piece in data.chunks(7) {
            accel.update(piece);
            scalar.update(piece);
        }
        assert_eq!(
            accel.finalize(),
            scalar.finalize(),
            "stream mismatch at len {len}"
        );
    }
    let mut accel = Md5::new();
    accel.update(b"guangyapan");
    let mut cloned = accel.clone();
    accel.update(b"-accel");
    cloned.update(b"-accel");
    assert_eq!(accel.clone().finalize(), cloned.finalize());
    assert_eq!(accel.finalize(), md5::Md5::digest(b"guangyapan-accel"));
}

#[test]
fn pipelined_file_md5_matches_scalar_over_multiple_chunks() {
    // Spans chunk boundaries for the two-buffer reader pipeline: empty, partial
    // chunk, exact chunk, chunk + 1, and several full chunks plus a tail.
    for len in [
        0usize,
        1,
        1000,
        MD5_CHUNK_SIZE - 1,
        MD5_CHUNK_SIZE,
        MD5_CHUNK_SIZE + 1,
    ] {
        let path = temp_file(&format!("md5-pipe-{len}.bin"), len as u64, false);
        let expected = hex_lower(&md5::Md5::digest(&sample(len)));
        assert_eq!(
            calculate_file_md5(&path).unwrap(),
            expected,
            "mismatch at len {len}"
        );
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
    // Multi-chunk file on disk (3 × 1 MiB + 7 bytes).
    let len = 3 * MD5_CHUNK_SIZE + 7;
    let path = temp_file("md5-pipe-multi.bin", len as u64, true);
    let expected = hex_lower(&md5::Md5::digest(&vec![0u8; len]));
    assert_eq!(calculate_file_md5(&path).unwrap(), expected);
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn all_legacy_vectors_match_streaming_and_chunk_boundaries() {
    for &(len, md5, gcid, cid) in LEGACY_VECTORS {
        let data = sample(len);
        let mut reader = io::Cursor::new(&data);
        let hashes = calculate_all_hashes_reader(&mut reader, len as u64).unwrap();
        assert_eq!(hashes.md5, md5, "md5 mismatch at len {len}");
        assert_eq!(hashes.gcid, gcid, "gcid mismatch at len {len}");
        assert_eq!(hashes.cid, cid, "cid mismatch at len {len}");
        assert_eq!(hashes.file_size, len as u64);
    }
}

#[test]
fn gcid_block_size_thresholds_are_inclusive_and_integer() {
    assert_eq!(gcid_block_size(0), GCID_BLOCK_256K);
    assert_eq!(gcid_block_size(0x0800_0000), GCID_BLOCK_256K);
    assert_eq!(gcid_block_size(0x0800_0001), GCID_BLOCK_512K);
    assert_eq!(gcid_block_size(0x1000_0000), GCID_BLOCK_512K);
    assert_eq!(gcid_block_size(0x1000_0001), GCID_BLOCK_1M);
    assert_eq!(gcid_block_size(0x2000_0000), GCID_BLOCK_1M);
    assert_eq!(gcid_block_size(0x2000_0001), GCID_BLOCK_2M);
    assert_eq!(gcid_block_size(u64::MAX), GCID_BLOCK_2M);
}

#[test]
fn cid_ranges_use_exact_20480_slices_and_integer_floor_midpoint() {
    assert_eq!(cid_ranges(0), vec![(0, 0)]);
    assert_eq!(cid_ranges(61_439), vec![(0, 61_439)]);
    assert_eq!(
        cid_ranges(61_440),
        vec![(0, 20_480), (20_480, 40_960), (40_960, 61_440)]
    );
    assert_eq!(
        cid_ranges(61_441),
        vec![(0, 20_480), (20_480, 40_960), (40_961, 61_441)]
    );
    assert_eq!(
        cid_ranges(100_000),
        vec![(0, 20_480), (33_333, 53_813), (79_520, 100_000)]
    );
}

#[test]
fn file_entry_points_use_streaming_md5_gcid_and_cid() {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "gyp-hash-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for &(len, md5, gcid, cid) in &[LEGACY_VECTORS[0], LEGACY_VECTORS[4]] {
        let path = dir.join(format!("sample-{len}.bin"));
        std::fs::write(&path, sample(len)).unwrap();
        let all = calculate_all_hashes(&path).unwrap();
        assert_eq!(all.md5, md5);
        assert_eq!(all.gcid, gcid);
        assert_eq!(all.cid, cid);
        assert_eq!(all.file_size, len as u64);
        let gcid_cid = calculate_gcid_cid(&path).unwrap();
        assert_eq!(gcid_cid.gcid, gcid);
        assert_eq!(gcid_cid.cid, cid);
        assert_eq!(gcid_cid.file_size, len as u64);
        assert_eq!(calculate_file_md5(&path).unwrap(), md5);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn large_short_reads_match_independent_hashlib_vector() {
    // 64 MiB + 63 bytes of repeating 00..ff, including a partial last block.
    struct Pattern(usize);
    impl Read for Pattern {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = buf.len().min(8191);
            for (i, byte) in buf[..n].iter_mut().enumerate() {
                *byte = (self.0 + i) as u8;
            }
            self.0 += n;
            Ok(n)
        }
    }
    let size = 64 * 1024 * 1024 + 63;
    let mut reader = Pattern(0);
    let hashes = calculate_all_hashes_reader(&mut reader, size).unwrap();
    assert_eq!(reader.0 as u64, size);
    assert_eq!(hashes.md5, "bb11ef5c9f917a5abcf986ff56ca7273");
    assert_eq!(hashes.gcid, "0B01DD9DF525F815F09A2C1CE9FCEDE4941765DA");
    assert_eq!(hashes.cid, "BB8C2A5C7BB353D4596655699E0D68FDA1337817");
}

#[test]
fn streaming_never_requests_more_than_selected_block_for_large_file() {
    struct BoundedReader {
        first_request: Option<usize>,
        delivered: u64,
        max_request: usize,
        fail_after: u64,
    }
    impl Read for BoundedReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            assert!(
                buf.len() <= GCID_BLOCK_2M as usize,
                "requested buffer exceeds bounded block size: {}",
                buf.len()
            );
            self.first_request.get_or_insert(buf.len());
            self.max_request = self.max_request.max(buf.len());
            if self.delivered >= self.fail_after {
                return Err(io::Error::other(
                    "intentional stop before reading huge file",
                ));
            }
            let remaining = self.fail_after - self.delivered;
            let take = (buf.len() as u64).min(remaining) as usize;
            buf[..take].fill(0);
            self.delivered += take as u64;
            Ok(take)
        }
    }
    let mut reader = BoundedReader {
        first_request: None,
        delivered: 0,
        max_request: 0,
        fail_after: 1_500_000,
    };
    let err = calculate_all_hashes_reader(&mut reader, 0x1_0000_0000).unwrap_err();
    assert!(err.to_string().contains("intentional stop"));
    assert_eq!(reader.first_request, Some(GCID_BLOCK_2M as usize));
    assert!(reader.max_request <= GCID_BLOCK_2M as usize);
    assert_eq!(reader.delivered, 1_500_000);
}

#[test]
fn midstream_io_error_stops_after_serial_prefix_without_read_ahead() {
    struct FailingReader(usize);
    impl Read for FailingReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0 += 1;
            assert_eq!(buf.len(), GCID_BLOCK_256K as usize);
            if self.0 == 14 {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "stop"));
            }
            buf.fill(42);
            Ok(buf.len())
        }
    }
    let mut reader = FailingReader(0);
    let err = calculate_all_hashes_reader_with_progress(&mut reader, PROGRESS_INTERVAL, |_, _| {
        panic!("unexpected progress before first window")
    })
    .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(reader.0, 14);
}

#[test]
fn progress_callback_cadence_matches_legacy_16mib_and_end() {
    struct ZeroReader(u64);
    impl Read for ZeroReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.0 == 0 {
                return Ok(0);
            }
            let take = (buf.len() as u64).min(self.0) as usize;
            buf[..take].fill(0);
            self.0 -= take as u64;
            Ok(take)
        }
    }
    let size = PROGRESS_INTERVAL + 1024;
    let mut reader = ZeroReader(size);
    let mut events = Vec::new();
    let _ = calculate_all_hashes_reader_with_progress(&mut reader, size, |done, total| {
        events.push((done, total));
    })
    .unwrap();
    let first = (PROGRESS_INTERVAL / GCID_BLOCK_256K) * GCID_BLOCK_256K;
    assert_eq!(events, vec![(first, size), (size, size)]);
}

#[test]
fn short_reads_still_produce_legacy_vector() {
    struct ShortReader<'a> {
        data: &'a [u8],
        pos: usize,
    }
    impl Read for ShortReader<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.pos >= self.data.len() {
                return Ok(0);
            }
            let take = buf.len().min(7).min(self.data.len() - self.pos);
            buf[..take].copy_from_slice(&self.data[self.pos..self.pos + take]);
            self.pos += take;
            Ok(take)
        }
    }
    let len = 61_441usize;
    let data = sample(len);
    let mut reader = ShortReader {
        data: &data,
        pos: 0,
    };
    let hashes = calculate_all_hashes_reader(&mut reader, len as u64).unwrap();
    let expected = LEGACY_VECTORS[4];
    assert_eq!(hashes.md5, expected.1);
    assert_eq!(hashes.gcid, expected.2);
    assert_eq!(hashes.cid, expected.3);
}

#[test]
fn missing_file_and_reader_errors_are_propagated() {
    let missing = std::env::temp_dir().join(format!(
        "gyp-hash-missing-{}-{}.bin",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let err = calculate_all_hashes(&missing).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
    let err = calculate_file_md5(&missing).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound);

    struct FailingReader;
    impl Read for FailingReader {
        fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "denied"))
        }
    }
    let err = calculate_all_hashes_reader(&mut FailingReader, 10).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
}

fn temp_file(name: &str, size: u64, sparse: bool) -> std::path::PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(1000);
    let dir = std::env::temp_dir().join(format!(
        "gyp-hash-ctrl-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    let file = std::fs::File::create(&path).unwrap();
    if sparse {
        file.set_len(size).unwrap();
    } else {
        drop(file);
        std::fs::write(&path, sample(size as usize)).unwrap();
    }
    path
}

#[test]
fn file_level_cancel_before_start_errors_and_closes_resource() {
    let path = temp_file("cancel.bin", 100_000, false);
    let token = CancelToken::new();
    token.cancel();
    let mut events = Vec::new();
    let err =
        calculate_all_hashes_with_progress_and_cancel(&path, Some(&token), |offset, total| {
            events.push((offset, total))
        })
        .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::Interrupted);
    assert_eq!(err.to_string(), CANCELLED_MESSAGE);
    assert!(events.is_empty());
    // The cancelled call must drop/close its file handle before returning.
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn file_level_cancel_from_first_progress_stops_at_16mib_window() {
    let size = PROGRESS_INTERVAL + 1;
    let path = temp_file("cancel-progress.bin", size, true);
    let token = CancelToken::new();
    let progress_token = token.clone();
    let mut events = Vec::new();
    let err =
        calculate_all_hashes_with_progress_and_cancel(&path, Some(&token), |offset, total| {
            events.push((offset, total));
            if events.len() == 1 {
                progress_token.cancel();
            }
        })
        .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::Interrupted);
    assert_eq!(err.to_string(), CANCELLED_MESSAGE);
    assert_eq!(events, vec![(PROGRESS_INTERVAL, size)]);
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn cancel_on_final_progress_and_empty_file_follow_legacy_loop_semantics() {
    // Empty file: the while loop never runs, so pre-cancel is not observed.
    let empty = temp_file("empty-cancel.bin", 0, false);
    let token = CancelToken::new();
    token.cancel();
    let result = calculate_all_hashes_with_progress_and_cancel(&empty, Some(&token), |_, _| {
        panic!("empty file must not emit progress")
    })
    .unwrap();
    assert_eq!(result.md5, "d41d8cd98f00b204e9800998ecf8427e");
    assert_eq!(result.gcid, "DA39A3EE5E6B4B0D3255BFEF95601890AFD80709");
    assert_eq!(result.cid, "DA39A3EE5E6B4B0D3255BFEF95601890AFD80709");
    std::fs::remove_file(&empty).unwrap();
    std::fs::remove_dir_all(empty.parent().unwrap()).unwrap();

    // Exactly 16 MiB: the first progress callback is the EOF callback; the
    // legacy loop exits immediately, so cancelling there still returns hashes.
    let exact = temp_file("exact-16m.bin", PROGRESS_INTERVAL, true);
    let token = CancelToken::new();
    let progress_token = token.clone();
    let mut events = Vec::new();
    let result =
        calculate_all_hashes_with_progress_and_cancel(&exact, Some(&token), |offset, total| {
            events.push((offset, total));
            progress_token.cancel();
        })
        .unwrap();
    assert_eq!(events, vec![(PROGRESS_INTERVAL, PROGRESS_INTERVAL)]);
    assert_eq!(result.file_size, PROGRESS_INTERVAL);
    assert_eq!(result.md5.len(), 32);
    std::fs::remove_file(&exact).unwrap();
    std::fs::remove_dir_all(exact.parent().unwrap()).unwrap();
}

#[test]
fn declared_size_changes_after_stat_follow_legacy_read_semantics() {
    // Shrunk stream: 70,000 bytes available for declared 100,000-byte file.
    let full = sample(100_000);
    let actual = &full[..70_000];
    let mut shrunk = io::Cursor::new(actual);
    let mut events = Vec::new();
    let hashes =
        calculate_all_hashes_reader_with_control(&mut shrunk, 100_000, None, |offset, total| {
            events.push((offset, total))
        })
        .unwrap();
    assert_eq!(hashes.file_size, 100_000);
    assert_eq!(hashes.md5, hex_lower(&Md5::digest(actual)));
    assert_eq!(hashes.gcid, hex_upper(&Sha1::digest(&Sha1::digest(actual))));
    let mut cid_expected = Sha1::new();
    cid_expected.update(&actual[..20_480]);
    cid_expected.update(&actual[33_333..53_813]);
    assert_eq!(hashes.cid, hex_upper(&cid_expected.finalize()));
    // 70,000 != declared 100,000: no progress event fires before EOF break.
    assert!(events.is_empty());

    // Grown stream: extra bytes beyond the declared stat size are ignored.
    let mut grown = io::Cursor::new(sample(200_000));
    let mut events = Vec::new();
    let hashes =
        calculate_all_hashes_reader_with_control(&mut grown, 100_000, None, |offset, total| {
            events.push((offset, total))
        })
        .unwrap();
    let expected = LEGACY_VECTORS[5];
    assert_eq!(hashes.md5, expected.1);
    assert_eq!(hashes.gcid, expected.2);
    assert_eq!(hashes.cid, expected.3);
    assert_eq!(hashes.file_size, 100_000);
    assert_eq!(events, vec![(100_000, 100_000)]);
}
