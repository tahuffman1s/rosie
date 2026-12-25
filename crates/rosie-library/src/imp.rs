//! Implementation of `Library`: SQLite storage, scanning, queries.

mod calibredb;
pub(crate) mod cio;
mod zipdir;
mod cover;
mod heur;
mod index;
mod filter;
mod koreader;
mod list;
mod manage;
mod meta;
mod more;
mod render;

use crate::*;
use index::{Job, Shared, COVER, KOREADER, META};
use list::{Found, Lister};
use meta::{CalEntry, CalMap};
use rusqlite::{params, Connection, Row};
use std::sync::atomic::{AtomicBool, Ordering as AtOrd};
use std::sync::Arc;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) fn walk_counters() -> (u64, u64) {
    (list::DIRS_READ.load(AtOrd::Relaxed), list::FILES_STATTED.load(AtOrd::Relaxed))
}

pub(crate) fn test_gate(root: &Path, closed: bool) {
    list::set_gate(root, closed)
}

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
    /// The background queue, shared with the threads that work it.
    shared: Arc<Shared>,
    /// The running (or last) background listing: its cancel flag and thread.
    listing: Option<(Arc<AtomicBool>, std::thread::JoinHandle<()>)>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // The threads close their database connections before the library is gone (USB
        // drive mode exports the storage right after).
        self.stop_listing();
        self.shared.join_worker();
    }
}

const COLS: &str = "id, path, title, sort_title, authors, series, series_index, tags, language, format, \
                    cover_thumb, cover_hero, added, last_read, progress, status";

/// SQL: a book the views list (see `Inner::open`, schema version 4).
const VISIBLE: &str = "(hidden = 2 OR (hidden = 0 AND junk = 0))";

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

/// What a listing needs from the library, owned so it can run on its own thread.
#[derive(Clone)]
struct Sources {
    books_dir: PathBuf,
    exclude: Vec<PathBuf>,
    thumbs_dir: PathBuf,
    extra: Vec<PathBuf>,
    hidden: Vec<PathBuf>,
    volume: Option<PathBuf>,
}

/// `p` is on the storage but outside the books folder and every extra source
/// (`Config::volume`): set aside.
fn set_aside(volume: Option<&Path>, books_dir: &Path, extra: &[PathBuf], p: &Path) -> bool {
    volume.is_some_and(|v| p.starts_with(v)) && !p.starts_with(books_dir) && !extra.iter().any(|e| p.starts_with(e))
}

impl Sources {
    /// The library root holding `p` (the last one listed wins, as for a nested card).
    fn root_of(&self, p: &Path) -> &Path {
        self.extra.iter().rev().chain(std::iter::once(&self.books_dir)).find(|r| p.starts_with(r)).unwrap_or(&self.books_dir)
    }
}

/// A book row as the last scan left it.
struct Ex {
    id: i64,
    mtime: i64,
    size: i64,
    /// Never opened in Rosie.
    never: bool,
    /// KOReader stamp read.
    ko: Option<String>,
    junk: bool,
    hidden: i64,
}

/// The books of a progressive listing, inserted as soon as they are found (title and
/// authors from the file name: Calibre's files are parsed at the end of the walk).
fn insert_batch(conn: &mut Connection, src: &Sources, new: &[Found], known: &HashSet<String>, added: &mut HashSet<String>, shared: &Shared) -> Result<()> {
    let tx = conn.transaction()?;
    let (t, mut visible) = (now(), false);
    let mut keys = Vec::new();
    {
        let mut st = tx.prepare_cached(
            "INSERT OR IGNORE INTO books (path, mtime, size, title, sort_title, authors, series, series_index, \
             tags, language, format, added, pending, junk) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        )?;
        for f in new {
            let key = f.path.to_string_lossy();
            if known.contains(&*key) {
                continue;
            }
            let m = provisional(src.root_of(&f.path), &f.path, f.format, None, None);
            let authors = serde_json::to_string(&m.authors).unwrap_or_else(|_| "[]".into());
            let tags = serde_json::to_string(&m.tags).unwrap_or_else(|_| "[]".into());
            let need = if f.junk { 0 } else { COVER | META };
            st.execute(params![key, f.mtime, f.size, m.title, m.sort_title, authors, m.series, m.series_index, tags, m.language, format_str(f.format), t, need, f.junk])?;
            visible |= !f.junk;
            keys.push(key.into_owned());
        }
    }
    tx.commit()?;
    added.extend(keys);
    if visible {
        shared.changed.store(true, AtOrd::Relaxed);
    }
    Ok(())
}

/// Phase 1: lists the files and brings the database in line, in short transactions (no
/// book file is opened), then queues the books with work left. With `progressive` the
/// new books are inserted while the walk goes (`insert_batch`); the rest (changes,
/// Calibre's metadata, forgetting vanished books) happens after a complete walk only.
/// `Ok(None)`: `abort` cut it short, nothing was forgotten.
fn phase1(conn: &mut Connection, src: &Sources, shared: &Shared, abort: &(dyn Fn() -> bool + Sync), progressive: bool) -> Result<Option<ScanReport>> {
    let mut sidecars: Vec<(PathBuf, PathBuf)> = Vec::new(); // (root, dir)
    let mut skip: Vec<&Path> = src.exclude.iter().map(|p| p.as_path()).collect();
    skip.push(&src.thumbs_dir);
    let mut roots: Vec<PathBuf> = vec![src.books_dir.clone()];
    let mut unreadable: Vec<PathBuf> = Vec::new();
    let mut batch_added: HashSet<String> = HashSet::new();
    let known: HashSet<String> = if progressive {
        let mut st = conn.prepare("SELECT path FROM books")?;
        let v = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        v
    } else {
        HashSet::new()
    };
    let (found, w) = {
        let mut cb = |new: &[Found], total: usize| {
            shared.set_listing(Some(total));
            if let Err(e) = insert_batch(conn, src, new, &known, &mut batch_added, shared) {
                eprintln!("rosie: library: listing: {e}");
            }
        };
        let mut lister = Lister::new(&skip, abort, if progressive { Some(&mut cb) } else { None });
        lister.walk_root(&src.books_dir)?;
        sidecars.extend(lister.w.sidecars.drain(..).map(|d| (src.books_dir.clone(), d)));
        // Extra roots: one that cannot be read (a card being removed) keeps its books known.
        for root in &src.extra {
            if lister.aborted {
                break;
            }
            if lister.walk_root(root).is_err() {
                unreadable.push(root.clone());
            } else {
                roots.push(root.clone());
            }
            sidecars.extend(lister.w.sidecars.drain(..).map(|d| (root.clone(), d)));
        }
        if lister.aborted {
            return Ok(None);
        }
        (lister.found, lister.w)
    };
    // Folders holding one book (in one or more formats): their metadata.opf and
    // cover.jpg are that book's.
    let mut per_dir: HashMap<PathBuf, HashSet<String>> = HashMap::new();
    for f in &found {
        let stem = f.path.file_stem().map(|s| meta::fold(&s.to_string_lossy())).unwrap_or_default();
        per_dir.entry(f.path.parent().map(|p| p.to_path_buf()).unwrap_or_default()).or_default().insert(stem);
    }
    let mut existing: HashMap<String, Ex> = HashMap::new();
    {
        let mut st = conn.prepare(
            "SELECT path, id, mtime, size, (last_read IS NULL AND loc IS NULL AND status=0), ko, junk, hidden FROM books",
        )?;
        for r in st.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, Ex { id: r.get(1)?, mtime: r.get(2)?, size: r.get(3)?, never: r.get(4)?, ko: r.get(5)?, junk: r.get(6)?, hidden: r.get(7)? }))
        })? {
            let (p, v) = r?;
            existing.insert(p, v);
        }
    }
    let root_of = |p: &Path| -> PathBuf {
        roots.iter().rev().find(|r| p.starts_with(r)).cloned().unwrap_or_else(|| src.books_dir.clone())
    };
    // Calibre's files: parsed (or taken from the cache) only for a root where they
    // changed since the last scan or that has new or changed books.
    let recorded: HashMap<String, String> = {
        let mut st = conn.prepare("SELECT dir, stamp FROM sidecars")?;
        let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        v
    };
    let stamps: Vec<(PathBuf, PathBuf, Option<String>)> =
        sidecars.iter().map(|(r, d)| (r.clone(), d.clone(), index::sidecar_stamp(d))).collect();
    let fresh = |f: &Found| !matches!(existing.get(&*f.path.to_string_lossy()), Some(e) if e.mtime == f.mtime && e.size == f.size);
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
        let mut cache = shared.calibre.lock().unwrap();
        for r in &changed_roots {
            // The root's own file first: it wins over a sub-folder's.
            let mut dirs: Vec<&PathBuf> = sidecars.iter().filter(|(rr, _)| rr == r).map(|(_, d)| d).collect();
            dirs.sort_by_key(|d| *d != r);
            let v = dirs.into_iter().filter_map(|d| cache.get(d).map(|m| (d.clone(), m))).collect();
            maps.insert(r.clone(), v);
            if abort() {
                return Ok(None);
            }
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
    let mut flipped = false;
    // id -> (found index, sole, recorded path when matched by a fallback)
    let mut queued: HashMap<i64, (usize, bool, Option<PathBuf>)> = HashMap::new();
    let t = now();
    // The work a book needs only while it shows (or the user hid or showed it by hand):
    // decided in SQL on the live row, the user may have changed it since `existing`.
    const PENDING: &str = "CASE WHEN hidden != 0 OR ?1 = 0 THEN ?2 ELSE 0 END";
    const CHUNK: usize = 400;
    for (c, chunk) in found.chunks(CHUNK).enumerate() {
        if abort() {
            return Ok(None);
        }
        // Short transactions: the UI writes (reading progress) between them.
        let tx = conn.transaction()?;
        for (k, f) in chunk.iter().enumerate() {
            let i = c * CHUNK + k;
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
                if f.junk || !never || !ko_dir.as_ref().is_some_and(|d| w.sdr.contains(d)) {
                    return 0;
                }
                let now = koreader::sidecar_file(&f.path).and_then(|p| index::stamp(&p)).map(index::stamp_str);
                if now.is_some() && now != *seen_stamp { KOREADER } else { 0 }
            };
            let ex = existing.get(&key);
            // Filtered books and books the user shows or hides are all "books"; those the
            // filter holds back (and nobody asked for) are not counted.
            let counted = !f.junk || ex.is_some_and(|e| e.hidden != 0);
            if batch_added.contains(&key) {
                // Inserted by the progressive listing from the file name alone.
                // (Gone from the table: the user deleted it meanwhile.)
                let Some(ex) = ex else { continue };
                let m = provisional(&root, &f.path, f.format, cal, level);
                let authors = serde_json::to_string(&m.authors).unwrap_or_else(|_| "[]".into());
                let tags = serde_json::to_string(&m.tags).unwrap_or_else(|_| "[]".into());
                let need = need | ko_want(true, &None);
                tx.execute(
                    &format!("UPDATE books SET mtime=?3, size=?4, title=?5, sort_title=?6, authors=?7, series=?8, series_index=?9, \
                              tags=?10, language=?11, pending={PENDING} WHERE id=?12"),
                    params![f.junk, need, f.mtime, f.size, m.title, m.sort_title, authors, m.series, m.series_index, tags, m.language, ex.id],
                )?;
                if counted { rep.added += 1 }
                queued.insert(ex.id, (i, sole, cal_key));
                continue;
            }
            match ex {
                Some(e) if e.mtime == f.mtime && e.size == f.size => {
                    let id = e.id;
                    // The file is as before, but Calibre may have changed its metadata
                    // (SEND_BOOK_METADATA rewrites `metadata.calibre`, not the book).
                    let upd = match cal {
                        Some(c) => Inner::apply_calibre_update(&tx, id, &c.meta)?,
                        None => false,
                    };
                    if counted {
                        if upd { rep.updated += 1 } else { rep.unchanged += 1 }
                    }
                    if e.junk != f.junk {
                        // The filter changed its mind (a file grew, a new rule).
                        tx.execute(
                            "UPDATE books SET junk=?1, pending=CASE WHEN hidden != 0 OR ?1 = 0 THEN pending | ?2 ELSE 0 END WHERE id=?3",
                            params![f.junk, need, id],
                        )?;
                        flipped = true;
                    }
                    let k = ko_want(e.never, &e.ko);
                    if k != 0 {
                        tx.execute("UPDATE books SET pending=pending | ? WHERE id=?", params![k, id])?;
                    }
                    queued.insert(id, (i, sole, cal_key));
                }
                Some(e) => {
                    let id = e.id;
                    // Changed file: the old title and cover stay until phase 2 has read it.
                    let need = need | ko_want(e.never, &e.ko);
                    tx.execute(
                        &format!("UPDATE books SET mtime=?3, size=?4, format=?5, junk=?1, pending={PENDING} WHERE id=?6"),
                        params![f.junk, need, f.mtime, f.size, format_str(f.format), id],
                    )?;
                    if let Some(c) = cal {
                        Inner::apply_calibre_update(&tx, id, &c.meta)?;
                    }
                    if counted { rep.updated += 1 }
                    flipped |= e.junk != f.junk;
                    queued.insert(id, (i, sole, cal_key));
                }
                None => {
                    let m = provisional(&root, &f.path, f.format, cal, level);
                    let need = if f.junk { 0 } else { need | ko_want(true, &None) };
                    let authors = serde_json::to_string(&m.authors).unwrap_or_else(|_| "[]".into());
                    let tags = serde_json::to_string(&m.tags).unwrap_or_else(|_| "[]".into());
                    tx.execute(
                        "INSERT INTO books (path, mtime, size, title, sort_title, authors, series, series_index, \
                         tags, language, format, added, pending, junk) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                        params![key, f.mtime, f.size, m.title, m.sort_title, authors, m.series, m.series_index,
                                tags, m.language, format_str(f.format), t, need, f.junk],
                    )?;
                    if counted { rep.added += 1 }
                    queued.insert(tx.last_insert_rowid(), (i, sole, cal_key));
                }
            }
        }
        tx.commit()?;
    }
    if abort() {
        return Ok(None);
    }
    // The walk was complete: forget what is gone (never below a hidden or unreadable root).
    let tx = conn.transaction()?;
    let mut gone = Vec::new();
    for (p, e) in &existing {
        let path = Path::new(p);
        // Nor outside a chosen books folder: those books are set aside, not gone.
        let aside = set_aside(src.volume.as_deref(), &src.books_dir, &src.extra, path);
        if !seen.contains(p) && !aside && !src.hidden.iter().any(|h| path.starts_with(h)) && !unreadable.iter().any(|u| path.starts_with(u)) {
            tx.execute("DELETE FROM books WHERE id=?", [e.id])?;
            gone.push(e.id);
            if !e.junk || e.hidden != 0 { rep.removed += 1 }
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
        cover::remove_thumbs(&src.thumbs_dir, id);
    }
    let _ = conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()));
    jobs.sort_by_key(|(i, _)| *i);
    shared.refill(jobs.into_iter().map(|(_, j)| j).collect());
    if rep.added + rep.updated + rep.removed > 0 || flipped {
        shared.changed.store(true, AtOrd::Relaxed);
    }
    Ok(Some(rep))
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
        if ver < 4 {
            // Hiding: `hidden` 0 follows the filter, 1 hidden by the user (`hidden_at`
            // when), 2 shown by the user although the filter judged it not a book;
            // `junk` 1 is the filter's verdict (the next scan fills it in).
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE books ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;
                 ALTER TABLE books ADD COLUMN hidden_at INTEGER;
                 ALTER TABLE books ADD COLUMN junk INTEGER NOT NULL DEFAULT 0;
                 PRAGMA user_version = 4;
                 COMMIT;",
            )?;
        }
        Ok(Inner { config, conn, extra: Vec::new(), hidden: Vec::new(), shared: Arc::new(Shared::new()), listing: None })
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

    /// Cancels a running background listing and waits for it (it checks at every directory
    /// entry); what it committed stays, nothing is forgotten.
    fn stop_listing(&mut self) {
        if let Some((cancel, h)) = self.listing.take() {
            cancel.store(true, AtOrd::Relaxed);
            let _ = h.join();
        }
        self.shared.set_listing(None);
    }

    fn sources(&self) -> Sources {
        Sources {
            books_dir: self.config.books_dir.clone(),
            exclude: self.config.exclude.clone(),
            thumbs_dir: self.config.thumbs_dir.clone(),
            extra: self.extra.clone(),
            hidden: self.hidden.clone(),
            volume: self.config.volume.clone(),
        }
    }

    pub fn set_sources(&mut self, extra: Vec<PathBuf>, hidden: Vec<PathBuf>) {
        // A listing in progress was started for the old sources (a card ejected): the
        // caller scans again.
        self.stop_listing();
        self.shared.forget_below(&hidden);
        self.extra = extra;
        self.hidden = hidden;
    }

    fn is_hidden(&self, p: &Path) -> bool {
        self.hidden.iter().any(|h| p.starts_with(h)) || set_aside(self.config.volume.as_deref(), &self.config.books_dir, &self.extra, p)
    }

    fn ctx(&self) -> index::Ctx {
        index::Ctx { thumbs_dir: self.config.thumbs_dir.clone(), sizes: self.config.thumbs }
    }

    pub fn scan(&mut self) -> Result<ScanReport> {
        self.stop_listing();
        let src = self.sources();
        let rep = phase1(&mut self.conn, &src, &self.shared, &|| false, false)?.unwrap_or_default();
        let ctx = self.ctx();
        let mut rep = rep;
        rep.failed = index::run_here(&self.shared, &mut self.conn, &ctx)?;
        Ok(rep)
    }

    pub fn scan_background(&mut self) -> Result<ScanReport> {
        self.stop_listing();
        let src = self.sources();
        let (shared, db, ctx) = (self.shared.clone(), self.config.db_path.clone(), self.ctx());
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        shared.set_listing(Some(0));
        let h = std::thread::Builder::new().name("rosie-list".into()).spawn(move || {
            index::nice(5);
            let abort = || c.load(AtOrd::Relaxed) || shared.stopped();
            let res = index::open_conn(&db).map_err(Error::from).and_then(|mut conn| phase1(&mut conn, &src, &shared, &abort, true));
            match res {
                Ok(Some(rep)) => {
                    *shared.report.lock().unwrap() = Some(rep);
                    // Phase 2 starts now that the card is quiet.
                    shared.ensure_worker(&db, &ctx);
                }
                Ok(None) => {}
                Err(e) => eprintln!("rosie: library: listing: {e}"),
            }
            shared.set_listing(None);
        });
        match h {
            Ok(h) => self.listing = Some((cancel, h)),
            Err(e) => {
                self.shared.set_listing(None);
                return Err(e.into());
            }
        }
        Ok(ScanReport::default())
    }

    pub fn indexing(&self) -> Option<Indexing> {
        let listing = self.shared.listing();
        let p = self.shared.queue.lock().unwrap().progress();
        if listing.is_none() && p.is_none() {
            return None;
        }
        let (done, total) = p.unwrap_or((0, 0));
        Some(Indexing { done, total, listing })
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

    /// The books the views show: not hidden by the user, not held back by the filter
    /// (unless the user showed them), and not on unavailable storage.
    fn load_visible(&self, and: &str) -> Result<Vec<Book>> {
        let mut st = self.conn.prepare(&format!("SELECT {COLS} FROM books WHERE {VISIBLE}{and}"))?;
        let mut v = st.query_map([], row_book)?.collect::<rusqlite::Result<Vec<_>>>()?;
        v.retain(|b| !self.is_hidden(&b.path));
        Ok(v)
    }

    fn load_all(&self) -> Result<Vec<Book>> {
        self.load_visible("")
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
        let mut v = self.load_visible(" AND status=1")?;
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

    pub fn set_last_read(&mut self, id: BookId, at: Timestamp) -> Result<()> {
        let n = self.conn.execute("UPDATE books SET last_read=? WHERE id=?", params![at, id.0])?;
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
