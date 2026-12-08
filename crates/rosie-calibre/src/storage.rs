//! Book model, the `DeviceStorage` trait and a directory-backed implementation.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// A book as Calibre knows it. `metadata` is Calibre's JSON metadata dict kept
/// verbatim (round-tripped back to Calibre unchanged except for fields we own);
/// the accessors read it.
#[derive(Debug, Clone, PartialEq)]
pub struct CalibreBook {
    pub lpath: String,
    pub metadata: Map<String, Value>,
}

impl CalibreBook {
    fn str_field(&self, key: &str) -> Option<&str> {
        self.metadata.get(key)?.as_str().filter(|s| !s.is_empty())
    }
    fn str_list(&self, key: &str) -> Vec<String> {
        match self.metadata.get(key) {
            Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect(),
            _ => Vec::new(),
        }
    }
    pub fn uuid(&self) -> Option<&str> {
        self.str_field("uuid")
    }
    pub fn title(&self) -> Option<&str> {
        self.str_field("title")
    }
    pub fn authors(&self) -> Vec<String> {
        self.str_list("authors")
    }
    /// Series name and index (index defaults to 1.0 when Calibre sent none).
    pub fn series(&self) -> Option<(String, f64)> {
        let name = self.str_field("series")?.to_owned();
        let idx = self.metadata.get("series_index").and_then(Value::as_f64).unwrap_or(1.0);
        Some((name, idx))
    }
    pub fn tags(&self) -> Vec<String> {
        self.str_list("tags")
    }
    pub fn last_modified(&self) -> Option<&str> {
        self.str_field("last_modified")
    }
}

/// Reading state kept on the device and synced to Calibre's read / last-read
/// columns (`isReadSyncCol`, `isReadDateSyncCol`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ReadState {
    pub is_read: bool,
    /// ISO 8601
    pub last_read: Option<String>,
    /// 0..1
    pub progress: Option<f32>,
}

/// Implemented by the library crate for the real device; `DirStorage` below is
/// a plain directory implementation.
pub trait DeviceStorage {
    fn books(&self) -> io::Result<Vec<CalibreBook>>;
    fn total_space(&self) -> u64;
    fn free_space(&self) -> u64;
    /// Store a book file streamed from Calibre; `data` yields exactly `len` bytes.
    /// `book.metadata` has the thumbnail removed (see `store_cover`).
    fn store_book(&mut self, book: &CalibreBook, data: &mut dyn Read, len: u64) -> io::Result<()>;
    /// Cover thumbnail if Calibre sent one (JPEG bytes).
    fn store_cover(&mut self, lpath: &str, jpeg: &[u8]) -> io::Result<()>;
    fn update_metadata(&mut self, book: &CalibreBook) -> io::Result<()>;
    fn delete_book(&mut self, lpath: &str) -> io::Result<()>;
    fn read_state(&self, lpath: &str) -> Option<ReadState>;
    /// Calibre's device info dict (device_store_uuid, device_name...) persisted as Calibre asks.
    fn device_info(&self) -> Option<serde_json::Value>;
    fn set_device_info(&mut self, info: serde_json::Value) -> io::Result<()>;

    /// Addition: Calibre pushed new values for its read / last-read sync
    /// columns along with book metadata; adopt them as the device's state so
    /// the next book list does not look like a local change. Default: ignore.
    fn set_read_state(&mut self, _lpath: &str, _state: ReadState) -> io::Result<()> {
        Ok(())
    }
    /// Addition: open a stored book for `GET_BOOK_FILE_SEGMENT` (Calibre
    /// fetching a file from the device); returns the reader and its length.
    fn open_book(&self, _lpath: &str) -> io::Result<(Box<dyn Read>, u64)> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "open_book not supported"))
    }
}

/// A relative, forward-slash path that cannot leave the library root.
/// Calibre-supplied `lpath`s must pass this before touching the file system.
pub fn is_safe_lpath(lpath: &str) -> bool {
    !lpath.is_empty()
        && !lpath.starts_with('/')
        && !lpath.contains(['\\', '\0', ':'])
        && lpath.split('/').all(|c| !c.is_empty() && c != "." && c != "..")
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    books: BTreeMap<String, Map<String, Value>>,
    read: BTreeMap<String, ReadState>,
    device_info: Option<Value>,
}

/// Files under `root` plus one JSON cache file (`.rosie-calibre.json`) holding
/// the Calibre metadata, read states and device info. Covers live in
/// `root/.covers/<lpath>.jpg`.
pub struct DirStorage {
    root: PathBuf,
    state: State,
    quota: u64,
}

const STATE_FILE: &str = ".rosie-calibre.json";

impl DirStorage {
    /// Open (creating if needed) a library directory. The default capacity is 4 GiB.
    pub fn new(root: impl Into<PathBuf>) -> io::Result<Self> {
        let root = root.into();
        fs::create_dir_all(&root)?;
        let state = match fs::read(root.join(STATE_FILE)) {
            Ok(b) => serde_json::from_slice(&b).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => State::default(),
            Err(e) => return Err(e),
        };
        Ok(DirStorage { root, state, quota: 4 << 30 })
    }

    /// Pretend the device has `bytes` of capacity (total and free space are derived from it).
    pub fn with_quota(mut self, bytes: u64) -> Self {
        self.quota = bytes;
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Seed a read state (tests and importers).
    pub fn put_read_state(&mut self, lpath: &str, st: ReadState) -> io::Result<()> {
        self.state.read.insert(lpath.to_owned(), st);
        self.save()
    }

    pub fn cover_path(&self, lpath: &str) -> PathBuf {
        self.root.join(".covers").join(format!("{lpath}.jpg"))
    }

    fn path(&self, lpath: &str) -> io::Result<PathBuf> {
        if is_safe_lpath(lpath) {
            Ok(self.root.join(lpath))
        } else {
            Err(io::Error::new(io::ErrorKind::InvalidInput, format!("unsafe lpath {lpath:?}")))
        }
    }

    fn save(&self) -> io::Result<()> {
        let tmp = self.root.join(format!("{STATE_FILE}.tmp"));
        fs::write(&tmp, serde_json::to_vec_pretty(&self.state)?)?;
        fs::rename(tmp, self.root.join(STATE_FILE))
    }

    fn used(&self) -> u64 {
        self.state.books.keys().filter_map(|l| fs::metadata(self.root.join(l)).ok()).map(|m| m.len()).sum()
    }
}

impl DeviceStorage for DirStorage {
    fn books(&self) -> io::Result<Vec<CalibreBook>> {
        Ok(self
            .state
            .books
            .iter()
            .filter(|(l, _)| self.root.join(l).is_file())
            .map(|(l, m)| CalibreBook { lpath: l.clone(), metadata: m.clone() })
            .collect())
    }
    fn total_space(&self) -> u64 {
        self.quota
    }
    fn free_space(&self) -> u64 {
        self.quota.saturating_sub(self.used())
    }
    fn store_book(&mut self, book: &CalibreBook, data: &mut dyn Read, len: u64) -> io::Result<()> {
        let path = self.path(&book.lpath)?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("part");
        let copied = fs::File::create(&tmp).and_then(|mut f| io::copy(&mut data.take(len), &mut f));
        match copied {
            Ok(n) if n == len => fs::rename(&tmp, &path)?,
            Ok(_) => {
                let _ = fs::remove_file(&tmp);
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                return Err(e);
            }
        }
        self.state.books.insert(book.lpath.clone(), book.metadata.clone());
        self.save()
    }
    fn store_cover(&mut self, lpath: &str, jpeg: &[u8]) -> io::Result<()> {
        self.path(lpath)?;
        let p = self.cover_path(lpath);
        if let Some(dir) = p.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(p, jpeg)
    }
    fn update_metadata(&mut self, book: &CalibreBook) -> io::Result<()> {
        match self.state.books.get_mut(&book.lpath) {
            Some(m) => *m = book.metadata.clone(),
            None => return Err(io::Error::new(io::ErrorKind::NotFound, "no such book")),
        }
        self.save()
    }
    fn delete_book(&mut self, lpath: &str) -> io::Result<()> {
        let path = self.path(lpath)?;
        let known = self.state.books.remove(lpath).is_some();
        self.state.read.remove(lpath);
        let _ = fs::remove_file(self.cover_path(lpath));
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound && known => {}
            Err(e) => return Err(e),
        }
        self.save()
    }
    fn read_state(&self, lpath: &str) -> Option<ReadState> {
        self.state.read.get(lpath).cloned()
    }
    fn device_info(&self) -> Option<Value> {
        self.state.device_info.clone()
    }
    fn set_device_info(&mut self, info: Value) -> io::Result<()> {
        self.state.device_info = Some(info);
        self.save()
    }
    fn set_read_state(&mut self, lpath: &str, state: ReadState) -> io::Result<()> {
        self.put_read_state(lpath, state)
    }
    fn open_book(&self, lpath: &str) -> io::Result<(Box<dyn Read>, u64)> {
        let f = fs::File::open(self.path(lpath)?)?;
        let len = f.metadata()?.len();
        Ok((Box::new(f), len))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lpath_safety() {
        for ok in ["a.epub", "Author/Title.epub", "a b/c.pdf"] {
            assert!(is_safe_lpath(ok), "{ok}");
        }
        for bad in ["", "/etc/passwd", "../x.epub", "a/../b", "a//b", "a\\b", "C:x", "./a", "a\0b"] {
            assert!(!is_safe_lpath(bad), "{bad:?}");
        }
    }

    #[test]
    fn accessors() {
        let m = serde_json::json!({"uuid":"u","title":"T","authors":["A","B"],"series":"S","series_index":2.5,"tags":["x"],"last_modified":"2026"});
        let b = CalibreBook { lpath: "t.epub".into(), metadata: m.as_object().unwrap().clone() };
        assert_eq!(b.uuid(), Some("u"));
        assert_eq!(b.title(), Some("T"));
        assert_eq!(b.authors(), ["A", "B"]);
        assert_eq!(b.series(), Some(("S".into(), 2.5)));
        assert_eq!(b.tags(), ["x"]);
        assert_eq!(b.last_modified(), Some("2026"));
        let e = CalibreBook { lpath: "e".into(), metadata: Map::new() };
        assert!(e.uuid().is_none() && e.series().is_none() && e.authors().is_empty());
    }
}
