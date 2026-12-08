//! Battery state from the kernel's power_supply sysfs files.
use std::fs;
use std::path::{Path, PathBuf};

pub struct ErosBattery {
    dir: PathBuf,
}

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

impl ErosBattery {
    /// `dir/axp20x-battery`, else the first supply whose `type` is "Battery".
    pub fn open(dir: &Path) -> Option<Self> {
        let named = dir.join("axp20x-battery");
        if named.is_dir() {
            return Some(ErosBattery { dir: named });
        }
        let mut found: Vec<PathBuf> = fs::read_dir(dir)
            .ok()?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| read_trimmed(&p.join("type")).as_deref() == Some("Battery"))
            .collect();
        found.sort();
        found.into_iter().next().map(|dir| ErosBattery { dir })
    }
}

impl crate::Battery for ErosBattery {
    fn state(&self) -> Option<crate::BatteryState> {
        let percent = read_trimmed(&self.dir.join("capacity"))?.parse::<i64>().ok()?;
        let charging = read_trimmed(&self.dir.join("status")).as_deref() == Some("Charging");
        Some(crate::BatteryState { percent: percent.clamp(0, 100) as u8, charging })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Battery, BatteryState};

    fn tmp(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("rosie-batt-{}-{}", tag, std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn supply(root: &Path, name: &str, files: &[(&str, &str)]) {
        let d = root.join(name);
        fs::create_dir_all(&d).unwrap();
        for (f, v) in files {
            fs::write(d.join(f), format!("{v}\n")).unwrap();
        }
    }

    #[test]
    fn named_battery() {
        let r = tmp("named");
        supply(&r, "axp20x-battery", &[("capacity", "73"), ("status", "Charging")]);
        let b = ErosBattery::open(&r).unwrap();
        assert_eq!(b.state(), Some(BatteryState { percent: 73, charging: true }));
        fs::remove_dir_all(&r).unwrap();
    }

    #[test]
    fn fallback_by_type() {
        let r = tmp("type");
        supply(&r, "ac", &[("type", "Mains")]);
        supply(&r, "bat0", &[("type", "Battery"), ("capacity", "250"), ("status", "Discharging")]);
        let b = ErosBattery::open(&r).unwrap();
        assert_eq!(b.state(), Some(BatteryState { percent: 100, charging: false }));
        fs::remove_dir_all(&r).unwrap();
    }

    #[test]
    fn none_and_unreadable() {
        let r = tmp("none");
        supply(&r, "ac", &[("type", "Mains")]);
        assert!(ErosBattery::open(&r).is_none());
        supply(&r, "axp20x-battery", &[]);
        assert_eq!(ErosBattery::open(&r).unwrap().state(), None);
        fs::remove_dir_all(&r).unwrap();
    }
}
