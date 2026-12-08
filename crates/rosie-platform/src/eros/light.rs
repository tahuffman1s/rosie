//! Frontlight: two LM3630A strings through sysfs backlight devices.
//!
//! Port of khome's powerd.lua. The chip runs in exponential mode: code c
//! (4..=255; below 4 the string is off) drives I = 0.85^(44 - (c + 1) / 5.8181),
//! so the arithmetic is done in current. Brightness sets the total current on the
//! chip's own exponential scale, warmth shares it between the strings (bank A is
//! warm, bank B cold; `swap` reverses that).
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const CODE_MIN: i32 = 4;
const CODE_MAX: i32 = 255;

struct Bank {
    brightness: PathBuf,
    max: i32,
}

pub struct ErosLight {
    warm: Option<Bank>,
    cold: Option<Bank>,
    brightness: u8,
    warmth: u8,
}

fn code_to_current(code: i32) -> f64 {
    if code < CODE_MIN {
        return 0.0;
    }
    0.85f64.powf(44.0 - (code as f64 + 1.0) / 5.8181)
}

fn current_to_code(current: f64, max: i32) -> i32 {
    if current <= 0.0 {
        return 0;
    }
    let code = (5.8181 * (44.0 - current.ln() / 0.85f64.ln()) - 1.0 + 0.5).floor() as i32;
    if code < CODE_MIN {
        return 0;
    }
    code.min(max).min(CODE_MAX)
}

fn current_min() -> f64 {
    code_to_current(CODE_MIN)
}

fn level_to_current(level: u8) -> f64 {
    if level == 0 {
        return 0.0;
    }
    current_min().powf(1.0 - level as f64 / 100.0)
}

fn current_to_level(current: f64) -> u8 {
    if current <= 0.0 {
        return 0;
    }
    let level = (100.0 * (1.0 - current.ln() / current_min().ln()) + 0.5).floor();
    level.clamp(1.0, 100.0) as u8
}

fn read_int(path: &Path) -> Option<i32> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// The two LED strings in the order (A, B).
fn find_banks(dir: &Path) -> (Option<Bank>, Option<Bank>) {
    let mut names: Vec<String> = match fs::read_dir(dir) {
        Ok(rd) => rd
            .filter_map(|e| e.ok())
            .filter(|e| e.path().join("brightness").exists())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect(),
        Err(_) => return (None, None),
    };
    names.sort();
    let (mut a, mut b) = (None, None);
    for name in names {
        let max = read_int(&dir.join(&name).join("max_brightness"))
            .filter(|m| *m > 0)
            .unwrap_or(255);
        let bank = Bank { brightness: dir.join(&name).join("brightness"), max };
        let lower = name.to_lowercase();
        if lower.ends_with("-a") || lower.ends_with("leda") {
            if a.is_none() {
                a = Some(bank);
            }
        } else if lower.ends_with("-b") || lower.ends_with("ledb") {
            if b.is_none() {
                b = Some(bank);
            }
        } else if a.is_none() {
            a = Some(bank);
        } else if b.is_none() {
            b = Some(bank);
        }
    }
    (a, b)
}

impl ErosLight {
    pub fn open(dir: &Path, swap: bool) -> io::Result<Self> {
        let (mut a, mut b) = find_banks(dir);
        if swap {
            std::mem::swap(&mut a, &mut b);
        }
        if a.is_none() && b.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("no frontlight in {}", dir.display()),
            ));
        }
        let (warm, cold) = (a, b);
        let cur = |b: &Option<Bank>| {
            b.as_ref()
                .map_or(0.0, |b| code_to_current(read_int(&b.brightness).unwrap_or(0)))
        };
        let (c, w) = (cur(&cold), cur(&warm));
        let total = c + w;
        let brightness = current_to_level(total);
        let warmth = if total > 0.0 { (w / total * 100.0 + 0.5).floor() as u8 } else { 0 };
        Ok(ErosLight { warm, cold, brightness, warmth })
    }
}

impl crate::Light for ErosLight {
    fn set(&mut self, brightness: u8, warmth: u8) -> io::Result<()> {
        let brightness = brightness.min(100);
        let warmth = warmth.min(100);
        self.brightness = brightness;
        self.warmth = warmth;
        let total = level_to_current(brightness);
        let share = if self.warm.is_some() && self.cold.is_some() {
            warmth as f64 / 100.0
        } else if self.warm.is_some() {
            1.0
        } else {
            0.0
        };
        let mut result = Ok(());
        let mut write = |bank: &Option<Bank>, current: f64| {
            if let Some(bank) = bank {
                let code = current_to_code(current, bank.max);
                if let Err(e) = fs::write(&bank.brightness, format!("{code}\n")) {
                    result = Err(e);
                }
            }
        };
        write(&self.cold, total * (1.0 - share));
        write(&self.warm, total * share);
        result
    }

    fn get(&self) -> (u8, u8) {
        (self.brightness, self.warmth)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Light;

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(tag: &str) -> Tmp {
            let p = std::env::temp_dir().join(format!("rosie-light-{}-{}", tag, std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Tmp(p)
        }
        fn bank(&self, name: &str, max: &str) {
            let d = self.0.join(name);
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("brightness"), "0\n").unwrap();
            fs::write(d.join("max_brightness"), format!("{max}\n")).unwrap();
        }
        fn get(&self, name: &str) -> String {
            fs::read_to_string(self.0.join(name).join("brightness")).unwrap().trim().to_string()
        }
        fn put(&self, name: &str, v: &str) {
            fs::write(self.0.join(name).join("brightness"), v).unwrap();
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn ab(tag: &str) -> Tmp {
        let t = Tmp::new(tag);
        t.bank("frontlight-a", "255");
        t.bank("frontlight-b", "255");
        t
    }

    #[test]
    fn known_codes() {
        let t = ab("codes");
        let mut l = ErosLight::open(&t.0, false).unwrap();
        l.set(50, 0).unwrap();
        assert_eq!((t.get("frontlight-b"), t.get("frontlight-a")), ("129".into(), "0".into()));
        l.set(50, 50).unwrap();
        assert_eq!((t.get("frontlight-a"), t.get("frontlight-b")), ("105".into(), "105".into()));
        l.set(100, 100).unwrap();
        assert_eq!((t.get("frontlight-a"), t.get("frontlight-b")), ("255".into(), "0".into()));
        l.set(1, 100).unwrap();
        assert_eq!(t.get("frontlight-a"), "7");
        l.set(0, 100).unwrap();
        assert_eq!(t.get("frontlight-a"), "0");
        assert_eq!(l.get(), (0, 100));
    }

    #[test]
    fn clamps() {
        let t = ab("clamp");
        let mut l = ErosLight::open(&t.0, false).unwrap();
        l.set(200, 250).unwrap();
        assert_eq!(l.get(), (100, 100));
        assert_eq!(t.get("frontlight-a"), "255");
    }

    #[test]
    fn swap_reverses() {
        let t = ab("swap");
        let mut l = ErosLight::open(&t.0, true).unwrap();
        l.set(100, 100).unwrap();
        assert_eq!((t.get("frontlight-a"), t.get("frontlight-b")), ("0".into(), "255".into()));
    }

    #[test]
    fn led_names() {
        let t = Tmp::new("names");
        t.bank("lm3630a_ledb", "255");
        t.bank("lm3630a_leda", "255");
        let mut l = ErosLight::open(&t.0, false).unwrap();
        l.set(100, 100).unwrap();
        assert_eq!((t.get("lm3630a_leda"), t.get("lm3630a_ledb")), ("255".into(), "0".into()));
    }

    #[test]
    fn max_cap() {
        let t = Tmp::new("cap");
        t.bank("frontlight-a", "100");
        t.bank("frontlight-b", "0");
        let mut l = ErosLight::open(&t.0, false).unwrap();
        l.set(100, 100).unwrap();
        assert_eq!(t.get("frontlight-a"), "100");
        l.set(100, 0).unwrap();
        assert_eq!(t.get("frontlight-b"), "255");
    }

    #[test]
    fn single_bank_gets_all() {
        let t = Tmp::new("single");
        t.bank("frontlight-b", "255");
        let mut l = ErosLight::open(&t.0, false).unwrap();
        l.set(100, 100).unwrap();
        assert_eq!(t.get("frontlight-b"), "255");
    }

    #[test]
    fn open_reads_back() {
        let t = ab("readback");
        t.put("frontlight-a", "105");
        t.put("frontlight-b", "105");
        let l = ErosLight::open(&t.0, false).unwrap();
        assert_eq!(l.get(), (50, 50));
        let t2 = ab("readoff");
        assert_eq!(ErosLight::open(&t2.0, false).unwrap().get(), (0, 0));
    }

    #[test]
    fn open_without_banks_errors() {
        let t = Tmp::new("none");
        assert!(ErosLight::open(&t.0, false).is_err());
    }
}
