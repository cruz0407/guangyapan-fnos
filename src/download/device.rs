//! Destination storage classification for automatic connection planning.
//!
//! A single rotational disk writes one seek stream far faster than several
//! distant ranges interleaved into the same file. Automatic mode therefore
//! prefers the sequential single-stream path only when the destination mount
//! can be *proven* to be backed by exactly one rotational device.
//!
//! Classification is read-only, bounded and deliberately conservative:
//!
//! - Linux resolves the mount entry for the target directory from
//!   `/proc/self/mountinfo` (longest component-wise mount point, octal escapes
//!   decoded). Only known local block filesystems are considered. When the
//!   target folder does not exist yet (a new download folder), the nearest
//!   existing ancestor directory decides instead: the probe never creates
//!   directories, and resolving only as far as `/` stays [`StorageKind::Unknown`].
//! - A real block device number (for example an ext4/xfs/dm/md mount) is
//!   resolved through `/sys/dev/block/<major>:<minor>`.
//! - Btrfs uses an anonymous device number (`0:N`) without a sysfs node; only
//!   for `btrfs` is the mount source stat'ed for its block `rdev`, and only
//!   when `/sys/fs/btrfs/<fsid>/devices/` proves the filesystem has exactly one
//!   device. Multi-device Btrfs and multi-member all-rotational md/RAID stay
//!   [`StorageKind::Unknown`] because one mount source cannot prove the whole
//!   set.
//! - Device-mapper and md nodes are always resolved through their visible
//!   `slaves/`; their own `queue/rotational` is never trusted. Any unreadable
//!   branch, malformed marker, missing queue on a non-partition leaf, directory
//!   entry error, excessive depth/fan-out or canonical-path alias makes the
//!   whole result [`StorageKind::Unknown`].
//! - Everything else (Windows, overlay/fuse/network/synthetic filesystems,
//!   mixed HDD+SSD, unknown topologies) reports [`StorageKind::Unknown`] and
//!   keeps the previous automatic behavior.
//!
//! The Linux-only wiring is exercised cross-platform by the pure parser tests;
//! other targets only compile the probe entry point, so silence unused items.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::path::{Path, PathBuf};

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

/// Local block-backed filesystems eligible for storage classification. Anything
/// else (`overlay`, `fuse.*`, NFS/CIFS, tmpfs, proc/sys, ...) stays unknown so
/// a synthetic or remote mount can never be mistaken for a local HDD.
const LOCAL_BLOCK_FS: &[&str] = &[
    "btrfs", "ext2", "ext3", "ext4", "xfs", "f2fs", "jfs", "reiserfs", "nilfs2", "bcachefs",
    "vfat", "exfat", "ntfs3", "ntfs", "hfsplus", "udf", "iso9660",
];

/// Deepest `slaves/` chain accepted before reporting unknown.
const MAX_DEPTH: usize = 8;
/// Total device nodes visited in one classification (prevents fan-out abuse).
const MAX_NODES: usize = 64;

struct MountEntry {
    device: (u32, u32),
    mount_point: String,
    fs_type: String,
    // Kept for the Btrfs source-path fallback; the parser never logs it.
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
        let (Some(fs_type), Some(source)) = (right.next(), right.next()) else {
            continue;
        };
        out.push(MountEntry {
            device,
            mount_point: unescape_mount(mount),
            fs_type: fs_type.to_owned(),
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

fn read_flag(path: &Path) -> Result<bool, ()> {
    let text = std::fs::read_to_string(path).map_err(|_| ())?;
    match text.trim() {
        "0" => Ok(false),
        "1" => Ok(true),
        _ => Err(()),
    }
}

/// Device-mapper and md nodes must expose their lower devices; their own queue
/// flag is not evidence about hidden members. Names cover cases where a
/// container hides the `dm`/`md` sysfs subdirectories.
fn is_stacked(canonical: &Path) -> bool {
    let name = canonical
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    name.starts_with("dm-")
        || name.starts_with("md")
        || canonical.join("dm").is_dir()
        || canonical.join("md").is_dir()
}

struct Scan {
    flags: Vec<bool>,
    seen: std::collections::HashSet<PathBuf>,
    incomplete: bool,
}

impl Scan {
    fn visit(&mut self, node: &Path, depth: usize) {
        if self.incomplete {
            return;
        }
        if depth > MAX_DEPTH || self.seen.len() >= MAX_NODES {
            self.incomplete = true;
            return;
        }
        let Ok(canonical) = std::fs::canonicalize(node) else {
            self.incomplete = true;
            return;
        };
        // Canonical paths collapse symlink aliases, cycles and junction loops:
        // a second path to the same device cannot prove an independent leaf.
        if !self.seen.insert(canonical.clone()) {
            self.incomplete = true;
            return;
        }
        let mut slaves = Vec::new();
        match std::fs::read_dir(canonical.join("slaves")) {
            Ok(entries) => {
                for entry in entries {
                    let Ok(entry) = entry else {
                        self.incomplete = true;
                        return;
                    };
                    slaves.push(entry.path());
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                self.incomplete = true;
                return;
            }
        }
        if !slaves.is_empty() {
            slaves.sort();
            for slave in slaves {
                self.visit(&slave, depth + 1);
                if self.incomplete {
                    return;
                }
            }
            return;
        }
        if is_stacked(&canonical) {
            self.incomplete = true;
            return;
        }
        match read_flag(&canonical.join("queue/rotational")) {
            Ok(flag) => self.flags.push(flag),
            Err(()) => {
                // Only a partition may inherit the whole-disk flag; every
                // other missing/unreadable/malformed marker is unknown.
                let partition =
                    std::fs::metadata(canonical.join("partition")).is_ok_and(|meta| meta.is_file());
                let parent = canonical
                    .parent()
                    .ok_or(())
                    .and_then(|parent| read_flag(&parent.join("queue/rotational")));
                match (partition, parent) {
                    (true, Ok(flag)) => self.flags.push(flag),
                    _ => self.incomplete = true,
                }
            }
        }
    }
}

/// Resolve one sysfs device node (a whole disk, partition, `dm-*` or `md*`)
/// to a storage class. Returns `Rotational` only for exactly one confirmed
/// rotational leaf; all-non-rotational leaf sets report `NonRotational`;
/// anything incomplete, mixed or multi-disk rotational reports `Unknown`.
pub fn resolve_node(node: &Path) -> StorageKind {
    if !node.exists() {
        return StorageKind::Unknown;
    }
    let mut scan = Scan {
        flags: Vec::new(),
        seen: std::collections::HashSet::new(),
        incomplete: false,
    };
    scan.visit(node, 0);
    if scan.incomplete || scan.flags.is_empty() {
        StorageKind::Unknown
    } else if scan.flags.iter().all(|flag| !*flag) {
        StorageKind::NonRotational
    } else if scan.flags.len() == 1 && scan.flags[0] {
        StorageKind::Rotational
    } else {
        // Multiple rotational leaves (multi-disk md/RAID/btrfs) or a mixed
        // set: a single mount source and a sequential plan are not provably
        // equivalent to one HDD.
        StorageKind::Unknown
    }
}

fn default_node(sysfs: &Path, major: u32, minor: u32) -> PathBuf {
    sysfs.join("dev/block").join(format!("{major}:{minor}"))
}

/// Prove that `node` belongs to a Btrfs instance with exactly one device.
/// `/sys/fs/btrfs/<fsid>/devices/` lists every member block device; without a
/// single unambiguous match the filesystem layout is unknown.
fn btrfs_single_device(sysfs: &Path, node: &Path) -> bool {
    let Ok(target) = std::fs::canonicalize(node) else {
        return false;
    };
    let target_name = target.file_name().map(|name| name.to_os_string());
    let Ok(entries) = std::fs::read_dir(sysfs.join("fs/btrfs")) else {
        return false;
    };
    let mut matched = 0usize;
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        let devices_dir = entry.path().join("devices");
        if !devices_dir.exists() {
            // `/sys/fs/btrfs/features` is not a filesystem instance.
            continue;
        }
        let Ok(devices) = std::fs::read_dir(&devices_dir) else {
            return false;
        };
        let mut count = 0usize;
        let mut hit = false;
        for dev in devices {
            let Ok(dev) = dev else {
                return false;
            };
            count += 1;
            let path = dev.path();
            if target_name.as_deref() == Some(dev.file_name().as_os_str())
                || std::fs::canonicalize(&path).is_ok_and(|candidate| candidate == target)
            {
                hit = true;
            }
        }
        if hit {
            matched += 1;
            if count != 1 {
                return false;
            }
        }
    }
    matched == 1
}

/// Pure classification over mountinfo text and a sysfs root. `resolve_source`
/// maps a mount source path (for example `/dev/mapper/vol1`) to its block
/// device `major:minor`; production stats the node, tests inject it.
///
/// `device_node` names the sysfs node for a device number so the parser can be
/// tested on filesystems that forbid `:` in a path.
pub fn classify_with_node(
    mountinfo: &str,
    sysfs: &Path,
    target: &Path,
    resolve_source: &mut dyn FnMut(&str) -> Option<(u32, u32)>,
    device_node: &dyn Fn(&Path, u32, u32) -> PathBuf,
) -> StorageKind {
    let entries = parse_mountinfo(mountinfo);
    let Some(entry) = mount_for(&entries, target) else {
        return StorageKind::Unknown;
    };
    if !LOCAL_BLOCK_FS.contains(&entry.fs_type.as_str()) {
        return StorageKind::Unknown;
    }
    let direct = device_node(sysfs, entry.device.0, entry.device.1);
    if direct.exists() {
        return resolve_node(&direct);
    }
    // Btrfs superblocks use an anonymous device number (`0:N`) with no sysfs
    // node; only `btrfs` may fall back to the block device behind the mount
    // source, and only when sysfs proves that instance has one device.
    if entry.fs_type != "btrfs" || !entry.source.starts_with('/') {
        return StorageKind::Unknown;
    }
    let Some((major, minor)) = resolve_source(&entry.source) else {
        return StorageKind::Unknown;
    };
    let node = device_node(sysfs, major, minor);
    if !node.exists() || !btrfs_single_device(sysfs, &node) {
        return StorageKind::Unknown;
    }
    resolve_node(&node)
}

/// Walk up from `dir` to the nearest directory that resolves to an absolute
/// canonical path, so a target whose parent folders are created later still
/// classifies against the mount that will hold it. Only read-only lookups are
/// used (the probe never creates a directory). An unresolvable symlink
/// component and a resolution that stops at filesystem root both return
/// `None`, which keeps the conservative [`StorageKind::Unknown`].
fn nearest_existing_ancestor(
    dir: &Path,
    canonicalize: &dyn Fn(&Path) -> std::io::Result<PathBuf>,
    is_symlink: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let mut candidate = if dir.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        dir.to_path_buf()
    };
    loop {
        if let Ok(resolved) = canonicalize(&candidate) {
            // Root alone proves nothing about where new folders under it
            // would land (the mount below may differ).
            return resolved.parent().is_some().then_some(resolved);
        }
        if is_symlink(&candidate) {
            // A dangling or looping symlink hides the real destination.
            return None;
        }
        let parent = candidate.parent()?;
        candidate = if parent.as_os_str().is_empty() {
            // A bare relative path only resolves against the current
            // directory, which just failed to canonicalize.
            if candidate.as_path() == Path::new(".") {
                return None;
            }
            PathBuf::from(".")
        } else {
            parent.to_path_buf()
        };
    }
}

/// Read-only path lookup used by the Linux probe; injectable for tests.
fn canonicalize_existing(path: &Path) -> std::io::Result<PathBuf> {
    std::fs::canonicalize(path)
}

/// True only when `path` itself is a symlink (even a dangling one), without
/// following it. `symlink_metadata` fails for a missing path.
fn is_symlink_path(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

/// Classify the storage behind `dir` (the directory that holds a `.part`),
/// resolving a not-yet-existing directory through its nearest existing
/// ancestor. All filesystem lookups are injected so the ancestor walk and the
/// mount classification stay deterministic cross-platform.
pub fn classify_dir(
    mountinfo: &str,
    sysfs: &Path,
    dir: &Path,
    canonicalize: &dyn Fn(&Path) -> std::io::Result<PathBuf>,
    is_symlink: &dyn Fn(&Path) -> bool,
    resolve_source: &mut dyn FnMut(&str) -> Option<(u32, u32)>,
    device_node: &dyn Fn(&Path, u32, u32) -> PathBuf,
) -> StorageKind {
    let Some(target) = nearest_existing_ancestor(dir, canonicalize, is_symlink) else {
        return StorageKind::Unknown;
    };
    classify_with_node(mountinfo, sysfs, &target, resolve_source, device_node)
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

/// Classify the storage behind the directory that holds `part`. The target
/// folder may not exist yet; its nearest existing ancestor decides the mount.
#[cfg(target_os = "linux")]
pub fn classify_target(part: &Path) -> StorageKind {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let dir = part
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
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
    classify_dir(
        &mountinfo,
        Path::new("/sys"),
        dir,
        &canonicalize_existing,
        &is_symlink_path,
        &mut resolve,
        &default_node,
    )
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
    fn fake_node(sysfs: &Path, major: u32, minor: u32) -> PathBuf {
        sysfs.join("dev/block").join(format!("{major}-{minor}"))
    }

    /// Create a directory alias for the canonical-dedupe test. Symlinks need
    /// privileges on Windows, where a junction (no admin required) works.
    fn link_dir(target: &Path, link: &Path) -> bool {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, link).is_ok()
        }
        #[cfg(windows)]
        {
            // `cmd` treats `/` as a switch separator; normalize mixed paths.
            let link = link.to_string_lossy().replace('/', "\\");
            let target = target.to_string_lossy().replace('/', "\\");
            std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        }
    }

    fn fake_sysfs() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // A rotating disk with one partition and a dm-over-md stack.
        write_file(&root.join("dev/block/8-0/queue/rotational"), "1\n");
        // Partition 8:17 has no queue of its own and inherits the parent disk.
        write_file(&root.join("dev/block/8-17/partition"), "1\n");
        write_file(&root.join("dev/block/queue/rotational"), "1\n");
        write_file(
            &root.join("dev/block/253-1/slaves/dm-0/slaves/md0/slaves/sdb/queue/rotational"),
            "1\n",
        );
        // An SSD and a mixed md array.
        write_file(&root.join("dev/block/8-32/queue/rotational"), "0\n");
        write_file(
            &root.join("dev/block/9-0/slaves/sdb/queue/rotational"),
            "1\n",
        );
        write_file(
            &root.join("dev/block/9-0/slaves/nvme0n1/queue/rotational"),
            "0\n",
        );
        // Single-device Btrfs instances for the source-fallback tests.
        write_file(
            &root.join("fs/btrfs/uuid-vol1/devices/253-1/queue/rotational"),
            "1\n",
        );
        write_file(
            &root.join("fs/btrfs/uuid-vol2/devices/253-2/queue/rotational"),
            "0\n",
        );
        std::fs::create_dir_all(root.join("fs/btrfs/features")).unwrap();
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
        assert_eq!(entries[2].fs_type, "btrfs");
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
    fn nas_sysfs() -> tempfile::TempDir {
        let sysfs = fake_sysfs();
        let root = sysfs.path();
        // SSD partition: sda3 lives under its parent disk directory (linked as
        // md1's slave, like the real sysfs symlink) and inherits rotational=0.
        write_file(&root.join("dev/block/sda/queue/rotational"), "0\n");
        write_file(&root.join("dev/block/sda/sda3/partition"), "3\n");
        let md_slaves = root.join("dev/block/253-2/slaves/dm-1/slaves/md1/slaves");
        std::fs::create_dir_all(&md_slaves).unwrap();
        assert!(
            link_dir(&root.join("dev/block/sda/sda3"), &md_slaves.join("sda3")),
            "directory link for the NAS fixture"
        );
        // Btrfs instances list their single member device.
        std::fs::create_dir_all(root.join("fs/btrfs/uuid-vol1/devices/253-1")).unwrap();
        std::fs::create_dir_all(root.join("fs/btrfs/uuid-vol2/devices/253-2")).unwrap();
        sysfs
    }

    /// The NAS mountinfo, including a rotating ext4 root so a mis-resolved
    /// target that fell back to `/` would visibly flip to `Rotational`.
    const NAS_MOUNTINFO: &str = "36 29 0:41 / /vol1 rw shared:1 - btrfs /dev/mapper/vol1 rw\n\
                                  37 36 0:42 / /vol2 rw shared:2 - btrfs /dev/mapper/vol2 rw\n\
                                  29 1 8:0 / / rw - ext4 /dev/sdb rw\n";

    fn nas_resolve(source: &str) -> Option<(u32, u32)> {
        match source {
            "/dev/mapper/vol1" => Some((253, 1)),
            "/dev/mapper/vol2" => Some((253, 2)),
            _ => None,
        }
    }

    /// Canonicalize against an explicit set of existing paths: anything else
    /// fails like `ENOENT`, exactly like a target folder not created yet.
    fn existing_paths(paths: &[&str]) -> impl Fn(&Path) -> std::io::Result<PathBuf> {
        let paths: Vec<String> = paths.iter().map(|path| (*path).to_owned()).collect();
        move |path: &Path| match path.to_str() {
            Some(text) if paths.iter().any(|known| known == text) => Ok(PathBuf::from(text)),
            _ => Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
        }
    }

    fn no_symlinks(_path: &Path) -> bool {
        false
    }

    /// NAS topology (two Btrfs volumes with anonymous `0:N` device numbers):
    /// `/vol1` = md0 (sdb, rotational) over dm; `/vol2` = md1 (sda3, SSD
    /// partition) over dm. Both mount sources resolve through dm -> md -> disk.
    #[test]
    fn nas_vol1_hdd_and_vol2_ssd_chains_are_distinguished() {
        let sysfs = nas_sysfs();
        let root = sysfs.path();
        let text = "36 29 0:41 / /vol1 rw shared:1 - btrfs /dev/mapper/vol1 rw\n\
                    37 36 0:42 / /vol2 rw shared:2 - btrfs /dev/mapper/vol2 rw\n";
        let mut resolve = |source: &str| match source {
            "/dev/mapper/vol1" => Some((253, 1)),
            "/dev/mapper/vol2" => Some((253, 2)),
            _ => None,
        };
        assert_eq!(
            classify(text, root, Path::new("/vol1/1000/x.part"), &mut resolve),
            StorageKind::Rotational
        );
        assert_eq!(
            classify(text, root, Path::new("/vol2/test/x.part"), &mut resolve),
            StorageKind::NonRotational
        );
    }

    /// v1.3.41 real-device regression: the task target folder did not exist
    /// yet when the attempt probed storage (`stage` creates it later), so
    /// `canonicalize(parent)` failed and `/vol1` degraded to `Unknown` (the old
    /// four-lane Range plan). The nearest existing ancestor decides instead.
    #[test]
    fn missing_target_folder_classifies_from_its_nearest_existing_ancestor() {
        let sysfs = nas_sysfs();
        let root = sysfs.path();
        // Task 1798694506576_36: `.../11` existed, `.../11/SNOS-334` did not.
        let exist1 = existing_paths(&[
            "/",
            "/vol1",
            "/vol1/1000",
            "/vol1/1000/飞牛影视",
            "/vol1/1000/飞牛影视/11",
        ]);
        let mut resolve = nas_resolve;
        let anc = StorageKind::Rotational;
        assert_eq!(
            classify_dir(
                NAS_MOUNTINFO,
                root,
                Path::new("/vol1/1000/飞牛影视/11/SNOS-334"),
                &exist1,
                &no_symlinks,
                &mut resolve,
                &fake_node,
            ),
            anc
        );
        // Nested new folders under the same existing ancestor stay the same.
        assert_eq!(
            classify_dir(
                NAS_MOUNTINFO,
                root,
                Path::new("/vol1/1000/飞牛影视/11/SNOS-334/包装/子目录"),
                &exist1,
                &no_symlinks,
                &mut resolve,
                &fake_node,
            ),
            anc
        );
        // Only `/vol1` exists: every new level below it still resolves there.
        let exist_root = existing_paths(&["/", "/vol1"]);
        assert_eq!(
            classify_dir(
                NAS_MOUNTINFO,
                root,
                Path::new("/vol1/新目录/再下一级/deep"),
                &exist_root,
                &no_symlinks,
                &mut resolve,
                &fake_node,
            ),
            anc
        );
        // The same missing-folder path string is unchanged by the pure parser
        // (behavior for an existing target folder is identical).
        assert_eq!(
            classify(
                NAS_MOUNTINFO,
                root,
                Path::new("/vol1/1000/飞牛影视/11/SNOS-334/x.part"),
                &mut resolve,
            ),
            anc
        );
        // SSD volume with a missing leaf folder stays NonRotational.
        let exist2 = existing_paths(&["/", "/vol2", "/vol2/test"]);
        let ssd = classify_dir(
            NAS_MOUNTINFO,
            root,
            Path::new("/vol2/test/新目录/子目录"),
            &exist2,
            &no_symlinks,
            &mut resolve,
            &fake_node,
        );
        assert_eq!(ssd, StorageKind::NonRotational);
        // Automatic routing after classification: the HDD ancestor plans one
        // sequential lane (effectiveConnections=1), SSD keeps four, and manual
        // 1..=16 widths are untouched.
        let plan = super::super::segments::planned_connections;
        let mib = 1u64 << 20;
        assert_eq!(plan(640 * mib, 0, None, anc), 1);
        assert_eq!(plan(640 * mib, 0, None, ssd), 4);
        assert_eq!(plan(640 * mib, 0, None, StorageKind::Unknown), 4);
        for configured in 1..=16u64 {
            assert_eq!(
                plan(640 * mib, configured, None, anc),
                configured as usize,
                "manual width {configured} must stay manual"
            );
            assert_eq!(
                plan(640 * mib, configured, None, ssd),
                configured as usize,
                "manual width {configured} must stay manual"
            );
        }
    }

    #[test]
    fn root_only_dangling_symlink_and_relative_ancestors_are_conservative() {
        let sysfs = nas_sysfs();
        let root = sysfs.path();
        let mut resolve = nas_resolve;
        // Only `/` exists (a rotating ext4 mount here): nothing proves the new
        // folders land on that disk, so the result stays conservative Unknown.
        let only_root = existing_paths(&["/"]);
        assert_eq!(
            classify_dir(
                NAS_MOUNTINFO,
                root,
                Path::new("/新目录/SNOS-334"),
                &only_root,
                &no_symlinks,
                &mut resolve,
                &fake_node,
            ),
            StorageKind::Unknown
        );
        // Nothing resolves at all.
        let nothing = existing_paths(&[]);
        assert_eq!(
            classify_dir(
                NAS_MOUNTINFO,
                root,
                Path::new("/vol1/新目录"),
                &nothing,
                &no_symlinks,
                &mut resolve,
                &fake_node,
            ),
            StorageKind::Unknown
        );
        // A dangling/looping symlink component hides the real destination.
        let none = |_path: &Path| -> std::io::Result<PathBuf> {
            Err(std::io::Error::from(std::io::ErrorKind::NotFound))
        };
        let dangling = |path: &Path| path == Path::new("/vol1/link");
        assert_eq!(
            classify_dir(
                NAS_MOUNTINFO,
                root,
                Path::new("/vol1/link/new"),
                &none,
                &dangling,
                &mut resolve,
                &fake_node,
            ),
            StorageKind::Unknown
        );
        // A relative target resolves against the current directory (`/vol2`).
        let relative = |path: &Path| -> std::io::Result<PathBuf> {
            if path == Path::new(".") {
                Ok(PathBuf::from("/vol2"))
            } else {
                Err(std::io::Error::from(std::io::ErrorKind::NotFound))
            }
        };
        assert_eq!(
            classify_dir(
                NAS_MOUNTINFO,
                root,
                Path::new("newdir/sub"),
                &relative,
                &no_symlinks,
                &mut resolve,
                &fake_node,
            ),
            StorageKind::NonRotational
        );
    }

    #[test]
    fn real_missing_folder_ancestor_resolves_without_creating_directories() {
        let tree = tempfile::tempdir().unwrap();
        let base = tree.path().join("vol1/1000/11");
        std::fs::create_dir_all(&base).unwrap();
        let expected = std::fs::canonicalize(&base).unwrap();
        let target = base.join("SNOS-334/包装/子目录");
        let canonicalize = canonicalize_existing;
        assert_eq!(
            nearest_existing_ancestor(&target, &canonicalize, &is_symlink_path),
            Some(expected.clone())
        );
        // The probe is read-only: no folder was created on the way up.
        assert!(!base.join("SNOS-334").exists());
        assert_eq!(std::fs::read_dir(&base).unwrap().count(), 0);
        // An existing directory resolves to itself.
        assert_eq!(
            nearest_existing_ancestor(&base, &canonicalize, &is_symlink_path),
            Some(expected)
        );
        // A symlinked ancestor is followed to its canonical target.
        let real = tree.path().join("real");
        std::fs::create_dir_all(&real).unwrap();
        let link = tree.path().join("link");
        if link_dir(&real, &link) {
            let resolved =
                nearest_existing_ancestor(&link.join("new/sub"), &canonicalize, &is_symlink_path);
            assert_eq!(resolved, Some(std::fs::canonicalize(&real).unwrap()));
            assert!(!link.join("new").exists());
        }
    }

    /// Linux entry point: a task path whose folder does not exist yet must
    /// classify exactly like a sibling part in the existing ancestor, and the
    /// probe must not create that folder.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_missing_folder_matches_its_existing_ancestor_classification() {
        let tree = tempfile::tempdir().unwrap();
        let base = tree.path().join("1000/飞牛影视/11");
        std::fs::create_dir_all(&base).unwrap();
        let existing_part = base.join(".guangyapan-existing.part");
        let missing_part = base.join("SNOS-334/489155.com@SNOS-334.mp4");
        assert_eq!(
            classify_target(&missing_part),
            classify_target(&existing_part)
        );
        assert!(!base.join("SNOS-334").exists());
    }

    /// Full route reproduction of the v1.3.41 bug: the storage class probed
    /// for `/vol1/.../SNOS-334` while that folder does not exist yet drives a
    /// fresh automatic transfer into the HDD single stream (one GET, no
    /// sidecar), not the old four-lane segmented Range plan. When the probe
    /// can only reach `/`, it stays `Unknown` and the four-lane plan remains.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn missing_new_target_folder_routes_auto_hdd_single_stream_not_four_lanes() {
        use super::super::{PartOptions, fetch_to_part, segments};
        use std::sync::atomic::Ordering;
        use tokio_util::sync::CancellationToken;

        let sysfs = nas_sysfs();
        let root = sysfs.path();
        let mut resolve = nas_resolve;
        let exist_vol1 = existing_paths(&[
            "/",
            "/vol1",
            "/vol1/1000",
            "/vol1/1000/飞牛影视",
            "/vol1/1000/飞牛影视/11",
        ]);
        let hdd = classify_dir(
            NAS_MOUNTINFO,
            root,
            Path::new("/vol1/1000/飞牛影视/11/SNOS-334"),
            &exist_vol1,
            &no_symlinks,
            &mut resolve,
            &fake_node,
        );
        assert_eq!(hdd, StorageKind::Rotational);
        let only_root = existing_paths(&["/"]);
        let unknown = classify_dir(
            NAS_MOUNTINFO,
            root,
            Path::new("/新目录/SNOS-334"),
            &only_root,
            &no_symlinks,
            &mut resolve,
            &fake_node,
        );
        assert_eq!(unknown, StorageKind::Unknown);

        let total = (16u64 << 20) + 13;
        for (storage, lanes) in [(hdd, 1u64), (unknown, 4u64)] {
            let source = super::super::d76_tests::fast_source(total).await;
            let dir = tempfile::tempdir().unwrap();
            let part = dir.path().join(".guangyapan-task.part");
            let n = fetch_to_part(
                &source.url,
                &part,
                0,
                PartOptions {
                    expected: Some(total),
                    connections: Some(0),
                    storage_kind: Some(storage),
                    ..Default::default()
                },
                CancellationToken::new(),
                std::time::Duration::from_secs(30),
                |_| {},
            )
            .await
            .unwrap();
            assert_eq!(n, total);
            assert!(std::fs::read(&part).unwrap().iter().all(|byte| *byte == 7));
            if lanes == 1 {
                assert_eq!(
                    source.peak.load(Ordering::Relaxed),
                    1,
                    "automatic HDD plan must issue one sequential GET"
                );
                assert!(
                    matches!(segments::load_meta(&part), segments::MetaLoad::Absent),
                    "single stream must not write a segment sidecar"
                );
            } else {
                assert!(
                    source.peak.load(Ordering::Relaxed) >= 2,
                    "unknown storage keeps the four-lane Range plan"
                );
                match segments::load_meta(&part) {
                    segments::MetaLoad::Valid(meta) => {
                        assert_eq!(meta.segments.len(), 4);
                        assert!(meta.is_complete());
                    }
                    other => panic!("expected four-segment sidecar, got {other:?}"),
                }
            }
        }
    }

    #[test]
    fn unreadable_missing_or_malformed_leaf_is_unknown() {
        let sysfs = fake_sysfs();
        let root = sysfs.path();
        // A stacked node whose second leaf has no queue at all: previously the
        // known HDD leaf alone decided `Rotational`.
        write_file(
            &root.join("dev/block/64-0/slaves/sdb/queue/rotational"),
            "1\n",
        );
        std::fs::create_dir_all(root.join("dev/block/64-0/slaves/sdx")).unwrap();
        assert_eq!(
            resolve_node(&root.join("dev/block/64-0")),
            StorageKind::Unknown
        );
        // A malformed marker is unknown.
        write_file(
            &root.join("dev/block/64-0/slaves/sdx/queue/rotational"),
            "2\n",
        );
        assert_eq!(
            resolve_node(&root.join("dev/block/64-0")),
            StorageKind::Unknown
        );
        // Unreadable marker (directory instead of file) is unknown.
        let marker = root.join("dev/block/64-0/slaves/sdx/queue/rotational");
        std::fs::remove_file(&marker).unwrap();
        std::fs::create_dir_all(&marker).unwrap();
        assert_eq!(
            resolve_node(&root.join("dev/block/64-0")),
            StorageKind::Unknown
        );
        // Missing queue on a physical leaf without a partition marker.
        std::fs::create_dir_all(root.join("dev/block/64-1")).unwrap();
        assert_eq!(
            resolve_node(&root.join("dev/block/64-1")),
            StorageKind::Unknown
        );
        // `slaves` unreadable as a directory (regular file) is unknown.
        std::fs::create_dir_all(root.join("dev/block/64-2")).unwrap();
        write_file(&root.join("dev/block/64-2/slaves"), "not a directory\n");
        assert_eq!(
            resolve_node(&root.join("dev/block/64-2")),
            StorageKind::Unknown
        );
        // A dm/md node with an empty or hidden slave set never inherits its
        // own flag.
        write_file(&root.join("dev/block/dm-9/queue/rotational"), "1\n");
        std::fs::create_dir_all(root.join("dev/block/dm-9/slaves")).unwrap();
        assert_eq!(
            resolve_node(&root.join("dev/block/dm-9")),
            StorageKind::Unknown
        );
        // Once the missing leaf resolves, a single rotational leaf classifies.
        write_file(
            &root.join("dev/block/64-3/slaves/sdx/queue/rotational"),
            "1\n",
        );
        assert_eq!(
            resolve_node(&root.join("dev/block/64-3")),
            StorageKind::Rotational
        );
    }

    #[test]
    fn fuse_overlay_and_unknown_filesystems_never_use_the_source_fallback() {
        let sysfs = fake_sysfs();
        let root = sysfs.path();
        let mut resolve = |source: &str| match source {
            "/dev/sdb" => Some((8, 0)),
            "/dev/sdc" => Some((8, 32)),
            _ => None,
        };
        // Synthetic/remote filesystems with a fake block source stay unknown
        // even when the source stats to a real block device.
        for line in [
            "36 29 0:60 / /data rw - fuse.fake /dev/sdb rw\n",
            "36 29 0:61 / /data rw - fuse.sshfs /dev/sdb rw\n",
            "36 29 0:62 / /data rw - overlay /dev/sdb rw\n",
            "36 29 0:63 / /data rw - nfs4 /dev/sdb rw\n",
            "36 29 3:1 / /data rw - nfs4 /dev/sdb rw\n",
            "36 29 8:32 / /data rw - tmpfs /dev/sdc rw\n",
        ] {
            assert_eq!(
                classify(line, root, Path::new("/data/x"), &mut resolve),
                StorageKind::Unknown,
                "line: {line}"
            );
        }
        // A whitelisted local filesystem still resolves through its sysfs node.
        let ext4 = "36 29 8:32 / /data rw - ext4 /dev/sdc rw\n";
        assert_eq!(
            classify(ext4, root, Path::new("/data/x"), &mut resolve),
            StorageKind::NonRotational
        );
    }

    #[test]
    fn multi_device_btrfs_and_multi_disk_md_are_unknown() {
        let sysfs = fake_sysfs();
        let root = sysfs.path();
        let mut resolve = |source: &str| match source {
            "/dev/mapper/multi" => Some((253, 1)),
            _ => None,
        };
        // The Btrfs instance lists two members: the mount source cannot prove
        // the whole set.
        write_file(
            &root.join("fs/btrfs/uuid-vol1/devices/253-9/queue/rotational"),
            "1\n",
        );
        let text = "38 37 0:41 / /vol1 rw - btrfs /dev/mapper/multi rw\n";
        assert_eq!(
            classify(text, root, Path::new("/vol1/a"), &mut resolve),
            StorageKind::Unknown
        );
        // Two-member md: all-rotational is still multi-disk, mixed is unknown,
        // all-SSD is non-rotational.
        write_file(
            &root.join("dev/block/65-0/slaves/sdb/queue/rotational"),
            "1\n",
        );
        write_file(
            &root.join("dev/block/65-0/slaves/sdc/queue/rotational"),
            "1\n",
        );
        assert_eq!(
            resolve_node(&root.join("dev/block/65-0")),
            StorageKind::Unknown
        );
        write_file(
            &root.join("dev/block/65-1/slaves/sdb/queue/rotational"),
            "1\n",
        );
        write_file(
            &root.join("dev/block/65-1/slaves/nvme0n1/queue/rotational"),
            "0\n",
        );
        assert_eq!(
            resolve_node(&root.join("dev/block/65-1")),
            StorageKind::Unknown
        );
        write_file(
            &root.join("dev/block/65-2/slaves/nvme0n1/queue/rotational"),
            "0\n",
        );
        write_file(
            &root.join("dev/block/65-2/slaves/nvme1n1/queue/rotational"),
            "0\n",
        );
        assert_eq!(
            resolve_node(&root.join("dev/block/65-2")),
            StorageKind::NonRotational
        );
    }

    #[test]
    fn depth_budget_and_alias_limits_are_conservative() {
        let sysfs = fake_sysfs();
        let root = sysfs.path();
        // 10 stacked levels exceed MAX_DEPTH: unknown, not the leaf flag.
        let mut path = root.join("dev/block/70-0");
        let node = path.clone();
        for level in 0..10 {
            path = path.join("slaves").join(format!("dm-{level}"));
            std::fs::create_dir_all(&path).unwrap();
        }
        write_file(&path.join("queue/rotational"), "1\n");
        assert_eq!(resolve_node(&node), StorageKind::Unknown);
        // A chain within the depth limit classifies from its single leaf.
        write_file(
            &root.join("dev/block/70-1/slaves/dm-0/slaves/sdb/queue/rotational"),
            "1\n",
        );
        assert_eq!(
            resolve_node(&root.join("dev/block/70-1")),
            StorageKind::Rotational
        );
        // Fan-out beyond MAX_NODES is unknown.
        write_file(
            &root.join("dev/block/71-0/slaves/sdb/queue/rotational"),
            "1\n",
        );
        let fan = root.join("dev/block/71-0");
        for index in 0..70 {
            write_file(
                &fan.join("slaves")
                    .join(format!("disk{index}"))
                    .join("queue/rotational"),
                "1\n",
            );
        }
        assert_eq!(resolve_node(&fan), StorageKind::Unknown);
        // An alias to the same canonical leaf is not an independent device.
        write_file(
            &root.join("dev/block/72-0/slaves/sdb/queue/rotational"),
            "1\n",
        );
        let alias_parent = root.join("dev/block/72-0/slaves");
        let target = alias_parent.join("sdb");
        let link = alias_parent.join("sdb-alias");
        if link_dir(&target, &link) {
            assert_eq!(
                resolve_node(&root.join("dev/block/72-0")),
                StorageKind::Unknown
            );
            // Same leaf reached twice through a nested chain as well.
            write_file(
                &root.join("dev/block/72-1/slaves/dm-0/slaves/sdb/queue/rotational"),
                "1\n",
            );
            let nested = root.join("dev/block/72-1/slaves");
            let nested_link = nested.join("alias");
            if link_dir(&nested.join("dm-0"), &nested_link) {
                assert_eq!(
                    resolve_node(&root.join("dev/block/72-1")),
                    StorageKind::Unknown
                );
            }
        } else {
            // Without alias support, still verify the duplicate canonical key
            // used by the scanner is rejected.
            let mut seen = std::collections::HashSet::new();
            let canonical = std::fs::canonicalize(&target).unwrap();
            assert!(seen.insert(canonical.clone()));
            assert!(!seen.insert(canonical));
        }
    }

    #[test]
    fn partition_node_inherits_parent_disk_rotational_flag() {
        let sysfs = fake_sysfs();
        let root = sysfs.path();
        assert_eq!(
            resolve_node(&fake_node(root, 8, 17)),
            StorageKind::Rotational
        );
        // Node 8-17 has no queue of its own: only the parent fallback.
        assert!(!root.join("dev/block/8-17/queue/rotational").exists());
        assert_eq!(
            resolve_node(&fake_node(root, 8, 32)),
            StorageKind::NonRotational
        );
        assert_eq!(resolve_node(&fake_node(root, 1, 1)), StorageKind::Unknown);
        // A node without a queue and without a partition marker stays unknown
        // even if a parent queue exists.
        std::fs::create_dir_all(root.join("dev/block/8-18")).unwrap();
        assert_eq!(resolve_node(&fake_node(root, 8, 18)), StorageKind::Unknown);
    }

    #[test]
    fn labels_are_stable_and_redacted() {
        assert_eq!(StorageKind::Unknown.label(), "unknown");
        assert_eq!(StorageKind::Rotational.label(), "rotational");
        assert_eq!(StorageKind::NonRotational.label(), "ssd");
    }
}
