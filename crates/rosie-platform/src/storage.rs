//! Where the storage is mounted, and the SD card.
//!
//! On eros (init/init.c in the eros repository) the **eMMC** is `/dev/mmcblk2`; its data
//! partition 1 (FAT32, about 6.7 GB) is mounted at `/mnt/ext1`: the user's books and
//! Rosie's data. It is the books root (`ROSIE_BOOKS`, `Paths::books`).
//!
//! The SD slot is `/dev/mmcblk0`. The daemon `eros-sdmount` mounts its FAT/exFAT
//! partition at [`SD_MOUNT`] (`/mnt/sd`) at boot and on insert, unmounts it (lazily) on
//! removal, and writes one line to [`SD_STATE`] (see [`SdState`]). `eros-sdmount eject`
//! syncs and unmounts, `eros-sdmount mount` mounts again without reinserting. Nothing
//! mounts anything at `/mnt/sd` (the stock PocketBook firmware's name for the SD card).
//! `/mnt/secure` is the stock firmware's private ext2 partition and is not mounted either.
//!
//! Rosie never keeps its own data on the SD card: only books are read from it.
//!
//! An app that wants to offer "other storage" (a USB stick someone mounted under `/mnt`)
//! asks [`mounts`] and treats the list as possibly empty.

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// The internal user partition and the books root on eros.
pub const INTERNAL: &str = "/mnt/ext1";
/// Where `eros-sdmount` mounts the SD card's FAT/exFAT partition.
pub const SD_MOUNT: &str = "/mnt/sd";
/// The SD card's state file, one line (see [`SdState::parse`]).
pub const SD_STATE: &str = "/run/eros/sd";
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
    /// The device node, e.g. `/dev/mmcblk0p1` (the SD card).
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

/// The disk a partition node belongs to: `mmcblk0p2` -> `mmcblk0`, `sda1` -> `sda`.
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

/// What `eros-sdmount` last wrote to [`SD_STATE`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SdState {
    /// No card in the slot.
    #[default]
    Absent,
    /// The partition is mounted at [`SD_MOUNT`].
    Mounted { dev: String, fstype: String },
    /// The user ejected it in software; the card is still in the slot.
    Ejected,
    /// A card is there but cannot be mounted (no known file system, damaged); the reason.
    Unmountable(String),
}

impl SdState {
    /// `absent` | `mounted <dev> <fstype>` | `ejected` | `unmountable <reason>`; the first
    /// line only. `None` for anything else (empty, garbage): the caller falls back to
    /// `/proc/mounts`.
    pub fn parse(text: &str) -> Option<SdState> {
        let line = text.lines().next()?.trim();
        let (word, rest) = line.split_once(char::is_whitespace).map_or((line, ""), |(w, r)| (w, r.trim()));
        match word {
            "absent" => Some(SdState::Absent),
            "ejected" => Some(SdState::Ejected),
            "mounted" => {
                let mut it = rest.split_whitespace();
                let dev = it.next().unwrap_or("").to_string();
                let fstype = it.next().unwrap_or("").to_string();
                Some(SdState::Mounted { dev, fstype })
            }
            "unmountable" => Some(SdState::Unmountable(rest.to_string())),
            _ => None,
        }
    }

    pub fn is_mounted(&self) -> bool {
        matches!(self, SdState::Mounted { .. })
    }

    /// A short phrase for the Storage screen.
    pub fn label(&self) -> String {
        match self {
            SdState::Absent => "No card".into(),
            SdState::Mounted { .. } => "Ready".into(),
            SdState::Ejected => "Ejected".into(),
            SdState::Unmountable(r) if r.is_empty() => "Cannot be read".into(),
            SdState::Unmountable(r) => format!("Cannot be read ({r})"),
        }
    }
}

/// The state from the state file's text, else from `/proc/mounts` text: mounted when
/// `sd_mount` is a mount point, absent otherwise.
pub fn sd_state_from(state_file: Option<&str>, proc_mounts: &str, sd_mount: &Path) -> SdState {
    if let Some(s) = state_file.and_then(SdState::parse) {
        return s;
    }
    proc_mounts
        .lines()
        .find_map(|l| {
            let mut w = l.split_whitespace();
            let (dev, path, fs) = (w.next()?, w.next()?, w.next()?);
            (Path::new(&unescape(path)) == sd_mount).then(|| SdState::Mounted { dev: dev.into(), fstype: fs.into() })
        })
        .unwrap_or(SdState::Absent)
}

/// What the status light (LED) shows. Stored as one word in `<books>/eros/status-light`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatusLight {
    /// The charging indicator only.
    #[default]
    Charging,
    /// Charging, and blinking on storage (eMMC / SD) activity.
    ChargingStorage,
    Off,
}

impl StatusLight {
    pub const ALL: [StatusLight; 3] = [StatusLight::Charging, StatusLight::ChargingStorage, StatusLight::Off];

    /// The word in the file.
    pub fn word(self) -> &'static str {
        match self {
            StatusLight::Charging => "charging",
            StatusLight::ChargingStorage => "charging+storage",
            StatusLight::Off => "off",
        }
    }

    /// The file's text; a missing or unknown word reads as `Charging`.
    pub fn parse(text: &str) -> StatusLight {
        match text.trim() {
            "charging+storage" => StatusLight::ChargingStorage,
            "off" => StatusLight::Off,
            _ => StatusLight::Charging,
        }
    }

    /// The label on the Status light page.
    pub fn label(self) -> &'static str {
        match self {
            StatusLight::Charging => "Charging",
            StatusLight::ChargingStorage => "Charging + storage activity",
            StatusLight::Off => "Off",
        }
    }
}

/// (total, free) bytes of the file system holding `path` (`statvfs`).
/// True when the key file has at least one line that is not blank or a comment.
pub fn has_ssh_keys(p: &Path) -> bool {
    std::fs::read_to_string(p)
        .map(|t| t.lines().any(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#')))
        .unwrap_or(false)
}

pub fn space(path: &Path) -> Option<(u64, u64)> {
    let c = CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: a zeroed statvfs is a valid out-parameter.
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    let bs = s.f_frsize as u64;
    Some((s.f_blocks as u64 * bs, s.f_bavail as u64 * bs))
}

/// The message of a refused eject (the card is in use).
pub const SD_BUSY: &str = "SD card is busy";

/// The USB drive state file, one line (see [`UsbState::parse`]).
pub const USB_STATE: &str = "/run/eros/usb";

/// What `/run/eros/usb` says (written by the eros watch daemon and `eros-usbdrive`).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum UsbState {
    /// Unplugged, or on a charger: no computer.
    #[default]
    Idle,
    /// A computer enumerated the device; nothing is exported.
    Host,
    /// The storage is exported as USB drives: the internal one, and the SD card if `sd`.
    Exported { internal: bool, sd: bool },
    /// Connecting was refused: a file system is busy (the reason follows).
    Busy(String),
    Error(String),
}

impl UsbState {
    /// `idle`, `host`, `exported internal[ sd]`, `busy REASON`, `error REASON`. A missing,
    /// empty or unknown line is `Idle`.
    pub fn parse(text: &str) -> UsbState {
        let line = text.lines().next().unwrap_or("").trim();
        let (word, rest) = line.split_once(char::is_whitespace).map_or((line, ""), |(w, r)| (w, r.trim()));
        match word {
            "host" => UsbState::Host,
            "exported" => {
                let has = |n: &str| rest.split_whitespace().any(|w| w == n);
                UsbState::Exported { internal: has("internal"), sd: has("sd") }
            }
            "busy" => UsbState::Busy(rest.to_string()),
            "error" => UsbState::Error(rest.to_string()),
            _ => UsbState::Idle,
        }
    }

    pub fn is_exported(&self) -> bool {
        matches!(self, UsbState::Exported { .. })
    }

    /// Something is on the other end (anything but `Idle`).
    pub fn plugged(&self) -> bool {
        *self != UsbState::Idle
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROC: &str = "\
rootfs / rootfs rw 0 0
proc /proc proc rw,nosuid 0 0
/dev/mmcblk2p1 /mnt/ext1 vfat rw,noatime,nodev,nosuid,fmask=0022 0 0
/dev/mmcblk0p1 /mnt/sd vfat rw,relatime 0 0
/dev/sda1 /mnt/usb\\040stick exfat rw 0 0
/dev/mmcblk2p2 /mnt/system ext4 ro 0 0
/dev/sdb1 /media/x vfat rw 0 0
tmpfs /mnt tmpfs rw 0 0
";

    #[test]
    fn picks_removable_fat_volumes_under_mnt() {
        let m = parse_mounts(PROC, |d| match d {
            "/dev/mmcblk2p1" => Medium::Internal,
            "/dev/mmcblk0p1" => Medium::Sd,
            "/dev/sda1" => Medium::Usb,
            _ => Medium::Other,
        });
        let paths: Vec<_> = m.iter().map(|m| m.path.to_str().unwrap()).collect();
        assert_eq!(paths, ["/mnt/ext1", "/mnt/sd", "/mnt/usb stick"]);
        assert_eq!(m[0].medium, Medium::Internal);
        assert!(!m[0].removable() && m[1].removable() && m[2].removable());
        assert!(m[0].is_books_root(Path::new(INTERNAL)));
        assert_eq!(m[2].fstype, "exfat");
    }

    #[test]
    fn disk_names() {
        assert_eq!(disk_of("mmcblk0p2"), "mmcblk0");
        assert_eq!(disk_of("mmcblk2"), "mmcblk2");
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
        w("mmcblk2/device/type", "MMC\n");
        w("mmcblk0/device/type", "SD\n");
        w("sda/removable", "1\n");
        w("sdb/removable", "0\n");
        let m = |d: &str| sysfs_medium(&dir, d);
        assert_eq!(m("/dev/mmcblk2p1"), Medium::Internal);
        assert_eq!(m("/dev/mmcblk0p1"), Medium::Sd);
        assert_eq!(m("/dev/sda1"), Medium::Usb);
        assert_eq!(m("/dev/sdb1"), Medium::Other);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sd_state_lines() {
        assert_eq!(SdState::parse("absent\n"), Some(SdState::Absent));
        assert_eq!(SdState::parse("ejected"), Some(SdState::Ejected));
        assert_eq!(
            SdState::parse("mounted /dev/mmcblk0p1 exfat\n"),
            Some(SdState::Mounted { dev: "/dev/mmcblk0p1".into(), fstype: "exfat".into() })
        );
        assert_eq!(SdState::parse("unmountable unknown file system\n"), Some(SdState::Unmountable("unknown file system".into())));
        assert_eq!(SdState::parse("unmountable"), Some(SdState::Unmountable(String::new())));
        assert_eq!(SdState::parse(""), None);
        assert_eq!(SdState::parse("garbage here"), None);
        // Only the first line counts.
        assert_eq!(SdState::parse("absent\nmounted a b"), Some(SdState::Absent));
        assert!(SdState::parse("mounted").unwrap().is_mounted());
    }

    #[test]
    fn sd_state_falls_back_to_proc_mounts() {
        let sd = Path::new("/mnt/sd");
        assert_eq!(sd_state_from(Some("ejected\n"), PROC, sd), SdState::Ejected);
        for f in [None, Some(""), Some("???")] {
            assert_eq!(sd_state_from(f, PROC, sd), SdState::Mounted { dev: "/dev/mmcblk0p1".into(), fstype: "vfat".into() });
            assert_eq!(sd_state_from(f, "proc /proc proc rw 0 0\n", sd), SdState::Absent);
        }
    }

    #[test]
    fn status_light_words() {
        assert_eq!(StatusLight::parse(""), StatusLight::Charging);
        assert_eq!(StatusLight::parse("blink\n"), StatusLight::Charging);
        for l in StatusLight::ALL {
            assert_eq!(StatusLight::parse(&format!("{}\n", l.word())), l);
        }
    }

    #[test]
    fn space_of_a_directory() {
        let (t, f) = space(&std::env::temp_dir()).unwrap();
        assert!(t > 0 && f <= t);
        assert!(space(Path::new("/nonexistent-rosie")).is_none());
    }

    #[test]
    fn mounts_never_panics() {
        let _ = mounts();
    }

    #[test]
    fn usb_state_lines() {
        use super::UsbState::*;
        assert_eq!(UsbState::parse("idle\n"), Idle);
        assert_eq!(UsbState::parse(""), Idle);
        assert_eq!(UsbState::parse("nonsense"), Idle);
        assert_eq!(UsbState::parse("host\n"), Host);
        assert_eq!(UsbState::parse("exported internal\n"), Exported { internal: true, sd: false });
        assert_eq!(UsbState::parse("exported internal sd"), Exported { internal: true, sd: true });
        assert_eq!(UsbState::parse("busy /mnt/ext1 is in use"), Busy("/mnt/ext1 is in use".into()));
        assert_eq!(UsbState::parse("error no gadget"), Error("no gadget".into()));
        assert!(UsbState::parse("exported internal").is_exported());
        assert!(!Idle.plugged() && Host.plugged());
    }
}
