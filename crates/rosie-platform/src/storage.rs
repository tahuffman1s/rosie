//! Where the storage is mounted.
//!
//! On eros (init/init.c in the eros repository) exactly one data volume is mounted for
//! Rosie: `/mnt/ext1`, partition 1 of the **eMMC** (FAT32, about 6.7 GB), the user's
//! books and Rosie's data. It is the books root (`ROSIE_BOOKS`, `Paths::books`). It is
//! not the SD card: the SD slot is not mounted automatically on eros, and nothing mounts
//! anything at `/mnt/ext2` (that is the stock PocketBook firmware's name for the SD card;
//! eros has no such mount unless the user or a script makes one). `/mnt/secure` is the
//! stock firmware's private ext2 partition and is not mounted either.
//!
//! An app that wants to offer "other storage" (an SD card or a USB stick someone mounted
//! under `/mnt`) asks [`mounts`] and treats the list as possibly empty.

use std::path::{Path, PathBuf};

/// The internal user partition and the books root on eros.
pub const INTERNAL: &str = "/mnt/ext1";
/// Where the stock firmware mounts the SD card. Not mounted by eros; only a convention.
pub const SD_STOCK: &str = "/mnt/ext2";
/// Mounts under this prefix are candidates for [`mounts`].
pub const ROOT: &str = "/mnt";

/// Where a mounted volume lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Medium {
    /// The device's eMMC.
    Internal,
    /// An SD or microSD card.
    Sd,
    /// A removable SCSI disk (USB stick or card reader).
    Usb,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount {
    /// The device node, e.g. `/dev/mmcblk1p1`.
    pub device: String,
    pub path: PathBuf,
    /// `vfat` or `exfat`.
    pub fstype: String,
    pub medium: Medium,
}

impl Mount {
    /// True for anything but the internal partition: the volume can go away.
    pub fn removable(&self) -> bool {
        matches!(self.medium, Medium::Sd | Medium::Usb)
    }
    /// True for the volume that holds the books root.
    pub fn is_books_root(&self, books: &Path) -> bool {
        self.path == books
    }
}

/// vfat/exfat mounts under `/mnt` from `/proc/mounts`, sorted by path. The kind of
/// medium comes from `/sys/block`. Empty when `/proc/mounts` is unreadable (the sim on a
/// system without it).
pub fn mounts() -> Vec<Mount> {
    let text = std::fs::read_to_string("/proc/mounts").unwrap_or_default();
    parse_mounts(&text, |dev| sysfs_medium(Path::new("/sys/block"), dev))
}

/// The testable core of [`mounts`]: `/proc/mounts` text and a function from device node
/// to medium. Octal escapes (`\040`) in paths are decoded.
pub fn parse_mounts(text: &str, medium: impl Fn(&str) -> Medium) -> Vec<Mount> {
    let mut out: Vec<Mount> = text
        .lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            let (device, path, fstype) = (w.next()?, w.next()?, w.next()?);
            let path = PathBuf::from(unescape(path));
            if !matches!(fstype, "vfat" | "exfat") || !path.starts_with(ROOT) || path == Path::new(ROOT) {
                return None;
            }
            Some(Mount { device: device.into(), path, fstype: fstype.into(), medium: medium(device) })
        })
        .collect();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let b = s.as_bytes();
    let mut i = 0;
    let mut bytes = Vec::new();
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
            bytes.push(u8::from_str_radix(&s[i + 1..i + 4], 8).unwrap_or(b'?'));
            i += 4;
        } else {
            bytes.push(b[i]);
            i += 1;
        }
    }
    out.push_str(&String::from_utf8_lossy(&bytes));
    out
}

/// The disk a partition node belongs to: `mmcblk1p2` -> `mmcblk1`, `sda1` -> `sda`.
fn disk_of(node: &str) -> String {
    if node.starts_with("mmcblk") || node.starts_with("nvme") {
        node.rsplit_once('p').filter(|(_, n)| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit())).map_or(node, |(d, _)| d).to_string()
    } else {
        node.trim_end_matches(|c: char| c.is_ascii_digit()).to_string()
    }
}

fn sysfs_medium(sys_block: &Path, device: &str) -> Medium {
    let node = device.rsplit('/').next().unwrap_or(device);
    let disk = disk_of(node);
    let read = |rel: &str| std::fs::read_to_string(sys_block.join(&disk).join(rel)).ok().map(|s| s.trim().to_string());
    if disk.starts_with("mmcblk") {
        return match read("device/type").as_deref() {
            Some("MMC") => Medium::Internal,
            Some("SD") | Some("SDIO") => Medium::Sd,
            _ => Medium::Other,
        };
    }
    if disk.starts_with("sd") && read("removable").as_deref() == Some("1") {
        return Medium::Usb;
    }
    Medium::Other
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROC: &str = "\
rootfs / rootfs rw 0 0
proc /proc proc rw,nosuid 0 0
/dev/mmcblk0p1 /mnt/ext1 vfat rw,noatime,nodev,nosuid,fmask=0022 0 0
/dev/mmcblk1p1 /mnt/ext2 vfat rw,relatime 0 0
/dev/sda1 /mnt/usb\\040stick exfat rw 0 0
/dev/mmcblk0p2 /mnt/system ext4 ro 0 0
/dev/sdb1 /media/x vfat rw 0 0
tmpfs /mnt tmpfs rw 0 0
";

    #[test]
    fn picks_removable_fat_volumes_under_mnt() {
        let m = parse_mounts(PROC, |d| match d {
            "/dev/mmcblk0p1" => Medium::Internal,
            "/dev/mmcblk1p1" => Medium::Sd,
            "/dev/sda1" => Medium::Usb,
            _ => Medium::Other,
        });
        let paths: Vec<_> = m.iter().map(|m| m.path.to_str().unwrap()).collect();
        assert_eq!(paths, ["/mnt/ext1", "/mnt/ext2", "/mnt/usb stick"]);
        assert_eq!(m[0].medium, Medium::Internal);
        assert!(!m[0].removable() && m[1].removable() && m[2].removable());
        assert!(m[0].is_books_root(Path::new(INTERNAL)));
        assert_eq!(m[2].fstype, "exfat");
    }

    #[test]
    fn disk_names() {
        assert_eq!(disk_of("mmcblk1p2"), "mmcblk1");
        assert_eq!(disk_of("mmcblk0"), "mmcblk0");
        assert_eq!(disk_of("sda12"), "sda");
    }

    #[test]
    fn medium_from_sysfs() {
        let dir = std::env::temp_dir().join(format!("rosie-storage-test-{}", std::process::id()));
        let w = |p: &str, v: &str| {
            let f = dir.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, v).unwrap();
        };
        w("mmcblk0/device/type", "MMC\n");
        w("mmcblk1/device/type", "SD\n");
        w("sda/removable", "1\n");
        w("sdb/removable", "0\n");
        let m = |d: &str| sysfs_medium(&dir, d);
        assert_eq!(m("/dev/mmcblk0p1"), Medium::Internal);
        assert_eq!(m("/dev/mmcblk1p1"), Medium::Sd);
        assert_eq!(m("/dev/sda1"), Medium::Usb);
        assert_eq!(m("/dev/sdb1"), Medium::Other);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mounts_never_panics() {
        let _ = mounts();
    }
}
