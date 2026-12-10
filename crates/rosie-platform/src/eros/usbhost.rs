//! USB host mode: the kernel's `wusb3801` driver lets the USB-C port power an accessory
//! (and become the USB host) only when its `allow_source` parameter is set.
//!
//! - Gate: `EROS_USBHOST_ALLOW`, default `/sys/module/wusb3801/parameters/allow_source`;
//!   `1` allows, `0` forbids (and cuts VBUS at once). Reads `Y` / `N`. Absent: the kernel
//!   has no host support and the feature is unavailable.
//! - Port: `EROS_TYPEC_DIR`, default `/sys/class/typec`: `port0/power_role` reads like
//!   `source [sink]` (the bracket is the current role) and a partner exists when
//!   `port0/port0-partner` is a directory. "Powered" is: power role source and a partner.
//! - Battery current for the over-current guard: `axp20x-battery` in
//!   `EROS_POWER_SUPPLY_DIR` (`status`, `current_now` in microamps).
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::env_path;

pub struct ErosUsbHost {
    gate: PathBuf,
    typec: PathBuf,
    supply: PathBuf,
}

/// The bracketed word of a role file (`source [sink]` gives `sink`).
pub fn current_role(text: &str) -> Option<&str> {
    let a = text.find('[')?;
    let b = text[a..].find(']')? + a;
    Some(&text[a + 1..b])
}

fn read(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

impl ErosUsbHost {
    pub fn new(gate: &Path, typec: &Path, supply: &Path) -> Self {
        ErosUsbHost { gate: gate.to_path_buf(), typec: typec.to_path_buf(), supply: supply.to_path_buf() }
    }

    /// `None` when the gate does not exist (no host support in this kernel).
    pub fn from_env() -> Option<Self> {
        let u = Self::new(
            &env_path("EROS_USBHOST_ALLOW", "/sys/module/wusb3801/parameters/allow_source"),
            &env_path("EROS_TYPEC_DIR", "/sys/class/typec"),
            &env_path("EROS_POWER_SUPPLY_DIR", "/sys/class/power_supply"),
        );
        crate::UsbHost::available(&u).then_some(u)
    }
}

impl crate::UsbHost for ErosUsbHost {
    fn available(&self) -> bool {
        self.gate.exists()
    }

    fn set_allowed(&mut self, on: bool) -> io::Result<()> {
        fs::write(&self.gate, if on { "1" } else { "0" })
    }

    fn powered(&self) -> bool {
        let port = self.typec.join("port0");
        read(&port.join("power_role")).as_deref().and_then(current_role) == Some("source")
            && port.join("port0-partner").is_dir()
    }

    fn discharge_ma(&self) -> Option<u32> {
        let d = self.supply.join("axp20x-battery");
        if read(&d.join("status"))? != "Discharging" {
            return None;
        }
        let ua: i64 = read(&d.join("current_now"))?.parse().ok()?;
        Some((ua.unsigned_abs() / 1000).min(u32::MAX as u64) as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::UsbHost;

    fn rig(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("rosie-usbhost-{}-{}", tag, std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(p.join("typec/port0")).unwrap();
        fs::create_dir_all(p.join("ps/axp20x-battery")).unwrap();
        p
    }

    #[test]
    fn role_parsing() {
        assert_eq!(current_role("source [sink]"), Some("sink"));
        assert_eq!(current_role("[source] sink\n"), Some("source"));
        assert_eq!(current_role("source sink"), None);
    }

    #[test]
    fn absent_gate_is_unavailable() {
        let r = rig("absent");
        let u = ErosUsbHost::new(&r.join("gate"), &r.join("typec"), &r.join("ps"));
        assert!(!u.available());
        assert!(!u.powered());
        fs::remove_dir_all(&r).unwrap();
    }

    #[test]
    fn gate_and_powered() {
        let r = rig("gate");
        fs::write(r.join("gate"), "N\n").unwrap();
        let mut u = ErosUsbHost::new(&r.join("gate"), &r.join("typec"), &r.join("ps"));
        assert!(u.available());
        u.set_allowed(true).unwrap();
        assert_eq!(fs::read_to_string(r.join("gate")).unwrap(), "1");
        u.set_allowed(false).unwrap();
        assert_eq!(fs::read_to_string(r.join("gate")).unwrap(), "0");
        // Sink with a partner: not powered. Source without partner: not powered.
        fs::write(r.join("typec/port0/power_role"), "source [sink]\n").unwrap();
        fs::create_dir(r.join("typec/port0/port0-partner")).unwrap();
        assert!(!u.powered());
        fs::write(r.join("typec/port0/power_role"), "[source] sink\n").unwrap();
        assert!(u.powered());
        fs::remove_dir(r.join("typec/port0/port0-partner")).unwrap();
        assert!(!u.powered());
        fs::remove_dir_all(&r).unwrap();
    }

    #[test]
    fn discharge_current() {
        let r = rig("cur");
        let u = ErosUsbHost::new(&r.join("gate"), &r.join("typec"), &r.join("ps"));
        let b = r.join("ps/axp20x-battery");
        assert_eq!(u.discharge_ma(), None);
        fs::write(b.join("status"), "Discharging\n").unwrap();
        fs::write(b.join("current_now"), "-1350000\n").unwrap();
        assert_eq!(u.discharge_ma(), Some(1350));
        fs::write(b.join("current_now"), "420000\n").unwrap();
        assert_eq!(u.discharge_ma(), Some(420));
        fs::write(b.join("status"), "Charging\n").unwrap();
        assert_eq!(u.discharge_ma(), None);
        fs::remove_dir_all(&r).unwrap();
    }
}
