//! Destination storage classification for automatic connection planning.
//!
//! A single rotational disk writes one seek stream far faster than several
//! distant ranges interleaved into the same file. Automatic mode therefore
//! prefers the sequential single-stream path when the destination mount is
//! backed only by rotational devices. Classification is read-only and never
//! changes an in-flight layout: Linux resolves the mount entry for the target
//! directory to its block device(s) through `/proc/self/mountinfo` and sysfs
//! (`queue/rotational`, following `slaves` through dm/md). Everything else
//! (Windows, network/overlay filesystems, mixed or unknown topologies) reports
//! [`StorageKind::Unknown`] and keeps the existing automatic behavior.
//!
//! The Linux-only wiring is exercised cross-platform by the pure parser tests;
//! other targets only compile the probe entry point, so silence unused items.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::path::Path;

/// Coarse destination storage class. `Unknown` must never be treated as a
/// slow disk: it keeps the previous automatic multi-connection behavior.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageKind {
    Unknown,
    Rotational,
    NonRotational,
}

impl StorageKind {
    /// Short, stable diagnostic label (no paths or device names).
    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Rotational => "rotational",
            Self::NonRotational => "ssd",
        }
    }
}

struct MountEntry {
    device: (u32, u32),
    mount_point: String,
    // Kept for the source-path fallback; the parser never logs it.
    source: String,
}

fn unescape_mount(value: &str) -> String {
    if !value.contains('\\') {
        return value.to_owned();
    }
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\\'
            && index + 3 < bytes.len()
            && bytes[index + 1..=index + 3]
                .iter()
                .all(|b| (b'0'..=b'7').contains(b))
        {
            let value = (bytes[index + 1] - b'0') as u32 * 64
                + (bytes[index + 2] - b'0') as u32 * 8
                + (bytes[index + 3] - b'0') as u32;
            if let Ok(byte) = u8::try_from(value) {
                out.push(byte);
                index += 4;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_pair(value: &str) -> Option<(u32, u32)> {
    let (major, minor) = value.split_once(':')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

/// Mount entries never contain spaces except as octal escapes, so the fixed
/// field layout of `/proc/self/mountinfo` is unambiguous.
fn parse_mountinfo(mountinfo: &str) -> Vec<MountEntry> {
    let mut out = Vec::new();
    for line in mountinfo.lines() {
        let Some((before, after)) = line.split_once(" - ") else {
            continue;
        };
        let mut left = before.split_whitespace();
        let (Some(_id), Some(_parent), Some(device), Some(_root), Some(mount)) = (
            left.next(),
            left.next(),
            left.next(),
            left.next(),
            left.next(),
        ) else {
            continue;
        };
        let Some(device) = parse_pair(device) else {
            continue;
        };
        let mut right = after.split_whitespace();
        let (Some(_fs_type), Some(source)) = (right.next(), right.next()) else {
            continue;
        };
        out.push(MountEntry {
            device,
            mount_point: unescape_mount(mount),
            source: unescape_mount(source),
        });
    }
    out
}

/// The most specific mount entry whose mount point contains `target`.
fn mount_for<'a>(entries: &'a [MountEntry], target: &Path) -> Option<&'a MountEntry> {
    entries
        .iter()
        .filter(|entry| !entry.mount_point.is_empty() && target.starts_with(&entry.mount_point))
        .max_by_key(|entry| entry.mount_point.len())
}

/// Collect the rotational flags of every leaf block device under `node`.
/// Device-mapper and md nodes expose their members under `slaves/`; a
/// partition has no `queue/` and inherits the parent disk through `..`
/// (symlinks are resolved by the kernel before `..`, so this also works on a
/// real `/sys/dev/block/<major>:<minor>` link).
fn collect_rotational(
    node: &Path,
    depth: usize,
    seen: &mut Vec<std::path::PathBuf>,
    flags: &mut Vec<bool>,
) {
    if depth > 8 || seen.iter().any(|path| path == node) {
        return;
    }
    seen.push(node.to_path_buf());
    let mut slaves: Vec<std::path::PathBuf> = std::fs::read_dir(node.join("slaves"))
        .map(|entries| entries.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    if slaves.is_empty() {
        slaves = std::fs::read_dir(node.join("../slaves"))
            .map(|entries| entries.filter_map(|e| e.ok().map(|e| e.path())).collect())
            .unwrap_or_default();
    }
    if !slaves.is_empty() {
        slaves.sort();
        for slave in slaves {
            collect_rotational(&slave, depth + 1, seen, flags);
        }
        return;
    }
    for candidate in [
        node.join("queue/rotational"),
        node.join("../queue/rotational"),
    ] {
        if let Ok(text) = std::fs::read_to_string(&candidate) {
            match text.trim() {
                "0" => flags.push(false),
                "1" => flags.push(true),
                _ => {}
            }
            return;
        }
    }
}

fn default_node(sysfs: &Path, major: u32, minor: u32) -> std::path::PathBuf {
    sysfs.join("dev/block").join(format!("{major}:{minor}"))
}

/// Resolve one sysfs device node (a whole disk, partition, `dm-*` or `md*`)
/// to a storage class by following its `slaves/`.
pub fn resolve_node(node: &Path) -> StorageKind {
    if !node.exists() {
        return StorageKind::Unknown;
    }
    let mut flags = Vec::new();
    let mut seen = Vec::new();
    collect_rotational(node, 0, &mut seen, &mut flags);
    if flags.is_empty() {
        StorageKind::Unknown
    } else if flags.iter().all(|flag| *flag) {
        StorageKind::Rotational
    } else if flags.iter().all(|flag| !*flag) {
        StorageKind::NonRotational
    } else {
        // Mixed HDD/SSD stacking: keep the previous automatic behavior.
        StorageKind::Unknown
    }
}

/// Pure classification over mountinfo text and a sysfs root. `resolve_source`
/// maps a mount source path (for example `/dev/mapper/vol1`) to its block
/// device `major:minor`; production stats the node, tests inject it.
pub fn classify_with(
    mountinfo: &str,
    sysfs: &Path,
    target: &Path,
    resolve_source: &mut dyn FnMut(&str) -> Option<(u32, u32)>,
) -> StorageKind {
    classify_with_node(mountinfo, sysfs, target, resolve_source, &default_node)
}

/// Same as [`classify_with`] with an injectable device-node naming scheme so
/// the parser can be tested on filesystems that forbid `:` in a path.
pub fn classify_with_node(
    mountinfo: &str,
    sysfs: &Path,
    target: &Path,
    resolve_source: &mut dyn FnMut(&str) -> Option<(u32, u32)>,
    device_node: &dyn Fn(&Path, u32, u32) -> std::path::PathBuf,
) -> StorageKind {
    let entries = parse_mountinfo(mountinfo);
    let Some(entry) = mount_for(&entries, target) else {
        return StorageKind::Unknown;
    };
    // Filesystem superblocks such as Btrfs use an anonymous device number
    // (`0:N`) that has no sysfs node; their real block device is the mount
    // source. Try the recorded device first, then the source path.
    let (major, minor) = if device_node(sysfs, entry.device.0, entry.device.1).exists() {
        entry.device
    } else {
        match entry
            .source
            .starts_with('/')
            .then(|| resolve_source(&entry.source))
            .flatten()
        {
            Some(pair) => pair,
            None => return StorageKind::Unknown,
        }
    };
    resolve_node(&device_node(sysfs, major, minor))
}

/// Linux `dev_t` major/minor decomposition (glibc encoding).
#[cfg(target_os = "linux")]
fn dev_major(dev: u64) -> u32 {
    (((dev >> 8) & 0xfff) | ((dev >> 32) & 0xffff_f000)) as u32
}

#[cfg(target_os = "linux")]
fn dev_minor(dev: u64) -> u32 {
    ((dev & 0xff) | ((dev >> 12) & 0xffff_ff00)) as u32
}

/// Classify the storage behind the directory that holds `part`.
#[cfg(target_os = "linux")]
pub fn classify_target(part: &Path) -> StorageKind {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let dir = part
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let Ok(target) = std::fs::canonicalize(dir) else {
        return StorageKind::Unknown;
    };
    let Ok(mountinfo) = std::fs::read_to_string("/proc/self/mountinfo") else {
        return StorageKind::Unknown;
    };
    let mut resolve = |source: &str| -> Option<(u32, u32)> {
        let meta = std::fs::metadata(source).ok()?;
        if !meta.file_type().is_block_device() {
            return None;
        }
        let device = meta.rdev();
        Some((dev_major(device), dev_minor(device)))
    };
    classify_with(&mountinfo, Path::new("/sys"), &target, &mut resolve)
}

/// Unknown devices never change automatic planning.
#[cfg(not(target_os = "linux"))]
pub fn classify_target(_part: &Path) -> StorageKind {
    StorageKind::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_file(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// Windows forbids `:` in directory names, so fixtures name device nodes
    /// `major-minor`; production uses the sysfs `major:minor` spelling.
    fn fake_node(sysfs: &Path, major: u32, minor: u32) -> std::path::PathBuf {
        sysfs.join("dev/block").join(format!("{major}-{minor}"))
    }

    fn fake_sysfs() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        // A rotating disk with one partition and a dm-over-md stack.
        write_file(&dir.path().join("dev/block/8-0/queue/rotational"), "1\n");
        // Partition 8:17 has no queue of its own and inherits the parent disk.
        std::fs::create_dir_all(dir.path().join("dev/block/8-17")).unwrap();
        write_file(&dir.path().join("dev/block/queue/rotational"), "1\n");
        write_file(
            &dir.path()
                .join("dev/block/253-1/slaves/dm-0/slaves/md0/slaves/sdb/queue/rotational"),
            "1\n",
        );
        // An SSD and a mixed md array.
        write_file(&dir.path().join("dev/block/8-32/queue/rotational"), "0\n");
        write_file(
            &dir.path().join("dev/block/9-0/slaves/sdb/queue/rotational"),
            "1\n",
        );
        write_file(
            &dir.path()
                .join("dev/block/9-0/slaves/nvme0n1/queue/rotational"),
            "0\n",
        );
        dir
    }

    fn classify(
        text: &str,
        sysfs: &Path,
        target: &Path,
        resolve: &mut dyn FnMut(&str) -> Option<(u32, u32)>,
    ) -> StorageKind {
        classify_with_node(text, sysfs, target, resolve, &fake_node)
    }

    #[test]
    fn parses_mountinfo_and_picks_the_longest_mount_point() {
        let text = "36 29 8:1 / / rw shared:1 - ext4 /dev/sda1 rw\n\
                    37 36 8:17 / /vol1 rw shared:2 - ext4 /dev/sdb1 rw\n\
                    38 37 253:1 / /vol1/test rw - btrfs /dev/mapper/vol1 rw\n";
        let entries = parse_mountinfo(text);
        assert_eq!(entries.len(), 3);
        assert_eq!(
            mount_for(&entries, Path::new("/vol1/test/a.part"))
                .unwrap()
                .mount_point,
            "/vol1/test"
        );
        // `/vol1x` must not match the `/vol1` mount.
        assert_eq!(
            mount_for(&entries, Path::new("/vol1x/a"))
                .unwrap()
                .mount_point,
            "/"
        );
    }

    #[test]
    fn unescapes_octal_mount_points() {
        let text = "36 29 0:41 / /mnt/my\\040disk rw - btrfs /dev/sdb1 rw\n";
        let entries = parse_mountinfo(text);
        assert_eq!(entries[0].mount_point, "/mnt/my disk");
        assert_eq!(entries[0].source, "/dev/sdb1");
    }

    #[test]
    fn btrfs_anonymous_device_resolves_through_dm_md_slaves() {
        let sysfs = fake_sysfs();
        let text = "38 37 0:41 / /vol1 rw - btrfs /dev/mapper/vol1 rw\n";
        let mut resolve = |source: &str| match source {
            "/dev/mapper/vol1" => Some((253, 1)),
            _ => None,
        };
        assert_eq!(
            classify(text, sysfs.path(), Path::new("/vol1/a"), &mut resolve),
            StorageKind::Rotational
        );
    }

    /// NAS topology (two Btrfs volumes with anonymous `0:N` device numbers):
    /// `/vol1` = md0 (sdb, rotational) over dm; `/vol2` = md1 (sda3, SSD
    /// partition) over dm. Both mount sources resolve through dm -> md -> disk.
    #[test]
    fn nas_vol1_hdd_and_vol2_ssd_chains_are_distinguished() {
        let sysfs = tempfile::tempdir().unwrap();
        write_file(
            &sysfs
                .path()
                .join("dev/block/253-1/slaves/dm-0/slaves/md0/slaves/sdb/queue/rotational"),
            "1\n",
        );
        // ssd partition: sda3 has no queue of its own; the parent disk does.
        std::fs::create_dir_all(
            sysfs
                .path()
                .join("dev/block/253-2/slaves/dm-1/slaves/md1/slaves/sda3"),
        )
        .unwrap();
        write_file(
            &sysfs
                .path()
                .join("dev/block/253-2/slaves/dm-1/slaves/md1/slaves/queue/rotational"),
            "0\n",
        );
        let text = "36 29 0:41 / /vol1 rw shared:1 - btrfs /dev/mapper/vol1 rw\n\
                    37 36 0:42 / /vol2 rw shared:2 - btrfs /dev/mapper/vol2 rw\n";
        let mut resolve = |source: &str| match source {
            "/dev/mapper/vol1" => Some((253, 1)),
            "/dev/mapper/vol2" => Some((253, 2)),
            _ => None,
        };
        assert_eq!(
            classify(
                text,
                sysfs.path(),
                Path::new("/vol1/1000/x.part"),
                &mut resolve
            ),
            StorageKind::Rotational
        );
        assert_eq!(
            classify(
                text,
                sysfs.path(),
                Path::new("/vol2/test/x.part"),
                &mut resolve
            ),
            StorageKind::NonRotational
        );
    }

    #[test]
    fn ssd_and_mixed_and_unknown_topologies_are_not_rotational() {
        let sysfs = fake_sysfs();
        let ssd = "36 29 8:32 / /data rw - ext4 /dev/sda2 rw\n";
        let mut none = |_: &str| None;
        assert_eq!(
            classify(ssd, sysfs.path(), Path::new("/data/x"), &mut none),
            StorageKind::NonRotational
        );
        let mixed = "36 29 9:0 / /data rw - ext4 /dev/md0 rw\n";
        assert_eq!(
            classify(mixed, sysfs.path(), Path::new("/data/x"), &mut none),
            StorageKind::Unknown
        );
        // Network shares and synthetic filesystems have no sysfs block node.
        for line in [
            "36 29 0:50 / /data rw - nfs4 server:/export rw\n",
            "36 29 0:51 / /data rw - overlay overlay rw\n",
            "36 29 0:52 / /data rw - tmpfs tmpfs rw\n",
        ] {
            assert_eq!(
                classify(line, sysfs.path(), Path::new("/data/x"), &mut none),
                StorageKind::Unknown
            );
        }
        // Missing sysfs device and unresolvable source stay unknown.
        let missing = "36 29 8:99 / /data rw - ext4 /dev/missing rw\n";
        assert_eq!(
            classify(missing, sysfs.path(), Path::new("/data/x"), &mut none),
            StorageKind::Unknown
        );
        // No matching mount entry.
        assert_eq!(
            classify(ssd, sysfs.path(), Path::new("/elsewhere/x"), &mut none),
            StorageKind::Unknown
        );
    }

    #[test]
    fn partition_node_inherits_parent_disk_rotational_flag() {
        let sysfs = fake_sysfs();
        assert_eq!(
            resolve_node(&fake_node(sysfs.path(), 8, 17)),
            StorageKind::Rotational
        );
        // Node 8-17 has no queue/ of its own: only the parent fallback.
        assert!(
            !sysfs
                .path()
                .join("dev/block/8-17/queue/rotational")
                .exists(),
            "fixture must rely on the parent fallback"
        );
        assert_eq!(
            resolve_node(&fake_node(sysfs.path(), 8, 32)),
            StorageKind::NonRotational
        );
        assert_eq!(
            resolve_node(&fake_node(sysfs.path(), 1, 1)),
            StorageKind::Unknown
        );
    }

    #[test]
    fn labels_are_stable_and_redacted() {
        assert_eq!(StorageKind::Unknown.label(), "unknown");
        assert_eq!(StorageKind::Rotational.label(), "rotational");
        assert_eq!(StorageKind::NonRotational.label(), "ssd");
    }
}
