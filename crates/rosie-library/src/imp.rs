//! Implementation of `Library`: SQLite storage, scanning, queries.

mod calibredb;
mod cover;
mod heur;
mod index;
mod koreader;
mod meta;
mod more;
mod render;

use crate::*;
use index::{Job, Shared, COVER, KOREADER, META};
use meta::{CalEntry, CalMap};
use rusqlite::{params, Connection, Row};
use std::sync::Arc;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Db(e.to_string())
    }
}

pub(crate) struct Inner {
    config: Config,
    conn: Connection,
    /// More folders to scan (a mounted SD card).
    extra: Vec<PathBuf>,
    /// Folders whose books are not available now (an ejected SD card): not listed, not
    /// opened, and not forgotten by a scan.
    hidden: Vec<PathBuf>,
    /// The background queue, shared with the thread that works it.
    shared: Arc<Shared>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // The thread closes its database connection before the library is gone (USB drive
        // mode exports the storage right after).
        self.shared.stop();
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

const COLS: &str = "id, path, title, sort_title, authors, series, series_index, tags, language, format, \
                    cover_thumb, cover_hero, added, last_read, progress, status";

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS books (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    path TEXT NOT NULL UNIQUE,
    mtime INTEGER NOT NULL,
    size INTEGER NOT NULL,
    title TEXT NOT NULL,
    sort_title TEXT NOT NULL,
    authors TEXT NOT NULL DEFAULT '[]',
    series TEXT,
    series_index REAL,
    tags TEXT NOT NULL DEFAULT '[]',
    language TEXT,
    format TEXT NOT NULL,
    cover_thumb TEXT,
    cover_hero TEXT,
    added INTEGER NOT NULL,
    last_read INTEGER,
    progress REAL NOT NULL DEFAULT 0,
    status INTEGER NOT NULL DEFAULT 0,
    loc TEXT
);
";

fn now() -> Timestamp {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn format_str(f: Format) -> &'static str {
    match f {
        Format::Epub => "epub",
        Format::Pdf => "pdf",
        Format::Cbz => "cbz",
        Format::Fb2 => "fb2",
        Format::Fbz => "fbz",
        Format::Mobi => "mobi",
        Format::Azw3 => "azw3",
        Format::Cbr => "cbr",
        Format::Txt => "txt",
        Format::Html => "html",
        Format::Rtf => "rtf",
        Format::Docx => "docx",
        Format::Odt => "odt",
        Format::Djvu => "djvu",
    }
}

fn format_from(s: &str) -> Format {
    match s {
        "epub" => Format::Epub,
        "pdf" => Format::Pdf,
        "cbz" => Format::Cbz,
        "fb2" => Format::Fb2,
        "fbz" => Format::Fbz,
        "azw3" => Format::Azw3,
        "cbr" => Format::Cbr,
        "txt" => Format::Txt,
        "html" => Format::Html,
        "rtf" => Format::Rtf,
        "docx" => Format::Docx,
        "odt" => Format::Odt,
        "djvu" => Format::Djvu,
        _ => Format::Mobi,
    }
}

fn status_int(s: Status) -> i64 {
    match s {
        Status::New => 0,
        Status::Reading => 1,
        Status::Finished => 2,
    }
}

fn status_from(i: i64) -> Status {
    match i {
        1 => Status::Reading,
        2 => Status::Finished,
        _ => Status::New,
    }
}

fn json_list(s: &str) -> Vec<String> {
    serde_json::from_str(s).unwrap_or_default()
}

fn row_book(r: &Row) -> rusqlite::Result<Book> {
    let series: Option<String> = r.get(5)?;
    let thumb: Option<String> = r.get(10)?;
    let hero: Option<String> = r.get(11)?;
    Ok(Book {
        id: BookId(r.get(0)?),
        path: PathBuf::from(r.get::<_, String>(1)?),
        title: r.get(2)?,
        sort_title: r.get(3)?,
        authors: json_list(&r.get::<_, String>(4)?),
        series: series.map(|name| Series { name, index: r.get(6).ok().flatten() }),
        tags: json_list(&r.get::<_, String>(7)?),
        language: r.get(8)?,
        format: format_from(&r.get::<_, String>(9)?),
        cover_thumb: thumb.map(PathBuf::from),
        cover_hero: hero.map(PathBuf::from),
        added: r.get(12)?,
        last_read: r.get(13)?,
        progress: r.get::<_, f64>(14)? as f32,
        status: status_from(r.get(15)?),
    })
}

fn cmp_f64(a: Option<f64>, b: Option<f64>) -> Ordering {
    match (a, b) {
        (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn by_title(a: &Book, b: &Book) -> Ordering {
    a.sort_title.to_lowercase().cmp(&b.sort_title.to_lowercase()).then(a.id.cmp(&b.id))
}

fn groups<'a>(books: impl Iterator<Item = Vec<&'a str>>) -> Vec<Group> {
    let mut m: HashMap<&str, usize> = HashMap::new();
    for names in books {
        let uniq: HashSet<&str> = names.into_iter().collect();
        for n in uniq {
            *m.entry(n).or_default() += 1;
        }
    }
    let mut v: Vec<Group> = m.into_iter().map(|(name, count)| Group { name: name.to_string(), count }).collect();
    v.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.name.cmp(&b.name)));
    v
}

/// Case-insensitive order with runs of digits compared as numbers ("Vol 2" < "Vol 10").
fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(&b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().copied().filter(|c| c.is_ascii_digit()) {
                        s.push(c);
                        it.next();
                    }
                    s
                };
                let (m, n) = (take(&mut x), take(&mut y));
                let (mt, nt) = (m.trim_start_matches('0'), n.trim_start_matches('0'));
                let o = mt.len().cmp(&nt.len()).then_with(|| mt.cmp(nt));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                if c != d {
                    return c.cmp(&d);
                }
                x.next();
                y.next();
            }
        }
    }
}

struct Found {
    path: PathBuf,
    format: Format,
    mtime: i64,
    size: i64,
}

/// Folders that never hold books: system and recycle-bin folders (hidden ones, such as
/// `.Trash-1000`, `.calibre`, `.covers`, are skipped anyway).
const SYSTEM_DIRS: [&str; 4] = ["system volume information", "$recycle.bin", "lost.dir", "recycled"];

/// What a walk collects besides the books.
#[derive(Default)]
struct Walk {
    /// Folders (the root and those directly below it) holding Calibre's files.
    sidecars: Vec<PathBuf>,
    /// KOReader `.sdr` folders (not entered).
    sdr: HashSet<PathBuf>,
}

/// Lists book files below `dir`. Hidden, system and KOReader folders are not entered,
/// files of other kinds are passed over quietly.
fn walk(dir: &Path, depth: usize, skip: &[&Path], out: &mut Vec<Found>, w: &mut Walk) -> std::io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let Ok(e) = e else { continue };
        let name = e.file_name();
        let lname = name.to_string_lossy().to_lowercase();
        if lname.starts_with('.') {
            continue;
        }
        let path = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if lname.ends_with(".sdr") {
                w.sdr.insert(path);
            } else if !SYSTEM_DIRS.contains(&lname.as_str()) && !skip.iter().any(|s| path == *s) && depth < 32 {
                let _ = walk(&path, depth + 1, skip, out, w);
            }
        } else if let Some(format) = Format::from_path(&path) {
            let Ok(md) = std::fs::metadata(&path) else { continue };
            if !md.is_file() {
                continue;
            }
            let mtime = md
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            out.push(Found { path, format, mtime, size: md.len() as i64 });
        } else if depth <= 1 && index::CALIBRE_FILES.iter().any(|f| name == *f) && !w.sidecars.iter().any(|d| d == dir) {
            w.sidecars.push(dir.to_path_buf());
        }
    }
    Ok(())
}

/// Calibre's entry for a path (tolerant of case and accents): the root's file first,
/// then a sub-folder's. Returns the path Calibre recorded with it.
fn lookup<'a>(maps: &'a [(PathBuf, Arc<CalMap>)], path: &Path) -> Option<(&'a Path, &'a CalEntry)> {
    maps.iter().find_map(|(_, m)| m.get(path))
}

/// Matches books no path matched to entries whose own file is not on the card (moved or
/// renamed after Calibre sent them): by file name, else by size and extension; only where
/// exactly one candidate fits. `cal` is per found book, filled in place.
fn match_stale<'a>(maps: &'a [(PathBuf, Arc<CalMap>)], found: &[&Found], cal: &mut [Option<(&'a Path, &'a CalEntry)>], present: &HashSet<String>) {
    if cal.iter().all(|c| c.is_some()) {
        return;
    }
    let claimed: HashSet<&Path> = cal.iter().flatten().map(|(k, _)| *k).collect();
    let stale: Vec<(&Path, &CalEntry)> = maps
        .iter()
        .flat_map(|(_, m)| m.iter())
        .filter(|(k, _)| !claimed.contains(k) && !present.contains(&meta::fold(&k.to_string_lossy())))
        .collect();
    if stale.is_empty() {
        return;
    }
    let name = |p: &Path| p.file_name().map(|n| meta::fold(&n.to_string_lossy())).unwrap_or_default();
    let ext = |p: &Path| p.extension().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let mut used: HashSet<&Path> = HashSet::new();
    for (i, f) in found.iter().enumerate() {
        if cal[i].is_some() {
            continue;
        }
        let by_name: Vec<_> = stale.iter().filter(|(k, _)| !used.contains(k) && name(k) == name(&f.path)).collect();
        let pick = if by_name.len() == 1 {
            Some(*by_name[0])
        } else {
            let by_size: Vec<_> = stale
                .iter()
                .filter(|(k, e)| !used.contains(k) && e.size == Some(f.size as u64) && f.size > 0 && ext(k) == ext(&f.path))
                .collect();
            (by_size.len() == 1).then(|| *by_size[0])
        };
        if let Some((k, e)) = pick {
            used.insert(k);
            cal[i] = Some((k, e));
        }
    }
}

/// Title, authors, ... before the book file is read: Calibre's, else the file and folder
/// names'.
fn provisional(root: &Path, path: &Path, format: Format, cal: Option<&CalEntry>, level: Option<heur::Layout>) -> meta::Meta {
    let mut m = cal.map(|c| c.meta.clone()).unwrap_or_default();
    if !cal.is_some_and(|c| c.complete()) {
        m.fill_from(heur::guess(root, path, format, level));
    }
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let title = m.title.take().unwrap_or(stem);
    if m.sort_title.is_none() {
        m.sort_title = Some(meta::derive_sort_title(&title));
    }
    m.title = Some(title);
    m
}

impl Inner {
    pub fn open(config: Config) -> Result<Inner> {
        if let Some(p) = config.db_path.parent() {
            std::fs::create_dir_all(p)?;
        }
        let conn = index::open_conn(&config.db_path)?;
        let _: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        let ver: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if ver < 1 {
            conn.execute_batch(SCHEMA)?;
            conn.execute_batch("PRAGMA user_version = 1;")?;
        }
        if ver < 2 {
            // Background indexing: what is still to be read per book (index::META, COVER),
            // and the metadata.calibre files the last scan saw.
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE books ADD COLUMN pending INTEGER NOT NULL DEFAULT 0;
                 CREATE TABLE IF NOT EXISTS sidecars (dir TEXT PRIMARY KEY, stamp TEXT NOT NULL);
                 PRAGMA user_version = 2;
                 COMMIT;",
            )?;
        }
        if ver < 3 {
            // KOReader sidecar stamp last read for the book.
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE books ADD COLUMN ko TEXT;
                 PRAGMA user_version = 3;
                 COMMIT;",
            )?;
        }
        Ok(Inner { config, conn, extra: Vec::new(), hidden: Vec::new(), shared: Arc::new(Shared::new()), worker: None })
    }

    /// Applies Calibre's fields to an unchanged book; true when anything differed.
    fn apply_calibre_update(tx: &Connection, id: i64, m: &meta::Meta) -> Result<bool> {
        let authors = (!m.authors.is_empty()).then(|| serde_json::to_string(&m.authors).unwrap_or_default());
        let tags = (!m.tags.is_empty()).then(|| serde_json::to_string(&m.tags).unwrap_or_default());
        let n = tx.execute(
            "UPDATE books SET title=COALESCE(?1,title), sort_title=COALESCE(?2,sort_title), authors=COALESCE(?3,authors), \
             series=COALESCE(?4,series), series_index=CASE WHEN ?4 IS NULL THEN series_index ELSE ?5 END, tags=COALESCE(?6,tags) \
             WHERE id=?7 AND (title IS NOT COALESCE(?1,title) OR sort_title IS NOT COALESCE(?2,sort_title) \
             OR authors IS NOT COALESCE(?3,authors) OR series IS NOT COALESCE(?4,series) \
             OR (?4 IS NOT NULL AND series_index IS NOT ?5) OR tags IS NOT COALESCE(?6,tags))",
            params![m.title, m.sort_title, authors, m.series, m.series_index, tags, id],
        )?;
        Ok(n > 0)
    }

    pub fn set_sources(&mut self, extra: Vec<PathBuf>, hidden: Vec<PathBuf>) {
        self.shared.forget_below(&hidden);
        self.extra = extra;
        self.hidden = hidden;
    }

    fn is_hidden(&self, p: &Path) -> bool {
        self.hidden.iter().any(|h| p.starts_with(h))
    }

    fn ctx(&self) -> index::Ctx {
        index::Ctx { thumbs_dir: self.config.thumbs_dir.clone(), sizes: self.config.thumbs }
    }

    pub fn scan(&mut self) -> Result<ScanReport> {
        let mut rep = self.phase1()?;
        let ctx = self.ctx();
        rep.failed = index::run_here(&self.shared, &mut self.conn, &ctx)?;
        Ok(rep)
    }

    pub fn scan_background(&mut self) -> Result<ScanReport> {
        let rep = self.phase1()?;
        if self.worker.is_none() && self.shared.queue.lock().unwrap().progress().is_some() {
            let (shared, db, ctx) = (self.shared.clone(), self.config.db_path.clone(), self.ctx());
            self.worker = Some(
                std::thread::Builder::new()
                    .name("rosie-index".into())
                    .spawn(move || index::run(shared, db, ctx))?,
            );
        }
        self.shared.notify();
        Ok(rep)
    }

    pub fn indexing(&self) -> Option<Indexing> {
        self.shared.queue.lock().unwrap().progress().map(|(done, total)| Indexing { done, total })
    }

    pub fn take_updated(&mut self) -> Vec<BookId> {
        let mut v = std::mem::take(&mut *self.shared.updated.lock().unwrap());
        v.sort_unstable();
        v.dedup();
        v.into_iter().map(BookId).collect()
    }

    pub fn want_cover(&self, id: BookId) {
        self.shared.front(id.0)
    }

    pub fn hold_background(&self, d: std::time::Duration) {
        self.shared.hold(d)
    }

    /// Phase 1: lists the files and brings the database in line in one transaction (no
    /// book file is opened), then queues the books with work left.
    fn phase1(&mut self) -> Result<ScanReport> {
        let mut found = Vec::new();
        let mut sidecars: Vec<(PathBuf, PathBuf)> = Vec::new(); // (root, dir)
        let mut skip: Vec<&Path> = self.config.exclude.iter().map(|p| p.as_path()).collect();
        skip.push(&self.config.thumbs_dir);
        let mut roots: Vec<PathBuf> = vec![self.config.books_dir.clone()];
        let mut w = Walk::default();
        walk(&self.config.books_dir, 0, &skip, &mut found, &mut w)?;
        sidecars.extend(w.sidecars.drain(..).map(|d| (self.config.books_dir.clone(), d)));
        // Extra roots: one that cannot be read (a card being removed) keeps its books known.
        let mut unreadable: Vec<PathBuf> = Vec::new();
        for root in &self.extra {
            if walk(root, 0, &skip, &mut found, &mut w).is_err() {
                unreadable.push(root.clone());
            } else {
                roots.push(root.clone());
            }
            sidecars.extend(w.sidecars.drain(..).map(|d| (root.clone(), d)));
        }
        // Folders holding one book (in one or more formats): their metadata.opf and
        // cover.jpg are that book's.
        let mut per_dir: HashMap<PathBuf, HashSet<String>> = HashMap::new();
        for f in &found {
            let stem = f.path.file_stem().map(|s| meta::fold(&s.to_string_lossy())).unwrap_or_default();
            per_dir.entry(f.path.parent().map(|p| p.to_path_buf()).unwrap_or_default()).or_default().insert(stem);
        }
        // id, mtime, size, never opened in Rosie, KOReader stamp read
        let mut existing: HashMap<String, (i64, i64, i64, bool, Option<String>)> = HashMap::new();
        {
            let mut st = self.conn.prepare(
                "SELECT path, id, mtime, size, (last_read IS NULL AND loc IS NULL AND status=0), ko FROM books",
            )?;
            for r in st.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))
            })? {
                let (p, v) = r?;
                existing.insert(p, v);
            }
        }
        let root_of = |p: &Path| -> PathBuf {
            roots.iter().rev().find(|r| p.starts_with(r)).cloned().unwrap_or_else(|| self.config.books_dir.clone())
        };
        // Calibre's files: parsed (or taken from the cache) only for a root where they
        // changed since the last scan or that has new or changed books.
        let recorded: HashMap<String, String> = {
            let mut st = self.conn.prepare("SELECT dir, stamp FROM sidecars")?;
            let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
            v
        };
        let stamps: Vec<(PathBuf, PathBuf, Option<String>)> =
            sidecars.iter().map(|(r, d)| (r.clone(), d.clone(), index::sidecar_stamp(d))).collect();
        let fresh = |f: &Found| !matches!(existing.get(&*f.path.to_string_lossy()), Some(&(_, mt, sz, _, _)) if mt == f.mtime && sz == f.size);
        let mut changed_roots: Vec<PathBuf> = Vec::new();
        for (r, d, st) in &stamps {
            if st.is_none() || recorded.get(&*d.to_string_lossy()) != st.as_ref() {
                changed_roots.push(r.clone());
            }
        }
        for f in found.iter().filter(|f| fresh(f)) {
            changed_roots.push(root_of(&f.path));
        }
        changed_roots.sort();
        changed_roots.dedup();
        let mut maps: HashMap<PathBuf, Vec<(PathBuf, Arc<CalMap>)>> = HashMap::new();
        {
            let mut cache = self.shared.calibre.lock().unwrap();
            for r in &changed_roots {
                // The root's own file first: it wins over a sub-folder's.
                let mut dirs: Vec<&PathBuf> = sidecars.iter().filter(|(rr, _)| rr == r).map(|(_, d)| d).collect();
                dirs.sort_by_key(|d| *d != r);
                let v = dirs.into_iter().filter_map(|d| cache.get(d).map(|m| (d.clone(), m))).collect();
                maps.insert(r.clone(), v);
            }
        }
        // Calibre's entry per found book: by path (tolerantly), then stale entries by
        // name or size; and per root the folder level that names authors, learned from
        // Calibre's entries, for the books it does not describe.
        let mut cal: Vec<Option<(&Path, &CalEntry)>> = Vec::with_capacity(found.len());
        let mut levels: HashMap<PathBuf, Option<heur::Layout>> = HashMap::new();
        {
            let mut by_root: HashMap<PathBuf, Vec<usize>> = HashMap::new();
            for (i, f) in found.iter().enumerate() {
                let root = root_of(&f.path);
                cal.push(maps.get(&root).and_then(|m| lookup(m, &f.path)));
                by_root.entry(root).or_default().push(i);
            }
            for (root, idx) in by_root {
                let Some(m) = maps.get(&root) else { continue };
                let present: HashSet<String> = idx.iter().map(|&i| meta::fold(&found[i].path.to_string_lossy())).collect();
                let fs: Vec<&Found> = idx.iter().map(|&i| &found[i]).collect();
                let mut sub: Vec<Option<(&Path, &CalEntry)>> = idx.iter().map(|&i| cal[i]).collect();
                match_stale(m, &fs, &mut sub, &present);
                for (k, &i) in idx.iter().enumerate() {
                    cal[i] = sub[k];
                }
                let samples = m
                    .iter()
                    .flat_map(|(_, mm)| mm.iter())
                    .map(|(k, e)| (heur::folders_up(&root, k), e.meta.authors.as_slice()));
                let level = heur::learn_author_level(samples);
                levels.insert(root, level);
            }
        }
        let mut rep = ScanReport::default();
        let mut seen = HashSet::new();
        // id -> (found index, sole, recorded path when matched by a fallback)
        let mut queued: HashMap<i64, (usize, bool, Option<PathBuf>)> = HashMap::new();
        let t = now();
        let tx = self.conn.transaction()?;
        for (i, f) in found.iter().enumerate() {
            let key = f.path.to_string_lossy().into_owned();
            seen.insert(key.clone());
            let root = root_of(&f.path);
            let level = levels.get(&root).copied().flatten();
            let (cal_key, cal) = match cal[i] {
                Some((k, e)) => ((k != f.path).then(|| k.to_path_buf()), Some(e)),
                None => (None, None),
            };
            let sole = per_dir.get(f.path.parent().unwrap_or(Path::new(""))).is_some_and(|s| s.len() == 1);
            let need = COVER | if cal.is_some_and(|c| c.complete()) { 0 } else { META };
            // A KOReader sidecar, for a book never opened in Rosie, read once per change.
            let ko_dir = f.path.file_name().map(|n| f.path.with_file_name(koreader::sdr_name(&n.to_string_lossy())));
            let ko_want = |never: bool, seen_stamp: &Option<String>| -> i64 {
                if !never || !ko_dir.as_ref().is_some_and(|d| w.sdr.contains(d)) {
                    return 0;
                }
                let now = koreader::sidecar_file(&f.path).and_then(|p| index::stamp(&p)).map(index::stamp_str);
                if now.is_some() && now != *seen_stamp { KOREADER } else { 0 }
            };
            match existing.get(&key) {
                Some((id, mt, sz, never, ko)) if *mt == f.mtime && *sz == f.size => {
                    let id = *id;
                    // The file is as before, but Calibre may have changed its metadata
                    // (SEND_BOOK_METADATA rewrites `metadata.calibre`, not the book).
                    let upd = match cal {
                        Some(c) => Self::apply_calibre_update(&tx, id, &c.meta)?,
                        None => false,
                    };
                    if upd { rep.updated += 1 } else { rep.unchanged += 1 }
                    let k = ko_want(*never, ko);
                    if k != 0 {
                        tx.execute("UPDATE books SET pending=pending | ? WHERE id=?", params![k, id])?;
                    }
                    queued.insert(id, (i, sole, cal_key));
                }
                Some((id, _, _, never, ko)) => {
                    let id = *id;
                    // Changed file: the old title and cover stay until phase 2 has read it.
                    let need = need | ko_want(*never, ko);
                    tx.execute("UPDATE books SET mtime=?, size=?, format=?, pending=? WHERE id=?", params![f.mtime, f.size, format_str(f.format), need, id])?;
                    if let Some(c) = cal {
                        Self::apply_calibre_update(&tx, id, &c.meta)?;
                    }
                    rep.updated += 1;
                    queued.insert(id, (i, sole, cal_key));
                }
                None => {
                    let m = provisional(&root, &f.path, f.format, cal, level);
                    let need = need | ko_want(true, &None);
                    let authors = serde_json::to_string(&m.authors).unwrap_or_else(|_| "[]".into());
                    let tags = serde_json::to_string(&m.tags).unwrap_or_else(|_| "[]".into());
                    tx.execute(
                        "INSERT INTO books (path, mtime, size, title, sort_title, authors, series, series_index, \
                         tags, language, format, added, pending) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)",
                        params![key, f.mtime, f.size, m.title, m.sort_title, authors, m.series, m.series_index,
                                tags, m.language, format_str(f.format), t, need],
                    )?;
                    rep.added += 1;
                    queued.insert(tx.last_insert_rowid(), (i, sole, cal_key));
                }
            }
        }
        let mut gone = Vec::new();
        for (p, (id, ..)) in &existing {
            let path = Path::new(p);
            if !seen.contains(p) && !self.hidden.iter().any(|h| path.starts_with(h)) && !unreadable.iter().any(|u| path.starts_with(u)) {
                tx.execute("DELETE FROM books WHERE id=?", [id])?;
                gone.push(*id);
                rep.removed += 1;
            }
        }
        for (_, d, st) in &stamps {
            if let Some(st) = st {
                tx.execute("INSERT OR REPLACE INTO sidecars (dir, stamp) VALUES (?, ?)", params![d.to_string_lossy(), st])?;
            }
        }
        // The books with work left, in the order they were found.
        let mut jobs = Vec::new();
        {
            let mut st = tx.prepare("SELECT id, pending FROM books WHERE pending != 0")?;
            for r in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))? {
                let (id, need) = r?;
                if let Some((i, sole, cal_key)) = queued.get(&id) {
                    let f = &found[*i];
                    let root = root_of(&f.path);
                    let level = levels.get(&root).copied().flatten();
                    jobs.push((*i, Job { id, path: f.path.clone(), format: f.format, mtime: f.mtime, size: f.size, need, root, sole: *sole, cal_key: cal_key.clone(), level }));
                }
            }
        }
        tx.commit()?;
        for id in gone {
            cover::remove_thumbs(&self.config.thumbs_dir, id);
        }
        let _ = self.conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()));
        jobs.sort_by_key(|(i, _)| *i);
        self.shared.refill(jobs.into_iter().map(|(_, j)| j).collect());
        Ok(rep)
    }

    fn load_all(&self) -> Result<Vec<Book>> {
        let mut st = self.conn.prepare(&format!("SELECT {COLS} FROM books"))?;
        let mut v = st.query_map([], row_book)?.collect::<rusqlite::Result<Vec<_>>>()?;
        v.retain(|b| !self.is_hidden(&b.path));
        Ok(v)
    }

    pub fn book(&self, id: BookId) -> Result<Book> {
        self.conn
            .query_row(&format!("SELECT {COLS} FROM books WHERE id=?"), [id.0], row_book)
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Error::NotFound(id),
                e => e.into(),
            })
            .and_then(|b| if self.is_hidden(&b.path) { Err(Error::NotFound(id)) } else { Ok(b) })
    }

    pub fn continue_reading(&self, limit: usize) -> Result<Vec<Book>> {
        let mut v: Vec<Book> = self.load_all()?.into_iter().filter(|b| b.status == Status::Reading).collect();
        v.sort_by(|a, b| b.last_read.cmp(&a.last_read).then(b.id.cmp(&a.id)));
        v.truncate(limit);
        Ok(v)
    }

    pub fn recently_added(&self, limit: usize) -> Result<Vec<Book>> {
        let mut v = self.load_all()?;
        v.sort_by(|a, b| b.added.cmp(&a.added).then(b.id.cmp(&a.id)));
        v.truncate(limit);
        Ok(v)
    }

    pub fn all(&self, sort: Sort) -> Result<Vec<Book>> {
        let mut v = self.load_all()?;
        match sort {
            Sort::Recent => v.sort_by(|a, b| {
                // last_read desc with None last, then added desc
                b.last_read.is_some().cmp(&a.last_read.is_some())
                    .then(b.last_read.cmp(&a.last_read))
                    .then(b.added.cmp(&a.added))
                    .then(a.id.cmp(&b.id))
            }),
            Sort::Title => v.sort_by(by_title),
            Sort::Added => v.sort_by(|a, b| b.added.cmp(&a.added).then(a.id.cmp(&b.id))),
            Sort::Author => v.sort_by(|a, b| {
                let key = |x: &Book| x.authors.first().map(|s| s.to_lowercase());
                let (ka, kb) = (key(a), key(b));
                ka.is_none().cmp(&kb.is_none())
                    .then(ka.cmp(&kb))
                    .then_with(|| {
                        let sn = |x: &Book| x.series.as_ref().map(|s| s.name.to_lowercase());
                        let (sa, sb) = (sn(a), sn(b));
                        sa.is_none().cmp(&sb.is_none()).then(sa.cmp(&sb)).then_with(|| {
                            cmp_f64(a.series.as_ref().and_then(|s| s.index), b.series.as_ref().and_then(|s| s.index))
                        })
                    })
                    .then_with(|| by_title(a, b))
            }),
        }
        Ok(v)
    }

    pub fn authors(&self) -> Result<Vec<Group>> {
        let all = self.load_all()?;
        Ok(groups(all.iter().map(|b| b.authors.iter().map(|s| s.as_str()).collect())))
    }

    pub fn by_author(&self, author: &str) -> Result<Vec<Book>> {
        let mut v: Vec<Book> = self.load_all()?.into_iter().filter(|b| b.authors.iter().any(|a| a == author)).collect();
        v.sort_by(by_title);
        Ok(v)
    }

    pub fn series(&self) -> Result<Vec<Group>> {
        let all = self.load_all()?;
        Ok(groups(all.iter().map(|b| b.series.iter().map(|s| s.name.as_str()).collect())))
    }

    pub fn by_series(&self, series: &str) -> Result<Vec<Book>> {
        let mut v: Vec<Book> =
            self.load_all()?.into_iter().filter(|b| b.series.as_ref().map_or(false, |s| s.name == series)).collect();
        v.sort_by(|a, b| {
            cmp_f64(a.series.as_ref().and_then(|s| s.index), b.series.as_ref().and_then(|s| s.index))
                .then_with(|| by_title(a, b))
        });
        Ok(v)
    }

    pub fn tags(&self) -> Result<Vec<Group>> {
        let all = self.load_all()?;
        Ok(groups(all.iter().map(|b| b.tags.iter().map(|s| s.as_str()).collect())))
    }

    pub fn by_tag(&self, tag: &str) -> Result<Vec<Book>> {
        let mut v: Vec<Book> = self.load_all()?.into_iter().filter(|b| b.tags.iter().any(|t| t == tag)).collect();
        v.sort_by(by_title);
        Ok(v)
    }

    pub fn folder(&self, dir: Option<&Path>) -> Result<Folder> {
        let all = self.load_all()?;
        let dir: Option<PathBuf> = match dir {
            Some(d) => Some(d.to_path_buf()),
            None => {
                let mut roots: Vec<PathBuf> = std::iter::once(self.config.books_dir.clone())
                    .chain(self.extra.iter().cloned())
                    .filter(|r| !self.is_hidden(r))
                    .collect();
                roots.dedup();
                let used: Vec<PathBuf> = roots.into_iter().filter(|r| all.iter().any(|b| b.path.starts_with(r))).collect();
                if used.len() == 1 {
                    used.into_iter().next()
                } else {
                    let folders = used
                        .into_iter()
                        .map(|r| FolderEntry {
                            name: r.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| r.to_string_lossy().into_owned()),
                            count: all.iter().filter(|b| b.path.starts_with(&r)).count(),
                            path: r,
                        })
                        .collect();
                    return Ok(Folder { path: None, folders, books: Vec::new() });
                }
            }
        };
        let Some(dir) = dir else { return Ok(Folder { path: None, folders: Vec::new(), books: Vec::new() }) };
        let mut subs: HashMap<String, usize> = HashMap::new();
        let mut books = Vec::new();
        for b in all {
            let Ok(rel) = b.path.strip_prefix(&dir) else { continue };
            let mut comps = rel.components();
            let first = comps.next().map(|c| c.as_os_str().to_string_lossy().into_owned());
            match (first, comps.next()) {
                (Some(_), None) => books.push(b),
                (Some(f), Some(_)) => *subs.entry(f).or_default() += 1,
                _ => {}
            }
        }
        let mut folders: Vec<FolderEntry> =
            subs.into_iter().map(|(name, count)| FolderEntry { path: dir.join(&name), name, count }).collect();
        folders.sort_by(|a, b| natural_cmp(&a.name, &b.name));
        let fname = |b: &Book| b.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        books.sort_by(|a, b| natural_cmp(&fname(a), &fname(b)).then(a.id.cmp(&b.id)));
        Ok(Folder { path: Some(dir), folders, books })
    }

    pub fn search(&self, query: &str) -> Result<Vec<Book>> {
        let q = query.to_lowercase();
        let hit = |s: &str| s.to_lowercase().contains(&q);
        let mut v: Vec<Book> = self
            .load_all()?
            .into_iter()
            .filter(|b| {
                hit(&b.title)
                    || b.authors.iter().any(|a| hit(a))
                    || b.series.as_ref().map_or(false, |s| hit(&s.name))
                    || b.tags.iter().any(|t| hit(t))
            })
            .collect();
        v.sort_by(by_title);
        Ok(v)
    }

    pub fn set_progress(&mut self, id: BookId, progress: f32, location: &str) -> Result<()> {
        let p = if progress.is_nan() { 0.0 } else { progress.clamp(0.0, 1.0) };
        let status = if p >= 0.999 { Status::Finished } else { Status::Reading };
        let n = self.conn.execute(
            "UPDATE books SET progress=?, loc=?, last_read=?, status=? WHERE id=?",
            params![p as f64, location, now(), status_int(status), id.0],
        )?;
        if n == 0 { Err(Error::NotFound(id)) } else { Ok(()) }
    }

    pub fn location(&self, id: BookId) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT loc FROM books WHERE id=?", [id.0], |r| r.get(0))
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Error::NotFound(id),
                e => e.into(),
            })
    }

    pub fn set_status(&mut self, id: BookId, status: Status) -> Result<()> {
        let n = self.conn.execute("UPDATE books SET status=? WHERE id=?", params![status_int(status), id.0])?;
        if n == 0 { Err(Error::NotFound(id)) } else { Ok(()) }
    }
}
