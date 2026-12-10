//! Power off, restart, restart into FEL or recovery, and sleep.
//!
//! Power off and restart: a configured command, else the reboot syscall.
//!
//! `reboot_to` leaves a request in an RTC general-purpose register (they survive reset,
//! `docs/fel.md`) by writing physical memory through `/dev/mem` (`EROS_DEVMEM`), then
//! restarts:
//! - FEL: GP2 (`0x01c20508`) = `0x5aa5a55a`, which boot0 and our SPL check (`boot/spl/main.c`).
//! - Recovery: GP5 (`0x01c20514`) = `0x52435652` ("RCVR"), the request stage 2's menu
//!   makes for the kernel's early init (`boot/stage2/main.c`).
//!
//! `suspend` writes `freeze` to `/sys/power/state` (`EROS_POWER_STATE`; `mem` when only
//! that is offered and `/sys/power/mem_sleep` (`EROS_MEM_SLEEP`) selects `s2idle`).
use std::io::{self, Write};
use std::os::unix::io::AsRawFd;
use std::path::PathBuf;
use std::process::Command;

use crate::BootTarget;

pub const RTC_GP2: u64 = 0x01c2_0508;
pub const FEL_FLAG: u32 = 0x5aa5_a55a;
pub const RTC_GP5: u64 = 0x01c2_0514;
pub const RECOVERY_MAGIC: u32 = 0x5243_5652;

pub struct ErosPower {
    poweroff: Option<String>,
    reboot: Option<String>,
    devmem: PathBuf,
    state: PathBuf,
    mem_sleep: PathBuf,
    backlight: PathBuf,
    /// The RTC's `wakealarm` and `since_epoch` files (`EROS_RTC_DIR`, default `/sys/class/rtc/rtc0`).
    wakealarm: PathBuf,
    since_epoch: PathBuf,
    /// The alarm armed for the coming sleep (Unix time).
    armed: Option<i64>,
    woke: crate::WakeReason,
    /// Light values taken off for a sleep that an alarm ended: still off until `restore_lights`.
    saved_lights: Vec<(PathBuf, String)>,
}

/// The kernel's frontlight driver (lm3630a) has no suspend hook: its strings stay lit while
/// the system sleeps. Write 0 to every backlight and return the values to put back.
fn lights_off(dir: &std::path::Path) -> Vec<(PathBuf, String)> {
    let mut saved = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return saved };
    for e in rd.filter_map(|e| e.ok()) {
        let f = e.path().join("brightness");
        let Ok(v) = std::fs::read_to_string(&f) else { continue };
        if v.trim().parse::<u32>().map_or(true, |n| n == 0) {
            continue;
        }
        if std::fs::write(&f, "0\n").is_ok() {
            saved.push((f, v.trim().to_string()));
        }
    }
    saved
}

fn lights_restore(saved: Vec<(PathBuf, String)>) {
    for (f, v) in saved {
        let _ = std::fs::write(f, format!("{v}\n"));
    }
}

impl ErosPower {
    /// EROS_POWEROFF_CMD / EROS_REBOOT_CMD; empty means the syscall.
    pub fn from_env() -> Self {
        let get = |name: &str| Some(crate::eros::env_or(name, "")).filter(|s| !s.trim().is_empty());
        Self::with_commands(get("EROS_POWEROFF_CMD"), get("EROS_REBOOT_CMD"))
    }

    pub fn with_commands(poweroff: Option<String>, reboot: Option<String>) -> Self {
        ErosPower {
            poweroff,
            reboot,
            devmem: crate::eros::env_path("EROS_DEVMEM", "/dev/mem"),
            state: crate::eros::env_path("EROS_POWER_STATE", "/sys/power/state"),
            mem_sleep: crate::eros::env_path("EROS_MEM_SLEEP", "/sys/power/mem_sleep"),
            backlight: crate::eros::env_path("EROS_BACKLIGHT_DIR", "/sys/class/backlight"),
            wakealarm: crate::eros::env_path("EROS_RTC_WAKEALARM", "/sys/class/rtc/rtc0/wakealarm"),
            since_epoch: crate::eros::env_path("EROS_RTC_SINCE_EPOCH", "/sys/class/rtc/rtc0/since_epoch"),
            armed: None,
            woke: crate::WakeReason::Other,
            saved_lights: Vec::new(),
        }
    }

    /// Point the RTC's `wakealarm` and `since_epoch` files elsewhere.
    pub fn with_rtc(mut self, wakealarm: PathBuf, since_epoch: PathBuf) -> Self {
        self.wakealarm = wakealarm;
        self.since_epoch = since_epoch;
        self
    }

    /// The RTC's time, else the system clock.
    fn rtc_now(&self) -> i64 {
        std::fs::read_to_string(&self.since_epoch)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or_else(|| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs() as i64)
            })
    }

    /// Did the alarm armed for this sleep go off? It was armed, the file reads empty now (a
    /// fired alarm clears it) and the time has come (2 s of slack for the RTC's rounding).
    fn alarm_fired(&self) -> bool {
        let Some(at) = self.armed else { return false };
        let pending = std::fs::read_to_string(&self.wakealarm).map_or(false, |s| !s.trim().is_empty());
        !pending && self.rtc_now() >= at - 2
    }

    /// Where the frontlight's backlight devices are (switched off while asleep).
    pub fn with_backlight(mut self, dir: PathBuf) -> Self {
        self.backlight = dir;
        self
    }

    /// Point the physical-memory device, `state` and `mem_sleep` files elsewhere.
    pub fn with_files(mut self, devmem: PathBuf, state: PathBuf, mem_sleep: PathBuf) -> Self {
        self.devmem = devmem;
        self.state = state;
        self.mem_sleep = mem_sleep;
        self
    }
}

/// Write one 32-bit register at physical address `phys` through the mapping of `path`.
fn write_phys(path: &std::path::Path, phys: u64, value: u32) -> io::Result<()> {
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)?;
    let base = phys & !0xfff;
    let off = (phys & 0xfff) as usize;
    // SAFETY: maps one page of the device and writes one aligned word inside it.
    unsafe {
        let p = libc::mmap(
            std::ptr::null_mut(),
            0x1000,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            f.as_raw_fd(),
            base as libc::off_t,
        );
        if p == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        std::ptr::write_volatile((p as *mut u8).add(off) as *mut u32, value);
        libc::munmap(p, 0x1000);
    }
    Ok(())
}

fn run(cmd: &str) -> io::Result<()> {
    let status = Command::new("sh").arg("-c").arg(cmd).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("`{cmd}` failed: {status}")))
    }
}

fn syscall(op: libc::c_int) -> io::Result<()> {
    // SAFETY: plain syscalls; on success reboot() does not return.
    unsafe {
        libc::sync();
        if libc::reboot(op) != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

impl crate::Power for ErosPower {
    fn power_off(&mut self) -> io::Result<()> {
        match &self.poweroff {
            Some(c) => run(c),
            None => syscall(libc::LINUX_REBOOT_CMD_POWER_OFF),
        }
    }

    fn reboot(&mut self) -> io::Result<()> {
        match &self.reboot {
            Some(c) => run(c),
            None => syscall(libc::LINUX_REBOOT_CMD_RESTART),
        }
    }

    fn reboot_to(&mut self, target: BootTarget) -> io::Result<()> {
        let (reg, val) = match target {
            BootTarget::Normal => return self.reboot(),
            BootTarget::Fel => (RTC_GP2, FEL_FLAG),
            BootTarget::Recovery => (RTC_GP5, RECOVERY_MAGIC),
        };
        unsafe { libc::sync() };
        write_phys(&self.devmem, reg, val)?;
        self.reboot()
    }

    fn suspend(&mut self) -> io::Result<()> {
        unsafe { libc::sync() };
        let offered = std::fs::read_to_string(&self.state)?;
        let word = if offered.split_whitespace().any(|w| w == "freeze") {
            "freeze"
        } else if offered.split_whitespace().any(|w| w == "mem")
            && std::fs::read_to_string(&self.mem_sleep)
                .map(|s| s.contains("[s2idle]"))
                .unwrap_or(false)
        {
            "mem"
        } else {
            return Err(io::Error::from(io::ErrorKind::Unsupported));
        };
        // The light goes off before the sleep and comes back after the wake, also when
        // the sleep is refused.
        self.woke = crate::WakeReason::Other;
        let off = lights_off(&self.backlight);
        self.saved_lights.extend(off);
        // The Wi-Fi card's driver hangs the resume: the hook unbinds it first.
        let hook = std::path::Path::new(SLEEP_HOOK).exists();
        if hook {
            let _ = Command::new(SLEEP_HOOK).arg("pre").status();
        }
        // Blocks until the device has woken again. EBUSY: a driver refused; try again.
        let r = crate::retry_busy(crate::SUSPEND_RETRIES, crate::SUSPEND_RETRY_GAP, || {
            std::fs::OpenOptions::new()
                .write(true)
                .open(&self.state)?
                .write_all(word.as_bytes())
        });
        if hook {
            let _ = Command::new(SLEEP_HOOK).arg("post").status();
        }
        // An alarm wake (overnight task) keeps the light off; anything else, and a refused
        // sleep, brings it back.
        if r.is_ok() && self.alarm_fired() {
            self.woke = crate::WakeReason::Alarm;
        } else {
            lights_restore(std::mem::take(&mut self.saved_lights));
        }
        self.armed = None;
        r
    }

    fn set_wake_alarm(&mut self, at_unix: Option<i64>) -> io::Result<()> {
        // The kernel refuses a new time while one is armed: clear first.
        self.armed = None;
        std::fs::write(&self.wakealarm, "0")?;
        if let Some(t) = at_unix {
            std::fs::write(&self.wakealarm, t.to_string())?;
            self.armed = Some(t);
        }
        Ok(())
    }

    fn last_wake(&self) -> crate::WakeReason {
        self.woke
    }

    fn restore_lights(&mut self) {
        lights_restore(std::mem::take(&mut self.saved_lights));
    }
}

/// Run before (`pre`) and after (`post`) the sleep: Wi-Fi down and the SDIO radio unbound.
const SLEEP_HOOK: &str = "/usr/sbin/eros-sleep";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Power;

    #[test]
    fn commands_run() {
        let dir = std::env::temp_dir();
        let a = dir.join(format!("rosie-power-off-{}", std::process::id()));
        let b = dir.join(format!("rosie-power-rb-{}", std::process::id()));
        let mut p = ErosPower::with_commands(
            Some(format!("touch {}", a.display())),
            Some(format!("touch {}", b.display())),
        );
        p.power_off().unwrap();
        assert!(a.exists() && !b.exists());
        p.reboot().unwrap();
        assert!(b.exists());
        let _ = std::fs::remove_file(a);
        let _ = std::fs::remove_file(b);
    }

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rosie-power-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn word_at(path: &std::path::Path, phys: u64) -> u32 {
        let b = std::fs::read(path).unwrap();
        let o = phys as usize;
        u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
    }

    #[test]
    fn reboot_to_writes_the_rtc_flags() {
        let d = tmpdir("rto");
        let mem = d.join("mem");
        std::fs::File::create(&mem)
            .unwrap()
            .set_len(0x01c2_1000)
            .unwrap();
        let marker = d.join("rebooted");
        let mut p = ErosPower::with_commands(None, Some(format!("touch {}", marker.display())))
            .with_files(mem.clone(), d.join("state"), d.join("mem_sleep"));
        p.reboot_to(BootTarget::Fel).unwrap();
        assert_eq!(word_at(&mem, RTC_GP2), 0x5aa5_a55a);
        assert!(marker.exists());
        assert_eq!(word_at(&mem, RTC_GP5), 0);
        p.reboot_to(BootTarget::Recovery).unwrap();
        assert_eq!(word_at(&mem, RTC_GP5), 0x5243_5652);
        // A missing device must not reboot.
        let _ = std::fs::remove_file(&marker);
        let mut q = ErosPower::with_commands(None, Some(format!("touch {}", marker.display())))
            .with_files(d.join("none"), d.join("state"), d.join("mem_sleep"));
        assert!(q.reboot_to(BootTarget::Fel).is_err());
        assert!(!marker.exists());
        // Normal is a plain reboot.
        q.reboot_to(BootTarget::Normal).unwrap();
        assert!(marker.exists());
    }

    #[test]
    fn suspend_writes_state() {
        let d = tmpdir("susp");
        let state = d.join("state");
        std::fs::write(&state, "freeze mem disk").unwrap();
        let mut p = ErosPower::with_commands(None, None).with_files(
            d.join("m"),
            state.clone(),
            d.join("ms"),
        );
        p.suspend().unwrap();
        assert!(std::fs::read_to_string(&state)
            .unwrap()
            .starts_with("freeze"));
        // Only `mem` offered: needs s2idle selected.
        std::fs::write(&state, "mem").unwrap();
        assert!(p.suspend().is_err());
        std::fs::write(d.join("ms"), "[s2idle] deep").unwrap();
        p.suspend().unwrap();
        assert_eq!(std::fs::read_to_string(&state).unwrap(), "mem");
        std::fs::write(&state, "disk").unwrap();
        assert_eq!(p.suspend().unwrap_err().kind(), io::ErrorKind::Unsupported);
    }

    #[test]
    fn suspend_turns_the_light_off_and_back() {
        let d = tmpdir("light");
        let state = d.join("state");
        std::fs::write(&state, "freeze").unwrap();
        let bl = d.join("bl");
        for (n, v) in [("frontlight-a", "120"), ("frontlight-b", "0")] {
            std::fs::create_dir_all(bl.join(n)).unwrap();
            std::fs::write(bl.join(n).join("brightness"), format!("{v}\n")).unwrap();
        }
        let mut p = ErosPower::with_commands(None, None)
            .with_files(d.join("m"), state, d.join("ms"))
            .with_backlight(bl.clone());
        p.suspend().unwrap();
        let rd = |n: &str| std::fs::read_to_string(bl.join(n).join("brightness")).unwrap();
        assert_eq!(rd("frontlight-a").trim(), "120");
        assert_eq!(rd("frontlight-b").trim(), "0");
        // The file the light was off in: lights_off alone writes 0.
        let saved = lights_off(&bl);
        assert_eq!(saved.len(), 1);
        assert_eq!(rd("frontlight-a").trim(), "0");
        lights_restore(saved);
        assert_eq!(rd("frontlight-a").trim(), "120");
    }

    #[test]
    fn alarm_wake_keeps_the_light_off_until_restored() {
        let d = tmpdir("alarm");
        let state = d.join("state");
        std::fs::write(&state, "freeze").unwrap();
        let bl = d.join("bl");
        std::fs::create_dir_all(bl.join("fl")).unwrap();
        std::fs::write(bl.join("fl").join("brightness"), "80\n").unwrap();
        let (wa, se) = (d.join("wakealarm"), d.join("since_epoch"));
        let mut p = ErosPower::with_commands(None, None)
            .with_files(d.join("m"), state, d.join("ms"))
            .with_backlight(bl.clone())
            .with_rtc(wa.clone(), se.clone());
        let rd = || std::fs::read_to_string(bl.join("fl").join("brightness")).unwrap();
        // Armed, fired (file empty, time reached): Alarm, light stays off.
        p.set_wake_alarm(Some(1000)).unwrap();
        assert_eq!(std::fs::read_to_string(&wa).unwrap(), "1000");
        std::fs::write(&wa, "").unwrap();
        std::fs::write(&se, "999\n").unwrap();
        p.suspend().unwrap();
        assert_eq!(p.last_wake(), crate::WakeReason::Alarm);
        assert_eq!(rd().trim(), "0");
        // A second sleep keeps the saved value; a key wake then brings it back.
        p.set_wake_alarm(Some(5000)).unwrap();
        std::fs::write(&se, "100\n").unwrap();
        p.suspend().unwrap();
        assert_eq!(p.last_wake(), crate::WakeReason::Other);
        assert_eq!(rd().trim(), "80");
        // Not armed: Other. Alarm still pending in the file: Other.
        p.set_wake_alarm(None).unwrap();
        assert_eq!(std::fs::read_to_string(&wa).unwrap(), "0");
        p.suspend().unwrap();
        assert_eq!(p.last_wake(), crate::WakeReason::Other);
        p.set_wake_alarm(Some(1000)).unwrap();
        std::fs::write(&se, "2000\n").unwrap();
        p.suspend().unwrap();
        assert_eq!(p.last_wake(), crate::WakeReason::Other);
        // Alarm wake then restore_lights.
        std::fs::write(&wa, "").unwrap();
        p.set_wake_alarm(Some(2000)).unwrap();
        std::fs::write(&wa, "").unwrap();
        p.suspend().unwrap();
        assert_eq!(p.last_wake(), crate::WakeReason::Alarm);
        assert_eq!(rd().trim(), "0");
        p.restore_lights();
        assert_eq!(rd().trim(), "80");
        // A refused sleep after an alarm wake restores the light too.
        std::fs::write(&wa, "").unwrap();
        p.set_wake_alarm(Some(2000)).unwrap();
        std::fs::write(&wa, "").unwrap();
        p.suspend().unwrap();
        assert_eq!(rd().trim(), "0");
        std::fs::write(d.join("state"), "disk").unwrap();
        assert!(p.suspend().is_err());
    }

    #[test]
    fn failing_command_errors() {
        let mut p = ErosPower::with_commands(Some("exit 3".into()), Some("false".into()));
        assert!(p.power_off().is_err());
        assert!(p.reboot().is_err());
    }
}
