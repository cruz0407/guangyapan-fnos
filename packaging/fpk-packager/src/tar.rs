//! Minimal deterministic USTAR tar writer.
//!
//! All entries are owned by uid 0 / gid 0 with uname=gname="root" and mtime 0,
//! matching the legacy FPK contract (owner + permission bits are part of the
//! install/upgrade compatibility surface; mtime is intentionally normalised
//! for reproducible output).

pub struct TarEntry {
    pub path: String,
    pub dir: bool,
    pub mode: u32,
    pub data: Vec<u8>,
}

impl TarEntry {
    pub fn file(path: impl Into<String>, mode: u32, data: Vec<u8>) -> Self {
        Self {
            path: path.into(),
            dir: false,
            mode,
            data,
        }
    }

    pub fn dir(path: impl Into<String>, mode: u32) -> Self {
        Self {
            path: path.into(),
            dir: true,
            mode,
            data: Vec::new(),
        }
    }
}

pub fn tar_ustar(entries: &[TarEntry]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    for entry in entries {
        let mut name = entry.path.replace('\\', "/");
        if entry.dir {
            name = format!("{}/", name.trim_end_matches('/'));
        }
        if name.is_empty() {
            return Err("empty tar entry name".to_string());
        }
        let (name_field, prefix_field) = split_name(&name)?;

        let mut header = [0u8; 512];
        write_field(&mut header, 0, 100, name_field.as_bytes());
        write_field(
            &mut header,
            100,
            8,
            format!("{:07o}\0", entry.mode).as_bytes(),
        );
        write_field(&mut header, 108, 8, b"0000000\0");
        write_field(&mut header, 116, 8, b"0000000\0");
        let size = if entry.dir { 0 } else { entry.data.len() };
        write_field(&mut header, 124, 12, format!("{:011o}\0", size).as_bytes());
        write_field(&mut header, 136, 12, b"00000000000\0");
        for byte in &mut header[148..156] {
            *byte = b' ';
        }
        header[156] = if entry.dir { b'5' } else { b'0' };
        write_field(&mut header, 257, 6, b"ustar\0");
        write_field(&mut header, 263, 2, b"00");
        write_field(&mut header, 265, 32, b"root");
        write_field(&mut header, 297, 32, b"root");
        write_field(&mut header, 329, 8, b"0000000\0");
        write_field(&mut header, 337, 8, b"0000000\0");
        write_field(&mut header, 345, 155, prefix_field.as_bytes());

        let checksum: u32 = header.iter().map(|&byte| u32::from(byte)).sum();
        write_field(
            &mut header,
            148,
            8,
            format!("{:06o}\0 ", checksum).as_bytes(),
        );

        out.extend_from_slice(&header);
        if !entry.dir {
            out.extend_from_slice(&entry.data);
            let pad = (512 - (entry.data.len() % 512)) % 512;
            out.resize(out.len() + pad, 0);
        }
    }
    out.resize(out.len() + 1024, 0);
    Ok(out)
}

fn write_field(header: &mut [u8; 512], start: usize, len: usize, value: &[u8]) {
    let copy_len = value.len().min(len);
    header[start..start + copy_len].copy_from_slice(&value[..copy_len]);
    for byte in &mut header[start + copy_len..start + len] {
        *byte = 0;
    }
}

fn split_name(name: &str) -> Result<(String, String), String> {
    let bytes = name.as_bytes();
    if bytes.len() <= 100 {
        return Ok((name.to_string(), String::new()));
    }
    if bytes.len() > 256 {
        return Err(format!("tar path too long: {name}"));
    }
    for pos in (1..bytes.len()).rev() {
        if bytes[pos] == b'/' && pos <= 155 {
            let rest = &name[pos + 1..];
            if !rest.is_empty() && rest.len() <= 100 {
                return Ok((rest.to_string(), name[..pos].to_string()));
            }
        }
    }
    Err(format!("tar path cannot be split into name/prefix: {name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_dir_and_file_headers() {
        let tar = tar_ustar(&[
            TarEntry::dir("cmd", 0o755),
            TarEntry::file("cmd/main", 0o755, b"#!/bin/bash\nexit 0\n".to_vec()),
        ])
        .unwrap();
        assert_eq!(tar.len(), 512 + 512 + 512 + 1024);
        assert_eq!(&tar[0..4], b"cmd/");
        assert_eq!(tar[156], b'5');
        assert_eq!(tar[512..512 + 8], *b"cmd/main");
        assert_eq!(tar[512 + 156], b'0');
        assert_eq!(tar[512 + 257..512 + 263], *b"ustar\0");
        assert_eq!(tar[512 + 265..512 + 269], *b"root");
        assert_eq!(tar[512 + 297..512 + 301], *b"root");
        assert_eq!(tar[512 + 100..512 + 108], *b"0000755\0");
        assert_eq!(tar[512 + 108..512 + 116], *b"0000000\0");
        assert_eq!(tar[512 + 116..512 + 124], *b"0000000\0");
        assert_eq!(tar[512 + 136..512 + 148], *b"00000000000\0");
    }

    #[test]
    fn pads_data_to_512_boundary() {
        let tar = tar_ustar(&[TarEntry::file("a.txt", 0o644, b"x".to_vec())]).unwrap();
        assert_eq!(tar.len(), 512 + 512 + 1024);
        assert_eq!(tar[512], b'x');
        assert!(tar[513..1024].iter().all(|&b| b == 0));
    }

    #[test]
    fn splits_long_names_into_prefix() {
        let long = format!("{}/{}", "p".repeat(120), "f".repeat(60));
        let (name, prefix) = split_name(&long).unwrap();
        assert_eq!(prefix.len(), 120);
        assert_eq!(name.len(), 60);
    }
}
