//! Hiding, the automatic not-a-book filter's results, and deleting books.
//!
//! Storage (schema version 4, `books` columns): `hidden` 0 follows the filter, 1 hidden by
//! the user (`hidden_at`, in milliseconds, when), 2 shown by the user although the filter judged the file
//! not a book; `junk` 1 is the filter's verdict (see `filter.rs`), re-evaluated at every
//! scan. A book is listed when `hidden = 2 OR (hidden = 0 AND junk = 0)` (`imp::VISIBLE`).
//! Filtered books are in the database but get no phase-2 work (metadata, covers) until the
//! user shows them. Hidden state is keyed by the book row, which is keyed by path: it
//! survives rescans, restarts and a changed mtime or size on the same path.
//!
//! Delete removes the file first; any error but NotFound is returned and nothing else is
//! touched. Then, best effort: the KOReader `.sdr` folder, a same-stem cover or `.opf`
//! next to the book (only when no other book file has that stem), the folder's
//! `metadata.opf` and `cover.*` (only when no book file and no sub-folder is left in it, and
//! never in a library root), folders left empty up to but not including the root, the
//! thumbnails, the row and the queued background job.
//!
//! Calibre: `metadata.calibre` is not rewritten, so it keeps listing a deleted book. That
//! entry cannot bring the book back (a scan lists files, not Calibre's entries) and
//! becomes a stale entry: `match_stale` may hand its metadata to an unmatched file of the
//! same file name, or the same size and extension, but only when exactly one candidate
//! fits, and the entry's own file is not on the card. Copying the same book back thus gets
//! its Calibre metadata again, which is right; an unrelated file does not match.
use super::index::{Job, COVER, META};
use super::{cover, koreader, row_book, Inner, COLS, VISIBLE};
use crate::*;
use rusqlite::params;
use std::sync::atomic::Ordering;

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

impl Inner {
    pub fn set_hidden(&mut self, id: BookId, hidden: bool) -> Result<()> {
        let n = if hidden {
            self.conn.execute("UPDATE books SET hidden=1, hidden_at=? WHERE id=?", params![now_ms(), id.0])?
        } else {
            // A filtered book the user shows stays shown (2) and gets its phase-2 work.
            self.conn.execute(
                "UPDATE books SET hidden=CASE WHEN junk=1 THEN 2 ELSE 0 END, hidden_at=NULL, \
                 pending=CASE WHEN junk=1 AND hidden != 2 THEN pending | ?1 ELSE pending END WHERE id=?2",
                params![COVER | META, id.0],
            )?
        };
        if n == 0 {
            return Err(Error::NotFound(id));
        }
        if !hidden {
            let row = self.conn.query_row("SELECT path, format, mtime, size, pending FROM books WHERE id=?", [id.0], |r| {
                Ok((PathBuf::from(r.get::<_, String>(0)?), r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?))
            })?;
            let (path, format, mtime, size, need) = row;
            if need != 0 {
                let root = self.sources().root_of(&path).to_path_buf();
                let job = Job { id: id.0, path, format: super::format_from(&format), mtime, size, need, root, sole: false, cal_key: None, level: None };
                self.shared.push_front(job);
                self.shared.ensure_worker(&self.config.db_path, &self.ctx());
            }
        }
        self.shared.changed.store(true, Ordering::Relaxed);
        Ok(())
    }

    pub fn hidden(&self) -> Result<Vec<(Book, HiddenWhy)>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {COLS}, hidden FROM books WHERE NOT {VISIBLE} ORDER BY hidden DESC, hidden_at DESC, path"
        ))?;
        let rows = st.query_map([], |r| Ok((row_book(r)?, r.get::<_, i64>(16)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .filter(|(b, _)| !self.is_hidden(&b.path))
            .map(|(b, h)| (b, if h == 1 { HiddenWhy::User } else { HiddenWhy::Filtered }))
            .collect())
    }

    pub fn delete(&mut self, id: BookId) -> Result<()> {
        let book = self.book(id)?;
        match std::fs::remove_file(&book.path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::Io(e)),
        }
        let root = self.sources().root_of(&book.path).to_path_buf();
        remove_leftovers(&book.path, &root);
        cover::remove_thumbs(&self.config.thumbs_dir, id.0);
        self.shared.drop_job(id.0);
        self.conn.execute("DELETE FROM books WHERE id=?", [id.0])?;
        self.shared.changed.store(true, Ordering::Relaxed);
        Ok(())
    }

    pub fn take_changed(&mut self) -> bool {
        self.shared.changed.swap(false, Ordering::Relaxed)
    }

    pub fn take_report(&mut self) -> Option<ScanReport> {
        self.shared.report.lock().unwrap().take()
    }
}

/// What belongs to a book that is gone from `path` (see the module doc); best effort.
fn remove_leftovers(path: &Path, root: &Path) {
    let Some(dir) = path.parent() else { return };
    let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else { return };
    // KOReader's reading state.
    let sdr = dir.join(koreader::sdr_name(&name));
    if std::fs::symlink_metadata(&sdr).is_ok_and(|m| m.is_dir()) {
        let _ = std::fs::remove_dir_all(&sdr);
    }
    let (books, subdirs, entries) = scan_dir(dir);
    // Calibre's cover (and .opf) next to the book under its name, unless another format
    // of the same title is still there.
    let stem = path.file_stem();
    if !books.iter().any(|b| b.file_stem() == stem) {
        for ext in ["jpg", "jpeg", "png", "opf"] {
            let _ = std::fs::remove_file(path.with_extension(ext));
        }
    }
    // The folder's own metadata.opf and cover, when it held only this book.
    if dir != root && books.is_empty() && !subdirs {
        for e in &entries {
            let lower = e.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            if matches!(lower.as_str(), "metadata.opf" | "cover.jpg" | "cover.jpeg" | "cover.png") {
                let _ = std::fs::remove_file(e);
            }
        }
    }
    // Folders left empty, up to the root.
    let mut d = dir;
    while d != root && d.starts_with(root) {
        if std::fs::remove_dir(d).is_err() {
            break;
        }
        match d.parent() {
            Some(p) => d = p,
            None => break,
        }
    }
}

/// Book files, whether there are sub-folders (KOReader's `.sdr` and hidden ones aside),
/// and all entries of `dir`.
fn scan_dir(dir: &Path) -> (Vec<PathBuf>, bool, Vec<PathBuf>) {
    let (mut books, mut subdirs, mut all) = (Vec::new(), false, Vec::new());
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        let n = e.file_name().to_string_lossy().to_lowercase();
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            subdirs |= !n.starts_with('.') && !n.ends_with(".sdr");
        } else if Format::from_path(&p).is_some() {
            books.push(p.clone());
        }
        all.push(p);
    }
    (books, subdirs, all)
}
