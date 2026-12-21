//! Deterministic gzip writer that emits RFC 1952 containers with stored
//! (uncompressed) DEFLATE blocks. This keeps the packager free of external
//! crates while producing archives that every gzip/tar implementation accepts.
//!
//! Stored blocks are valid but not compressed; package size is therefore
//! larger than the legacy zlib-compressed output. Compression is a separate
//! optimisation and is deliberately not claimed as production packaging.

pub fn gzip_stored(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 65535 * 5 + 32);
    // ID1 ID2 CM FLG MTIME(4, zero) XFL OS(unix)
    out.extend_from_slice(&[0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0x03]);

    if data.is_empty() {
        // Single final stored block with LEN=0 / NLEN=0xffff.
        out.extend_from_slice(&[0x01, 0x00, 0x00, 0xff, 0xff]);
    } else {
        let mut offset = 0usize;
        while offset < data.len() {
            let chunk_len = (data.len() - offset).min(0xffff);
            let is_last = offset + chunk_len == data.len();
            out.push(if is_last { 0x01 } else { 0x00 });
            let len = chunk_len as u16;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(!len).to_le_bytes());
            out.extend_from_slice(&data[offset..offset + chunk_len]);
            offset += chunk_len;
        }
    }

    out.extend_from_slice(&crc32(data).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, slot) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *slot = c;
    }
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc = table[((crc ^ u32::from(byte)) & 0xff) as usize] ^ (crc >> 8);
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_matches_known_vector() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn gzip_header_and_empty_block() {
        let gz = gzip_stored(b"");
        assert_eq!(&gz[..10], &[0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0x03]);
        assert_eq!(&gz[10..15], &[0x01, 0x00, 0x00, 0xff, 0xff]);
        assert_eq!(gz.len(), 23);
    }

    #[test]
    fn splits_large_input_into_stored_blocks() {
        let data = vec![7u8; 70000];
        let gz = gzip_stored(&data);
        assert_eq!(&gz[10..11], &[0x00]);
        assert_eq!(&gz[10 + 5 + 65535..10 + 5 + 65535 + 1], &[0x01]);
    }
}
