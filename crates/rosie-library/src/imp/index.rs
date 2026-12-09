//! Phase 2 of a scan: reading the book files for metadata and making cover thumbnails.
//! `Library::scan` runs it on the calling thread; `Library::scan_background` leaves it
//! to one long-lived thread at idle priority that pauses while the UI is busy
//! (`hold_background`) and commits its results in batches.
//!
//! Work is kept in the database (`books.pending`), not only in the queue: a book whose
//! work was not finished (the card was ejected, Rosie stopped) is queued again by the
//! next scan, and one that was finished is never read again while its (path, size, mtime)
//! stays the same.

use super::cover;
use super::meta::{self, CalEntry, CalMap, Meta};
use super::render;
use crate::{Format, ThumbSizes};
use rusqlite::{params, Connection};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// `books.pending` bits: metadata still to be read from the book file.
pub const META: i64 = 1;
/// Cover thumbnails still to be made.
pub const COVER: i64 = 2;

/// Results are committed after this many books or this long, whichever comes first.
const BATCH: usize = 16;
const BATCH_TIME: Duration = Duration::from_secs(3);

#[derive(Clone, Debug)]
pub struct Job {
    pub id: i64,
    pub path: PathBuf,
    pub format: Format,
    pub mtime: i64,
    pub size: i64,
    pub need: i64,
    /// The library root holding the book (for Calibre's sidecars and `.covers`).
    pub root: PathBuf,
    /// The only book in its folder (so the folder's `metadata.opf` / `cover.jpg` are its).
    pub sole: bool,
}

pub struct Outcome {
    job: Job,
    /// The file is not there now (card ejected): nothing is written, the work stays pending.
    gone: bool,
    /// The file could not be parsed (it is still listed, under its file name).
    pub failed: bool,
    meta: Option<Meta>,
    /// `Some` when covers were done: the thumbnail paths, or `None` for no cover.
    thumbs: Option<Option<(PathBuf, PathBuf)>>,
}

#[derive(Default)]
pub struct Queue {
    pub jobs: VecDeque<Job>,
    in_flight: Option<i64>,
    /// Processed but not committed yet.
    unflushed: usize,
    done: usize,
}

impl Queue {
    pub fn progress(&self) -> Option<(usize, usize)> {
        let left = self.jobs.len() + self.unflushed + self.in_flight.is_some() as usize;
        (left > 0).then(|| (self.done, self.done + left))
    }
}

/// Modification time (ns) and size of a file: tells a changed `metadata.calibre`.
pub type Stamp = (i128, u64);

pub fn stamp(path: &Path) -> Option<Stamp> {
    let md = std::fs::metadata(path).ok()?;
    let t = md.modified().ok()?;
    let ns = match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i128,
        Err(e) => -(e.duration().as_nanos() as i128),
    };
    Some((ns, md.len()))
}

pub fn stamp_str(s: Stamp) -> String {
    format!("{}:{}", s.0, s.1)
}

/// Parsed `metadata.calibre` files by folder, kept while the file's stamp is the same:
/// the 10 MB file of a big card is parsed once, not at every scan or remount.
#[derive(Default)]
pub struct CalCache {
    maps: HashMap<PathBuf, (Stamp, Arc<CalMap>)>,
}

impl CalCache {
    /// `dir/metadata.calibre`, parsed (from the cache when unchanged); `None` without one.
    pub fn get(&mut self, dir: &Path) -> Option<Arc<CalMap>> {
        let st = stamp(&dir.join("metadata.calibre"))?;
        if let Some((s, m)) = self.maps.get(dir) {
            if *s == st {
                return Some(m.clone());
            }
        }
        let m = Arc::new(meta::load_calibre_file(dir));
        self.maps.insert(dir.to_path_buf(), (st, m.clone()));
        Some(m)
    }
}

/// Calibre's entry for a book under `root`: the root's `metadata.calibre` first, then the
/// one of the root's sub-folder holding the book (a wireless-connection folder).
pub fn cal_entry(cache: &Mutex<CalCache>, root: &Path, path: &Path) -> Option<CalEntry> {
    let mut c = cache.lock().unwrap();
    if let Some(e) = c.get(root).and_then(|m| m.get(path).cloned()) {
        return Some(e);
    }
    let first = path.strip_prefix(root).ok()?.components().next()?;
    let sub = root.join(first);
    if sub == path {
        return None;
    }
    c.get(&sub).and_then(|m| m.get(path).cloned())
}

pub struct Shared {
    pub queue: Mutex<Queue>,
    cv: Condvar,
    stop: AtomicBool,
    /// Milliseconds since `base` until which the thread stays paused.
    hold_until: AtomicU64,
    base: Instant,
    pub calibre: Mutex<CalCache>,
    /// Books changed by the background thread, for `take_updated`.
    pub updated: Mutex<Vec<i64>>,
}

impl Shared {
    pub fn new() -> Shared {
        Shared {
            queue: Mutex::new(Queue::default()),
            cv: Condvar::new(),
            stop: AtomicBool::new(false),
            hold_until: AtomicU64::new(0),
            base: Instant::now(),
            calibre: Mutex::new(CalCache::default()),
            updated: Mutex::new(Vec::new()),
        }
    }

    fn now_ms(&self) -> u64 {
        self.base.elapsed().as_millis() as u64
    }

    pub fn hold(&self, d: Duration) {
        self.hold_until.fetch_max(self.now_ms() + d.as_millis() as u64, Ordering::Relaxed);
    }

    pub fn notify(&self) {
        self.cv.notify_all();
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        let _q = self.queue.lock().unwrap();
        self.cv.notify_all();
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Replaces the queue with `jobs` (the book being worked on now is left out).
    pub fn refill(&self, mut jobs: Vec<Job>) {
        let mut q = self.queue.lock().unwrap();
        if let Some(id) = q.in_flight {
            jobs.retain(|j| j.id != id);
        }
        q.jobs = jobs.into();
        if q.progress().is_none() {
            q.done = 0;
        }
        self.cv.notify_all();
    }

    /// Takes the next job for the synchronous scan.
    pub fn pop(&self) -> Option<Job> {
        self.queue.lock().unwrap().jobs.pop_front()
    }

    pub fn front(&self, id: i64) {
        let mut q = self.queue.lock().unwrap();
        if let Some(i) = q.jobs.iter().position(|j| j.id == id) {
            if i > 0 {
                let j = q.jobs.remove(i).unwrap();
                q.jobs.push_front(j);
            }
        }
    }

    /// Drops the queued books below any of `hidden` (an ejected card).
    pub fn forget_below(&self, hidden: &[PathBuf]) {
        if hidden.is_empty() {
            return;
        }
        let mut q = self.queue.lock().unwrap();
        q.jobs.retain(|j| !hidden.iter().any(|h| j.path.starts_with(h)));
        if q.progress().is_none() {
            q.done = 0;
        }
    }
}

/// What processing needs besides the job.
#[derive(Clone)]
pub struct Ctx {
    pub thumbs_dir: PathBuf,
    pub sizes: ThumbSizes,
}

/// Reads what the job needs. Touches no database.
pub fn process(job: &Job, ctx: &Ctx, calibre: &Mutex<CalCache>) -> Outcome {
    let mut out = Outcome { job: job.clone(), gone: false, failed: false, meta: None, thumbs: None };
    if !job.path.is_file() {
        out.gone = true;
        return out;
    }
    let cal = cal_entry(calibre, &job.root, &job.path);
    let dir = job.path.parent().unwrap_or(&job.root);
    let mut embedded: Option<Option<Vec<u8>>> = None;
    if job.need & META != 0 {
        // Calibre's metadata, then the folder's metadata.opf, then the book's own, then
        // the file name.
        let ex = meta::read_book(&job.path, job.format);
        out.failed = ex.meta.is_none();
        let mut m = cal.as_ref().map(|c| c.meta.clone()).unwrap_or_default();
        if job.sole {
            if let Some(o) = std::fs::read_to_string(dir.join("metadata.opf")).ok().and_then(|x| meta::parse_opf(&x)) {
                m.fill_from(o.meta);
            }
        }
        m.fill_from(ex.meta.unwrap_or_default());
        let stem = job.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let title = m.title.take().unwrap_or(stem);
        if m.sort_title.is_none() {
            m.sort_title = Some(meta::derive_sort_title(&title));
        }
        m.title = Some(title);
        out.meta = Some(m);
        embedded = Some(ex.cover);
    }
    if job.need & COVER != 0 {
        // Covers, best first: next to the book under its name (Calibre USB plugin), the
        // book folder's cover.jpg, Calibre's stored cover (wireless, then the metadata
        // file's thumbnail), the one inside the book, its first page.
        let bytes = cover::sidecar_cover(&job.path)
            .or_else(|| if job.sole { cover::dir_cover(dir) } else { None })
            .or_else(|| cover::wireless_cover(&job.root, &job.path))
            .or_else(|| cal.as_ref().and_then(|c| c.thumbnail()))
            .or_else(|| match embedded.take() {
                Some(c) => c,
                None => meta::read_book(&job.path, job.format).cover,
            });
        let (dir, id, sizes) = (&ctx.thumbs_dir, job.id, ctx.sizes);
        let thumbs = bytes.and_then(|b| cover::make_thumbs(&b, dir, id, sizes)).or_else(|| {
            // No usable cover: render the first page.
            let b = render::first_page(&job.path, job.format)?;
            cover::make_thumbs(&b, dir, id, sizes)
        });
        out.thumbs = Some(thumbs);
    }
    out
}

/// Writes outcomes in one transaction; returns the ids of the books that changed. A book
/// changed or removed since its job was queued is left alone (the next scan queues it).
pub fn apply(conn: &mut Connection, outs: &[Outcome], thumbs_dir: &Path) -> rusqlite::Result<Vec<i64>> {
    let tx = conn.transaction()?;
    let mut changed = Vec::new();
    for o in outs {
        if o.gone {
            continue;
        }
        let j = &o.job;
        let mut n = 0;
        if let Some(m) = &o.meta {
            let authors = serde_json::to_string(&m.authors).unwrap_or_else(|_| "[]".into());
            let tags = serde_json::to_string(&m.tags).unwrap_or_else(|_| "[]".into());
            n += tx.execute(
                "UPDATE books SET title=?, sort_title=?, authors=?, series=?, series_index=?, tags=?, language=?, \
                 pending=pending & ~1 WHERE id=? AND mtime=? AND size=?",
                params![m.title, m.sort_title, authors, m.series, m.series_index, tags, m.language, j.id, j.mtime, j.size],
            )?;
        }
        if let Some(t) = &o.thumbs {
            let s = |p: &PathBuf| p.to_string_lossy().into_owned();
            let (g, h) = match t {
                Some((g, h)) => (Some(s(g)), Some(s(h))),
                None => (None, None),
            };
            let k = tx.execute(
                "UPDATE books SET cover_thumb=?, cover_hero=?, pending=pending & ~2 WHERE id=? AND mtime=? AND size=?",
                params![g, h, j.id, j.mtime, j.size],
            )?;
            if t.is_none() && k > 0 {
                cover::remove_thumbs(thumbs_dir, j.id);
            }
            if k == 0 {
                let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM books WHERE id=?)", [j.id], |r| r.get(0))?;
                if !exists {
                    cover::remove_thumbs(thumbs_dir, j.id);
                }
            }
            n += k;
        }
        if n > 0 {
            changed.push(j.id);
        }
    }
    tx.commit()?;
    Ok(changed)
}

/// The calling thread gives way to everything else: idle CPU and I/O class, lowest nice.
fn lower_priority() {
    #[cfg(target_os = "linux")]
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, 19);
        // Raw syscall: musl's sched_setscheduler wrapper is a stub.
        const SCHED_IDLE: libc::c_long = 5;
        // The kernel's struct sched_param is one int (libc's musl one has more fields).
        let prio: libc::c_int = 0;
        libc::syscall(libc::SYS_sched_setscheduler, 0 as libc::c_long, SCHED_IDLE, &prio as *const libc::c_int);
        // IOPRIO_WHO_PROCESS (1) with 0 = this thread; IOPRIO_CLASS_IDLE (3) << 13.
        libc::syscall(libc::SYS_ioprio_set, 1 as libc::c_long, 0 as libc::c_long, (3 << 13) as libc::c_long);
    }
}

pub fn open_conn(db: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open(db)?;
    conn.busy_timeout(Duration::from_secs(30))?;
    conn.execute_batch("PRAGMA synchronous=NORMAL;")?;
    Ok(conn)
}

/// The background thread: takes jobs until told to stop.
pub fn run(shared: Arc<Shared>, db: PathBuf, ctx: Ctx) {
    lower_priority();
    let mut conn = match open_conn(&db) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("rosie: library: background: {e}");
            return;
        }
    };
    let mut batch: Vec<Outcome> = Vec::new();
    let mut since = Instant::now();
    let flush = |conn: &mut Connection, batch: &mut Vec<Outcome>| {
        if batch.is_empty() {
            return;
        }
        let n = batch.len();
        match apply(conn, batch, &ctx.thumbs_dir) {
            Ok(ids) => shared.updated.lock().unwrap().extend(ids),
            Err(e) => eprintln!("rosie: library: background: {e}"),
        }
        batch.clear();
        let mut q = shared.queue.lock().unwrap();
        q.unflushed -= n;
        q.done += n;
        if q.progress().is_none() {
            q.done = 0;
            drop(q);
            // Idle now: fold the write-ahead log back into the database.
            let _ = conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()));
        }
    };
    loop {
        // Paused while the UI is busy (input, page turns).
        loop {
            if shared.stopped() {
                flush(&mut conn, &mut batch);
                return;
            }
            let now = shared.now_ms();
            let until = shared.hold_until.load(Ordering::Relaxed);
            if now >= until {
                break;
            }
            std::thread::sleep(Duration::from_millis((until - now).min(250)));
        }
        let job = {
            let mut q = shared.queue.lock().unwrap();
            loop {
                if shared.stopped() {
                    break None;
                }
                if let Some(j) = q.jobs.pop_front() {
                    q.in_flight = Some(j.id);
                    break Some(j);
                }
                if !batch.is_empty() {
                    break None;
                }
                q = shared.cv.wait(q).unwrap();
            }
        };
        let Some(job) = job else {
            flush(&mut conn, &mut batch);
            since = Instant::now();
            continue;
        };
        let out = process(&job, &ctx, &shared.calibre);
        batch.push(out);
        let empty = {
            let mut q = shared.queue.lock().unwrap();
            q.in_flight = None;
            q.unflushed += 1;
            q.jobs.is_empty()
        };
        if empty || batch.len() >= BATCH || since.elapsed() >= BATCH_TIME {
            flush(&mut conn, &mut batch);
            since = Instant::now();
        }
    }
}

/// Runs jobs from the queue on this thread until it is empty (`Library::scan`); returns
/// how many book files could not be parsed.
pub fn run_here(shared: &Shared, conn: &mut Connection, ctx: &Ctx) -> rusqlite::Result<usize> {
    let mut failed = 0;
    let mut batch = Vec::new();
    while let Some(job) = shared.pop() {
        let out = process(&job, ctx, &shared.calibre);
        failed += out.failed as usize;
        batch.push(out);
        if batch.len() >= 64 {
            apply(conn, &batch, &ctx.thumbs_dir)?;
            batch.clear();
        }
    }
    apply(conn, &batch, &ctx.thumbs_dir)?;
    Ok(failed)
}
