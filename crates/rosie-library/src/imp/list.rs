//! Phase 1's directory walk. On the SD card every directory read and every `stat` costs,
//! so: a book file is stat'ed with `DirEntry::metadata` (relative to the open directory,
//! not a path lookup from `/`), a file whose extension is not a book format is never
//! stat'ed, folders that cannot hold books (`filter::prune_dir`) are not read, and no file
//! is opened. The walk runs on a background thread; it hands the books it found to
//! `progress` every few hundred files or half a second so the library fills while it goes.

use super::filter::{self, DirInfo, Verdict};
use super::index;
use crate::Format;
use std::collections::HashSet;
use std::fs::DirEntry;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, UNIX_EPOCH};

pub struct Found {
    pub path: PathBuf,
    pub format: Format,
    pub mtime: i64,
    pub size: i64,
    /// The not-a-book filter's verdict (`filter::judge`).
    pub junk: bool,
}

/// What a walk collects besides the books.
#[derive(Default)]
pub struct Walk {
    /// Folders (the root and those directly below it) holding Calibre's files.
    pub sidecars: Vec<PathBuf>,
    /// KOReader `.sdr` folders (not entered).
    pub sdr: HashSet<PathBuf>,
}

/// Directories read and files stat'ed by walks in this process (for benchmarks).
pub static DIRS_READ: AtomicU64 = AtomicU64::new(0);
pub static FILES_STATTED: AtomicU64 = AtomicU64::new(0);

/// Roots whose progressive walk waits after each batch it hands over (tests only: lets a
/// test look at the library mid-walk).
static GATES: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

pub fn set_gate(root: &Path, closed: bool) {
    let mut g = GATES.lock().unwrap();
    g.retain(|r| r != root);
    if closed {
        g.push(root.to_path_buf());
    }
}

/// Hand over new books after this many or this long, whichever first.
const BATCH_FILES: usize = 200;
const BATCH_TIME: Duration = Duration::from_millis(500);

type Abort<'a> = dyn Fn() -> bool + Sync + 'a;
type Progress<'a> = dyn FnMut(&[Found], usize) + 'a;

pub struct Lister<'a> {
    pub found: Vec<Found>,
    pub w: Walk,
    skip: &'a [&'a Path],
    /// Lower-case names of the folders from the root to the one being read.
    rel: Vec<String>,
    abort: &'a Abort<'a>,
    /// The walk was cut short by `abort`.
    pub aborted: bool,
    /// Called with the books found since the last call (and the total so far).
    progress: Option<&'a mut Progress<'a>>,
    handed: usize,
    last: Instant,
    root: PathBuf,
}

fn is_html(f: Format) -> bool {
    f == Format::Html
}

impl<'a> Lister<'a> {
    pub fn new(
        skip: &'a [&'a Path],
        abort: &'a Abort<'a>,
        progress: Option<&'a mut Progress<'a>>,
    ) -> Lister<'a> {
        Lister { found: Vec::new(), w: Walk::default(), skip, rel: Vec::new(), abort, aborted: false, progress, handed: 0, last: Instant::now(), root: PathBuf::new() }
    }

    /// Lists book files below the library root `dir`. Hidden, system and KOReader folders
    /// are not entered, files of other kinds are passed over quietly. `Err` only when
    /// `dir` itself cannot be read.
    pub fn walk_root(&mut self, dir: &Path) -> std::io::Result<()> {
        self.rel.clear();
        self.root = dir.to_path_buf();
        let r = self.walk(dir, 0);
        self.hand_over(true);
        r
    }

    fn hand_over(&mut self, force: bool) {
        let n = self.found.len() - self.handed;
        if n == 0 || !(force || n >= BATCH_FILES || self.last.elapsed() >= BATCH_TIME) {
            return;
        }
        if let Some(p) = self.progress.as_mut() {
            p(&self.found[self.handed..], self.found.len());
            while GATES.lock().unwrap().contains(&self.root) && !(self.abort)() {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        self.handed = self.found.len();
        self.last = Instant::now();
    }

    fn walk(&mut self, dir: &Path, depth: usize) -> std::io::Result<()> {
        DIRS_READ.fetch_add(1, Ordering::Relaxed);
        let rd = std::fs::read_dir(dir)?;
        let mut subdirs: Vec<(PathBuf, String)> = Vec::new();
        let mut files: Vec<(DirEntry, Format)> = Vec::new();
        let mut html = 0;
        for e in rd {
            if (self.abort)() {
                self.aborted = true;
                return Ok(());
            }
            let Ok(e) = e else { continue };
            let name = e.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                let lname = name.to_lowercase();
                if lname.ends_with(".sdr") {
                    self.w.sdr.insert(e.path());
                } else if depth < 32 && !filter::prune_dir(&self.rel, &lname) {
                    let path = e.path();
                    if !self.skip.iter().any(|s| path == *s) {
                        subdirs.push((path, lname));
                    }
                }
            } else if let Some(format) = Format::from_path(Path::new(&*name)) {
                html += is_html(format) as usize;
                files.push((e, format));
            } else if depth <= 1 && index::CALIBRE_FILES.iter().any(|f| *name == **f) && !self.w.sidecars.iter().any(|d| d == dir) {
                self.w.sidecars.push(dir.to_path_buf());
            }
        }
        let info = DirInfo { rel: &self.rel, html };
        let mut found = Vec::with_capacity(files.len());
        for (e, format) in files {
            FILES_STATTED.fetch_add(1, Ordering::Relaxed);
            // A symlink is followed (the old behaviour); anything else is a stat relative
            // to the directory.
            let md = match e.file_type() {
                Ok(t) if t.is_symlink() => std::fs::metadata(e.path()),
                _ => e.metadata(),
            };
            let Ok(md) = md else { continue };
            if !md.is_file() {
                continue;
            }
            let mtime = md
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let name = e.file_name();
            let junk = filter::judge(&info, &name.to_string_lossy(), format, md.len()) == Verdict::Filtered;
            found.push(Found { path: e.path(), format, mtime, size: md.len() as i64, junk });
        }
        self.found.append(&mut found);
        self.hand_over(false);
        for (path, lname) in subdirs {
            if self.aborted {
                break;
            }
            self.rel.push(lname);
            let _ = self.walk(&path, depth + 1);
            self.rel.pop();
        }
        Ok(())
    }
}
