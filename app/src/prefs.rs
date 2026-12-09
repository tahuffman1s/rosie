//! Rosie's saved settings: one `key = value` per line in `<data>/settings.txt`, written
//! atomically on every change. Each feature uses its own key prefix (`reader.`, `ui.`,
//! `quick.`, `airplane`, `time.`, `calibre.`, `apps.`), so modules never share a struct.
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::str::FromStr;

pub const FILE: &str = "settings.txt";

#[derive(Debug, Default)]
pub struct Prefs {
    path: Option<PathBuf>,
    map: BTreeMap<String, String>,
}

impl Prefs {
    /// Loads `<dir>/settings.txt` (missing or unreadable: empty, still saved there).
    pub fn load(dir: &Path) -> Prefs {
        let path = dir.join(FILE);
        let map = std::fs::read_to_string(&path).map(|s| parse(&s)).unwrap_or_default();
        Prefs { path: Some(path), map }
    }

    /// Kept in memory only (tests).
    pub fn memory() -> Prefs {
        Prefs::default()
    }

    pub fn str(&self, key: &str) -> Option<&str> {
        self.map.get(key).map(String::as_str)
    }

    pub fn get<T: FromStr>(&self, key: &str) -> Option<T> {
        self.str(key).and_then(|v| v.parse().ok())
    }

    pub fn get_or<T: FromStr>(&self, key: &str, default: T) -> T {
        self.get(key).unwrap_or(default)
    }

    pub fn bool(&self, key: &str, default: bool) -> bool {
        match self.str(key) {
            Some("1" | "true" | "on") => true,
            Some("0" | "false" | "off") => false,
            _ => default,
        }
    }

    /// Sets and saves. Values are one line (newlines become spaces).
    pub fn set(&mut self, key: &str, value: impl ToString) {
        let v = value.to_string().replace(['\n', '\r'], " ");
        if self.map.get(key) == Some(&v) {
            return;
        }
        self.map.insert(key.to_string(), v);
        if let Err(e) = self.save() {
            eprintln!("rosie: settings: {e}");
        }
    }

    pub fn remove(&mut self, key: &str) {
        if self.map.remove(key).is_some() {
            if let Err(e) = self.save() {
                eprintln!("rosie: settings: {e}");
            }
        }
    }

    /// Keys starting with `prefix`, with their values.
    pub fn with_prefix<'a>(&'a self, prefix: &'a str) -> impl Iterator<Item = (&'a str, &'a str)> + 'a {
        self.map.range(prefix.to_string()..).take_while(move |(k, _)| k.starts_with(prefix)).map(|(k, v)| (k.as_str(), v.as_str()))
    }

    fn save(&self) -> io::Result<()> {
        let Some(path) = &self.path else { return Ok(()) };
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let mut s = String::new();
        for (k, v) in &self.map {
            s.push_str(k);
            s.push_str(" = ");
            s.push_str(v);
            s.push('\n');
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, s)?;
        std::fs::rename(&tmp, path)
    }
}

fn parse(s: &str) -> BTreeMap<String, String> {
    s.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .filter(|(k, _)| !k.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = Prefs::load(dir.path());
        p.set("reader.font", "Literata");
        p.set("reader.size", 11.5);
        p.set("airplane", true);
        let p = Prefs::load(dir.path());
        assert_eq!(p.str("reader.font"), Some("Literata"));
        assert_eq!(p.get::<f32>("reader.size"), Some(11.5));
        assert!(p.bool("airplane", false));
        assert_eq!(p.with_prefix("reader.").count(), 2);
        assert_eq!(p.get_or("missing", 3), 3);
    }
}
