//! Calibre: wireless device connection and content server browsing.
//!
//! Seam contract (called from app.rs / settings / main.rs; keep these signatures):
//! `State::new`, `Page`, `Msg`, `view`, `update`, `wants_tick`, `tick`,
//! `settings_rows`, `sim_shots`. Saved values go through `app.prefs` (crate::prefs),
//! keys `calibre.*`. Network work runs on threads (`net`), polled by `tick`.
mod net;
mod shots;
#[cfg(test)]
mod tests;
mod view;

use crate::app::{App, Msg as AppMsg, Screen};
use crate::prefs::Prefs;
use net::{Conn, Job, SMsg, WMsg, WirelessJob};
use rosie_calibre::{Category, Config, Event, LibraryInfo, Order, ReadState, RemoteBook};
use rosie_library::{BookId, Sort, Status};
use rosie_platform::sim::SimHandle;
use rosie_platform::Platform;
use rosie_ui::canvas::GreyImage;
use rosie_ui::refresh::Change;
use rosie_ui::widget::*;
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

type E = El<AppMsg>;

/// Books fetched per listing (shown 6 to a page).
const FETCH: usize = 60;
const RETRY_AUTO: Duration = Duration::from_secs(45);

/// A listing of the content server.
#[derive(Clone, Debug, PartialEq)]
pub struct Src {
    pub title: String,
    pub query: String,
    pub order: Order,
}

/// Settings that are typed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Name,
    Password,
    ReadCol,
    DateCol,
    Folder,
    Url,
    User,
    ServerPass,
    Search,
}

impl Field {
    fn key(self) -> &'static str {
        match self {
            Field::Name => "calibre.name",
            Field::Password => "calibre.password",
            Field::ReadCol => "calibre.read_col",
            Field::DateCol => "calibre.date_col",
            Field::Folder => "calibre.folder",
            Field::Url => "calibre.server",
            Field::User => "calibre.server_user",
            Field::ServerPass => "calibre.server_pass",
            Field::Search => "",
        }
    }
    fn title(self) -> &'static str {
        match self {
            Field::Name => "Device name",
            Field::Password => "Password",
            Field::ReadCol => "Read column",
            Field::DateCol => "Last-read column",
            Field::Folder => "Folder",
            Field::Url => "Server address",
            Field::User => "User name",
            Field::ServerPass => "Server password",
            Field::Search => "Search",
        }
    }
    fn hint(self) -> &'static str {
        match self {
            Field::Name => "How Calibre lists this reader.",
            Field::Password => "The same as Calibre's \"Require password\" for the wireless connection. Empty: none.",
            Field::ReadCol => "A Yes/No column in Calibre, e.g. #read. Finished books are marked in it. Empty: off.",
            Field::DateCol => "A date column in Calibre, e.g. #read_date, for the last-read date. Empty: off.",
            Field::Folder => "Where Calibre's books go, inside the books folder. Empty: the books folder itself.",
            Field::Url => "Calibre's content server, e.g. 192.168.1.20:8080.",
            Field::User => "Only when the server asks for a login. Empty: none.",
            Field::ServerPass => "Only when the server asks for a login.",
            Field::Search => "Title, author, series or any Calibre search.",
        }
    }
    fn secret(self) -> bool {
        matches!(self, Field::Password | Field::ServerPass)
    }
}

/// Full screens of this feature (`Screen::Cal(Page)`).
#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    Main,
    Options,
    Edit(Field),
    Server,
    Books(Src),
    Groups(Category),
    Detail(u64),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Open(Page),
    Connect,
    Disconnect,
    ToggleAuto,
    Edit(Field),
    Key(KeyPress),
    ToggleMask,
    /// Open a book listing (loads it).
    Browse(Src),
    /// A name of an authors / series / tags listing: its books.
    Group(Category, String),
    Groups(Category),
    Download(u64),
    CancelDownload,
    NextLibrary,
    Retry,
}

// ----------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Idle,
    /// Looking for Calibre.
    Waiting,
    Connected,
}

struct Wireless {
    phase: Phase,
    host: String,
    library: String,
    /// Title, 1-based position, batch size of the book coming in.
    receiving: Option<(String, u64, u64)>,
    received: usize,
    removed: usize,
    error: Option<String>,
    note: Option<String>,
    /// Stopped by the user: auto-connect leaves it alone until the next Connect.
    user_stopped: bool,
    last_try: Option<Instant>,
    stop: Arc<AtomicBool>,
    tx: Sender<WMsg>,
    rx: Receiver<WMsg>,
    running: bool,
    /// USB drive mode is on: no sessions, no downloads (the storage is the computer's).
    paused: bool,
    ids: HashMap<String, BookId>,
    before: HashMap<String, bool>,
}

pub enum Load<T> {
    Idle,
    Loading,
    Done(T),
    Failed(String),
}

pub struct Books {
    pub src: Src,
    pub items: Vec<RemoteBook>,
    pub total: usize,
}

struct Edit {
    text: String,
    kb: KeyboardState,
    masked: bool,
}

pub struct Browser {
    tx: Sender<Job>,
    rx: Receiver<SMsg>,
    /// Kept so tests can feed replies.
    reply: Sender<SMsg>,
    lib: Option<String>,
    libs: Vec<LibraryInfo>,
    token: u64,
    pub books: Load<Books>,
    books_src: Option<Src>,
    pub groups: Load<Vec<rosie_calibre::Group>>,
    groups_cat: Option<Category>,
    covers: HashMap<u64, Option<Rc<GreyImage>>>,
    asked: HashSet<u64>,
    known: HashMap<u64, RemoteBook>,
    pub dl: Option<(u64, u64, u64)>,
    dl_stop: Arc<AtomicBool>,
    notice: Option<String>,
    inflight: usize,
    saved: HashMap<u64, String>,
}

/// This feature's state, kept in `App`.
pub struct State {
    /// The books folder (`crate::folder`): Calibre's books go below it.
    pub(crate) books_dir: PathBuf,
    wl: Wireless,
    edit: Edit,
    srv: Browser,
}

impl State {
    pub fn new(p: &Platform, prefs: &Prefs) -> State {
        let (tx, rx) = channel();
        let (jtx, jrx) = channel();
        let (rtx, rrx) = channel();
        let rtx2 = rtx.clone();
        std::thread::spawn(move || net::server_worker(jrx, rtx2));
        State {
            books_dir: crate::folder::books_dir(prefs, &p.system.paths()),
            wl: Wireless {
                phase: Phase::Idle,
                host: String::new(),
                library: String::new(),
                receiving: None,
                received: 0,
                removed: 0,
                error: None,
                note: None,
                user_stopped: false,
                last_try: None,
                stop: Arc::new(AtomicBool::new(false)),
                tx,
                rx,
                running: false,
                paused: false,
                ids: HashMap::new(),
                before: HashMap::new(),
            },
            edit: Edit { text: String::new(), kb: KeyboardState::default(), masked: true },
            srv: Browser {
                tx: jtx,
                rx: rrx,
                reply: rtx,
                lib: None,
                libs: vec![],
                token: 0,
                books: Load::Idle,
                books_src: None,
                groups: Load::Idle,
                groups_cat: None,
                covers: HashMap::new(),
                asked: HashSet::new(),
                known: HashMap::new(),
                dl: None,
                dl_stop: Arc::new(AtomicBool::new(false)),
                notice: None,
                inflight: 0,
                saved: HashMap::new(),
            },
        }
    }
}

// ------------------------------------------------------------------ prefs

fn pref(app: &App, f: Field) -> String {
    app.prefs.str(f.key()).unwrap_or("").to_owned()
}

fn auto(app: &App) -> bool {
    app.prefs.bool("calibre.auto", false)
}

fn device_name(app: &App) -> String {
    let n = pref(app, Field::Name);
    if n.trim().is_empty() { "Rosie".into() } else { n }
}

/// The folder Calibre's books go to: `calibre.folder` inside the books folder.
fn root(app: &App) -> PathBuf {
    let f = pref(app, Field::Folder);
    let mut p = app.cal.books_dir.clone();
    for c in f.split(['/', '\\']).map(str::trim).filter(|c| !c.is_empty() && *c != "." && *c != "..") {
        p.push(c);
    }
    p
}

fn conn(app: &App) -> Conn {
    Conn { url: pref(app, Field::Url), user: pref(app, Field::User), password: pref(app, Field::ServerPass) }
}

fn config(app: &App) -> Config {
    let opt = |f: Field| Some(pref(app, f)).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    Config {
        device_name: device_name(app),
        password: opt(Field::Password),
        extensions: net::EXTENSIONS.map(String::from).to_vec(),
        is_read_sync_col: opt(Field::ReadCol),
        is_read_date_sync_col: opt(Field::DateCol),
        ..Config::default()
    }
}

// ------------------------------------------------------------------ wireless

/// "Waiting for Calibre…" and the like.
pub fn wireless_status(app: &App) -> String {
    let w = &app.cal.wl;
    match w.phase {
        Phase::Idle => "Not connected".into(),
        Phase::Waiting => "Waiting for Calibre\u{2026}".into(),
        Phase::Connected => match &w.receiving {
            Some((t, i, n)) => format!("Receiving {t} {i} of {n}"),
            None => format!("Connected to {}", w.host),
        },
    }
}

fn iso(ts: i64) -> String {
    // Civil date from days since 1970 (Howard Hinnant's algorithm).
    let (days, secs) = (ts.div_euclid(86400), ts.rem_euclid(86400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}+00:00", secs / 3600, secs % 3600 / 60, secs % 60)
}

/// The reading state of every book below `root`, keyed by its lpath there.
fn reading_states(app: &App, root: &Path) -> (Vec<(String, ReadState)>, HashMap<String, BookId>) {
    let mut states = Vec::new();
    let mut ids = HashMap::new();
    for b in app.lib.all(Sort::Title).unwrap_or_default() {
        let Ok(rel) = b.path.strip_prefix(root) else { continue };
        let lpath = rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
        states.push((
            lpath.clone(),
            ReadState { is_read: b.status == Status::Finished, last_read: b.last_read.map(iso), progress: Some(b.progress) },
        ));
        ids.insert(lpath, b.id);
    }
    (states, ids)
}

fn start_wireless(app: &mut App) {
    if app.cal.wl.running {
        return;
    }
    if app.cal.wl.paused {
        app.cal.wl.error = Some("Not while connected to a computer".into());
        return;
    }
    if app.cal.srv.dl.is_some() {
        app.cal.wl.error = Some("Wait for the download to finish".into());
        return;
    }
    if !app.wifi_on {
        app.cal.wl.error = Some("Join a Wi-Fi network first".into());
        app.cal.wl.last_try = Some(Instant::now());
        return;
    }
    let root = root(app);
    let (states, ids) = reading_states(app, &root);
    let before = states.iter().map(|(l, s)| (l.clone(), s.is_read)).collect();
    let stop = Arc::new(AtomicBool::new(false));
    let job = WirelessJob { cfg: config(app), root, states, stop: stop.clone() };
    let tx = app.cal.wl.tx.clone();
    std::thread::spawn(move || net::wireless(job, tx));
    let w = &mut app.cal.wl;
    w.phase = Phase::Waiting;
    w.stop = stop;
    w.ids = ids;
    w.before = before;
    w.running = true;
    w.last_try = Some(Instant::now());
    w.user_stopped = false;
    w.host.clear();
    w.library.clear();
    w.receiving = None;
    w.received = 0;
    w.removed = 0;
    w.error = None;
    w.note = None;
}

fn stop_wireless(app: &mut App) {
    app.cal.wl.stop.store(true, Ordering::Relaxed);
    app.cal.wl.user_stopped = true;
    app.cal.wl.phase = Phase::Idle;
    app.cal.wl.receiving = None;
}

/// Drain the session thread's messages. True when something to show changed.
fn poll_wireless(app: &mut App) -> bool {
    let mut changed = false;
    // Books stored or deleted on the device: the cached free space is stale.
    let mut wrote = false;
    while let Ok(m) = app.cal.wl.rx.try_recv() {
        changed = true;
        match m {
            WMsg::Found(host) => {
                app.cal.wl.host = host;
                app.cal.wl.phase = Phase::Connected;
                app.cal.wl.note = None;
            }
            WMsg::Note(n) => app.cal.wl.note = Some(n),
            WMsg::Event(e) => {
                let w = &mut app.cal.wl;
                match e {
                    Event::Connected { library } => w.library = library,
                    Event::Receiving { title, index, total } => w.receiving = Some((title, index, total)),
                    Event::BookReceived { .. } => {
                        wrote = true;
                        w.received += 1;
                        w.receiving = None;
                    }
                    Event::BookDeleted { .. } => {
                        wrote = true;
                        w.removed += 1;
                    }
                    Event::MetadataUpdated { .. } => {}
                    Event::Message(m) => w.note = Some(m),
                    Event::Disconnected => {}
                }
            }
            WMsg::Done(res, changes) => {
                let w = &mut app.cal.wl;
                w.running = false;
                w.receiving = None;
                if !w.user_stopped {
                    w.phase = Phase::Idle;
                }
                w.last_try = Some(Instant::now());
                if let Err(e) = res {
                    w.error = Some(e);
                }
                finish_session(app, changes);
            }
        }
    }
    if wrote {
        crate::sd::space_changed(app);
    }
    changed
}

/// After a session: apply the read flags Calibre changed, rescan the library.
fn finish_session(app: &mut App, changes: Vec<(String, ReadState)>) {
    for (lpath, st) in changes {
        let Some(id) = app.cal.wl.ids.get(&lpath).copied() else { continue };
        let Ok(b) = app.lib.book(id) else { continue };
        let want = if st.is_read {
            Status::Finished
        } else if b.progress > 0.001 {
            Status::Reading
        } else {
            Status::New
        };
        if b.status != want {
            let _ = app.lib.set_status(id, want);
        }
    }
    rescan(app);
}

fn rescan(app: &mut App) {
    match crate::index::scan(&mut app.lib) {
        Ok(r) if r.added + r.updated + r.removed > 0 => app.changed(),
        Ok(_) => {}
        Err(e) => app.cal.wl.error = Some(format!("library scan: {e}")),
    }
    app.changed();
}

// ------------------------------------------------------------- content server

fn send(app: &mut App, job: Job) {
    app.cal.srv.inflight += 1;
    let _ = app.cal.srv.tx.send(job);
}

fn load_books(app: &mut App, src: Src) {
    let (conn, lib) = (conn(app), app.cal.srv.lib.clone());
    let s = &mut app.cal.srv;
    s.token += 1;
    s.books = Load::Loading;
    s.books_src = Some(src.clone());
    let job = Job::Books { token: s.token, conn, lib, query: src.query, order: src.order, num: FETCH };
    send(app, job);
}

fn load_groups(app: &mut App, cat: Category) {
    let (conn, lib) = (conn(app), app.cal.srv.lib.clone());
    let s = &mut app.cal.srv;
    s.token += 1;
    s.groups = Load::Loading;
    s.groups_cat = Some(cat);
    let job = Job::Groups { token: s.token, conn, lib, cat };
    send(app, job);
}

fn poll_server(app: &mut App) -> bool {
    let mut changed = false;
    while let Ok(m) = app.cal.srv.rx.try_recv() {
        changed = true;
        let s = &mut app.cal.srv;
        match m {
            SMsg::Books { token, lib, libs, res } => {
                s.inflight = s.inflight.saturating_sub(1);
                if token != s.token {
                    continue;
                }
                if !lib.is_empty() {
                    s.lib = Some(lib);
                    s.libs = libs;
                }
                s.books = match res {
                    Ok(p) => {
                        for b in &p.items {
                            s.known.insert(b.id, b.clone());
                        }
                        Load::Done(Books { src: s.books_src.clone().unwrap_or(Src { title: String::new(), query: String::new(), order: Order::Newest }), items: p.items, total: p.total })
                    }
                    Err(e) => Load::Failed(e),
                };
            }
            SMsg::Groups { token, lib, libs, res } => {
                s.inflight = s.inflight.saturating_sub(1);
                if token != s.token {
                    continue;
                }
                if !lib.is_empty() {
                    s.lib = Some(lib);
                    s.libs = libs;
                }
                s.groups = match res {
                    Ok(g) => Load::Done(g),
                    Err(e) => Load::Failed(e),
                };
            }
            SMsg::Cover { id, img } => {
                s.inflight = s.inflight.saturating_sub(1);
                let g = img.map(|(w, h, pixels)| Rc::new(GreyImage { width: w, height: h, pixels }));
                s.covers.insert(id, g);
            }
            SMsg::Progress { id, done, total } => s.dl = Some((id, done, total)),
            SMsg::Downloaded { id, res } => {
                s.inflight = s.inflight.saturating_sub(1);
                s.dl = None;
                s.dl_stop = Arc::new(AtomicBool::new(false));
                match res {
                    Ok(lpath) => {
                        s.saved.insert(id, lpath);
                        s.notice = Some("Added to your library".into());
                        crate::sd::space_changed(app);
                        rescan(app);
                    }
                    Err(e) => app.cal.srv.notice = Some(if e.contains("cancel") { "Download cancelled".into() } else { format!("Download failed: {e}") }),
                }
            }
        }
    }
    changed
}

/// The books the last layout of the list showed (before the first layout: the first few).
fn shown_books<'a>(app: &App, items: &'a [RemoteBook]) -> &'a [RemoteBook] {
    let (first, n) = app.paged.get().map_or((0, 8), |i| (i.first, i.shown));
    let first = first.min(items.len());
    &items[first..(first + n).min(items.len())]
}

/// Cover requests for what the current screen shows, and listings that went stale.
fn feed_server(app: &mut App) {
    let page = match &app.screen {
        Screen::Cal(p) => p.clone(),
        _ => return,
    };
    let ids: Vec<u64> = match &page {
        Page::Books(src) => {
            if app.cal.srv.books_src.as_ref() != Some(src) && !matches!(app.cal.srv.books, Load::Loading) {
                load_books(app, src.clone());
                return;
            }
            match &app.cal.srv.books {
                Load::Done(b) => shown_books(app, &b.items).iter().map(|b| b.id).collect(),
                _ => vec![],
            }
        }
        Page::Detail(id) => vec![*id],
        _ => vec![],
    };
    let (conn, lib) = (conn(app), app.cal.srv.lib.clone());
    let Some(lib) = lib else { return };
    for id in ids {
        if app.cal.srv.asked.insert(id) {
            send(app, Job::Cover { conn: conn.clone(), lib: lib.clone(), id });
        }
    }
}

fn start_download(app: &mut App, id: u64) {
    if app.cal.srv.dl.is_some() {
        return;
    }
    if app.cal.wl.paused {
        app.cal.srv.notice = Some("Not while connected to a computer".into());
        return;
    }
    if app.cal.wl.phase == Phase::Connected {
        app.cal.srv.notice = Some("Disconnect from Calibre first".into());
        return;
    }
    let (Some(book), Some(lib)) = (app.cal.srv.known.get(&id).cloned(), app.cal.srv.lib.clone()) else { return };
    app.cal.srv.notice = None;
    app.cal.srv.dl = Some((id, 0, 0));
    let job = Job::Download { conn: conn(app), lib, book: Box::new(book), root: root(app), stop: app.cal.srv.dl_stop.clone() };
    send(app, job);
}

// --------------------------------------------------------------------- seam

pub fn view(app: &mut App, page: Page) -> E {
    view::view(app, page)
}

pub fn update(app: &mut App, _p: &mut Platform, msg: Msg) -> io::Result<Change> {
    match msg {
        Msg::Open(pg) => {
            if matches!(pg, Page::Server) {
                app.cal.srv.notice = None;
            }
            app.push(Screen::Cal(pg));
            Ok(Change::Screen)
        }
        Msg::Connect => {
            start_wireless(app);
            Ok(Change::Content)
        }
        Msg::Disconnect => {
            stop_wireless(app);
            Ok(Change::Content)
        }
        Msg::ToggleAuto => {
            let on = !auto(app);
            app.prefs.set("calibre.auto", if on { "1" } else { "0" });
            Ok(Change::Content)
        }
        Msg::Edit(f) => {
            app.cal.edit = Edit { text: pref(app, f), kb: KeyboardState::default(), masked: f.secret() };
            app.push(Screen::Cal(Page::Edit(f)));
            Ok(Change::Screen)
        }
        Msg::ToggleMask => {
            app.cal.edit.masked = !app.cal.edit.masked;
            Ok(Change::Content)
        }
        Msg::Key(k) => {
            let Screen::Cal(Page::Edit(f)) = app.screen.clone() else { return Ok(Change::Content) };
            let e = &mut app.cal.edit;
            match e.kb.apply(k, &mut e.text) {
                Some(KeyPress::Enter) => {
                    let v = app.cal.edit.text.trim().to_owned();
                    if f == Field::Search {
                        let c = app.update(AppMsg::Back);
                        if !v.is_empty() {
                            let src = Src { title: format!("\u{201c}{v}\u{201d}"), query: v, order: Order::Title };
                            app.cal.srv.books = Load::Idle;
                            app.cal.srv.books_src = None;
                            app.cal.srv.asked.clear();
                            app.push(Screen::Cal(Page::Books(src.clone())));
                            load_books(app, src);
                            return Ok(Change::Screen);
                        }
                        return Ok(c);
                    }
                    app.prefs.set(f.key(), v);
                    if f == Field::Url {
                        // A different server: forget what we know of the old one.
                        let s = &mut app.cal.srv;
                        s.lib = None;
                        s.libs.clear();
                        s.books = Load::Idle;
                        s.books_src = None;
                        s.groups = Load::Idle;
                        s.groups_cat = None;
                        s.covers.clear();
                        s.asked.clear();
                    }
                    Ok(app.update(AppMsg::Back))
                }
                Some(KeyPress::Hide) => Ok(app.update(AppMsg::Back)),
                _ => Ok(Change::Content),
            }
        }
        Msg::Browse(src) => {
            if conn(app).url.trim().is_empty() {
                app.cal.srv.notice = Some("Enter the server address first".into());
                return Ok(Change::Content);
            }
            app.cal.srv.asked.clear();
            load_books(app, src.clone());
            app.push(Screen::Cal(Page::Books(src)));
            Ok(Change::Screen)
        }
        Msg::Groups(cat) => {
            if conn(app).url.trim().is_empty() {
                app.cal.srv.notice = Some("Enter the server address first".into());
                return Ok(Change::Content);
            }
            load_groups(app, cat);
            app.push(Screen::Cal(Page::Groups(cat)));
            Ok(Change::Screen)
        }
        Msg::Group(cat, name) => {
            let src = Src { title: name.clone(), query: rosie_calibre::exact_query(cat.field(), &name), order: if cat == Category::Series { Order::Series } else { Order::Title } };
            app.cal.srv.asked.clear();
            load_books(app, src.clone());
            app.push(Screen::Cal(Page::Books(src)));
            Ok(Change::Screen)
        }
        Msg::Download(id) => {
            start_download(app, id);
            Ok(Change::Content)
        }
        Msg::CancelDownload => {
            app.cal.srv.dl_stop.store(true, Ordering::Relaxed);
            Ok(Change::Content)
        }
        Msg::NextLibrary => {
            let s = &mut app.cal.srv;
            if s.libs.len() > 1 {
                let i = s.libs.iter().position(|l| Some(&l.id) == s.lib.as_ref()).map_or(0, |i| (i + 1) % s.libs.len());
                s.lib = Some(s.libs[i].id.clone());
                s.books = Load::Idle;
                s.books_src = None;
                s.groups = Load::Idle;
                s.covers.clear();
                s.asked.clear();
                s.known.clear();
            }
            Ok(Change::Content)
        }
        Msg::Retry => {
            match app.screen.clone() {
                Screen::Cal(Page::Books(src)) => load_books(app, src),
                Screen::Cal(Page::Groups(cat)) => load_groups(app, cat),
                _ => {}
            }
            Ok(Change::Content)
        }
    }
}

fn pending_server(app: &App) -> bool {
    let s = &app.cal.srv;
    if s.inflight > 0 || s.dl.is_some() {
        return true;
    }
    match &app.screen {
        Screen::Cal(Page::Books(src)) => {
            s.books_src.as_ref() != Some(src)
                || match &s.books {
                    Load::Done(b) => shown_books(app, &b.items).iter().any(|b| !s.asked.contains(&b.id)),
                    _ => false,
                }
        }
        Screen::Cal(Page::Detail(id)) => !s.asked.contains(id),
        _ => false,
    }
}

/// True while this feature needs `tick` about once a second (background work).
/// A Calibre session is running (keeps the device awake).
pub fn syncing(app: &App) -> bool {
    app.cal.wl.running
}

pub fn wants_tick(app: &App) -> bool {
    let w = &app.cal.wl;
    w.running || pending_server(app) || (auto(app) && app.wifi_on && !w.user_stopped)
}

/// Called about once a second while `wants_tick`, and after each input batch.
/// `Some(change)`: redraw.
pub fn tick(app: &mut App, _p: &mut Platform) -> io::Result<Option<Change>> {
    let mut changed = poll_wireless(app);
    changed |= poll_server(app);
    feed_server(app);
    let w = &app.cal.wl;
    if auto(app) && app.wifi_on && !w.running && !w.user_stopped && !w.paused && w.last_try.map_or(true, |t| t.elapsed() >= RETRY_AUTO) {
        start_wireless(app);
        changed = true;
    }
    let visible = matches!(app.screen, Screen::Cal(_));
    Ok((changed && visible).then_some(Change::Content))
}

/// USB drive mode starts: stop the wireless session and a download (without counting it as
/// the user's stop, so auto-connect resumes later), refuse new ones, and wait for the
/// threads to let go of the books folder (a few seconds at most).
pub fn usb_quiesce(app: &mut App) {
    app.cal.wl.paused = true;
    app.cal.wl.stop.store(true, Ordering::Relaxed);
    app.cal.wl.phase = Phase::Idle;
    app.cal.wl.receiving = None;
    app.cal.srv.dl_stop.store(true, Ordering::Relaxed);
    let until = Instant::now() + Duration::from_secs(5);
    while (app.cal.wl.running || app.cal.srv.dl.is_some()) && Instant::now() < until {
        poll_wireless(app);
        poll_server(app);
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// USB drive mode ended: sessions and downloads are allowed again (auto-connect retries
/// on its own).
pub fn usb_resume(app: &mut App) {
    app.cal.wl.paused = false;
    app.cal.wl.last_try = None;
}

/// Rows this feature adds to the Settings tab (a section title and nav rows).
pub fn settings_rows(app: &App) -> Vec<E> {
    use crate::settings::parts::{nav_row, section};
    vec![
        section("Calibre"),
        nav_row("Calibre", Some(match app.cal.wl.phase {
            Phase::Idle => "Off".to_string(),
            Phase::Waiting => "Waiting".to_string(),
            Phase::Connected => "Connected".to_string(),
        }), AppMsg::Cal(Msg::Open(Page::Main)), false),
    ]
}

/// PNGs of this feature's screens for `rosie --sim`.
pub fn sim_shots(app: &mut App, p: &mut Platform, state: &SimHandle, out: &Path) -> io::Result<()> {
    shots::run(app, p, state, out)
}
