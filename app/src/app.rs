//! The app: state, `view` (state to widget tree), `update` (message to state change),
//! and the input loop. Elm-like; screens live in `screens/`.
use crate::screens;
use crate::screens::{reader, search};
use crate::covers::Covers;
use rosie_library::{Book, BookId, Config, Folder, Group, HiddenWhy, Library, ScanReport, Sort, Status, ThumbSizes};
use rosie_platform::{BatteryState, Event, Platform, Refresh};
use rosie_ui::canvas::{Canvas, GreyImage};
use rosie_ui::gesture::{Dir, Gesture, Recognizer};
use rosie_ui::refresh::{Change, Planner};
use rosie_ui::text::Text;
use rosie_ui::widget::{self, El};
use rosie_ui::Rect;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Home,
    Library,
    Apps,
    Settings,
}

impl Tab {
    pub const ALL: [Tab; 4] = [Tab::Home, Tab::Library, Tab::Apps, Tab::Settings];
    pub fn index(self) -> usize {
        Tab::ALL.iter().position(|t| *t == self).unwrap_or(0)
    }
}

/// Which books the Library shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    All,
    /// Status New.
    Unread,
    Reading,
    Finished,
}

impl Filter {
    pub fn keeps(self, st: Status) -> bool {
        match self {
            Filter::All => true,
            Filter::Unread => st == Status::New,
            Filter::Reading => st == Status::Reading,
            Filter::Finished => st == Status::Finished,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Screen {
    Root(Tab),
    Details(BookId),
    Author(String),
    SeriesBooks(String),
    /// The books of one Calibre collection / tag.
    CollectionBooks(String),
    /// One folder of the card (`Library::folder`).
    Folder(std::path::PathBuf),
    Reader(BookId),
    /// The table of contents of the open book.
    Contents(BookId),
    Search,
    /// Books the user hid and files the filter dropped (`Library::hidden`).
    Hidden,
    /// A settings page below the Settings tab (`crate::settings`).
    Setting(crate::settings::Page),
    // Feature screens (each module owns its `Page`).
    Typo(crate::typo::Page),
    Quick(crate::quick::Page),
    Timeset(crate::timeset::Page),
    Cal(crate::cal::Page),
    Apps(crate::apps::Page),
    Readx(crate::readx::Page),
}

/// What the Library groups the books by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Books,
    Authors,
    Series,
    Collections,
    Folders,
}

/// How the Library draws books.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Covers,
    List,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    /// Swallows taps on a sheet; no feedback.
    Swallow,
    /// Closes the sheet; no feedback.
    Dismiss,
    Tab(Tab),
    Back,
    PagePrev,
    PageNext,
    Open(BookId),
    Read(BookId),
    OpenAuthor(String),
    OpenSeries(String),
    OpenCollection(String),
    OpenFolder(std::path::PathBuf),
    SeeAll,
    SetView(View),
    SetLayout(Layout),
    SetFilter(Filter),
    SetSource(crate::sd::Source),
    /// The Library's options sheet.
    OpenOptions,
    SetSort(Sort),
    /// Book actions of the Library (`crate::shelf`).
    Shelf(crate::shelf::Msg),
    ToggleFinished(BookId),
    ToggleLight,
    Brightness(u8),
    Warmth(u8),
    CycleFull,
    /// Step the auto-sleep delay (Settings > Sleep & power).
    CycleSleep,
    OpenSearch,
    /// A key of the on-screen keyboard (Search).
    Key(rosie_ui::widget::KeyPress),
    /// Screen-update settings (`crate::eink`).
    Eink(crate::eink::Msg),
    ShowKeyboard,
    /// A tap in the reader's page zones: no pressed feedback.
    ReaderTurn(i32),
    ReaderMenu,
    /// Text size steps (+1 / -1) in the reader.
    TextSize(i32),
    OpenToc,
    /// Jump to a page of the open book (from Contents).
    Goto(usize),
    /// Handled by `crate::settings::update`.
    Set(crate::settings::Msg),
    // Feature messages (routed by `dispatch` to the module's `update`).
    Typo(crate::typo::Msg),
    Quick(crate::quick::Msg),
    Timeset(crate::timeset::Msg),
    Cal(crate::cal::Msg),
    Apps(crate::apps::Msg),
    Readx(crate::readx::Msg),
    /// The power menu (`crate::power`).
    Power(crate::power::Msg),
}

impl Msg {
    /// Taps that show no pressed feedback.
    pub fn silent(&self) -> bool {
        matches!(self, Msg::Dismiss | Msg::Swallow | Msg::ReaderTurn(_) | Msg::ReaderMenu) || matches!(self, Msg::Readx(m) if m.silent())
    }
}

type ShelfKey = (Sort, Filter, crate::sd::Source);

/// The first books of a series or collection and its author, for the group lists.
#[derive(Clone, Default)]
pub struct GroupInfo {
    pub author: String,
    pub firsts: Vec<Book>,
}

/// The hidden books and the rows of the Hidden screen.
pub struct HiddenList {
    pub items: Vec<(Book, HiddenWhy)>,
}

/// Query results and lists prepared for the screens, kept until the library changes.
#[derive(Default)]
struct Cache {
    all: HashMap<Sort, Rc<Vec<Book>>>,
    /// The Books view: `all` with the filter and the storage choice applied.
    shelf: Option<(ShelfKey, Rc<Vec<Book>>)>,
    authors: Option<Rc<Vec<Group>>>,
    series: Option<Rc<Vec<Group>>>,
    tags: Option<Rc<Vec<Group>>>,
    series_info: Option<Rc<HashMap<String, GroupInfo>>>,
    tag_info: Option<Rc<HashMap<String, GroupInfo>>>,
    /// Books of one author / series / collection (`'a'`, `'s'`, `'c'` and the name).
    of: HashMap<(char, String), Rc<Vec<Book>>>,
    folders: HashMap<Option<PathBuf>, Rc<Folder>>,
    /// Lowercase search text of each book of `all(Sort::Title)`.
    hay: Option<Rc<Vec<String>>>,
    hidden: Option<Rc<HiddenList>>,
}

pub const FULL_CYCLE: [u32; 4] = [4, 8, 16, 0];
/// A swipe down that starts this close to the top opens the quick settings.
pub const QUICK_EDGE: i32 = 120;
/// How often features with background work are looked at.
pub const TICK: Duration = Duration::from_secs(1);

pub struct App {
    pub lib: Library,
    /// Rosie's data folder (font file for the reader, ...).
    pub data_dir: PathBuf,
    cache: RefCell<Cache>,
    pub text: Text,
    /// Shared with the virtual lists, which fetch covers while they lay out.
    pub(crate) covers: Rc<RefCell<Covers>>,
    pub(crate) idx: crate::index::State,
    pub reader: Option<reader::Reader>,
    /// Body text size of the reader, in points.
    pub font_pt: f32,
    pub search: search::State,
    canvas: Canvas,
    /// What the panel shows now (including a pressed control).
    shown: Vec<u8>,
    planner: Planner,
    rec: Recognizer,
    tree: Option<El<Msg>>,
    pressed: Option<Rect>,
    /// The screen was drawn since the next page's pictures were last made ready (`warm_next_page`).
    warm_due: bool,

    pub screen: Screen,
    stack: Vec<(Screen, usize)>,
    pub page: usize,
    /// Page count of the paged view built last.
    pub pages: usize,
    /// Written by a `Paged` widget at layout: its page count wins over `pages`.
    pub paged: rosie_ui::widget::PageSink,
    pub view: View,
    pub layout: Layout,
    pub filter: Filter,
    /// Internal storage, the SD card or both (Library).
    pub source: crate::sd::Source,
    pub sort: Sort,
    /// Generic "a sheet is open" flag some settings pages use (Library sheets are in `shelf`).
    pub sort_open: bool,
    /// The Library's sheets (options, book actions, delete confirmation).
    pub shelf: crate::shelf::State,
    /// Counts library changes; screens with prepared lists compare it.
    pub gen: u64,

    pub light_on: bool,
    pub brightness: u8,
    pub warmth: u8,
    light_dirty: bool,
    pub wifi_on: bool,
    pub full_cycle: usize,
    pub settings: crate::settings::State,
    /// When `Power::suspend` last returned (power-key debounce, `settings::WAKE_IGNORE`).
    pub last_wake: Option<Instant>,
    /// Overnight maintenance (`crate::overnight`): while headless nothing is drawn.
    pub(crate) overnight: crate::overnight::State,
    /// The button map and press state (`<books>/eros/keymap.toml`, see `crate::keymap`).
    pub keys: crate::keymap::Keys,
    /// Saved settings (`<data>/settings.txt`), one key prefix per feature.
    pub prefs: crate::prefs::Prefs,
    pub typo: crate::typo::State,
    pub quick: crate::quick::State,
    pub orient: crate::orient::State,
    pub timeset: crate::timeset::State,
    pub cal: crate::cal::State,
    pub apps: crate::apps::State,
    pub readx: crate::readx::State,
    pub sd: crate::sd::State,
    /// USB drive mode (`crate::usb`).
    pub usb: crate::usb::State,
    /// USB accessories (`crate::usbhost`).
    pub usbhost: crate::usbhost::State,
    /// WireGuard tunnels (`crate::vpn`).
    pub vpn: crate::vpn::State,
    /// The packet filter (`crate::firewall`).
    pub firewall: crate::firewall::State,
    /// The mouse cursor (`crate::pointer`).
    pub(crate) pointer: crate::pointer::State,
    /// Attached USB keyboards and mice (`crate::hwkeys`).
    pub hwkeys: crate::hwkeys::State,
    /// The power menu (`crate::power`).
    pub power: crate::power::State,
    /// Printers, where the system can print (`crate::printers`).
    pub printers: crate::printers::State,
    /// Sound, where the device has it (`crate::audio`).
    pub audio: crate::audio::State,
    /// The books folder chooser (`crate::folder`).
    pub folder: crate::folder::State,

    /// Status bar clock, from `Platform::clock` (set on every redraw).
    time: String,
    /// Unix time at the last redraw.
    pub now: i64,
    sim: bool,
    battery_fixed: Option<BatteryState>,
    battery: Option<BatteryState>,
    last_ms: u64,
    last_at: Instant,
    pub(crate) skew_ms: u64,
    /// `now_ms()` of the last input or wake (auto-sleep counts from here, see `crate::idle`).
    pub(crate) idle_from: u64,
}

impl App {
    /// `sim`: fixed clock and battery so pictures are deterministic.
    pub fn new(p: &Platform, sim: bool) -> App {
        let (w, h) = p.display.size();
        let (b, wm) = p.light.as_ref().map(|l| l.get()).unwrap_or((60, 40));
        let paths = p.system.paths();
        rosie_reader::set_page_cache_dir(Some(paths.data.join("cache/pages")));
        let prefs = if sim { crate::prefs::Prefs::load(&paths.data.join("sim")) } else { crate::prefs::Prefs::load(&paths.data) };
        let lib = open_library(&paths, &crate::folder::books_dir(&prefs, &paths), crate::sd::initial_sources(p));
        // The UI starts in its saved rotation (a quarter turn swaps the sides).
        let (w, h) = crate::rotate::start_rotation(&prefs).ui_size(w, h);
        let mut text = Text::new();
        text.set_scale(crate::typo::saved_ui_scale(&prefs));
        App {
            lib,
            data_dir: paths.data.clone(),
            cache: RefCell::new(Cache::default()),
            text,
            covers: Rc::new(RefCell::new(Covers::default())),
            idx: Default::default(),
            reader: None,
            font_pt: prefs.get_or("reader.font_pt", 11.0f32).clamp(reader::MIN_PT, reader::MAX_PT),
            search: search::State::default(),
            canvas: Canvas::new(w, h),
            shown: vec![255; (w * h) as usize],
            planner: {
                let mut pl = Planner::new(w, h);
                pl.set_policy(crate::eink::policy(&prefs));
                pl.set_foresee(crate::eink::foresee(&prefs));
                pl
            },
            rec: Recognizer::new(),
            tree: None,
            pressed: None,
            warm_due: false,
            screen: Screen::Root(Tab::Home),
            stack: Vec::new(),
            page: 0,
            pages: 1,
            paged: Default::default(),
            view: View::Books,
            layout: Layout::Covers,
            filter: Filter::All,
            source: crate::sd::Source::All,
            sort: Sort::Recent,
            sort_open: false,
            shelf: Default::default(),
            gen: 0,
            light_on: b > 0,
            brightness: if b > 0 { b } else { 60 },
            warmth: wm,
            light_dirty: false,
            wifi_on: false,
            full_cycle: 1,
            settings: crate::settings::State::new(p),
            last_wake: None,
            overnight: Default::default(),
            typo: crate::typo::State::new(p, &prefs),
            quick: crate::quick::State::new(p, &prefs),
            orient: crate::orient::State::new(p),
            timeset: crate::timeset::State::new(p, &prefs),
            cal: crate::cal::State::new(p, &prefs),
            apps: crate::apps::State::new(p, &prefs),
            readx: crate::readx::State::new(p, &prefs),
            sd: crate::sd::State::new(p),
            usb: crate::usb::State::new(p),
            usbhost: crate::usbhost::State::new(p),
            vpn: crate::vpn::State::new(p),
            firewall: crate::firewall::State::new(p),
            pointer: crate::pointer::State::new(w, h),
            hwkeys: Default::default(),
            power: Default::default(),
            folder: Default::default(),
            audio: crate::audio::State::new(p),
            printers: crate::printers::State::new(p),
            prefs,
            time: clock_text(p),
            now: p.clock.unix(),
            sim,
            battery_fixed: sim.then_some(BatteryState { percent: 76, charging: false }),
            battery: p.battery.as_ref().and_then(|b| b.state()),
            keys: crate::keymap::Keys::with_map(crate::keymap::load_map(&crate::keymap::file_in(&paths))),
            last_ms: 0,
            last_at: Instant::now(),
            skew_ms: 0,
            idle_from: 0,
        }
    }

    // ---------------------------------------------------------------- queries

    /// Use `lib` from now on and return the old library (USB drive mode closes the files
    /// of the real one while the storage is exported). Cached results and covers go.
    pub(crate) fn swap_library(&mut self, lib: Library) -> Library {
        self.changed();
        self.covers.borrow_mut().clear();
        std::mem::replace(&mut self.lib, lib)
    }

    /// Drop the cached covers of books whose cover or metadata changed.
    pub(crate) fn evict_covers(&mut self, ids: &[BookId]) {
        self.covers.borrow_mut().evict(ids);
    }

    /// Forget cached query results (after a change to the library).
    pub fn changed(&mut self) {
        *self.cache.borrow_mut() = Cache::default();
        self.gen += 1;
    }

    pub fn book(&self, id: BookId) -> Option<Book> {
        self.lib.book(id).ok()
    }

    /// Every book, sorted; hidden ones are not in it.
    pub fn all(&self, sort: Sort) -> Rc<Vec<Book>> {
        if let Some(v) = self.cache.borrow().all.get(&sort) {
            return v.clone();
        }
        let v = Rc::new(self.lib.all(sort).unwrap_or_default());
        self.cache.borrow_mut().all.insert(sort, v.clone());
        v
    }

    /// The Books view: sorted, with the Show filter and the storage choice applied.
    pub fn shelf_books(&self) -> Rc<Vec<Book>> {
        let key = (self.sort, self.filter, self.source);
        if let Some((k, v)) = &self.cache.borrow().shelf {
            if *k == key {
                return v.clone();
            }
        }
        let all = self.all(self.sort);
        let v = if self.filter == Filter::All && self.source == crate::sd::Source::All {
            all
        } else {
            Rc::new(all.iter().filter(|b| self.filter.keeps(b.status) && self.source.keeps(self.sd.on_sd(&b.path))).cloned().collect())
        };
        self.cache.borrow_mut().shelf = Some((key, v.clone()));
        v
    }

    pub fn authors(&self) -> Rc<Vec<Group>> {
        if let Some(v) = &self.cache.borrow().authors {
            return v.clone();
        }
        let v = Rc::new(self.lib.authors().unwrap_or_default());
        self.cache.borrow_mut().authors = Some(v.clone());
        v
    }

    pub fn series(&self) -> Rc<Vec<Group>> {
        if let Some(v) = &self.cache.borrow().series {
            return v.clone();
        }
        let v = Rc::new(self.lib.series().unwrap_or_default());
        self.cache.borrow_mut().series = Some(v.clone());
        v
    }

    /// Tags and Calibre collections.
    pub fn tags(&self) -> Rc<Vec<Group>> {
        if let Some(v) = &self.cache.borrow().tags {
            return v.clone();
        }
        let v = Rc::new(self.lib.tags().unwrap_or_default());
        self.cache.borrow_mut().tags = Some(v.clone());
        v
    }

    /// First covers and author of every series, from one pass over the library.
    pub fn series_info(&self) -> Rc<HashMap<String, GroupInfo>> {
        if let Some(v) = &self.cache.borrow().series_info {
            return v.clone();
        }
        let v = Rc::new(crate::screens::library::group_info(&self.all(Sort::Title), false));
        self.cache.borrow_mut().series_info = Some(v.clone());
        v
    }

    pub fn tag_info(&self) -> Rc<HashMap<String, GroupInfo>> {
        if let Some(v) = &self.cache.borrow().tag_info {
            return v.clone();
        }
        let v = Rc::new(crate::screens::library::group_info(&self.all(Sort::Title), true));
        self.cache.borrow_mut().tag_info = Some(v.clone());
        v
    }

    /// Books of one author (`'a'`), series (`'s'`) or collection (`'c'`).
    pub fn books_of(&self, kind: char, name: &str) -> Rc<Vec<Book>> {
        let key = (kind, name.to_string());
        if let Some(v) = self.cache.borrow().of.get(&key) {
            return v.clone();
        }
        let v = Rc::new(match kind {
            'a' => self.lib.by_author(name).unwrap_or_default(),
            's' => self.lib.by_series(name).unwrap_or_default(),
            _ => crate::screens::library::collection_books(self, name),
        });
        self.cache.borrow_mut().of.insert(key, v.clone());
        v
    }

    pub fn folder(&self, dir: Option<&Path>) -> Rc<Folder> {
        let key = dir.map(Path::to_path_buf);
        if let Some(v) = self.cache.borrow().folders.get(&key) {
            return v.clone();
        }
        let v = Rc::new(self.lib.folder(dir).unwrap_or(Folder { path: key.clone(), folders: vec![], books: vec![] }));
        self.cache.borrow_mut().folders.insert(key, v.clone());
        v
    }

    /// Lowercase text to search in, one entry per book of `all(Sort::Title)`.
    pub fn search_hay(&self) -> Rc<Vec<String>> {
        if let Some(v) = &self.cache.borrow().hay {
            return v.clone();
        }
        let v: Vec<String> = self
            .all(Sort::Title)
            .iter()
            .map(|b| {
                let mut s = b.title.to_lowercase();
                for t in b.authors.iter().chain(b.series.iter().map(|s| &s.name)).chain(b.tags.iter()) {
                    s.push('\n');
                    s.push_str(&t.to_lowercase());
                }
                s
            })
            .collect();
        let v = Rc::new(v);
        self.cache.borrow_mut().hay = Some(v.clone());
        v
    }

    /// Hidden books: those the user hid first, then those the filter dropped.
    pub fn hidden(&self) -> Rc<HiddenList> {
        if let Some(v) = &self.cache.borrow().hidden {
            return v.clone();
        }
        let v = Rc::new(HiddenList { items: self.lib.hidden().unwrap_or_default() });
        self.cache.borrow_mut().hidden = Some(v.clone());
        v
    }

    /// The book being read most recently.
    pub fn current(&self) -> Option<Book> {
        self.lib.continue_reading(1).ok().and_then(|v| v.into_iter().next())
    }

    pub fn recently_added(&self, n: usize) -> Vec<Book> {
        self.lib.recently_added(n).unwrap_or_default()
    }

    /// A cover scaled for `w` x `h` (see `Covers::get`).
    pub fn cover(&mut self, b: &Book, w: u32, h: u32) -> Rc<GreyImage> {
        let covers = self.covers.clone();
        let img = covers.borrow_mut().get(&mut self.text, b, w, h);
        self.want_covers();
        img
    }

    /// Tell the library which covers the screen lacks, so it makes them next.
    pub(crate) fn want_covers(&mut self) {
        for id in self.covers.borrow_mut().take_wanted() {
            self.lib.want_cover(id);
        }
    }

    /// Screen size in pixels.
    pub fn size(&self) -> (u32, u32) {
        (self.canvas.width, self.canvas.height)
    }

    pub fn time(&self) -> String {
        self.time.clone()
    }

    pub fn battery(&self) -> Option<BatteryState> {
        self.battery_fixed.or(self.battery)
    }

    pub fn full_every(&self) -> u32 {
        FULL_CYCLE[self.full_cycle]
    }

    /// The UI has another size (`crate::rotate`): canvas, the panel picture, planner, pointer
    /// and the open gestures start over, and the next redraw is one full GC16 of the panel.
    pub(crate) fn resize(&mut self, w: u32, h: u32) {
        self.canvas = Canvas::new(w, h);
        self.shown = vec![255; (w * h) as usize];
        self.planner.resize(w, h);
        self.rec = Recognizer::new();
        self.pointer = crate::pointer::State::new(w, h);
        self.tree = None;
        self.pressed = None;
    }

    /// The next redraw is a GC16 full refresh (after an app used the panel).
    pub fn force_full(&mut self) {
        self.planner.force_full();
    }

    /// The message and press rect of a tap at (x, y) on the current tree.
    #[cfg(test)]
    pub fn hit(&self, x: i32, y: i32) -> Option<(Msg, Rect)> {
        self.tree.as_ref().and_then(|t| t.tap(x, y))
    }

    // ---------------------------------------------------------------- view

    pub fn view(&mut self) -> El<Msg> {
        self.paged.set(None);
        // Exported to a computer: only this page, nothing of the library.
        if self.usb.locked() {
            return crate::usb::page(self);
        }
        // Switching off or restarting: only what the panel keeps showing.
        if let Some(how) = self.power.ending {
            return crate::power::end_view(self, how);
        }
        let mut root = match self.screen.clone() {
            Screen::Root(Tab::Home) => screens::home::view(self),
            Screen::Root(Tab::Library) => screens::library::view(self),
            Screen::Root(Tab::Settings) => screens::settings::view(self),
            Screen::Details(id) => screens::details::view(self, id),
            Screen::Author(name) => screens::library::author_view(self, &name),
            Screen::SeriesBooks(name) => screens::library::series_view(self, &name),
            Screen::CollectionBooks(name) => screens::library::collection_view(self, &name),
            Screen::Folder(dir) => screens::library::folder_view(self, &dir),
            Screen::Reader(_) => reader::view(self),
            Screen::Contents(_) => reader::contents_view(self),
            Screen::Search => search::view(self),
            Screen::Hidden => screens::library::hidden_view(self),
            Screen::Setting(pg) => crate::settings::view(self, pg),
            Screen::Root(Tab::Apps) => crate::apps::view(self, crate::apps::Page::Main),
            Screen::Typo(pg) => crate::typo::view(self, pg),
            Screen::Quick(pg) => crate::quick::view(self, pg),
            Screen::Timeset(pg) => crate::timeset::view(self, pg),
            Screen::Cal(pg) => crate::cal::view(self, pg),
            Screen::Apps(pg) => crate::apps::view(self, pg),
            Screen::Readx(pg) => crate::readx::view(self, pg),
        };
        if self.shelf.any() {
            root = crate::shelf::overlays(self, root);
        }
        if self.quick.open {
            root = crate::quick::overlay(self, root);
        }
        let root = crate::apps::notice_over(self, root);
        let root = crate::power::overlay(self, root);
        crate::usb::overlay_over(self, crate::usbhost::overlay_over(self, root))
    }

    // ---------------------------------------------------------------- update

    /// Go back one screen without side effects (reader sub-pages).
    pub(crate) fn pop(&mut self) -> bool {
        match self.stack.pop() {
            Some((s, page)) => {
                self.screen = s;
                self.page = page;
                true
            }
            None => false,
        }
    }

    /// Page-refresh interval of the panel planner (a book may override the setting).
    pub fn set_full_every_pages(&mut self, n: u32) {
        self.planner.set_full_every_pages(n);
    }

    pub(crate) fn push(&mut self, s: Screen) {
        let prev = std::mem::replace(&mut self.screen, s);
        self.stack.push((prev, self.page));
        self.page = 0;
        self.sort_open = false;
        self.shelf.close();
    }

    /// Leave a book that is open (save the place) before going elsewhere.
    pub(crate) fn close_book(&mut self) -> bool {
        let open = matches!(self.screen, Screen::Reader(_) | Screen::Contents(_)) || self.stack.iter().any(|(s, _)| matches!(s, Screen::Reader(_)));
        if open {
            reader::close(self);
        }
        open
    }

    /// The tab the current screen belongs to: the screen itself, else the bottom of the
    /// stack (Home when neither is a tab, as under the sleep image).
    pub(crate) fn root_tab(&self) -> Tab {
        std::iter::once(&self.screen)
            .chain(self.stack.iter().map(|(s, _)| s))
            .find_map(|s| match s {
                Screen::Root(t) => Some(*t),
                _ => None,
            })
            .unwrap_or(Tab::Home)
    }

    /// A reader screen is somewhere below the current one.
    pub(crate) fn on_stack_reader(&self) -> bool {
        self.stack.iter().any(|(s, _)| matches!(s, Screen::Reader(_)))
    }

    /// Show `s` as the only screen (no way back): the sim's pictures, tests.
    pub fn show(&mut self, s: Screen) {
        self.close_book();
        self.stack.clear();
        self.page = 0;
        self.sort_open = false;
        self.shelf.close();
        match s {
            Screen::Reader(id) => {
                self.screen = Screen::Reader(id);
                reader::open(self, id);
            }
            Screen::Search => {
                self.screen = Screen::Search;
                search::open(self);
            }
            s => self.screen = s,
        }
    }

    pub(crate) fn root(&mut self, t: Tab) {
        self.stack.clear();
        self.screen = Screen::Root(t);
        self.page = 0;
        self.sort_open = false;
        self.shelf.close();
    }

    pub fn update(&mut self, msg: Msg) -> Change {
        match msg {
            Msg::Swallow => Change::Content,
            Msg::Dismiss => {
                self.sort_open = false;
                self.shelf.close();
                Change::Content
            }
            Msg::Tab(t) => {
                if self.screen == Screen::Root(t) {
                    self.sort_open = false;
                    self.shelf.close();
                    return Change::Content;
                }
                let was_open = self.close_book();
                self.root(t);
                if was_open { Change::LeaveBook } else { Change::Screen }
            }
            Msg::Back => {
                // Back closes whatever is drawn on top first: the power menu, quick
                // settings, an app sheet.
                if self.power.open {
                    self.power.open = false;
                    return Change::Content;
                }
                if self.quick.open {
                    self.quick.open = false;
                    return Change::Content;
                }
                if self.apps.sheet.is_some() {
                    self.apps.sheet = None;
                    return Change::Content;
                }
                if crate::readx::back(self) {
                    return Change::Content;
                }
                if self.sort_open {
                    self.sort_open = false;
                    return Change::Content;
                }
                if self.shelf.back() {
                    return Change::Content;
                }
                let leaving_book = matches!(self.screen, Screen::Reader(_));
                if leaving_book {
                    reader::close(self);
                }
                match self.stack.pop() {
                    Some((s, page)) => {
                        self.screen = s;
                        self.page = page;
                        if leaving_book { Change::LeaveBook } else { Change::Screen }
                    }
                    None => Change::Content,
                }
            }
            Msg::PagePrev => self.turn(-1),
            Msg::PageNext => self.turn(1),
            Msg::Open(id) => {
                self.push(Screen::Details(id));
                Change::Screen
            }
            Msg::Read(id) => {
                self.push(Screen::Reader(id));
                reader::open(self, id);
                Change::Screen
            }
            Msg::OpenSearch => {
                self.push(Screen::Search);
                search::open(self);
                Change::Screen
            }
            Msg::Key(k) => search::key(self, k),
            Msg::ShowKeyboard => {
                self.search.kb_open = true;
                self.page = 0;
                Change::Content
            }
            Msg::ReaderTurn(d) => self.turn(d),
            Msg::ReaderMenu => reader::toggle_menu(self),
            Msg::TextSize(d) => reader::text_size(self, d),
            Msg::OpenToc => {
                let Screen::Reader(id) = self.screen else { return Change::Content };
                self.push(Screen::Contents(id));
                Change::Screen
            }
            Msg::Goto(p) => {
                if matches!(self.screen, Screen::Contents(_)) {
                    if let Some((s, page)) = self.stack.pop() {
                        self.screen = s;
                        self.page = page;
                    }
                }
                reader::goto(self, p)
            }
            Msg::OpenAuthor(a) => {
                self.push(Screen::Author(a));
                Change::Screen
            }
            Msg::OpenSeries(s) => {
                self.push(Screen::SeriesBooks(s));
                Change::Screen
            }
            Msg::OpenCollection(s) => {
                self.push(Screen::CollectionBooks(s));
                Change::Screen
            }
            Msg::OpenFolder(d) => {
                self.push(Screen::Folder(d));
                Change::Screen
            }
            Msg::SeeAll => {
                self.root(Tab::Library);
                self.view = View::Books;
                self.filter = Filter::All;
                self.source = crate::sd::Source::All;
                self.sort = Sort::Added;
                Change::Screen
            }
            Msg::SetView(v) => {
                self.view = v;
                self.page = 0;
                Change::Content
            }
            Msg::SetFilter(f) => {
                self.filter = f;
                self.page = 0;
                Change::Content
            }
            Msg::SetSource(s) => {
                self.source = s;
                self.page = 0;
                Change::Content
            }
            Msg::SetLayout(l) => {
                self.layout = l;
                self.page = 0;
                Change::Content
            }
            Msg::OpenOptions => crate::shelf::open_options(self),
            Msg::SetSort(s) => {
                self.sort = s;
                self.page = 0;
                Change::Content
            }
            Msg::Shelf(m) => crate::shelf::update(self, m),
            Msg::ToggleFinished(id) => {
                if let Some(b) = self.book(id) {
                    let now = if b.status == Status::Finished { Status::New } else { Status::Finished };
                    if let Err(e) = self.lib.set_status(id, now) {
                        eprintln!("rosie: {e}");
                    }
                    self.changed();
                }
                self.shelf.close();
                Change::Content
            }
            Msg::ToggleLight => {
                self.light_on = !self.light_on;
                self.light_dirty = true;
                Change::Content
            }
            Msg::Brightness(v) => {
                self.brightness = v;
                self.light_dirty = true;
                Change::Content
            }
            Msg::Warmth(v) => {
                self.warmth = v;
                self.light_dirty = true;
                Change::Content
            }
            // Routed by `dispatch` (they need the platform).
            Msg::Set(_) | Msg::Typo(_) | Msg::Quick(_) | Msg::Timeset(_) | Msg::Cal(_) | Msg::Apps(_) | Msg::Readx(_) | Msg::Eink(_) | Msg::Power(_) => Change::Content,
            Msg::CycleSleep => {
                crate::idle::cycle(self);
                Change::Content
            }
            Msg::CycleFull => {
                self.full_cycle = (self.full_cycle + 1) % FULL_CYCLE.len();
                self.planner.set_full_every_pages(self.full_every());
                Change::Content
            }
        }
    }

    fn turn(&mut self, d: i32) -> Change {
        if matches!(self.screen, Screen::Reader(_)) && !self.power.open {
            return reader::turn(self, d);
        }
        if self.sort_open || self.shelf.any() || self.power.open {
            return Change::Content;
        }
        let max = self.pages.saturating_sub(1);
        self.page = (self.page as i32 + d).clamp(0, max as i32) as usize;
        Change::Content
    }

    // ---------------------------------------------------------------- drawing

    /// Take the page count a `Paged` widget found while laying out the last tree.
    pub fn sync_pages(&mut self) {
        if let Some(i) = self.paged.get() {
            self.pages = i.pages;
            self.page = i.page;
        }
    }

    /// Build the tree, draw it, and present what changed.
    pub fn redraw(&mut self, p: &mut Platform, change: Change) -> io::Result<()> {
        // Overnight maintenance runs on the sleep image: nothing may be drawn.
        if self.overnight.headless {
            return Ok(());
        }
        if let Some(b) = p.battery.as_ref().and_then(|b| b.state()) {
            self.battery = Some(b);
        }
        self.time = crate::timeset::clock_text(&self.timeset, p);
        self.now = p.clock.unix();
        let mut tree = self.view();
        let (w, h) = (self.canvas.width, self.canvas.height);
        let mut c = Canvas::new(w, h);
        widget::render(&mut tree, &mut self.text, &mut c);
        self.sync_pages();
        self.want_covers();
        let caps = p.display.caps();
        self.planner.set_panel(caps.fast, caps.temperature);
        self.planner.set_direct(caps.direct);
        p.display.quick_greys(crate::eink::quick_greys(&self.prefs));
        rosie_ui::refresh::set_dots(crate::eink::dots(&self.prefs));
        let plan = self.planner.plan_at(&self.shown, &c.pixels, change, self.now_ms());
        crate::eink::log("redraw", self.planner.decisions());
        if !plan.is_empty() {
            crate::rotate::present(p, self.quick.rotation, &c, &plan)?;
        }
        self.shown.copy_from_slice(&c.pixels);
        self.canvas = c;
        self.tree = Some(tree);
        self.pressed = None;
        self.warm_due = true;
        self.reoverlay(p)
    }

    /// While nothing is asked for: the next page of the list on the screen is laid out and
    /// drawn once into nothing, so that its covers and icons are decoded and its text is
    /// measured when the page is turned to. Nothing on the panel or in the app changes.
    pub(crate) fn warm_next_page(&mut self) {
        if !std::mem::take(&mut self.warm_due) {
            return;
        }
        // Only the lists of books and apps: their pages are built from the app's state
        // alone. (Other screens keep things between two drawings that this would disturb.)
        let list = matches!(
            self.screen,
            Screen::Root(Tab::Library | Tab::Apps) | Screen::Author(_) | Screen::SeriesBooks(_) | Screen::CollectionBooks(_) | Screen::Folder(_)
        );
        if self.overnight.headless || !list || self.sort_open || self.shelf.any() || self.page + 1 >= self.pages {
            return;
        }
        let keep = (self.page, self.paged.get());
        self.page += 1;
        let mut tree = self.view();
        let mut c = Canvas::new(self.canvas.width, self.canvas.height);
        widget::render(&mut tree, &mut self.text, &mut c);
        self.page = keep.0;
        self.paged.set(keep.1);
        self.want_covers();
    }

    /// Draws the mouse cursor over what the panel shows (never into `canvas`, so screenshots
    /// and the next diff stay clean): erases the sprite at `from`, draws it at `to`. A fast
    /// update through the planner (`Change::Drag`), which schedules the quality clean-up of
    /// the area; hiding (`to` None) is a plain `Content` update, i.e. a quality one.
    pub(crate) fn overlay_cursor(&mut self, p: &mut Platform, from: Option<(i32, i32)>, to: Option<(i32, i32)>) -> io::Result<()> {
        if self.overnight.headless {
            return Ok(());
        }
        let (w, h) = (self.canvas.width, self.canvas.height);
        let mut c = Canvas::new(w, h);
        c.pixels.copy_from_slice(&self.shown);
        let mut rects = Vec::new();
        if let Some((x, y)) = from {
            let r = rosie_ui::pointer::sprite_rect(x, y, w, h);
            rosie_ui::pointer::restore(&mut c.pixels, &self.canvas.pixels, w, r);
            rects.push(r);
        }
        if let Some((x, y)) = to {
            rosie_ui::pointer::draw(&mut c.pixels, w, h, x, y);
            rects.push(rosie_ui::pointer::sprite_rect(x, y, w, h));
        }
        let change = if to.is_some() { Change::Drag } else { Change::Content };
        let caps = p.display.caps();
        self.planner.set_panel(caps.fast, caps.temperature);
        self.planner.set_direct(caps.direct);
        p.display.quick_greys(crate::eink::quick_greys(&self.prefs));
        rosie_ui::refresh::set_dots(crate::eink::dots(&self.prefs));
        let plan = self.planner.plan_rects_at(&rects, &c.pixels, change, self.now_ms());
        crate::eink::log("cursor", self.planner.decisions());
        if !plan.is_empty() {
            crate::rotate::present(p, self.quick.rotation, &c, &plan)?;
        }
        self.shown = c.pixels;
        Ok(())
    }

    /// After anything that redrew the panel without the cursor: put it back.
    fn reoverlay(&mut self, p: &mut Platform) -> io::Result<()> {
        match self.pointer.drawn() {
            Some(at) => self.overlay_cursor(p, None, Some(at)),
            None => Ok(()),
        }
    }

    /// A touch of the mouse, through the same path as a finger.
    /// The panel shows this now (a hosted app drew it): the next redraw is diffed against it.
    pub(crate) fn set_shown(&mut self, pixels: &[u8]) {
        self.shown.copy_from_slice(pixels);
        self.pressed = None;
    }

    /// One wait for input while the quick settings are shown over a paused app
    /// (`crate::apps::quick_over`). Only the panel takes part: touches and the mouse work
    /// it, the power key sleeps, any other key closes it. `false`: the sim script is used up.
    pub(crate) fn quick_step(&mut self, p: &mut Platform) -> io::Result<bool> {
        let now = self.now_ms();
        let deadline = [self.rec.next_deadline_ms(now), self.planner.next_deadline_ms(now), self.pointer.next_deadline_ms(now)]
            .into_iter()
            .flatten()
            .min()
            .map(Duration::from_millis);
        let events = p.input.poll(deadline.or(Some(TICK)))?;
        if events.is_empty() {
            let Some(d) = deadline else {
                return Ok(!self.sim);
            };
            if self.sim {
                self.skew_ms += d.as_millis() as u64;
            }
            for g in self.rec.tick(self.now_ms()) {
                self.gesture(p, g)?;
            }
            crate::pointer::tick(self, p)?;
            crate::eink::tick(self, p)?;
            return Ok(true);
        }
        for ev in events {
            self.last_ms = ev.time_ms();
            self.last_at = Instant::now();
            self.skew_ms = 0;
            match ev {
                Event::Touch { .. } => self.feed_touch(p, ev)?,
                Event::Key { key: rosie_platform::Key::Power, down: true, .. } => {
                    self.quick.open = false;
                    crate::settings::power_key(self, p)?;
                }
                // Esc on a USB keyboard, or any key of the device.
                Event::Key { down: true, .. } | Event::Typed { code: 1, down: true, .. } => self.dispatch(p, Msg::Quick(crate::quick::Msg::Close))?,
                Event::Pointer { .. } => crate::pointer::event(self, p, ev)?,
                _ => {}
            }
            if !self.quick.open {
                break;
            }
        }
        Ok(true)
    }

    pub(crate) fn feed_touch(&mut self, p: &mut Platform, ev: Event) -> io::Result<()> {
        for g in self.rec.feed(&ev) {
            self.gesture(p, g)?;
        }
        Ok(())
    }

    /// The refresh policy's settings changed (`crate::eink`).
    pub(crate) fn set_refresh_policy(&mut self, pol: rosie_ui::refresh::Policy) {
        self.planner.set_policy(pol);
    }

    /// Shadow tracking was switched (`crate::eink`).
    pub(crate) fn set_refresh_foresee(&mut self, f: Option<rosie_ui::refresh::Foresee>) {
        self.planner.set_foresee(f);
    }

    /// What was foreseen at the last clean-up, with shadow tracking on.
    pub(crate) fn refresh_foreseen(&self) -> &[(rosie_platform::Rect, u32)] {
        self.planner.foreseen()
    }

    /// Every fast-mode area gets its quality update now, without waiting for the timer.
    pub(crate) fn flush_cleanup(&mut self, p: &mut Platform) -> io::Result<()> {
        let plan = self.planner.flush(&self.shown);
        if !plan.is_empty() {
            crate::rotate::present(p, self.quick.rotation, &self.canvas, &plan)?;
        }
        Ok(())
    }

    /// Deferred refreshes that are due now (`None`: nothing).
    pub(crate) fn planner_tick(&mut self, now: u64) -> Option<Vec<Refresh>> {
        let plan = self.planner.tick(now, &self.shown);
        (!plan.is_empty()).then_some(plan)
    }

    pub(crate) fn refresh_decisions(&self) -> &[rosie_ui::refresh::Decision] {
        self.planner.decisions()
    }

    /// A fast-mode area still waits for its clean-up.
    #[cfg(test)]
    pub(crate) fn cleanup_pending(&self) -> bool {
        self.planner.cleanup_pending()
    }

    #[cfg(test)]
    pub(crate) fn shown_pixels(&self) -> &[u8] {
        &self.shown
    }

    /// Presents what is on the panel now (`shown`, pressed feedback included) again with
    /// `plan`: a clean-up changes the mode, not the picture.
    pub(crate) fn present_canvas(&mut self, p: &mut Platform, plan: &[Refresh]) -> io::Result<()> {
        let mut c = Canvas::new(self.canvas.width, self.canvas.height);
        c.pixels.copy_from_slice(&self.shown);
        crate::rotate::present(p, self.quick.rotation, &c, plan)
    }

    /// Invert `r` on the panel at once (A2).
    fn press(&mut self, p: &mut Platform, r: Rect) -> io::Result<()> {
        let mut c = Canvas::new(self.canvas.width, self.canvas.height);
        c.pixels.copy_from_slice(&self.canvas.pixels);
        c.invert_rect(r);
        let plan = self.planner.plan_rects_at(&[r], &c.pixels, Change::Pressed, self.now_ms());
        crate::eink::log("press", self.planner.decisions());
        if !plan.is_empty() {
            crate::rotate::present(p, self.quick.rotation, &c, &plan)?;
        }
        self.shown = c.pixels;
        self.pressed = Some(r);
        self.reoverlay(p)
    }

    /// Undo pressed feedback.
    fn unpress(&mut self, p: &mut Platform) -> io::Result<()> {
        let Some(r) = self.pressed.take() else {
            return Ok(());
        };
        let plan = self.planner.plan_rects_at(&[r], &self.canvas.pixels, Change::Pressed, self.now_ms());
        crate::eink::log("unpress", self.planner.decisions());
        if !plan.is_empty() {
            crate::rotate::present(p, self.quick.rotation, &self.canvas, &plan)?;
        }
        self.shown.copy_from_slice(&self.canvas.pixels);
        self.reoverlay(p)
    }

    pub(crate) fn dispatch(&mut self, p: &mut Platform, msg: Msg) -> io::Result<()> {
        if matches!(msg, Msg::Swallow) {
            return self.unpress(p);
        }
        // While the storage is exported only the USB page's own taps work.
        if self.usb.locked() && !matches!(msg, Msg::Set(crate::settings::Msg::Usb(_))) {
            return self.unpress(p);
        }
        let mut msg = msg;
        let hint = crate::eink::hint(&msg);
        let routed = match std::mem::replace(&mut msg, Msg::Swallow) {
            Msg::Eink(m) => Some(crate::eink::update(self, p, m)?),
            Msg::Set(m) => Some(crate::settings::update(self, p, m)?),
            Msg::Typo(m) => Some(crate::typo::update(self, p, m)?),
            Msg::Quick(m) => Some(crate::quick::update(self, p, m)?),
            Msg::Timeset(m) => Some(crate::timeset::update(self, p, m)?),
            Msg::Cal(m) => Some(crate::cal::update(self, p, m)?),
            Msg::Apps(m) => Some(crate::apps::update(self, p, m)?),
            Msg::Readx(m) => Some(crate::readx::update(self, p, m)?),
            Msg::Power(m) => Some(crate::power::update(self, p, m)?),
            // A book goes to the reader app when one is chosen (Settings, Default apps).
            Msg::Read(id) => match crate::defaults::read(self, p, id) {
                Some(c) => Some(c),
                None => {
                    msg = Msg::Read(id);
                    None
                }
            },
            other => {
                msg = other;
                None
            }
        };
        if let Some(change) = routed {
            return self.redraw(p, crate::eink::apply(hint, change));
        }
        if matches!(msg, Msg::Tab(Tab::Home | Tab::Library | Tab::Settings)) {
            // A card put in or taken out is seen at once when the user comes back here.
            crate::sd::poll(self, p, true);
        }
        if msg == Msg::Tab(Tab::Settings) {
            crate::settings::refresh(self, p);
        }
        let change = crate::eink::apply(hint, self.update(msg));
        let in_reader = matches!(self.screen, Screen::Reader(_));
        if self.light_dirty {
            self.light_dirty = false;
            let b = if self.light_on { self.brightness } else { 0 };
            if let Some(l) = p.light.as_mut() {
                l.set(b, self.warmth)?;
            }
        }
        self.redraw(p, change)?;
        if in_reader {
            // While the panel updates, get the next page ready.
            reader::prefetch(self);
        }
        Ok(())
    }

    // ---------------------------------------------------------------- input

    fn gesture(&mut self, p: &mut Platform, g: Gesture) -> io::Result<()> {
        match g {
            Gesture::Down { x, y } => {
                let hit = self.tree.as_ref().and_then(|t| t.tap(x, y));
                if let Some((m, r)) = hit {
                    if !m.silent() {
                        self.press(p, r)?;
                    }
                }
            }
            Gesture::Cancel => self.unpress(p)?,
            Gesture::Tap { x, y } => match self.tree.as_ref().and_then(|t| t.tap(x, y)) {
                Some((m, _)) => self.dispatch(p, m)?,
                None => self.unpress(p)?,
            },
            Gesture::LongPress { x, y } => match self.tree.as_ref().and_then(|t| t.long_press(x, y)) {
                Some(m) => self.dispatch(p, m)?,
                None => self.unpress(p)?,
            },
            Gesture::Swipe { dir, y, .. } => match dir {
                Dir::Left => self.dispatch(p, Msg::PageNext)?,
                Dir::Right => self.dispatch(p, Msg::PagePrev)?,
                Dir::Up | Dir::Down if !self.usb.locked() && crate::readx::pannable(self) => {
                    let dy = if dir == Dir::Up { 1 } else { -1 };
                    if let Some(c) = crate::readx::pan(self, 0, dy) {
                        self.redraw(p, c)?;
                    }
                }
                // From the top edge: the quick settings, on any screen.
                Dir::Down if y < QUICK_EDGE && !self.quick.open && !self.power.open => self.dispatch(p, Msg::Quick(crate::quick::Msg::Toggle))?,
                Dir::Up if self.quick.open => self.dispatch(p, Msg::Quick(crate::quick::Msg::Close))?,
                _ => {}
            },
        }
        Ok(())
    }

    pub(crate) fn now_ms(&self) -> u64 {
        self.last_ms + self.last_at.elapsed().as_millis() as u64 + self.skew_ms
    }

    /// A finger is on the screen (for `orient`'s gate).
    pub(crate) fn finger_down(&self) -> bool {
        self.rec.is_down()
    }

    /// Handle one batch of input (or a timeout). `false` when nothing happened and
    /// nothing is pending: the sim script is exhausted.
    pub fn step(&mut self, p: &mut Platform, timeout: Option<Duration>) -> io::Result<bool> {
        let kctx = crate::keymap::context(&self.screen);
        let now = self.now_ms();
        let deadline = [self.rec.next_deadline_ms(now), self.keys.next_deadline_ms(now, kctx), self.planner.next_deadline_ms(now), self.pointer.next_deadline_ms(now)]
            .into_iter()
            .flatten()
            .min()
            .map(Duration::from_millis);
        let wait = match (timeout, deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let events = p.input.poll(wait)?;
        if events.is_empty() {
            let Some(d) = deadline else {
                return Ok(false);
            };
            // The sim's poll returns at once: advance its clock by the wait instead.
            if self.sim {
                self.skew_ms += d.as_millis() as u64;
            }
            let gestures = self.rec.tick(self.now_ms());
            let mut any = !gestures.is_empty();
            for g in gestures {
                self.gesture(p, g)?;
            }
            let kctx = crate::keymap::context(&self.screen);
            for a in self.keys.tick(self.now_ms(), kctx) {
                any = true;
                crate::keymap::run(self, p, a)?;
            }
            // Fast-mode areas whose activity stopped get their quality update.
            any |= crate::pointer::tick(self, p)?;
            if crate::eink::tick(self, p)? {
                any = true;
                // The screen stands, in its greys: time for what is likely asked next.
                self.warm_next_page();
            }
            return Ok(any);
        }
        // Any input restarts the auto-sleep countdown.
        self.idle_from = self.now_ms();
        self.lib.hold_background(crate::index::HOLD);
        // Still here after a power-off or restart (the simulator): the screen comes back.
        if crate::power::wake(self) {
            self.redraw(p, Change::Screen)?;
        }
        let mut raws = crate::orient::raw_codes(self);
        let mut shown = false;
        for ev in events {
            let ev = crate::rotate::event(self.quick.rotation, self.canvas.width, self.canvas.height, ev);
            match ev {
                Event::Touch { time_ms, .. } => {
                    self.last_ms = time_ms;
                    self.last_at = Instant::now();
                    self.skew_ms = 0;
                    self.idle_from = self.now_ms();
                    for g in self.rec.feed(&ev) {
                        self.gesture(p, g)?;
                    }
                }
                Event::Key { key, down, time_ms } => {
                    self.last_ms = time_ms;
                    self.last_at = Instant::now();
                    self.skew_ms = 0;
                    self.idle_from = self.now_ms();
                    // The Developer key test shows keys instead of acting on them.
                    if matches!(self.screen, Screen::Setting(crate::settings::Page::KeyTest)) {
                        crate::orient::note_key(self, raws.next(), key, down);
                        shown = true;
                    }
                    if crate::orient::swallows(self, key) {
                        continue;
                    }
                    let key = crate::rotate::page_key(self.quick.rotation, key);
                    let kctx = crate::keymap::context(&self.screen);
                    for a in self.keys.feed(key, down, time_ms, kctx) {
                        crate::keymap::run(self, p, a)?;
                    }
                }
                Event::Typed { time_ms, .. } | Event::Pointer { time_ms, .. } | Event::Devices { time_ms, .. } => {
                    self.last_ms = time_ms;
                    self.last_at = Instant::now();
                    self.skew_ms = 0;
                    self.idle_from = self.now_ms();
                    match ev {
                        Event::Typed { .. } => crate::hwkeys::typed(self, p, ev)?,
                        Event::Pointer { .. } => crate::pointer::event(self, p, ev)?,
                        _ => crate::hwkeys::devices(self, p, ev)?,
                    }
                }
            }
        }
        if shown && matches!(self.screen, Screen::Setting(crate::settings::Page::KeyTest)) {
            self.redraw(p, Change::Content)?;
        }
        Ok(true)
    }

    /// Everything of a start up to and including the first screen. After a power-off by
    /// itself (`crate::session`) the place the user was at is drawn first and the start-up
    /// work comes after it; otherwise the work comes first, as it always did.
    pub(crate) fn start(&mut self, p: &mut Platform) -> io::Result<()> {
        let restored = crate::session::restore(self, p);
        if restored {
            self.redraw(p, Change::Screen)?;
            start_mark(if self.reader.is_some() { "first frame (restored book)" } else { "first frame (restored tab)" });
        }
        crate::settings::refresh(self, p);
        crate::quick::start(self, p);
        crate::settings::start(self, p);
        crate::timeset::start(self, p);
        crate::usbhost::start(self, p);
        crate::vpn::start(self, p);
        crate::firewall::start(self, p);
        crate::audio::start(self, p);
        crate::printers::start(self, p);
        if restored {
            // What the start-up work changed on the screen (the clock, a status icon, a
            // settings row); nothing is sent to the panel when nothing did.
            self.redraw(p, Change::Content)?;
            if self.reader.is_some() {
                reader::prefetch(self);
            }
        } else {
            self.redraw(p, Change::Screen)?;
            start_mark("first frame");
        }
        Ok(())
    }

    /// Draw the first screen and handle input forever.
    pub fn run(&mut self, p: &mut Platform) -> io::Result<()> {
        self.start(p)?;
        loop {
            // Wake every second only while something is busy; otherwise wake rarely (the Wi-Fi
            // status poll) or not at all, so an idle reader keeps the CPU asleep.
            let timeout = if crate::settings::wifi_busy(self) {
                Some(crate::settings::WIFI_FAST)
            } else if self.wants_tick() {
                Some(TICK)
            } else if self.settings.wifi.available {
                Some(crate::settings::WIFI_POLL)
            } else if crate::settings::wants_probe(self) {
                Some(crate::settings::WIFI_PROBE)
            } else {
                None
            };
            let timeout = match (timeout, crate::sd::poll_timeout(self)) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            let timeout = match (timeout, crate::usb::poll_timeout(self)) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            // Auto-rotate looks at its sensor thread twice a second while it is on (and awake).
            let timeout = match (timeout, crate::orient::poll_timeout(self)) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            // USB accessories: a look at the port every 2 s only while the setting is on.
            let timeout = match (timeout, crate::usbhost::poll_timeout(self)) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            // VPN: a look at the tunnel once a minute, only while one is up or automatic.
            let timeout = match (timeout, crate::vpn::poll_timeout(self)) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            // Sound: a look at the outputs every 3 s, only while the Sound page is open.
            let timeout = match (timeout, crate::audio::poll_timeout(self)) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            // Printers: a printer being set up, and the list while its page is open.
            let timeout = match (timeout, crate::printers::poll_timeout(self)) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            // The status bar clock (next minute) and the auto-sleep deadline are the only
            // timers an idle reader needs.
            let timeout = match (timeout, crate::idle::next_wake(self, p)) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            self.step(p, timeout)?;
            self.tick(p)?;
            crate::idle::tick(self, p)?;
        }
    }

    /// Some feature has background work (Calibre session, download, time sync).
    pub fn wants_tick(&self) -> bool {
        crate::settings::wants_tick(self)
            || crate::typo::wants_tick(self)
            || crate::quick::wants_tick(self)
            || crate::timeset::wants_tick(self)
            || crate::cal::wants_tick(self)
            || crate::apps::wants_tick(self)
            || crate::readx::wants_tick(self)
            || crate::index::wants_tick(self)
            || crate::sd::wants_tick(self)
            || crate::screens::reader::wants_tick(self)
    }

    /// Let every feature look at its background work; redraw once if any asks.
    pub fn tick(&mut self, p: &mut Platform) -> io::Result<()> {
        let mut change: Option<Change> = None;
        for f in [crate::usb::tick, crate::usbhost::tick, crate::vpn::tick, crate::audio::tick, crate::printers::tick, crate::sd::tick, crate::settings::tick, crate::typo::tick, crate::quick::tick, crate::orient::tick, crate::timeset::tick, crate::cal::tick, crate::apps::tick, crate::readx::tick, crate::index::tick, crate::screens::reader::tick] {
            if let Some(c) = f(self, p)? {
                change = Some(match change {
                    Some(Change::Screen) | None => c,
                    Some(prev) => prev,
                });
            }
        }
        match change {
            Some(c) => self.redraw(p, c),
            None => Ok(()),
        }
    }
}

static STARTED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

/// The process started (first thing in `main`): `start_mark` counts from here.
pub fn mark_started() {
    let _ = STARTED.set(Instant::now());
}

/// One log line with the time since the process started, for reading a start's timing from
/// the device's log: "rosie: start: first frame at 412 ms". Silent without `mark_started`
/// (the sim, tests).
pub fn start_mark(what: &str) {
    if let Some(t) = STARTED.get() {
        eprintln!("rosie: start: {what} at {} ms", t.elapsed().as_millis());
    }
}

/// "9:41" from the platform clock.
fn clock_text(p: &Platform) -> String {
    p.clock.time_text()
}

/// Opens the library under the platform's paths and scans it; if the data folder cannot
/// be used, falls back to a temporary one (books still show, state is lost at reboot).
/// `books_dir`: the books folder (`crate::folder`), the whole storage or a folder of it.
pub(crate) fn open_library(paths: &rosie_platform::Paths, books_dir: &Path, sources: (Vec<PathBuf>, Vec<PathBuf>)) -> Library {
    let try_open = |data: &Path| -> Option<Library> {
        std::fs::create_dir_all(data).ok()?;
        let cfg = Config {
            books_dir: books_dir.to_path_buf(),
            // A chosen folder: the books outside it are set aside, not forgotten.
            volume: (books_dir != paths.books).then(|| paths.books.clone()),
            db_path: data.join("library.db"),
            thumbs_dir: data.join("thumbs"),
            thumbs: ThumbSizes { grid: (216, 324), hero: (360, 540) },
            // Installed apps and their data live next to Rosie's data folder (apps::State).
            exclude: crate::sd::exclude_list(paths),
        };
        let mut lib = Library::open(cfg).map_err(|e| eprintln!("rosie: library: {e}")).ok()?;
        lib.set_sources(sources.0.clone(), sources.1.clone());
        match crate::index::scan(&mut lib) {
            // Under `scan_background` the counts come later (`index::tick`).
            Ok(r) if r != ScanReport::default() => eprintln!("rosie: library: {} new, {} changed, {} gone, {} unchanged", r.added, r.updated, r.removed, r.unchanged),
            Ok(_) => {}
            Err(e) => eprintln!("rosie: scan: {e}"),
        }
        Some(lib)
    };
    try_open(&paths.data)
        .or_else(|| try_open(&std::env::temp_dir().join("rosie-data")))
        .expect("rosie: no usable data folder")
}
