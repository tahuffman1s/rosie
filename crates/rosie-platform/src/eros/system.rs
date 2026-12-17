//! Clock and System on eros.
//!
//! Environment: `EROS_DATA_ROOT` (SD card, default `/mnt/ext1`), `EROS_SYS_ROOT` (prefix
//! for `/proc`, `/sys`, `/etc`, `/var` and `/run`, default empty), `EROS_RTC_DEV`
//! (default `/dev/rtc0`).
//!
//! SD card and status light: `EROS_SD_STATE` (default `<sys root>/run/eros/sd`),
//! `EROS_SD_MOUNT` (`/mnt/sd`), `EROS_SDMOUNT_CMD` (`eros-sdmount`; called with `eject` or
//! `mount`), `EROS_LED_CMD` (`eros-led`; called with `apply`). The status light choice is
//! the word in `<books>/eros/status-light`.
//!
//! Quick start: `EROS_QUICKSTART_CMD` (`eros-quickstart`; called with `arm`).
//!
//! Persisted next to Rosie's data (`<data>/`): `utc_offset` (seconds, text),
//! `time_format` (`12` or `24`, for apps).

use crate::storage::{self, SdState, StatusLight};
use crate::{Clock, DeviceInfo, Paths, System};
use std::io;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::Command;

fn data_dir_of(root: &Path) -> PathBuf {
    root.join("eros/rosie")
}

fn data_root() -> PathBuf {
    super::env_path("EROS_DATA_ROOT", "/mnt/ext1")
}

pub struct ErosClock {
    offset: i32,
    h12: bool,
    fmt_file: PathBuf,
    file: PathBuf,
    rtc: PathBuf,
}

impl ErosClock {
    pub fn from_env() -> Self {
        Self::new(
            &data_dir_of(&data_root()),
            super::env_path("EROS_RTC_DEV", "/dev/rtc0"),
        )
    }

    /// `data`: Rosie's data directory (holds `utc_offset`); `rtc`: the RTC device.
    pub fn new(data: &Path, rtc: PathBuf) -> Self {
        let file = data.join("utc_offset");
        let offset = std::fs::read_to_string(&file)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        let fmt_file = data.join("time_format");
        let h12 = std::fs::read_to_string(&fmt_file).is_ok_and(|s| s.trim() == "12");
        ErosClock { offset, h12, fmt_file, file, rtc }
    }
}

/// `struct rtc_time` of `linux/rtc.h`.
#[repr(C)]
#[derive(Default, Debug, PartialEq, Eq)]
struct RtcTime {
    tm_sec: i32,
    tm_min: i32,
    tm_hour: i32,
    tm_mday: i32,
    tm_mon: i32,
    tm_year: i32,
    tm_wday: i32,
    tm_yday: i32,
    tm_isdst: i32,
}

/// `_IOW('p', 0x0a, struct rtc_time)`
const RTC_SET_TIME: libc::c_ulong = 0x4024_700a;

fn rtc_time(unix: i64) -> RtcTime {
    let t = crate::LocalTime::from_unix(unix, 0);
    let leap = t.year % 4 == 0 && (t.year % 100 != 0 || t.year % 400 == 0);
    const CUM: [i32; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let yday = CUM[t.month as usize - 1] + t.day as i32 - 1 + (leap && t.month > 2) as i32;
    RtcTime {
        tm_sec: t.second as i32,
        tm_min: t.minute as i32,
        tm_hour: t.hour as i32,
        tm_mday: t.day as i32,
        tm_mon: t.month as i32 - 1,
        tm_year: t.year - 1900,
        tm_wday: (t.weekday as i32 + 1) % 7, // Sunday = 0
        tm_yday: yday,
        tm_isdst: 0,
    }
}

fn write_rtc(path: &Path, unix: i64) -> io::Result<()> {
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)?;
    let tm = rtc_time(unix);
    // SAFETY: RTC_SET_TIME reads one rtc_time from the pointer.
    if unsafe { libc::ioctl(f.as_raw_fd(), RTC_SET_TIME as _, &tm as *const RtcTime) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

impl Clock for ErosClock {
    fn unix(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }
    fn utc_offset(&self) -> i32 {
        self.offset
    }
    fn set_unix(&mut self, secs: i64) -> io::Result<()> {
        let ts = libc::timespec {
            tv_sec: secs as _,
            tv_nsec: 0,
        };
        // SAFETY: plain system call with a valid timespec.
        if unsafe { libc::clock_settime(libc::CLOCK_REALTIME, &ts) } != 0 {
            return Err(io::Error::last_os_error());
        }
        match write_rtc(&self.rtc, secs) {
            // No RTC device: the system clock is set, which is what can be done.
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            r => r,
        }
    }
    fn set_utc_offset(&mut self, offset_s: i32) -> io::Result<()> {
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&self.file, format!("{offset_s}\n"))?;
        self.offset = offset_s;
        Ok(())
    }
    fn hour24(&self) -> bool {
        !self.h12
    }
    fn set_hour24(&mut self, on: bool) -> io::Result<()> {
        if let Some(dir) = self.fmt_file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&self.fmt_file, if on { "24\n" } else { "12\n" })?;
        self.h12 = !on;
        Ok(())
    }
}

pub struct ErosSystem {
    root: PathBuf,
    sys: PathBuf,
    sd_state: PathBuf,
    sd_mount: PathBuf,
    sdmount_cmd: String,
    led_cmd: String,
    ssh_cmd: String,
    usb_state: PathBuf,
    usbdrive_cmd: String,
    quickstart_cmd: String,
}

/// Runs `cmd arg`; the trimmed stderr (or the exit status) as the error.
fn run_tool(cmd: &str, arg: &str) -> io::Result<()> {
    let out = Command::new(cmd).arg(arg).output().map_err(|e| io::Error::new(e.kind(), format!("{cmd}: {e}")))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if err.to_lowercase().contains("busy") {
        return Err(io::Error::other(storage::SD_BUSY));
    }
    Err(io::Error::other(if err.is_empty() { format!("{cmd} {arg} failed: {}", out.status) } else { err }))
}

/// Runs `cmd arg` (`eros-usbdrive connect`): the trimmed stderr, else stdout, else the exit
/// status is the error.
fn run_usbdrive(cmd: &str, arg: &str) -> io::Result<()> {
    let out = Command::new(cmd).arg(arg).output().map_err(|e| io::Error::new(e.kind(), format!("{cmd}: {e}")))?;
    if out.status.success() {
        return Ok(());
    }
    let text = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
    let (err, o) = (text(&out.stderr), text(&out.stdout));
    Err(io::Error::other(if !err.is_empty() { err } else if !o.is_empty() { o } else { format!("{cmd} {arg} failed: {}", out.status) }))
}

impl ErosSystem {
    pub fn from_env() -> Self {
        let sys = PathBuf::from(super::env_or("EROS_SYS_ROOT", ""));
        Self::new(data_root(), sys)
    }

    pub fn new(root: PathBuf, sys: PathBuf) -> Self {
        let sd_state = super::env_path("EROS_SD_STATE", &format!("{}{}", sys.display(), storage::SD_STATE));
        let usb_state = super::env_path("EROS_USB_STATE", &format!("{}{}", sys.display(), storage::USB_STATE));
        ErosSystem {
            root,
            sys,
            sd_state,
            sd_mount: super::env_path("EROS_SD_MOUNT", storage::SD_MOUNT),
            sdmount_cmd: super::env_or("EROS_SDMOUNT_CMD", "eros-sdmount"),
            led_cmd: super::env_or("EROS_LED_CMD", "eros-led"),
            ssh_cmd: super::env_or("EROS_SSH_CMD", "eros-ssh"),
            usb_state,
            usbdrive_cmd: super::env_or("EROS_USBDRIVE_CMD", "eros-usbdrive"),
            quickstart_cmd: super::env_or("EROS_QUICKSTART_CMD", "eros-quickstart"),
        }
    }

    fn status_light_file(&self) -> PathBuf {
        self.root.join("eros/status-light")
    }

    fn sys_path(&self, p: &str) -> PathBuf {
        PathBuf::from(format!("{}{}", self.sys.display(), p))
    }

    fn read(&self, p: &str) -> Option<String> {
        std::fs::read_to_string(self.sys_path(p)).ok()
    }

    fn data(&self) -> PathBuf {
        data_dir_of(&self.root)
    }

}

use storage::space as statvfs;

fn field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|l| {
        let (k, v) = l.split_once(':').or_else(|| l.split_once('='))?;
        (k.trim() == key).then(|| v.trim())
    })
}

fn kb(meminfo: &str, key: &str) -> Option<u64> {
    field(meminfo, key)?.split_whitespace().next()?.parse().ok()
}

impl System for ErosSystem {
    fn paths(&self) -> Paths {
        Paths {
            books: self.root.clone(),
            data: self.data(),
            logos: self.root.join("eros/logos"),
            boot_assets: self.root.join("boot-assets"),
        }
    }

    fn info(&self) -> DeviceInfo {
        let cpuinfo = self.read("/proc/cpuinfo").unwrap_or_default();
        let cores = cpuinfo
            .lines()
            .filter(|l| l.starts_with("processor"))
            .count();
        let name = field(&cpuinfo, "model name").unwrap_or("ARM").to_string();
        let mhz = self
            .read("/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq")
            .and_then(|s| s.trim().parse::<u64>().ok())
            .map(|khz| format!(", {:.1} GHz", khz as f64 / 1e6));
        let cpu = format!("{} x {}{}", cores.max(1), name, mhz.unwrap_or_default());
        let mem = self.read("/proc/meminfo").unwrap_or_default();
        let mut storage = Vec::new();
        if let Some((t, f)) = statvfs(&self.root) {
            storage.push(("Internal storage".to_string(), t, f));
        }
        // The SD card is not listed: its first statvfs after a mount reads the whole FAT
        // (12-21 s on a 1 TB card). The app asks for it on a worker thread (`space_fn`).
        if let Some((t, f)) = statvfs(&self.sys_path("/")) {
            storage.push(("System".to_string(), t, f));
        }
        let osr = self.read("/etc/os-release").unwrap_or_default();
        let os = field(&osr, "PRETTY_NAME")
            .or_else(|| field(&osr, "NAME"))
            .unwrap_or("eros")
            .trim_matches('"')
            .to_string();
        let ver = self.read("/proc/version").unwrap_or_default();
        let release = ver.split_whitespace().nth(2).unwrap_or("").to_string();
        let build = ver.rsplit_once(") ").map(|(_, b)| b.trim()).unwrap_or("");
        let kernel = format!("{release} {build}").trim().to_string();
        let uptime_s = self
            .read("/proc/uptime")
            .and_then(|s| {
                s.split_whitespace()
                    .next()
                    .and_then(|v| v.parse::<f64>().ok())
            })
            .map(|v| v as u64);
        let model = self
            .read("/proc/device-tree/model")
            .map(|s| {
                s.trim_matches(|c: char| c == '\0' || c.is_whitespace())
                    .to_string()
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "PocketBook InkPad Lite (PB970)".into());
        DeviceInfo {
            model,
            soc: "Allwinner B288".into(),
            cpu,
            ram_total_kb: kb(&mem, "MemTotal"),
            ram_free_kb: kb(&mem, "MemAvailable").or_else(|| kb(&mem, "MemFree")),
            storage,
            screen: "825 x 1200, 150 dpi, 16 greys".into(),
            wifi_mac: self
                .read("/sys/class/net/wlan0/address")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            os,
            kernel,
            uptime_s,
            serial: field(&cpuinfo, "Serial")
                .map(str::to_string)
                .filter(|s| !s.is_empty() && s.chars().any(|c| c != '0')),
        }
    }

    fn sd_mount_point(&self) -> Option<PathBuf> {
        Some(self.sd_mount.clone())
    }

    fn sd_state(&self) -> Option<SdState> {
        let file = std::fs::read_to_string(&self.sd_state).ok();
        let mounts = self.read("/proc/mounts").unwrap_or_default();
        Some(storage::sd_state_from(file.as_deref(), &mounts, &self.sd_mount))
    }

    fn sd_eject(&mut self) -> io::Result<()> {
        run_tool(&self.sdmount_cmd, "eject")
    }

    fn sd_mount(&mut self) -> io::Result<()> {
        run_tool(&self.sdmount_cmd, "mount")
    }

    fn usb_state(&self) -> Option<storage::UsbState> {
        let t = std::fs::read_to_string(&self.usb_state).unwrap_or_default();
        Some(storage::UsbState::parse(&t))
    }

    fn usb_connect(&mut self) -> io::Result<()> {
        run_usbdrive(&self.usbdrive_cmd, "connect")
    }

    fn usb_disconnect(&mut self) -> io::Result<()> {
        run_usbdrive(&self.usbdrive_cmd, "disconnect")
    }

    fn ssh_wifi(&self) -> crate::SshWifi {
        let on = std::fs::read_to_string(self.root.join("eros/ssh-wifi")).map(|t| t.trim() == "on").unwrap_or(false);
        crate::SshWifi { on, keys: storage::has_ssh_keys(&self.root.join("eros/ssh/authorized_keys")) }
    }

    fn set_ssh_wifi(&mut self, on: bool) -> io::Result<()> {
        if on && !self.ssh_wifi().keys {
            return Err(io::Error::other(crate::SSH_NO_KEYS));
        }
        let f = self.root.join("eros/ssh-wifi");
        if let Some(dir) = f.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&f, if on { "on\n" } else { "off\n" })?;
        run_tool(&self.ssh_cmd, "apply")
    }

    fn status_light(&self) -> StatusLight {
        std::fs::read_to_string(self.status_light_file()).map(|t| StatusLight::parse(&t)).unwrap_or_default()
    }

    fn set_status_light(&mut self, l: StatusLight) -> io::Result<()> {
        let f = self.status_light_file();
        if let Some(dir) = f.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&f, format!("{}\n", l.word()))?;
        run_tool(&self.led_cmd, "apply")
    }

    fn quickstart_arm(&mut self) -> io::Result<()> {
        run_tool(&self.quickstart_cmd, "arm")
    }

    fn logs(&self, max: usize) -> Vec<String> {
        let text = match self.read("/var/log/messages") {
            Some(t) => t,
            None => klog(),
        };
        let lines: Vec<&str> = text.lines().collect();
        lines[lines.len().saturating_sub(max)..]
            .iter()
            .map(|s| s.to_string())
            .collect()
    }
}

/// The kernel ring buffer (`klogctl` READ_ALL).
fn klog() -> String {
    // SAFETY: SYSLOG_ACTION_SIZE_BUFFER (10) and READ_ALL (3) with a buffer of that size.
    unsafe {
        let n = libc::klogctl(10, std::ptr::null_mut(), 0);
        if n <= 0 {
            return String::new();
        }
        let mut buf = vec![0u8; n as usize];
        let got = libc::klogctl(3, buf.as_mut_ptr() as *mut libc::c_char, n);
        if got <= 0 {
            return String::new();
        }
        buf.truncate(got as usize);
        String::from_utf8_lossy(&buf).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rosie-sys-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn put(root: &Path, p: &str, text: &str) {
        let f = root.join(p.trim_start_matches('/'));
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text).unwrap();
    }

    #[test]
    fn utc_offset_persists() {
        let d = tmp("clock");
        let mut c = ErosClock::new(&d.join("data"), d.join("rtc"));
        assert_eq!(c.utc_offset(), 0);
        c.set_utc_offset(-18000).unwrap();
        assert_eq!(
            std::fs::read_to_string(d.join("data/utc_offset"))
                .unwrap()
                .trim(),
            "-18000"
        );
        let c2 = ErosClock::new(&d.join("data"), d.join("rtc"));
        assert_eq!(c2.utc_offset(), -18000);
        assert_eq!(
            c2.local().hour,
            ((c2.unix() - 18000).rem_euclid(86400) / 3600) as u8
        );
    }

    #[test]
    fn rtc_time_fields() {
        // 2026-12-08 09:41:05 UTC, a Tuesday, day 342 of the year (0-based 341).
        let t = rtc_time(1_796_722_865);
        assert_eq!(
            (t.tm_year, t.tm_mon, t.tm_mday, t.tm_hour, t.tm_min, t.tm_sec),
            (126, 11, 8, 9, 41, 5)
        );
        assert_eq!((t.tm_wday, t.tm_yday), (2, 341));
        // Leap day 2024-02-29 is yday 59, a Thursday.
        let t = rtc_time(1_709_164_800);
        assert_eq!((t.tm_mon, t.tm_mday, t.tm_yday, t.tm_wday), (1, 29, 59, 4));
        assert_eq!(std::mem::size_of::<RtcTime>(), 36);
    }

    #[test]
    fn missing_rtc_is_not_an_error_for_write() {
        let d = tmp("rtcmissing");
        assert_eq!(
            write_rtc(&d.join("none"), 0).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    fn fake_sys(name: &str) -> (PathBuf, ErosSystem) {
        let d = tmp(name);
        let sys = d.join("sys");
        put(&sys, "/proc/cpuinfo", "processor\t: 0\nmodel name\t: ARMv7 Processor rev 5 (v7l)\nprocessor\t: 1\nmodel name\t: ARMv7 Processor rev 5 (v7l)\nSerial\t\t: 0000000000000000\n");
        put(&sys, "/proc/meminfo", "MemTotal:         504000 kB\nMemFree:          100000 kB\nMemAvailable:     231412 kB\n");
        put(
            &sys,
            "/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq",
            "1008000\n",
        );
        put(&sys, "/sys/class/net/wlan0/address", "02:0a:3b:4c:5d:6e\n");
        put(
            &sys,
            "/etc/os-release",
            "NAME=eros\nPRETTY_NAME=\"eros 0.1\"\n",
        );
        put(&sys, "/proc/version", "Linux version 7.4.0-eros (eros@build) (arm-gcc 13) #12 SMP PREEMPT Mon Dec 7 21:08:44 UTC 2026\n");
        put(&sys, "/proc/uptime", "12312.55 20000.00\n");
        put(&sys, "/proc/device-tree/model", "PocketBook PB970\0");
        let s = ErosSystem::new(
            d.join("ext1"),
            sys.clone(),
        );
        std::fs::create_dir_all(d.join("ext1")).unwrap();
        (d, s)
    }

    #[test]
    fn info_from_fake_proc() {
        let (d, s) = fake_sys("info");
        let i = s.info();
        assert_eq!(i.model, "PocketBook PB970");
        assert_eq!(i.cpu, "2 x ARMv7 Processor rev 5 (v7l), 1.0 GHz");
        assert_eq!(
            (i.ram_total_kb, i.ram_free_kb),
            (Some(504000), Some(231412))
        );
        assert_eq!(i.wifi_mac.as_deref(), Some("02:0a:3b:4c:5d:6e"));
        assert_eq!(i.os, "eros 0.1");
        assert_eq!(
            i.kernel,
            "7.4.0-eros #12 SMP PREEMPT Mon Dec 7 21:08:44 UTC 2026"
        );
        assert_eq!(i.uptime_s, Some(12312));
        assert_eq!(i.serial, None);
        assert_eq!(i.storage.len(), 2);
        assert!(i.storage[0].1 > 0);
        assert_eq!(s.paths().data, d.join("ext1/eros/rosie"));
    }

    fn script(d: &Path, name: &str, body: &str) -> String {
        use std::os::unix::fs::PermissionsExt;
        let f = d.join(name);
        std::fs::write(&f, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        f.to_string_lossy().into_owned()
    }

    #[test]
    fn sd_state_file_proc_mounts_and_commands() {
        let (d, mut s) = fake_sys("sd");
        s.sd_mount = d.join("sd");
        assert_eq!(s.sd_mount_point(), Some(d.join("sd")));
        // Neither the state file nor a mount: absent.
        assert_eq!(s.sd_state(), Some(SdState::Absent));
        // /proc/mounts alone.
        put(&d.join("sys"), "/proc/mounts", &format!("/dev/mmcblk0p1 {} vfat rw 0 0\n", d.join("sd").display()));
        assert!(s.sd_state().unwrap().is_mounted());
        // The state file wins.
        put(&d.join("sys"), "/run/eros/sd", "ejected\n");
        assert_eq!(s.sd_state(), Some(SdState::Ejected));
        // Eject: success, busy, other failure, missing tool.
        s.sdmount_cmd = script(&d, "ok", "echo \"$1\" > \"$0.arg\"");
        s.sd_eject().unwrap();
        assert_eq!(std::fs::read_to_string(d.join("ok.arg")).unwrap().trim(), "eject");
        s.sd_mount().unwrap();
        assert_eq!(std::fs::read_to_string(d.join("ok.arg")).unwrap().trim(), "mount");
        s.sdmount_cmd = script(&d, "busy", "echo 'umount: Device or resource busy' >&2; exit 1");
        assert_eq!(s.sd_eject().unwrap_err().to_string(), storage::SD_BUSY);
        s.sdmount_cmd = script(&d, "bad", "echo 'no card' >&2; exit 2");
        assert_eq!(s.sd_eject().unwrap_err().to_string(), "no card");
        s.sdmount_cmd = d.join("missing").to_string_lossy().into_owned();
        assert!(s.sd_eject().is_err());
        // The device info never lists the SD card (its statvfs is slow; the app asks on a thread).
        assert!(!s.info().storage.iter().any(|x| x.0 == "SD card"));
    }

    #[test]
    fn usb_state_file_and_commands() {
        let (d, mut s) = fake_sys("usb");
        // No file: idle.
        assert_eq!(s.usb_state(), Some(storage::UsbState::Idle));
        put(&d.join("sys"), "/run/eros/usb", "host\n");
        assert_eq!(s.usb_state(), Some(storage::UsbState::Host));
        put(&d.join("sys"), "/run/eros/usb", "exported internal sd\n");
        assert_eq!(s.usb_state(), Some(storage::UsbState::Exported { internal: true, sd: true }));
        s.usbdrive_cmd = script(&d, "usb", "echo \"$1\" > \"$0.arg\"");
        s.usb_connect().unwrap();
        assert_eq!(std::fs::read_to_string(d.join("usb.arg")).unwrap().trim(), "connect");
        s.usb_disconnect().unwrap();
        assert_eq!(std::fs::read_to_string(d.join("usb.arg")).unwrap().trim(), "disconnect");
        s.usbdrive_cmd = script(&d, "usbbad", "echo '/mnt/ext1: busy' >&2; exit 1");
        assert_eq!(s.usb_connect().unwrap_err().to_string(), "/mnt/ext1: busy");
        s.usbdrive_cmd = d.join("missing").to_string_lossy().into_owned();
        assert!(s.usb_connect().is_err());
    }

    #[test]
    fn ssh_wifi_file_keys_and_command() {
        let (d, mut s) = fake_sys("sshwifi");
        assert_eq!(s.ssh_wifi(), crate::SshWifi { on: false, keys: false });
        s.ssh_cmd = script(&d, "sshc", "echo \"$1\" > \"$0.arg\"");
        assert!(s.set_ssh_wifi(true).unwrap_err().to_string().contains("authorized_keys"));
        assert!(!s.ssh_wifi().on);
        std::fs::create_dir_all(d.join("ext1/eros/ssh")).unwrap();
        std::fs::write(d.join("ext1/eros/ssh/authorized_keys"), "# c\n").unwrap();
        assert!(!s.ssh_wifi().keys);
        std::fs::write(d.join("ext1/eros/ssh/authorized_keys"), "ssh-ed25519 AAAA x\n").unwrap();
        s.set_ssh_wifi(true).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("ext1/eros/ssh-wifi")).unwrap(), "on\n");
        assert_eq!(std::fs::read_to_string(d.join("sshc.arg")).unwrap().trim(), "apply");
        assert_eq!(s.ssh_wifi(), crate::SshWifi { on: true, keys: true });
        s.set_ssh_wifi(false).unwrap();
        assert!(!s.ssh_wifi().on);
    }

    #[test]
    fn status_light_file_and_led_command() {
        let (d, mut s) = fake_sys("led");
        assert_eq!(s.status_light(), StatusLight::Charging);
        s.led_cmd = script(&d, "led", "echo \"$1\" > \"$0.arg\"");
        s.set_status_light(StatusLight::ChargingStorage).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("ext1/eros/status-light")).unwrap(), "charging+storage\n");
        assert_eq!(std::fs::read_to_string(d.join("led.arg")).unwrap().trim(), "apply");
        assert_eq!(s.status_light(), StatusLight::ChargingStorage);
        std::fs::write(d.join("ext1/eros/status-light"), "garbage").unwrap();
        assert_eq!(s.status_light(), StatusLight::Charging);
        // The choice is saved even when the LED tool is missing; the error is reported.
        s.led_cmd = d.join("none").to_string_lossy().into_owned();
        assert!(s.set_status_light(StatusLight::Off).is_err());
        assert_eq!(s.status_light(), StatusLight::Off);
    }

    #[test]
    fn quickstart_command() {
        let (d, mut s) = fake_sys("quick");
        s.quickstart_cmd = script(&d, "qs", "echo \"$1\" > \"$0.arg\"");
        s.quickstart_arm().unwrap();
        assert_eq!(std::fs::read_to_string(d.join("qs.arg")).unwrap().trim(), "arm");
        // A failing or missing command is an error for the caller to ignore.
        s.quickstart_cmd = script(&d, "qsbad", "exit 3");
        assert!(s.quickstart_arm().is_err());
        s.quickstart_cmd = d.join("missing").to_string_lossy().into_owned();
        assert!(s.quickstart_arm().is_err());
    }

    #[test]
    fn logs_tail_of_messages() {
        let (d, s) = fake_sys("logs");
        put(&d.join("sys"), "/var/log/messages", "a\nb\nc\nd\n");
        assert_eq!(s.logs(2), ["c", "d"]);
        assert_eq!(s.logs(10).len(), 4);
    }
}
