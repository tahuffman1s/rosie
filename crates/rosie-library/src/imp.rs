//! Implementation of `Library`: SQLite storage, scanning, queries.

mod cover;
mod meta;
mod more;
mod render;

use crate::*;
use meta::Meta;
use rusqlite::{params, Connection, Row};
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

struct Found {
    path: PathBuf,
    format: Format,
    mtime: i64,
    size: i64,
}

fn walk(dir: &Path, skip: &[&Path], out: &mut Vec<Found>) -> std::io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let Ok(e) = e else { continue };
        let name = e.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let path = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if !skip.iter().any(|s| path == *s) {
                let _ = walk(&path, skip, out);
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
        }
    }
    Ok(())
}

impl Inner {
    pub fn open(config: Config) -> Result<Inner> {
        if let Some(p) = config.db_path.parent() {
            std::fs::create_dir_all(p)?;
        }
        let conn = Connection::open(&config.db_path)?;
        let _: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        conn.execute_batch("PRAGMA synchronous=NORMAL;")?;
        let ver: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if ver < 1 {
            conn.execute_batch(SCHEMA)?;
            conn.execute_batch("PRAGMA user_version = 1;")?;
        }
        Ok(Inner { config, conn, extra: Vec::new(), hidden: Vec::new() })
    }

    /// Merges all metadata sources for one file; returns metadata, failed flag and cover bytes.
    fn gather(
        &self,
        f: &Found,
        calibre: &HashMap<PathBuf, Meta>,
        sole_in_dir: bool,
    ) -> (Meta, bool, Option<Vec<u8>>) {
        let ex = meta::read_book(&f.path, f.format);
        let failed = ex.meta.is_none();
        let dir = f.path.parent().unwrap_or(&self.config.books_dir);
        let mut m = calibre.get(&f.path).cloned().unwrap_or_default();
        let thumbnail = m.thumbnail.take();
        if sole_in_dir {
            if let Some(o) = std::fs::read_to_string(dir.join("metadata.opf")).ok().and_then(|x| meta::parse_opf(&x)) {
                m.fill_from(o.meta);
            }
        }
        m.fill_from(ex.meta.unwrap_or_default());
        let stem = f.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let title = m.title.take().unwrap_or(stem);
        if m.sort_title.is_none() {
            m.sort_title = Some(meta::derive_sort_title(&title));
        }
        m.title = Some(title);
        // Covers, best first: next to the book under its name (Calibre USB plugin), the
        // book folder's cover.jpg, Calibre's stored cover (wireless, then the metadata
        // file's thumbnail), the one inside the book.
        let root = self.root_of(&f.path);
        let cover = cover::sidecar_cover(&f.path)
            .or_else(|| if sole_in_dir { cover::dir_cover(dir) } else { None })
            .or_else(|| cover::wireless_cover(root, &f.path))
            .or(thumbnail)
            .or(ex.cover);
        (m, failed, cover)
    }

    /// The library root (books folder or an extra root) that holds `path`.
    fn root_of(&self, path: &Path) -> &Path {
        self.extra
            .iter()
            .chain(std::iter::once(&self.config.books_dir))
            .find(|r| path.starts_with(r))
            .map(|r| r.as_path())
            .unwrap_or(&self.config.books_dir)
    }

    /// Applies the sidecar's fields to an unchanged book; true when anything differed.
    fn apply_calibre_update(&mut self, id: i64, path: &Path, calibre: &HashMap<PathBuf, Meta>) -> Result<bool> {
        let Some(m) = calibre.get(path) else { return Ok(false) };
        let authors = (!m.authors.is_empty()).then(|| serde_json::to_string(&m.authors).unwrap_or_default());
        let tags = (!m.tags.is_empty()).then(|| serde_json::to_string(&m.tags).unwrap_or_default());
        let n = self.conn.execute(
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
        self.extra = extra;
        self.hidden = hidden;
    }

    fn is_hidden(&self, p: &Path) -> bool {
        self.hidden.iter().any(|h| p.starts_with(h))
    }

    pub fn scan(&mut self) -> Result<ScanReport> {
        let mut found = Vec::new();
        let mut skip: Vec<&Path> = self.config.exclude.iter().map(|p| p.as_path()).collect();
        skip.push(&self.config.thumbs_dir);
        walk(&self.config.books_dir, &skip, &mut found)?;
        // Extra roots: one that cannot be read (a card being removed) keeps its books known.
        let mut unreadable: Vec<PathBuf> = Vec::new();
        for root in &self.extra {
            if walk(root, &skip, &mut found).is_err() {
                unreadable.push(root.clone());
            }
        }
        let mut per_dir: HashMap<PathBuf, usize> = HashMap::new();
        for f in &found {
            *per_dir.entry(f.path.parent().map(|p| p.to_path_buf()).unwrap_or_default()).or_default() += 1;
        }
        let mut calibre = meta::load_calibre(&self.config.books_dir);
        for root in &self.extra {
            calibre.extend(meta::load_calibre(root));
        }
        let mut existing: HashMap<String, (i64, i64, i64)> = HashMap::new();
        {
            let mut st = self.conn.prepare("SELECT path, id, mtime, size FROM books")?;
            for r in st.query_map([], |r| Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?, r.get(3)?))))? {
                let (p, v) = r?;
                existing.insert(p, v);
            }
        }
        let mut rep = ScanReport::default();
        let mut seen = HashSet::new();
        let t = now();
        for f in &found {
            let key = f.path.to_string_lossy().into_owned();
            seen.insert(key.clone());
            let prev = existing.get(&key).copied();
            if let Some((id, mt, sz)) = prev {
                if mt == f.mtime && sz == f.size {
                    // The file is as before, but Calibre may have changed its metadata
                    // (SEND_BOOK_METADATA rewrites `metadata.calibre`, not the book).
                    if self.apply_calibre_update(id, &f.path, &calibre)? {
                        rep.updated += 1;
                    } else {
                        rep.unchanged += 1;
                    }
                    continue;
                }
            }
            let sole = per_dir.get(f.path.parent().unwrap_or(Path::new(""))).copied() == Some(1);
            let (m, failed, cover_bytes) = self.gather(f, &calibre, sole);
            if failed {
                rep.failed += 1;
            }
            let authors = serde_json::to_string(&m.authors).unwrap_or_else(|_| "[]".into());
            let tags = serde_json::to_string(&m.tags).unwrap_or_else(|_| "[]".into());
            let id = match prev {
                Some((id, _, _)) => {
                    self.conn.execute(
                        "UPDATE books SET mtime=?, size=?, title=?, sort_title=?, authors=?, series=?, \
                         series_index=?, tags=?, language=?, format=? WHERE id=?",
                        params![f.mtime, f.size, m.title, m.sort_title, authors, m.series, m.series_index, tags,
                                m.language, format_str(f.format), id],
                    )?;
                    rep.updated += 1;
                    id
                }
                None => {
                    self.conn.execute(
                        "INSERT INTO books (path, mtime, size, title, sort_title, authors, series, series_index, \
                         tags, language, format, added) VALUES (?,?,?,?,?,?,?,?,?,?,?,?)",
                        params![key, f.mtime, f.size, m.title, m.sort_title, authors, m.series, m.series_index,
                                tags, m.language, format_str(f.format), t],
                    )?;
                    rep.added += 1;
                    self.conn.last_insert_rowid()
                }
            };
            cover::remove_thumbs(&self.config.thumbs_dir, id);
            let c = &self.config;
            let thumbs = cover_bytes
                .and_then(|b| cover::make_thumbs(&b, &c.thumbs_dir, id, c.thumbs))
                .or_else(|| {
                    // No usable embedded cover: render the first page.
                    let b = render::first_page(&f.path, f.format)?;
                    cover::make_thumbs(&b, &c.thumbs_dir, id, c.thumbs)
                });
            let (g, h) = match thumbs {
                Some((g, h)) => (Some(g.to_string_lossy().into_owned()), Some(h.to_string_lossy().into_owned())),
                None => (None, None),
            };
            self.conn.execute("UPDATE books SET cover_thumb=?, cover_hero=? WHERE id=?", params![g, h, id])?;
        }
        for (p, (id, _, _)) in &existing {
            let path = Path::new(p);
            if !seen.contains(p) && !self.is_hidden(path) && !unreadable.iter().any(|u| path.starts_with(u)) {
                self.conn.execute("DELETE FROM books WHERE id=?", [id])?;
                cover::remove_thumbs(&self.config.thumbs_dir, *id);
                rep.removed += 1;
            }
        }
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
