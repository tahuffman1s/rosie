//! Phase 2 of a scan: reading the book files for metadata and making cover thumbnails.
//! `Library::scan` runs it on the calling thread; `Library::scan_background` leaves it
//! to one long-lived thread at idle priority that pauses while the UI is busy
//! (`hold_background`) and commits its results in batches.
//!
//! Work is kept in the database (`books.pending`), not only in the queue: a book whose
//! work was not finished (the card was ejected, Rosie stopped) is queued again by the
//! next scan, and one that was finished is never read again while its (path, size, mtime)
//! stays the same.

use super::{cio, cover};
use super::meta::{self, CalEntry, CalMap, Meta};
use super::{calibredb, heur, koreader};
use super::render;
use crate::{Format, ThumbSizes};
use rusqlite::{params, Connection};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// `books.pending` bits: metadata still to be read from the book file.
pub const META: i64 = 1;
/// Cover thumbnails still to be made.
pub const COVER: i64 = 2;
/// A KOReader sidecar to read (to seed the progress of a book never opened in Rosie).
pub const KOREADER: i64 = 4;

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
    /// The only book in its folder (other formats of it aside), so the folder's
    /// `metadata.opf` / `cover.jpg` are its.
    pub sole: bool,
    /// The path Calibre recorded for the book when phase 1 matched it by a fallback
    /// (moved or renamed file); `None` to look it up by its own path.
    pub cal_key: Option<PathBuf>,
    /// The folder level naming authors under this root (`heur::learn_author_level`).
    pub level: Option<heur::Layout>,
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
    /// `Some` when the KOReader sidecar was looked at: its state and stamp, if usable.
    ko: Option<Option<(koreader::KoState, i64, String)>>,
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

/// The Calibre files a folder can hold: the device's `metadata.calibre` and a whole
/// library's `metadata.db`.
pub const CALIBRE_FILES: [&str; 2] = ["metadata.calibre", "metadata.db"];

/// Stamp of a folder's Calibre files together; `None` when it has neither.
pub fn sidecar_stamp(dir: &Path) -> Option<String> {
    let st: Vec<Option<Stamp>> = CALIBRE_FILES.iter().map(|f| stamp(&dir.join(f))).collect();
    if st.iter().all(|s| s.is_none()) {
        return None;
    }
    Some(st.iter().map(|s| s.map(stamp_str).unwrap_or_default()).collect::<Vec<_>>().join("|"))
}

/// Parsed Calibre metadata by folder, kept while the files' stamps are the same: the
/// 10 MB file of a big card is parsed once, not at every scan or remount.
#[derive(Default)]
pub struct CalCache {
    maps: HashMap<PathBuf, (String, Arc<CalMap>)>,
}

impl CalCache {
    /// `dir`'s `metadata.calibre` (first) and `metadata.db`, parsed (from the cache when
    /// unchanged); `None` without either.
    pub fn get(&mut self, dir: &Path) -> Option<Arc<CalMap>> {
        let st = sidecar_stamp(dir)?;
        if let Some((s, m)) = self.maps.get(dir) {
            if *s == st {
                return Some(m.clone());
            }
        }
        let mut m = meta::load_calibre_file(dir);
        if dir.join("metadata.db").is_file() {
            m.merge_lower(calibredb::load(dir));
        }
        let m = Arc::new(m);
        self.maps.insert(dir.to_path_buf(), (st, m.clone()));
        Some(m)
    }
}

/// The maps that can describe a book under `root`: the root's own first, then the one of
/// the root's sub-folder holding the book (a wireless-connection folder, a library).
fn maps_for(c: &mut CalCache, root: &Path, path: &Path) -> Vec<Arc<CalMap>> {
    let mut v: Vec<Arc<CalMap>> = c.get(root).into_iter().collect();
    if let Some(first) = path.strip_prefix(root).ok().and_then(|r| r.components().next()) {
        let sub = root.join(first);
        if sub != path {
            v.extend(c.get(&sub));
        }
    }
    v
}

/// Calibre's entry for a book under `root` (tolerant of case and accents in the path).
pub fn cal_entry(cache: &Mutex<CalCache>, root: &Path, path: &Path) -> Option<CalEntry> {
    let mut c = cache.lock().unwrap();
    maps_for(&mut c, root, path).iter().find_map(|m| m.get(path).map(|(_, e)| e.clone()))
}

/// Calibre's entry for a book no path matched, from what its file says: the same uuid,
/// else the same title and first author when that entry's own file is not there (the
/// book was moved or renamed after Calibre sent it).
fn cal_by_content(cache: &Mutex<CalCache>, root: &Path, path: &Path, m: &Meta) -> Option<CalEntry> {
    let mut c = cache.lock().unwrap();
    let maps = maps_for(&mut c, root, path);
    drop(c);
    if let Some(u) = &m.uuid {
        if let Some(e) = maps.iter().find_map(|x| x.by_uuid(u).map(|(_, e)| e.clone())) {
            return Some(e);
        }
    }
    let (t, a) = (m.title.as_deref()?, m.authors.first()?);
    let hits: Vec<(PathBuf, CalEntry)> =
        maps.iter().flat_map(|x| x.by_title_author(t, a)).map(|(k, e)| (k.to_path_buf(), e.clone())).collect();
    match hits.as_slice() {
        [(k, e)] if !k.is_file() => Some(e.clone()),
        _ => None,
    }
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
    /// Book files found so far by a background listing, `NOT_LISTING` when none runs. The
    /// phase-2 thread waits while it is set (the card has one head).
    listing: AtomicUsize,
    /// The set of visible books changed (`Library::take_changed`).
    pub changed: AtomicBool,
    /// The counts of the last finished listing (`Library::take_report`).
    pub report: Mutex<Option<crate::ScanReport>>,
    /// The phase-2 thread, started when there is work.
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
}

const NOT_LISTING: usize = usize::MAX;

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
            listing: AtomicUsize::new(NOT_LISTING),
            changed: AtomicBool::new(false),
            report: Mutex::new(None),
            worker: Mutex::new(None),
        }
    }

    pub fn listing(&self) -> Option<usize> {
        Some(self.listing.load(Ordering::Relaxed)).filter(|n| *n != NOT_LISTING)
    }

    pub fn set_listing(&self, n: Option<usize>) {
        self.listing.store(n.unwrap_or(NOT_LISTING), Ordering::Relaxed);
    }

    /// Starts the phase-2 thread if there is work and it is not running.
    pub fn ensure_worker(self: &Arc<Self>, db: &Path, ctx: &Ctx) {
        let mut w = self.worker.lock().unwrap();
        if w.is_none() && !self.stopped() && self.queue.lock().unwrap().progress().is_some() {
            let (shared, db, ctx) = (self.clone(), db.to_path_buf(), ctx.clone());
            *w = std::thread::Builder::new().name("rosie-index".into()).spawn(move || run(shared, db, ctx)).ok();
        }
        self.notify();
    }

    /// Stops the phase-2 thread and waits for it (it closes its database connection).
    pub fn join_worker(&self) {
        self.stop();
        let w = self.worker.lock().unwrap().take();
        if let Some(w) = w {
            let _ = w.join();
        }
    }

    /// Queues one job at the front (a book the user just showed).
    pub fn push_front(&self, job: Job) {
        let mut q = self.queue.lock().unwrap();
        q.jobs.retain(|j| j.id != job.id);
        q.jobs.push_front(job);
        self.cv.notify_all();
    }

    /// Forgets the queued job of a deleted book.
    pub fn drop_job(&self, id: i64) {
        let mut q = self.queue.lock().unwrap();
        q.jobs.retain(|j| j.id != id);
        if q.progress().is_none() {
            q.done = 0;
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

    pub fn stopped(&self) -> bool {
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
    let mut out = Outcome { job: job.clone(), gone: false, failed: false, meta: None, thumbs: None, ko: None };
    if !job.path.is_file() {
        out.gone = true;
        return out;
    }
    let mut cal = cal_entry(calibre, &job.root, job.cal_key.as_deref().unwrap_or(&job.path));
    let dir = job.path.parent().unwrap_or(&job.root);
    // The book's own cover, read only if nothing better is found (it stays unread otherwise).
    let mut embedded: Option<Option<meta::CoverFn>> = None;
    if job.need & META != 0 {
        // Calibre's metadata, then the book's own .opf (or its folder's metadata.opf),
        // then what the file says, then its file and folder names.
        let ex = meta::read_book(&job.path, job.format);
        out.failed = ex.meta.is_none();
        let own = ex.meta.unwrap_or_default();
        if cal.is_none() {
            cal = cal_by_content(calibre, &job.root, &job.path, &own);
        }
        let mut m = cal.as_ref().map(|c| c.meta.clone()).unwrap_or_default();
        let opf = cio::read_to_string(&job.path.with_extension("opf"))
            .ok()
            .or_else(|| if job.sole { cio::read_to_string(&dir.join("metadata.opf")).ok() } else { None })
            .and_then(|x| meta::parse_opf(&x));
        if let Some(o) = opf {
            m.fill_from(o.meta);
        }
        m.fill_from(own);
        m.fill_from(heur::guess(&job.root, &job.path, job.format, job.level));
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
                Some(c) => c.and_then(|read| read()),
                None => meta::read_book(&job.path, job.format).cover.and_then(|read| read()),
            });
        let (dir, id, sizes) = (&ctx.thumbs_dir, job.id, ctx.sizes);
        let thumbs = bytes.and_then(|b| cover::make_thumbs(&b, dir, id, sizes)).or_else(|| {
            // No usable cover: render the first page.
            let b = render::first_page(&job.path, job.format)?;
            cover::make_thumbs(&b, dir, id, sizes)
        });
        out.thumbs = Some(thumbs);
    }
    if job.need & KOREADER != 0 {
        out.ko = Some(koreader::sidecar_file(&job.path).and_then(|f| {
            let st = stamp(&f).map(stamp_str)?;
            let (k, mtime) = koreader::read(&job.path)?;
            Some((k, mtime, st))
        }));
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
        if let Some(ko) = &o.ko {
            // Only for a book never opened in Rosie: its own reading state always wins.
            if let Some((k, mtime, st)) = ko {
                let finished = k.finished || k.percent.is_some_and(|p| p >= 0.999);
                let p = if finished { 1.0 } else { k.percent.unwrap_or(0.0) };
                if finished || p > 0.0 {
                    let when = if *mtime > 0 { Some(*mtime) } else { k.modified };
                    let status = if finished { 2 } else { 1 };
                    n += tx.execute(
                        "UPDATE books SET progress=?, status=?, last_read=COALESCE(?, added) \
                         WHERE id=? AND mtime=? AND size=? AND last_read IS NULL AND loc IS NULL AND status=0",
                        params![p as f64, status, when, j.id, j.mtime, j.size],
                    )?;
                }
                tx.execute("UPDATE books SET ko=? WHERE id=?", params![st, j.id])?;
            }
            tx.execute("UPDATE books SET pending=pending & ~4 WHERE id=?", [j.id])?;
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

/// Lowers the calling thread's CPU priority (the card walk gives way to the UI).
pub fn nice(n: i32) {
    #[cfg(target_os = "linux")]
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, n);
    }
    let _ = n;
}

pub fn open_conn(db: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open(db)?;
    conn.busy_timeout(Duration::from_secs(10))?;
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
            if shared.listing().is_some() {
                std::thread::sleep(Duration::from_millis(100));
                continue;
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
