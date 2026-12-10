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
    /// Bytes of the stored books, counted once (a stat per book) and kept up to date by
    /// `store_book` and `delete_book`, so `free_space` (asked before every book and by
    /// Calibre's FREE_SPACE) does not stat every file of a big library each time.
    used: std::cell::Cell<Option<u64>>,
}

const STATE_FILE: &str = ".rosie-calibre.json";
/// Calibre's metadata cache in the books root (read by the library, KOReader, Kobo).
pub const METADATA_FILE: &str = "metadata.calibre";
pub const DRIVEINFO_FILE: &str = ".driveinfo.calibre";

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
        Ok(DirStorage { root, state, quota: 4 << 30, used: std::cell::Cell::new(None) })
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

    /// Replace all read states at once (one write); used to hand the app's reading
    /// state to a session before Calibre asks for the book list.
    pub fn set_read_states(&mut self, states: impl IntoIterator<Item = (String, ReadState)>) -> io::Result<()> {
        self.state.read = states.into_iter().collect();
        self.save()
    }

    fn write_atomic(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let tmp = self.root.join(format!("{name}.tmp"));
        fs::write(&tmp, bytes)?;
        fs::rename(tmp, self.root.join(name))
    }

    /// Writes the private state plus the two files Calibre's own device drivers
    /// (and KOReader, Kobo) use: `metadata.calibre` (JSON list of book metadata,
    /// each with its `lpath`) and `.driveinfo.calibre`.
    fn save(&self) -> io::Result<()> {
        self.write_atomic(STATE_FILE, &serde_json::to_vec_pretty(&self.state)?)?;
        let list: Vec<Value> = self
            .state
            .books
            .iter()
            .filter(|(_, m)| !m.is_empty())
            .map(|(l, m)| {
                let mut m = m.clone();
                m.insert("lpath".into(), l.clone().into());
                Value::Object(m)
            })
            .collect();
        self.write_atomic(METADATA_FILE, &serde_json::to_vec(&list)?)?;
        if let Some(info) = &self.state.device_info {
            self.write_atomic(DRIVEINFO_FILE, &serde_json::to_vec(info)?)?;
        }
        Ok(())
    }

    fn used(&self) -> u64 {
        if let Some(u) = self.used.get() {
            return u;
        }
        let u = self.state.books.keys().filter_map(|l| fs::metadata(self.root.join(l)).ok()).map(|m| m.len()).sum();
        self.used.set(Some(u));
        u
    }

    /// Size of a stored book's file, if it is one of ours.
    fn stored_len(&self, lpath: &str) -> Option<u64> {
        self.state.books.contains_key(lpath).then(|| fs::metadata(self.root.join(lpath)).map_or(0, |m| m.len()))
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
        let old = self.stored_len(&book.lpath);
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
        if let Some(u) = self.used.get() {
            self.used.set(Some(u.saturating_sub(old.unwrap_or(0)) + len));
        }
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
        let gone = self.stored_len(lpath);
        if let (Some(u), Some(n)) = (self.used.get(), gone) {
            self.used.set(Some(u.saturating_sub(n)));
        }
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
    fn writes_calibre_files() {
        let dir = std::env::temp_dir().join(format!("rosie-cal-st-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut st = DirStorage::new(&dir).unwrap();
        let m = serde_json::json!({"uuid":"u1","title":"T","authors":["A"],"series":"S","series_index":3.0,"tags":["x","y"]});
        let b = CalibreBook { lpath: "A/T.epub".into(), metadata: m.as_object().unwrap().clone() };
        st.store_book(&b, &mut &b"data"[..], 4).unwrap();
        st.set_device_info(serde_json::json!({"device_store_uuid":"d","device_name":"R"})).unwrap();
        let v: Value = serde_json::from_slice(&fs::read(dir.join(METADATA_FILE)).unwrap()).unwrap();
        assert_eq!(v[0]["lpath"], "A/T.epub");
        assert_eq!(v[0]["tags"], serde_json::json!(["x", "y"]));
        let d: Value = serde_json::from_slice(&fs::read(dir.join(DRIVEINFO_FILE)).unwrap()).unwrap();
        assert_eq!(d["device_store_uuid"], "d");
        st.delete_book("A/T.epub").unwrap();
        let v: Value = serde_json::from_slice(&fs::read(dir.join(METADATA_FILE)).unwrap()).unwrap();
        assert_eq!(v.as_array().unwrap().len(), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn streams_a_large_file_and_keeps_quota() {
        struct Gen(u64);
        impl Read for Gen {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let n = (self.0 as usize).min(buf.len());
                buf[..n].fill(7);
                self.0 -= n as u64;
                Ok(n)
            }
        }
        let dir = std::env::temp_dir().join(format!("rosie-cal-big-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut st = DirStorage::new(&dir).unwrap().with_quota(100 << 20);
        let b = CalibreBook { lpath: "big.pdf".into(), metadata: Map::new() };
        let len = 40u64 << 20;
        st.store_book(&b, &mut Gen(len), len).unwrap();
        assert_eq!(fs::metadata(dir.join("big.pdf")).unwrap().len(), len);
        assert_eq!(st.free_space(), (100 << 20) - len);
        assert!(!dir.join("big.part").exists());
        let b2 = CalibreBook { lpath: "short.pdf".into(), metadata: Map::new() };
        assert!(st.store_book(&b2, &mut Gen(10), 20).is_err());
        assert!(!dir.join("short.pdf").exists() && !dir.join("short.part").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn free_space_is_counted_once_and_kept_up_to_date() {
        let dir = std::env::temp_dir().join(format!("rosie-cal-used-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut st = DirStorage::new(&dir).unwrap().with_quota(1000);
        let put = |st: &mut DirStorage, l: &str, n: usize| {
            let b = CalibreBook { lpath: l.into(), metadata: Map::new() };
            st.store_book(&b, &mut vec![1u8; n].as_slice(), n as u64).unwrap();
        };
        assert_eq!(st.free_space(), 1000);
        put(&mut st, "a.epub", 100);
        put(&mut st, "b.epub", 50);
        assert_eq!(st.free_space(), 850);
        put(&mut st, "a.epub", 30); // replaced
        assert_eq!(st.free_space(), 920);
        st.delete_book("b.epub").unwrap();
        assert_eq!(st.free_space(), 970);
        // The cache agrees with a fresh count of the files.
        assert_eq!(DirStorage::new(&dir).unwrap().with_quota(1000).free_space(), 970);
        let _ = fs::remove_dir_all(&dir);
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
