//! Advanced reader controls: tap zones, fixed-layout views, dictionary, highlights, notes
//! and bookmarks, footnotes, go to, reading statistics.
//!
//! Seam contract (called from app.rs / settings / main.rs; keep these signatures):
//! `State::new`, `Page`, `Msg`, `view`, `update`, `wants_tick`, `tick`,
//! `settings_rows`, `sim_shots`. Saved values go through `app.prefs` (crate::prefs).
//!
//! Layout of the module: `zones` (tap zones), `store` (annotations, per-book settings,
//! Markdown), `stats`, `view` (fixed-layout view maths), `ui` (pages, menu, cards),
//! `fixtures` (a PDF and a dictionary for the sim and the tests).
pub mod fixtures;
pub mod stats;
pub mod store;
mod ui;
pub mod view;
pub mod zones;

use crate::app::{App, Msg as AppMsg, Screen};
use crate::prefs::Prefs;
use crate::screens::reader;
use rosie_dict::Dictionary;
use rosie_platform::sim::SimHandle;
use rosie_platform::Platform;
use rosie_reader::{Crop, Fit, Location};
use rosie_ui::refresh::Change;
use rosie_ui::widget::*;
use stats::Stats;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};
use store::{Annotations, BookKey, Kind, Mark};
use zones::{Zone, Zones};

type E = El<AppMsg>;

/// Pages of definition text hold about this many characters.
const CARD_CHARS: usize = 330;

/// The open book's annotations and reading session.
pub struct BookState {
    pub id: rosie_library::BookId,
    /// Key of the stats record (the annotation file's name).
    pub bid: String,
    pub title: String,
    pub author: String,
    pub ann: Annotations,
    /// Unix time of the last page turn (reading time counts up to `IDLE_CAP` after it).
    last: i64,
    turns: u32,
}

/// A selection waiting for Highlight or Note.
#[derive(Clone, Debug, PartialEq)]
pub struct Selection {
    pub page: usize,
    pub text: String,
    pub rects: Vec<(i32, i32, u32, u32)>,
}

/// The card over the page.
#[derive(Clone, Debug, PartialEq)]
pub enum Popup {
    /// A word and its definition (paged).
    Define { sel: Selection, dict: String, pages: Vec<String>, at: usize, found: bool },
    /// A selected passage.
    Selected(Selection),
    /// "Tap the last word": the first word is chosen.
    Picking { from: (i32, i32), sel: Selection },
    /// A footnote.
    Foot { text: String, target: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Bookmarks,
    Highlights,
    Notes,
}

impl Tab {
    pub const ALL: [Tab; 3] = [Tab::Bookmarks, Tab::Highlights, Tab::Notes];
    pub fn name(self) -> &'static str {
        match self {
            Tab::Bookmarks => "Bookmarks",
            Tab::Highlights => "Highlights",
            Tab::Notes => "Notes",
        }
    }
    fn kind(self) -> Kind {
        match self {
            Tab::Bookmarks => Kind::Bookmark,
            Tab::Highlights => Kind::Highlight,
            Tab::Notes => Kind::Note,
        }
    }
}

/// Screen state that is not saved.
pub struct Ui {
    pub popup: Option<Popup>,
    pub tab: Tab,
    /// Result of the last export: a path or an error text.
    pub exported: Option<String>,
    /// Go to: typed digits, and whether they are a percentage.
    pub go_digits: String,
    pub go_percent: bool,
    /// The note being written, its text, and the selection it belongs to.
    pub note: String,
    pub note_kb: KeyboardState,
    pub note_sel: Option<Selection>,
    /// Page marks computed for the shown page: (page, pages, marks, font bits) and the rects.
    marks_cache: Option<((usize, usize, usize, u32), Vec<(i32, i32, u32, u32)>)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DictInfo {
    pub ifo: PathBuf,
    pub name: String,
}

/// This feature's state, kept in `App`.
pub struct State {
    pub zones: Zones,
    pub stats: Stats,
    pub book: Option<BookState>,
    pub ui: Ui,
    pub dicts: Vec<DictInfo>,
    /// The opened dictionary, with the file stamp it was opened at.
    dict: Option<(PathBuf, Stamp, Arc<Dictionary>)>,
    /// A dictionary being opened on a background thread (see `prewarm`).
    pending: Option<(PathBuf, Stamp, JoinHandle<io::Result<Dictionary>>)>,
    /// When `dicts` was last scanned.
    scanned: Option<Instant>,
    pub books: PathBuf,
    data: PathBuf,
    pub utc_off: i32,
    /// The refresh setting of the app before the open book changed it.
    saved_full: Option<u32>,
}

impl State {
    pub fn new(p: &Platform, prefs: &Prefs) -> State {
        let paths = p.system.paths();
        State {
            zones: Zones::load(prefs),
            stats: Stats::load(&paths.data),
            book: None,
            ui: Ui {
                popup: None,
                tab: Tab::Bookmarks,
                exported: None,
                go_digits: String::new(),
                go_percent: false,
                note: String::new(),
                note_kb: KeyboardState::default(),
                note_sel: None,
                marks_cache: None,
            },
            dicts: Vec::new(),
            dict: None,
            pending: None,
            scanned: None,
            books: paths.books.clone(),
            data: paths.data.clone(),
            utc_off: p.clock.utc_offset(),
            saved_full: None,
        }
    }

    fn ann_dir(&self) -> PathBuf {
        self.data.join("annotations")
    }

    pub fn dict_dir(&self) -> PathBuf {
        self.books.join("dictionaries")
    }

    /// Looks for dictionaries below `<books>/dictionaries`. Reads only the `.ifo` files.
    pub fn scan_dicts(&mut self) {
        self.dicts = rosie_dict::find(&self.dict_dir())
            .into_iter()
            .map(|ifo| {
                let name = rosie_dict::info(&ifo).map(|i| i.name).unwrap_or_else(|_| ifo.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
                DictInfo { ifo, name }
            })
            .collect();
        self.scanned = Some(Instant::now());
    }

    /// The chosen dictionary's entry (the first found when none is chosen). Another app may
    /// install or remove dictionaries while Rosie runs, so the (cheap, `.ifo`-only) scan is
    /// repeated when the list is empty, when the wanted or opened `.ifo` is gone or the
    /// wanted one is not listed, and otherwise at most every `RESCAN` of wall time.
    fn pick(&mut self, want: &str) -> Option<DictInfo> {
        let listed = |s: &State| s.dicts.iter().any(|d| d.ifo.to_string_lossy() == want);
        let stale = self.dicts.is_empty()
            || self.scanned.is_none_or(|t| t.elapsed() >= RESCAN)
            || (!want.is_empty() && !listed(self))
            || (!want.is_empty() && !Path::new(want).exists())
            || self.dict.as_ref().is_some_and(|(p, ..)| !p.exists());
        if stale {
            self.scan_dicts();
        }
        self.dicts.iter().find(|d| d.ifo.to_string_lossy() == want).or_else(|| self.dicts.first()).cloned()
    }

    /// The chosen dictionary, opened: the cached one while its `.ifo`/`.idx` are unchanged
    /// (path + length + mtime), else the prewarmed one, else opened here.
    fn dictionary(&mut self, want: &str) -> Option<(String, Arc<Dictionary>)> {
        let Some(info) = self.pick(want) else {
            // Nothing left: let go of the files of a removed dictionary.
            self.dict = None;
            self.pending = None;
            return None;
        };
        let stamp = stamp(&info.ifo);
        if let Some((p, st, d)) = &self.dict {
            if *p == info.ifo && *st == stamp {
                return Some((info.name, d.clone()));
            }
        }
        self.dict = None;
        let mut opened = None;
        if let Some((p, st, h)) = self.pending.take() {
            // Same work as below, already under way: wait for it rather than start over.
            if p == info.ifo && st == stamp {
                opened = h.join().ok().and_then(Result::ok);
            }
        }
        let d = match opened {
            Some(d) => d,
            None => match Dictionary::open(&info.ifo) {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("rosie: dictionary {}: {e}", info.ifo.display());
                    return None;
                }
            },
        };
        let d = Arc::new(d);
        self.dict = Some((info.ifo.clone(), stamp, d.clone()));
        Some((info.name, d))
    }

    /// Starts opening the chosen dictionary on a thread (a book was just opened), so the
    /// first long press finds it ready. Nothing to do when it is open or already opening.
    pub fn prewarm(&mut self, want: &str) {
        let Some(info) = self.pick(want) else { return };
        let stamp = stamp(&info.ifo);
        let have = self.dict.as_ref().is_some_and(|(p, st, _)| *p == info.ifo && *st == stamp);
        let busy = self.pending.as_ref().is_some_and(|(p, st, _)| *p == info.ifo && *st == stamp);
        if have || busy {
            return;
        }
        let ifo = info.ifo.clone();
        self.pending = Some((info.ifo, stamp, std::thread::spawn(move || Dictionary::open(&ifo))));
    }
}

/// How long the list of dictionaries is trusted before it is scanned again.
const RESCAN: Duration = Duration::from_secs(5);

/// Length and modification time of the `.ifo` and the `.idx`: a changed file is reopened.
type Stamp = [Option<(u64, SystemTime)>; 2];

fn stamp(ifo: &Path) -> Stamp {
    let m = |p: PathBuf| std::fs::metadata(p).ok().map(|m| (m.len(), m.modified().unwrap_or(SystemTime::UNIX_EPOCH)));
    [m(ifo.to_path_buf()), m(ifo.with_extension("idx"))]
}

/// Full screens of this feature (`Screen::Readx(Page)`).
#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    /// Settings: reading controls.
    Main,
    Zones,
    Dict,
    Stats,
    GoTo,
    /// Bookmarks, highlights and notes of the open book.
    Annots,
    /// The keyboard page for a note.
    Note,
    /// View, page refresh and (fixed layout) fit, zoom, crop, columns, tone.
    View,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ViewMsg {
    Fit(Fit),
    Zoom(i32),
    /// 0 none, 1 automatic, 2 manual.
    CropMode(u8),
    CropStep(view::Side, i32),
    Columns(u8),
    Reflow(bool),
    Contrast(i32),
    Gamma(i32),
    Landscape(bool),
    Reset,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Open(Page),
    /// A tap on the page while a menu or card is open, or a pick is pending.
    PageTap(i32, i32),
    /// A long press on the page.
    PageHold(i32, i32),
    /// A tap on the n-th link of the page.
    Link(usize),
    /// The bookmark zone of the page.
    ZoneBookmark,
    ToggleBookmark,
    Close,
    // tap zones
    ZoneAction(Zone),
    ZoneStep(Zone, i32),
    SwapKeys,
    ZonesReset,
    // cards
    DefPage(i32),
    Highlight,
    NoteStart,
    Pick,
    FootGo,
    // annotations
    Tab(Tab),
    Jump(usize),
    Delete(usize),
    Export,
    Key(KeyPress),
    NoteSave,
    // go to
    GoDigit(u8),
    GoBack,
    GoPercent(bool),
    GoStep(i32),
    GoApply,
    // view and refresh
    View(ViewMsg),
    /// Full refresh every n pages for this book (`None`: the app's setting).
    Refresh(Option<u32>),
    PickDict(Option<usize>),
}

impl Msg {
    /// Taps on the page itself show no pressed feedback.
    pub fn silent(&self) -> bool {
        matches!(self, Msg::PageTap(..) | Msg::PageHold(..) | Msg::Link(_) | Msg::ZoneBookmark)
    }
}

pub fn msg(m: Msg) -> AppMsg {
    AppMsg::Readx(m)
}

pub fn view(app: &mut App, page: Page) -> E {
    ui::view(app, page)
}

/// The tap zones and the menu tiles etc. live in `ui`; the reader asks for them here.
pub use ui::{menu_panel, overlay_cards, PageMarks};

// ---------------------------------------------------------------- opening and closing

/// What a book needs to know before it is opened.
pub struct OpenOpts {
    pub view: rosie_reader::View,
    pub pdf_reflow: bool,
}

/// A book is opening: load its annotations and settings (the refresh rate applies at once).
pub fn open_book(app: &mut App, id: rosie_library::BookId, path: &Path, title: &str, author: &str) -> OpenOpts {
    close_book(app);
    let key = BookKey::new(&app.readx.books, path);
    let bid = key.file_name();
    let ann = Annotations::load(&app.readx.ann_dir(), key);
    let opts = OpenOpts {
        view: ann.setting("view").map(view::decode).unwrap_or_default(),
        pdf_reflow: ann.setting("reflow") == Some("1"),
    };
    let refresh = ann.setting("refresh").and_then(|v| v.parse::<u32>().ok());
    app.readx.ui.popup = None;
    app.readx.ui.marks_cache = None;
    app.readx.book = Some(BookState { id, bid, title: title.to_string(), author: author.to_string(), ann, last: app.now, turns: 0 });
    apply_refresh(app, refresh);
    let want = app.prefs.str("readx.dict").unwrap_or("").to_string();
    app.readx.prewarm(&want);
    opts
}

/// Sets the planner's page-refresh interval for this book; `None` restores the app's.
fn apply_refresh(app: &mut App, n: Option<u32>) {
    match n {
        Some(n) => {
            app.readx.saved_full.get_or_insert(app.full_every());
            app.set_full_every_pages(n);
        }
        None => {
            if let Some(n) = app.readx.saved_full.take() {
                app.set_full_every_pages(n);
            }
        }
    }
}

/// The book is closing: reading time, annotations and the refresh rate are put away.
pub fn close_book(app: &mut App) {
    let off = app.readx.utc_off;
    let now = app.now;
    if let Some(mut b) = app.readx.book.take() {
        let dt = (now - b.last).clamp(0, 60) as u64;
        app.readx.stats.add(stats::day_of(now, off), &b.bid, &b.title, dt, 0);
        if let Err(e) = b.ann.save() {
            eprintln!("rosie: annotations: {e}");
        }
        if let Err(e) = app.readx.stats.save() {
            eprintln!("rosie: statistics: {e}");
        }
    }
    apply_refresh(app, None);
    app.readx.ui.popup = None;
}

/// A page turn happened in the open book: count it and the reading time.
pub fn on_page_turn(app: &mut App) {
    let (now, off) = (app.now, app.readx.utc_off);
    let Some(b) = &mut app.readx.book else { return };
    let dt = (now - b.last).clamp(0, stats::IDLE_CAP) as u64;
    b.last = now;
    b.turns += 1;
    let save = b.turns % 20 == 0;
    let (bid, title) = (b.bid.clone(), b.title.clone());
    app.readx.stats.add(stats::day_of(now, off), &bid, &title, dt, 1);
    if save {
        if let Err(e) = app.readx.stats.save() {
            eprintln!("rosie: statistics: {e}");
        }
    }
}

/// Back pressed: closes a card first. `true` when it did.
pub fn back(app: &mut App) -> bool {
    if matches!(app.screen, Screen::Reader(_)) && app.readx.ui.popup.take().is_some() {
        return true;
    }
    false
}

// ---------------------------------------------------------------- the page

/// Marks to draw on the shown page.
pub fn page_marks(app: &mut App) -> PageMarks {
    ui::page_marks(app)
}

fn chapter_of(app: &App, page: usize) -> String {
    app.reader.as_ref().map(|r| r.chapter(page)).unwrap_or_default()
}

fn now(app: &App) -> i64 {
    app.now
}

/// The bookmarks of the open book: index in the annotations and page in this layout.
fn bookmark_pages(app: &App) -> Vec<(usize, usize)> {
    let (Some(r), Some(b)) = (&app.reader, &app.readx.book) else { return vec![] };
    let Some(doc) = r.doc() else { return vec![] };
    b.ann
        .marks
        .iter()
        .enumerate()
        .filter(|(_, m)| m.kind == Kind::Bookmark)
        .filter_map(|(i, m)| Some((i, doc.page_of(&m.loc.parse::<Location>().ok()?).ok()?)))
        .collect()
}

/// The current page carries a bookmark.
pub fn is_bookmarked(app: &App) -> bool {
    app.reader.as_ref().is_some_and(|r| bookmark_pages(app).iter().any(|(_, p)| *p == r.page))
}

fn toggle_bookmark(app: &mut App) -> Change {
    let Some(r) = &app.reader else { return Change::Content };
    let page = r.page;
    let (w, h) = app.size();
    let Some(doc) = r.doc() else { return Change::Content };
    let Ok(loc) = doc.location(page) else { return Change::Content };
    let words: Vec<String> = if plain_page(app).is_some() { doc.words(page, w, h).unwrap_or_default().into_iter().take(7).map(|w| w.text).collect() } else { vec![] };
    let chapter = r.chapter(page);
    let t = now(app);
    let marked: Vec<usize> = bookmark_pages(app).into_iter().filter(|(_, p)| *p == page).map(|(i, _)| i).collect();
    let Some(b) = &mut app.readx.book else { return Change::Content };
    if marked.is_empty() {
        b.ann.add(Mark { kind: Kind::Bookmark, at: t, loc: loc.to_string(), chapter, text: words.join(" "), note: String::new(), hint: 0 });
    } else {
        for i in marked.into_iter().rev() {
            b.ann.remove(i);
        }
    }
    if let Err(e) = b.ann.save() {
        eprintln!("rosie: annotations: {e}");
    }
    app.readx.ui.marks_cache = None;
    Change::Content
}

// ---------------------------------------------------------------- update

pub fn update(app: &mut App, p: &mut Platform, msg: Msg) -> io::Result<Change> {
    app.readx.utc_off = p.clock.utc_offset();
    Ok(match msg {
        Msg::Open(pg) => {
            match pg {
                Page::GoTo => {
                    app.readx.ui.go_digits.clear();
                    app.readx.ui.go_percent = false;
                }
                Page::Dict => app.readx.scan_dicts(),
                Page::Annots => app.readx.ui.exported = None,
                _ => {}
            }
            app.push(Screen::Readx(pg));
            Change::Screen
        }
        Msg::Close => {
            app.readx.ui.popup = None;
            Change::Content
        }
        Msg::PageTap(x, y) => page_tap(app, x, y),
        Msg::PageHold(x, y) => page_hold(app, x, y),
        Msg::Link(i) => link_tap(app, i),
        Msg::ZoneBookmark | Msg::ToggleBookmark => toggle_bookmark(app),
        Msg::ZoneAction(z) => {
            let a = app.readx.zones.action(z).cycle();
            app.readx.zones.set_action(z, a);
            save_zones(app);
            Change::Content
        }
        Msg::ZoneStep(z, d) => {
            app.readx.zones.step(z, d);
            save_zones(app);
            Change::Content
        }
        Msg::SwapKeys => {
            app.readx.zones.swap_keys = !app.readx.zones.swap_keys;
            save_zones(app);
            Change::Content
        }
        Msg::ZonesReset => {
            app.readx.zones = Zones::default();
            save_zones(app);
            Change::Content
        }
        Msg::DefPage(d) => {
            if let Some(Popup::Define { pages, at, .. }) = &mut app.readx.ui.popup {
                *at = (*at as i32 + d).clamp(0, pages.len() as i32 - 1) as usize;
            }
            Change::Content
        }
        Msg::Highlight => {
            let sel = match app.readx.ui.popup.take() {
                Some(Popup::Define { sel, .. }) | Some(Popup::Selected(sel)) | Some(Popup::Picking { sel, .. }) => Some(sel),
                _ => None,
            };
            if let Some(sel) = sel {
                add_mark(app, Kind::Highlight, &sel, "");
            }
            Change::Content
        }
        Msg::NoteStart => {
            let sel = match app.readx.ui.popup.take() {
                Some(Popup::Define { sel, .. }) | Some(Popup::Selected(sel)) | Some(Popup::Picking { sel, .. }) => Some(sel),
                _ => None,
            };
            app.readx.ui.note.clear();
            app.readx.ui.note_kb = KeyboardState::default();
            app.readx.ui.note_sel = sel;
            app.push(Screen::Readx(Page::Note));
            Change::Screen
        }
        Msg::Pick => {
            if let Some(Popup::Define { sel, .. }) = app.readx.ui.popup.take() {
                let from = sel.rects.first().map(|r| (r.0 + r.2 as i32 / 2, r.1 + r.3 as i32 / 2)).unwrap_or((0, 0));
                app.readx.ui.popup = Some(Popup::Picking { from, sel });
            }
            Change::Content
        }
        Msg::FootGo => {
            let Some(Popup::Foot { target, .. }) = app.readx.ui.popup.take() else { return Ok(Change::Content) };
            reader::goto(app, target)
        }
        Msg::Tab(t) => {
            app.readx.ui.tab = t;
            app.page = 0;
            Change::Content
        }
        Msg::Jump(i) => {
            let loc = app.readx.book.as_ref().and_then(|b| b.ann.marks.get(i)).and_then(|m| m.loc.parse::<Location>().ok());
            let page = loc.and_then(|l| app.reader.as_ref().and_then(|r| r.doc()).and_then(|d| d.page_of(&l).ok()));
            leave_pages(app);
            match page {
                Some(pg) => reader::goto(app, pg),
                None => Change::Screen,
            }
        }
        Msg::Delete(i) => {
            if let Some(b) = &mut app.readx.book {
                b.ann.remove(i);
                let _ = b.ann.save();
            }
            app.readx.ui.marks_cache = None;
            Change::Content
        }
        Msg::Export => {
            app.readx.ui.exported = Some(match export(app) {
                Ok(path) => format!("Saved to {}", path.display()),
                Err(e) => format!("Could not save the notes ({e})."),
            });
            Change::Content
        }
        Msg::Key(k) => {
            let mut text = std::mem::take(&mut app.readx.ui.note);
            let out = app.readx.ui.note_kb.apply(k, &mut text);
            app.readx.ui.note = text;
            if out == Some(KeyPress::Enter) {
                return update(app, p, Msg::NoteSave);
            }
            Change::Content
        }
        Msg::NoteSave => {
            if let Some(sel) = app.readx.ui.note_sel.take() {
                let note = app.readx.ui.note.trim().to_string();
                let kind = if note.is_empty() { Kind::Highlight } else { Kind::Note };
                add_mark(app, kind, &sel, &note);
            }
            app.readx.ui.note.clear();
            if matches!(app.screen, Screen::Readx(Page::Note)) {
                app.pop();
            }
            Change::Screen
        }
        Msg::GoDigit(d) => {
            let ui = &mut app.readx.ui;
            if ui.go_digits.len() < 4 {
                if ui.go_digits == "0" {
                    ui.go_digits.clear();
                }
                ui.go_digits.push((b'0' + d) as char);
            }
            Change::Content
        }
        Msg::GoBack => {
            app.readx.ui.go_digits.pop();
            Change::Content
        }
        Msg::GoPercent(on) => {
            // Keep the place: convert what is typed.
            let (page, pages) = app.reader.as_ref().map_or((0, 1), |r| (r.page, r.pages));
            app.readx.ui.go_percent = on;
            app.readx.ui.go_digits = if on { format!("{}", ((page + 1) * 100 / pages.max(1)).min(100)) } else { format!("{}", page + 1) };
            Change::Content
        }
        Msg::GoStep(d) => {
            let (cur, max) = go_value(app);
            let v = (cur as i64 + d as i64).clamp(if app.readx.ui.go_percent { 0 } else { 1 }, max as i64);
            app.readx.ui.go_digits = v.to_string();
            Change::Content
        }
        Msg::GoApply => {
            let Some(r) = &app.reader else { return Ok(Change::Content) };
            let pages = r.pages;
            let (v, max) = go_value(app);
            let page = if app.readx.ui.go_percent { ((v.min(100) * pages) / 100).min(pages - 1) } else { v.clamp(1, max) - 1 };
            leave_pages(app);
            reader::goto(app, page)
        }
        Msg::View(m) => {
            view_msg(app, m);
            Change::Content
        }
        Msg::Refresh(n) => {
            if let Some(b) = &mut app.readx.book {
                b.ann.set_setting("refresh", n.map(|n| n.to_string()));
                let _ = b.ann.save();
            }
            apply_refresh(app, n);
            Change::Content
        }
        Msg::PickDict(i) => {
            let v = i.and_then(|i| app.readx.dicts.get(i)).map(|d| d.ifo.to_string_lossy().into_owned()).unwrap_or_default();
            app.prefs.set("readx.dict", v);
            Change::Content
        }
    })
}

fn save_zones(app: &mut App) {
    let z = app.readx.zones.clone();
    z.save(&mut app.prefs);
}

/// Pops the reader sub-pages (Go to, Notes, ...) back to the book itself.
/// The screen has another size (`crate::rotate`): a selection and the highlight cache are
/// page coordinates of the old layout.
pub fn resized(app: &mut App) {
    app.readx.ui.popup = None;
    app.readx.ui.marks_cache = None;
}

fn leave_pages(app: &mut App) {
    while matches!(app.screen, Screen::Readx(_)) {
        if !app.pop() {
            break;
        }
    }
}

/// The value typed in Go to (or the current place when nothing is typed) and its maximum.
pub fn go_value(app: &App) -> (usize, usize) {
    let (page, pages) = app.reader.as_ref().map_or((0, 1), |r| (r.page, r.pages));
    let max = if app.readx.ui.go_percent { 100 } else { pages };
    let typed = app.readx.ui.go_digits.parse::<usize>().ok();
    (typed.unwrap_or(if app.readx.ui.go_percent { ((page + 1) * 100 / pages.max(1)).min(100) } else { page + 1 }), max)
}

fn add_mark(app: &mut App, kind: Kind, sel: &Selection, note: &str) {
    let chapter = chapter_of(app, sel.page);
    let t = now(app);
    let loc = app.reader.as_ref().and_then(|r| r.doc()).and_then(|d| d.location(sel.page).ok()).map(|l| l.to_string()).unwrap_or_default();
    let (w, h) = app.size();
    let hint = sel.rects.first().and_then(|r0| {
        let words = app.reader.as_ref()?.doc()?.words(sel.page, w, h).ok()?;
        let d = |x: &rosie_reader::Word| ((x.rect.0 - r0.0).abs() + (x.rect.1 - r0.1).abs()) as i64;
        words.iter().enumerate().min_by_key(|(_, x)| d(x)).map(|(i, _)| i)
    });
    if let Some(b) = &mut app.readx.book {
        b.ann.add(Mark { kind, at: t, loc, chapter, text: sel.text.clone(), note: note.to_string(), hint: hint.unwrap_or(0) });
        if let Err(e) = b.ann.save() {
            eprintln!("rosie: annotations: {e}");
        }
    }
    app.readx.ui.marks_cache = None;
}

// ---------------------------------------------------------------- touches on the page

fn page_tap(app: &mut App, x: i32, y: i32) -> Change {
    let (w, h) = app.size();
    match app.readx.ui.popup.take() {
        Some(Popup::Picking { from, mut sel }) => {
            let page = sel.page;
            let got = app.reader.as_ref().and_then(|r| r.doc()).and_then(|d| d.text_in(page, w, h, from, (x, y)).ok());
            match got {
                Some((text, rects)) if !text.trim().is_empty() => {
                    sel.text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                    sel.rects = rects;
                    app.readx.ui.popup = Some(Popup::Selected(sel));
                }
                _ => {}
            }
            Change::Content
        }
        Some(_) => Change::Content,
        None => {
            // The menu is open: a tap on the page closes it.
            reader::toggle_menu(app)
        }
    }
}

fn plain_page(app: &App) -> Option<(usize, &rosie_reader::Document)> {
    let r = app.reader.as_ref()?;
    (view::is_plain(&r.view) || !r.doc()?.is_fixed_layout()).then_some(())?;
    Some((r.page, r.doc()?))
}

fn page_hold(app: &mut App, x: i32, y: i32) -> Change {
    let (w, h) = app.size();
    let Some((page, doc)) = plain_page(app) else { return Change::Content };
    let Ok(Some(word)) = doc.word_at(page, w, h, x, y) else { return Change::Content };
    let text = word.text.trim().to_string();
    if text.is_empty() {
        return Change::Content;
    }
    let (dict_name, pages, found) = {
        let want = app.prefs.str("readx.dict").unwrap_or("").to_string();
        match app.readx.dictionary(&want) {
            None => (String::new(), vec!["No dictionary found. Put StarDict dictionaries in the dictionaries folder of your books (Settings, Reading, Dictionary).".to_string()], false),
            Some((name, d)) => match d.define(&text) {
                Ok(Some(def)) => {
                    let mut body = String::new();
                    for e in &def.entries {
                        if !body.is_empty() {
                            body.push('\n');
                        }
                        if def.entries.len() > 1 {
                            body.push_str(&e.headword);
                            body.push_str(": ");
                        }
                        body.push_str(&e.text);
                    }
                    (name, paginate(&body, CARD_CHARS), true)
                }
                Ok(None) => (name, vec![format!("No entry for \u{201c}{}\u{201d}.", text.trim_matches(|c: char| !c.is_alphanumeric()))], false),
                Err(e) => (name, vec![format!("The dictionary could not be read ({e}).")], false),
            },
        }
    };
    let sel = Selection { page, text, rects: vec![word.rect] };
    app.readx.ui.popup = Some(Popup::Define { sel, dict: dict_name, pages, at: 0, found });
    if let Some(r) = &mut app.reader {
        r.menu = false;
    }
    Change::Content
}

/// Splits `s` into pages of about `n` characters at line ends or blanks.
pub fn paginate(s: &str, n: usize) -> Vec<String> {
    let mut pages = Vec::new();
    let mut cur = String::new();
    for line in s.lines() {
        for word in line.split_whitespace() {
            if cur.chars().count() + word.chars().count() + 1 > n && !cur.is_empty() {
                pages.push(std::mem::take(&mut cur));
            }
            if !cur.is_empty() && !cur.ends_with('\n') {
                cur.push(' ');
            }
            cur.push_str(word);
        }
        cur.push('\n');
    }
    if !cur.trim().is_empty() {
        pages.push(cur.trim_end().to_string());
    }
    if pages.is_empty() {
        pages.push(String::new());
    }
    pages
}

/// The links of the shown page.
pub fn page_links(app: &App) -> Vec<rosie_reader::Link> {
    let (w, h) = app.size();
    let Some((page, doc)) = plain_page(app) else { return vec![] };
    doc.links(page, w, h).unwrap_or_default().into_iter().filter(|l| matches!(l.target, rosie_reader::LinkTarget::Page(_))).collect()
}

fn link_tap(app: &mut App, i: usize) -> Change {
    let links = page_links(app);
    let Some(l) = links.get(i) else { return Change::Content };
    let rosie_reader::LinkTarget::Page(target) = l.target else { return Change::Content };
    let text = app.reader.as_ref().and_then(|r| r.doc()).and_then(|d| d.link_text(l, 700).ok()).unwrap_or_default();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return reader::goto(app, target);
    }
    app.readx.ui.popup = Some(Popup::Foot { text, target });
    Change::Content
}

// ---------------------------------------------------------------- the view

fn bbox_of(r: &reader::Reader, page: usize) -> (f32, f32, f32, f32) {
    match (r.view.crop, r.doc()) {
        (Crop::Auto, Some(d)) => d.content_bbox(page).unwrap_or((0.0, 0.0, 1.0, 1.0)),
        _ => (0.0, 0.0, 1.0, 1.0),
    }
}

/// A page key or tap in a fixed-layout book: pans (or changes column) when the view
/// has more to show. `None`: turn the page as usual.
pub fn advance_view(app: &mut App, dir: i32) -> Option<Change> {
    let (w, h) = app.size();
    let r = app.reader.as_mut()?;
    if !r.doc()?.is_fixed_layout() {
        return None;
    }
    let bb = bbox_of(r, r.page);
    let old = r.view.clone();
    let mut v = old.clone();
    let step = view::advance(&mut v, dir, w, h, bb);
    r.view = v;
    match step {
        view::Step::Panned => {
            r.menu = false;
            Some(reader::rerender(app))
        }
        view::Step::Page(_) => {
            let at_edge = (dir > 0 && r.page + 1 >= r.pages) || (dir < 0 && r.page == 0);
            if at_edge {
                r.view = old;
                return Some(Change::Content);
            }
            None
        }
    }
}

/// A vertical swipe pans a zoomed fixed-layout page. `true` when it moved.
pub fn pan(app: &mut App, dx: i32, dy: i32) -> Option<Change> {
    let (w, h) = app.size();
    let r = app.reader.as_mut()?;
    if !r.doc()?.is_fixed_layout() {
        return None;
    }
    let bb = bbox_of(r, r.page);
    let mut v = r.view.clone();
    let moved = view::pan_by(&mut v, dx, dy, w, h, bb);
    r.view = v;
    moved.then(|| reader::rerender(app))
}

/// Swipes up and down only mean something on a pannable page.
pub fn pannable(app: &App) -> bool {
    app.reader.as_ref().is_some_and(|r| matches!(app.screen, Screen::Reader(_)) && r.doc().is_some_and(|d| d.is_fixed_layout()) && r.view.zoom > 1.0)
}

fn view_msg(app: &mut App, m: ViewMsg) {
    let (w, h) = app.size();
    if let ViewMsg::Reflow(on) = m {
        if let Some(b) = &mut app.readx.book {
            b.ann.set_setting("reflow", on.then(|| "1".to_string()));
            let _ = b.ann.save();
        }
        reader::reopen(app);
        return;
    }
    let Some(r) = &mut app.reader else { return };
    let v = &mut r.view;
    match m {
        ViewMsg::Fit(f) => v.fit = f,
        ViewMsg::Zoom(d) => v.zoom = view::zoom_step(v.zoom, d),
        ViewMsg::CropMode(0) => v.crop = Crop::None,
        ViewMsg::CropMode(1) => v.crop = Crop::Auto,
        ViewMsg::CropMode(_) => {
            if !matches!(v.crop, Crop::Manual { .. }) {
                v.crop = view::manual([5, 5, 5, 5]);
            }
        }
        ViewMsg::CropStep(side, d) => {
            let mut mg = view::margins(&v.crop);
            let i = view::Side::ALL.iter().position(|s| *s == side).unwrap_or(0);
            mg[i] = (mg[i] as i32 + 2 * d).clamp(0, 40) as u32;
            v.crop = view::manual(mg);
        }
        ViewMsg::Columns(n) => {
            v.columns = n;
            v.column = 0;
        }
        ViewMsg::Contrast(d) => v.contrast = (((v.contrast * 10.0).round() + d as f32) / 10.0).clamp(0.5, 2.5),
        ViewMsg::Gamma(d) => v.gamma = (((v.gamma * 10.0).round() + d as f32) / 10.0).clamp(0.5, 2.5),
        ViewMsg::Landscape(on) => v.landscape = on,
        ViewMsg::Reset => *v = rosie_reader::View::default(),
        ViewMsg::Reflow(_) => {}
    }
    if !matches!(m, ViewMsg::Contrast(_) | ViewMsg::Gamma(_) | ViewMsg::Landscape(_)) {
        v.pan = (0.0, 0.0);
        if !matches!(m, ViewMsg::Columns(_)) {
            v.column = 0;
        }
    }
    let _ = (w, h);
    let enc = view::encode(&r.view);
    let default = r.view == rosie_reader::View::default();
    if let Some(b) = &mut app.readx.book {
        b.ann.set_setting("view", (!default).then_some(enc));
        let _ = b.ann.save();
    }
    reader::rerender(app);
}

// ---------------------------------------------------------------- export

/// Writes `<books>/notes/<title>.md`; the path.
pub fn export(app: &mut App) -> io::Result<PathBuf> {
    let Some(b) = &app.readx.book else { return Err(io::Error::other("no book is open")) };
    let doc = app.reader.as_ref().and_then(|r| r.doc());
    let page_of = |loc: &str| -> Option<usize> { loc.parse::<Location>().ok().and_then(|l| doc?.page_of(&l).ok()).map(|p| p + 1) };
    let md = store::markdown(&b.title, &b.author, &b.ann.marks, &page_of);
    let dir = app.readx.books.join("notes");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{}.md", store::safe_name(&b.title)));
    std::fs::write(&path, md)?;
    Ok(path)
}

// ---------------------------------------------------------------- seam

/// True while this feature needs `tick` about once a second (background work).
pub fn wants_tick(_app: &App) -> bool {
    false
}

/// Called about once a second while `wants_tick`, and after each input batch.
/// `Some(change)`: redraw.
pub fn tick(app: &mut App, p: &mut Platform) -> io::Result<Option<Change>> {
    app.readx.utc_off = p.clock.utc_offset();
    Ok(None)
}

/// Rows this feature adds to the Settings tab (a section title and nav rows).
pub fn settings_rows(app: &App) -> Vec<E> {
    ui::settings_rows(app)
}

/// PNGs of this feature's screens for `rosie --sim`.
pub fn sim_shots(app: &mut App, p: &mut Platform, state: &SimHandle, out: &Path) -> io::Result<()> {
    ui::sim_shots(app, p, state, out)
}

#[cfg(test)]
mod tests;
