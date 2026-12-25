//! The book library: scans the books folder, reads metadata and covers, keeps them in
//! SQLite with reading state. See docs/DESIGN.md section 5. Owned by workstream C.
//!
//! The types and the `Library` method signatures below are the contract the UI uses;
//! change them only through workstream C.

use std::path::{Path, PathBuf};

/// Stable id of a book in the database (survives rescans while the file stays put).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BookId(pub i64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    Epub,
    Pdf,
    Cbz,
    Fb2,
    /// Zipped FB2 (`.fbz`, `.fb2.zip`).
    Fbz,
    Mobi,
    /// Kindle AZW3/KF8 and `.azw`.
    Azw3,
    Cbr,
    Txt,
    Html,
    Rtf,
    Docx,
    Odt,
    Djvu,
}

impl Format {
    /// By file extension, case-insensitive. `None` for files the library ignores.
    pub fn from_path(path: &Path) -> Option<Format> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "epub" => Format::Epub,
            "pdf" => Format::Pdf,
            "cbz" => Format::Cbz,
            "fb2" => Format::Fb2,
            "fbz" => Format::Fbz,
            "zip" => {
                let stem = path.file_stem()?.to_str()?.to_ascii_lowercase();
                if stem.ends_with(".fb2") { Format::Fbz } else { return None }
            }
            "mobi" | "prc" => Format::Mobi,
            "azw" | "azw3" => Format::Azw3,
            "cbr" => Format::Cbr,
            "txt" => Format::Txt,
            "html" | "htm" | "xhtml" => Format::Html,
            "rtf" => Format::Rtf,
            "docx" => Format::Docx,
            "odt" => Format::Odt,
            "djvu" | "djv" => Format::Djvu,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Status {
    New,
    Reading,
    Finished,
}

/// Seconds since the Unix epoch.
pub type Timestamp = i64;

#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub name: String,
    /// Position in the series (Calibre allows 1.5 and the like).
    pub index: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Book {
    pub id: BookId,
    pub title: String,
    /// Title for sorting ("Hobbit, The"); from Calibre's title_sort, else derived.
    pub sort_title: String,
    /// Display names, in the book's order.
    pub authors: Vec<String>,
    pub series: Option<Series>,
    /// Tags and Calibre collections, together.
    pub tags: Vec<String>,
    /// Language code as the book gives it, e.g. "en".
    pub language: Option<String>,
    pub format: Format,
    /// Absolute path of the book file.
    pub path: PathBuf,
    /// Cached grey thumbnail at the grid size (PNG), if the book has a cover.
    pub cover_thumb: Option<PathBuf>,
    /// Same at the hero (continue reading) size.
    pub cover_hero: Option<PathBuf>,
    pub added: Timestamp,
    pub last_read: Option<Timestamp>,
    /// 0.0 ..= 1.0
    pub progress: f32,
    pub status: Status,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sort {
    /// Most recently read first, then most recently added.
    Recent,
    Title,
    /// By first author's sort name, then series order, then sort title.
    Author,
    /// Most recently added first.
    Added,
}

/// Thumbnail sizes (width, height) in pixels; covers are fit inside, 8-bit grey PNG.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThumbSizes {
    pub grid: (u32, u32),
    pub hero: (u32, u32),
}

impl Default for ThumbSizes {
    fn default() -> Self {
        ThumbSizes { grid: (180, 270), hero: (360, 540) }
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    /// The books folder, scanned recursively (on the device: /mnt/ext1).
    pub books_dir: PathBuf,
    /// The SQLite database file.
    pub db_path: PathBuf,
    /// Where thumbnails are cached.
    pub thumbs_dir: PathBuf,
    pub thumbs: ThumbSizes,
    /// Folders (and everything below) the scan skips, e.g. Rosie's data, logos and
    /// boot-assets folders. Hidden folders (leading dot) are always skipped.
    pub exclude: Vec<PathBuf>,
    /// The storage `books_dir` is a folder of, when it is not all of it (the user chose a
    /// books folder). Books the database knows below it but outside `books_dir` (and
    /// outside every extra source) are set aside: not listed, not opened, and not
    /// forgotten by a scan, so their reading state is back when the books folder is
    /// widened again. `None`: nothing is set aside.
    pub volume: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanReport {
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    pub unchanged: usize,
    /// Files whose metadata could not be read; they are still listed under their file name.
    pub failed: usize,
}

/// Background indexing progress: `done` of `total` queued books processed so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Indexing {
    pub done: usize,
    pub total: usize,
    /// `Some(n)` while the storage is still being listed (phase 1 in the background):
    /// `n` book files found so far. `done`/`total` then count only work queued so far.
    pub listing: Option<usize>,
}

/// Why a book is in `Library::hidden` rather than the library views.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HiddenWhy {
    /// The user hid it (`Library::set_hidden`).
    User,
    /// The automatic filter judged it not a book (README, log, app data, ...).
    Filtered,
}

/// A group in the by-author, by-series and by-tag views.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub name: String,
    pub count: usize,
}

/// A sub-folder in the Folders view.
#[derive(Clone, Debug, PartialEq)]
pub struct FolderEntry {
    pub name: String,
    pub path: PathBuf,
    /// Books anywhere below it.
    pub count: usize,
}

/// One folder of the card as the Folders view shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Folder {
    /// The folder; `None` for the top, which lists the library roots when books are in
    /// more than one (internal storage and an SD card), else the one root's contents.
    pub path: Option<PathBuf>,
    /// Sub-folders holding books, by name (numbers in names in numeric order).
    pub folders: Vec<FolderEntry>,
    /// Books directly in it, by file name (numbers in names in numeric order).
    pub books: Vec<Book>,
}

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Db(String),
    NotFound(BookId),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "io: {e}"),
            Error::Db(e) => write!(f, "database: {e}"),
            Error::NotFound(id) => write!(f, "no book {}", id.0),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// The library. Own it on one thread.
pub struct Library {
    inner: imp::Inner,
}

impl Library {
    /// Opens (or creates) the database. Does not scan.
    pub fn open(config: Config) -> Result<Library> {
        Ok(Library { inner: imp::Inner::open(config)? })
    }

    /// Incremental scan: new, changed (mtime or size) and removed files, with all their
    /// metadata and covers read before it returns (phase 1 and phase 2 of
    /// `scan_background`, the second one on this thread).
    pub fn scan(&mut self) -> Result<ScanReport> {
        self.inner.scan()
    }

    /// Starts a fast incremental scan and returns at once (the report is all zeros; see
    /// `take_report`). Phase 1 runs on a background thread: lists new, changed and
    /// removed files and creates their entries in batches as it goes, so a fresh card
    /// fills the library progressively (`indexing().listing`, `take_changed`). Formerly
    /// it listed the files and created their entries before returning (title, authors, ... from `metadata.calibre` when it lists the
    /// file, else from the file name), then leaves the rest (metadata read from the book
    /// files, cover thumbnails) to a low-priority background thread. Books keep their
    /// entries keyed by (path, size, mtime): files seen before are not read again, and
    /// work left unfinished (an eject, a restart) continues where it stopped.
    /// `failed` is always 0 (files are only read in the background).
    pub fn scan_background(&mut self) -> Result<ScanReport> {
        self.inner.scan_background()
    }

    /// Background indexing progress, while there is work left; `None` when idle.
    pub fn indexing(&self) -> Option<Indexing> {
        self.inner.indexing()
    }

    /// Books the background thread changed (metadata or cover) since the last call.
    pub fn take_updated(&mut self) -> Vec<BookId> {
        self.inner.take_updated()
    }

    /// The UI shows this book's cover now: make it next in the background queue (no-op
    /// when it has its cover or is not queued).
    pub fn want_cover(&self, id: BookId) {
        self.inner.want_cover(id)
    }

    /// Keep the background thread paused for `d` from now (call on input and while
    /// turning pages so indexing never competes with them).
    pub fn hold_background(&self, d: std::time::Duration) {
        self.inner.hold_background(d)
    }

    /// Where else books live, and where they are unavailable now. `extra` folders (a
    /// mounted SD card) are scanned in addition to `books_dir`; books below a `hidden`
    /// folder (the card was ejected or removed) are not listed or opened and a scan keeps
    /// them in the database, so reading state returns with the card. A folder in `extra`
    /// that cannot be read during a scan is treated like a hidden one for that scan.
    pub fn set_sources(&mut self, extra: Vec<PathBuf>, hidden: Vec<PathBuf>) {
        self.inner.set_sources(extra, hidden)
    }

    pub fn book(&self, id: BookId) -> Result<Book> {
        self.inner.book(id)
    }

    /// Books with status Reading, most recently read first.
    pub fn continue_reading(&self, limit: usize) -> Result<Vec<Book>> {
        self.inner.continue_reading(limit)
    }

    /// Most recently added first.
    pub fn recently_added(&self, limit: usize) -> Result<Vec<Book>> {
        self.inner.recently_added(limit)
    }

    pub fn all(&self, sort: Sort) -> Result<Vec<Book>> {
        self.inner.all(sort)
    }

    /// Authors with their book counts, by name.
    pub fn authors(&self) -> Result<Vec<Group>> {
        self.inner.authors()
    }

    /// Books of one author, by sort title.
    pub fn by_author(&self, author: &str) -> Result<Vec<Book>> {
        self.inner.by_author(author)
    }

    /// Series with their book counts, by name.
    pub fn series(&self) -> Result<Vec<Group>> {
        self.inner.series()
    }

    /// Books of one series, in series order.
    pub fn by_series(&self, series: &str) -> Result<Vec<Book>> {
        self.inner.by_series(series)
    }

    /// Tags and collections with their book counts, by name.
    pub fn tags(&self) -> Result<Vec<Group>> {
        self.inner.tags()
    }

    /// Books with one tag, by sort title.
    pub fn by_tag(&self, tag: &str) -> Result<Vec<Book>> {
        self.inner.by_tag(tag)
    }

    /// The card's actual folders: `None` for the top (see `Folder::path`), else a folder
    /// from an earlier `FolderEntry::path`. Only folders holding books are listed.
    pub fn folder(&self, dir: Option<&Path>) -> Result<Folder> {
        self.inner.folder(dir)
    }

    /// Case-insensitive substring match on title, authors, series and tags; by sort title.
    pub fn search(&self, query: &str) -> Result<Vec<Book>> {
        self.inner.search(query)
    }

    /// Saves reading state: progress 0..=1 and the reader's opaque location string
    /// (`rosie_reader::Location::to_string`). Sets last_read to now and status to
    /// Reading (Finished when progress >= 0.999).
    pub fn set_progress(&mut self, id: BookId, progress: f32, location: &str) -> Result<()> {
        self.inner.set_progress(id, progress, location)
    }

    /// Sets when the book was last read (Unix seconds), which `set_progress` stamps with the
    /// current time: for imported reading history and demo data.
    pub fn set_last_read(&mut self, id: BookId, at: Timestamp) -> Result<()> {
        self.inner.set_last_read(id, at)
    }

    /// The location last saved with `set_progress`.
    pub fn location(&self, id: BookId) -> Result<Option<String>> {
        self.inner.location(id)
    }

    pub fn set_status(&mut self, id: BookId, status: Status) -> Result<()> {
        self.inner.set_status(id, status)
    }

    // ------------------------------------------------------------ hide, filter, delete

    /// Hides a book from every view (`all`, `search`, groups, folders, continue reading,
    /// recently added; `book(id)` still answers) or shows it again. The file is not
    /// touched. Kept across restarts and rescans while the file stays at its path.
    /// Showing a book the filter judged not a book keeps it shown from then on.
    pub fn set_hidden(&mut self, id: BookId, hidden: bool) -> Result<()> {
        self.inner.set_hidden(id, hidden)
    }

    /// Books not in the views: hidden by the user first (most recently hidden first), then
    /// those the filter dropped (by path). Books on unavailable storage are left out.
    pub fn hidden(&self) -> Result<Vec<(Book, HiddenWhy)>> {
        self.inner.hidden()
    }

    /// Deletes the book's file from storage, with what belongs only to it: its KOReader
    /// `.sdr` folder, a Calibre cover sidecar of the same name, its thumbnails, its
    /// database entry, and folders left empty (never a library root). On an error
    /// removing the book file itself (read-only or failing storage) nothing is changed
    /// and the error is returned. A file already gone is not an error. Calibre's
    /// `metadata.calibre` is not rewritten (see docs/DESIGN.md).
    pub fn delete(&mut self, id: BookId) -> Result<()> {
        self.inner.delete(id)
    }

    /// True once after books were added, removed, hidden or shown (by a background
    /// listing, `set_hidden` or `delete`): lists the UI cached are stale.
    pub fn take_changed(&mut self) -> bool {
        self.inner.take_changed()
    }

    /// The counts of the last background listing, once, after it finished.
    pub fn take_report(&mut self) -> Option<ScanReport> {
        self.inner.take_report()
    }
}

/// Directories read and book files stat'ed by listings in this process so far (for
/// benchmarks).
#[doc(hidden)]
pub fn walk_counters() -> (u64, u64) {
    imp::walk_counters()
}

/// Test hook: while closed, a background listing of the folder `root` pauses after each
/// batch of books it hands over, so a test can look at the library mid-walk.
#[doc(hidden)]
pub fn test_gate(root: &Path, closed: bool) {
    imp::test_gate(root, closed)
}

mod imp;

/// Counters of the file reads phase 2 makes (tests and diagnostics).
#[doc(hidden)]
pub mod io_stats {
    pub use crate::imp::cio::{reset, stats, IoStats};
}
