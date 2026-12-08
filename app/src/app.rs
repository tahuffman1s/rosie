//! The app: state, `view` (state to widget tree), `update` (message to state change),
//! and the input loop. Elm-like; screens live in `screens/`.
use crate::mock::{self, Book, Filter, Library, Sort, Status};
use crate::screens;
use rosie_platform::{BatteryState, Event, Key, Platform};
use rosie_ui::canvas::{Canvas, GreyImage};
use rosie_ui::gesture::{Dir, Gesture, Recognizer};
use rosie_ui::refresh::{Change, Planner};
use rosie_ui::text::Text;
use rosie_ui::widget::{self, El};
use rosie_ui::Rect;
use std::collections::HashMap;
use std::io;
use std::rc::Rc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Home,
    Library,
    Settings,
}

impl Tab {
    pub const ALL: [Tab; 3] = [Tab::Home, Tab::Library, Tab::Settings];
    pub fn index(self) -> usize {
        Tab::ALL.iter().position(|t| *t == self).unwrap_or(0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Screen {
    Root(Tab),
    Details(u32),
    Author(String),
    SeriesBooks(String),
    Wifi,
    About,
    Reader(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Grid,
    List,
    Authors,
    Series,
}

impl View {
    pub const ALL: [View; 4] = [View::Grid, View::List, View::Authors, View::Series];
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    /// A control that does nothing yet (still shows pressed feedback).
    Noop,
    /// Swallows taps on a sheet; no feedback.
    Swallow,
    /// Closes the sheet; no feedback.
    Dismiss,
    Tab(Tab),
    Back,
    PagePrev,
    PageNext,
    Open(u32),
    Read(u32),
    OpenAuthor(String),
    OpenSeries(String),
    SeeAll,
    SetView(View),
    SetFilter(Filter),
    OpenSort,
    SetSort(Sort),
    ToggleFinished(u32),
    ToggleLight,
    Brightness(u8),
    Warmth(u8),
    OpenWifi,
    OpenAbout,
    ToggleWifi,
    Connect(usize),
    CycleFull,
}

pub struct Network {
    pub name: &'static str,
    pub secured: bool,
    pub saved: bool,
}

pub const FULL_CYCLE: [u32; 4] = [4, 8, 16, 0];

pub struct App {
    pub lib: Library,
    pub text: Text,
    covers: HashMap<(u32, u32, u32), Rc<GreyImage>>,
    canvas: Canvas,
    /// What the panel shows now (including a pressed control).
    shown: Vec<u8>,
    planner: Planner,
    rec: Recognizer,
    tree: Option<El<Msg>>,
    pressed: Option<Rect>,

    pub screen: Screen,
    stack: Vec<(Screen, usize)>,
    pub page: usize,
    /// Page count of the paged view built last.
    pub pages: usize,
    pub view: View,
    pub filter: Filter,
    pub sort: Sort,
    pub sort_open: bool,
    pub status: HashMap<u32, Status>,

    pub light_on: bool,
    pub brightness: u8,
    pub warmth: u8,
    light_dirty: bool,
    pub wifi_on: bool,
    pub networks: Vec<Network>,
    pub connected: Option<usize>,
    pub full_cycle: usize,

    fixed_time: Option<&'static str>,
    battery_fixed: Option<BatteryState>,
    battery: Option<BatteryState>,
    last_ms: u64,
    last_at: Instant,
    skew_ms: u64,
}

impl App {
    /// `sim`: fixed clock and battery so pictures are deterministic.
    pub fn new(p: &Platform, sim: bool) -> App {
        let (w, h) = p.display.size();
        let (b, wm) = p.light.as_ref().map(|l| l.get()).unwrap_or((60, 40));
        App {
            lib: Library::mock(),
            text: Text::new(),
            covers: HashMap::new(),
            canvas: Canvas::new(w, h),
            shown: vec![255; (w * h) as usize],
            planner: Planner::new(w, h),
            rec: Recognizer::new(),
            tree: None,
            pressed: None,
            screen: Screen::Root(Tab::Home),
            stack: Vec::new(),
            page: 0,
            pages: 1,
            view: View::Grid,
            filter: Filter::All,
            sort: Sort::Recent,
            sort_open: false,
            status: HashMap::new(),
            light_on: b > 0,
            brightness: if b > 0 { b } else { 60 },
            warmth: wm,
            light_dirty: false,
            wifi_on: true,
            networks: vec![
                Network { name: "Hearth", secured: true, saved: true },
                Network { name: "Library Guest", secured: false, saved: false },
                Network { name: "Meridian 5G", secured: true, saved: false },
                Network { name: "Corner Cafe", secured: true, saved: true },
            ],
            connected: Some(0),
            full_cycle: 1,
            fixed_time: sim.then_some("9:41"),
            battery_fixed: sim.then_some(BatteryState { percent: 76, charging: false }),
            battery: p.battery.as_ref().and_then(|b| b.state()),
            last_ms: 0,
            last_at: Instant::now(),
            skew_ms: 0,
        }
    }

    // ---------------------------------------------------------------- queries

    /// Status and progress of a book, with the user's overrides applied.
    pub fn effective(&self, b: &Book) -> (Status, f32) {
        match self.status.get(&b.id) {
            Some(Status::Finished) => (Status::Finished, 1.0),
            Some(Status::New) => (Status::New, 0.0),
            Some(Status::Reading) | None => (b.status, b.progress),
        }
    }

    pub fn cover(&mut self, b: &Book, w: u32, h: u32) -> Rc<GreyImage> {
        if let Some(c) = self.covers.get(&(b.id, w, h)) {
            return c.clone();
        }
        let img = Rc::new(mock::cover(b, &mut self.text, w, h));
        self.covers.insert((b.id, w, h), img.clone());
        img
    }

    pub fn time(&self) -> String {
        if let Some(t) = self.fixed_time {
            return t.to_string();
        }
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        format!("{}:{:02}", secs / 3600 % 24, secs / 60 % 60)
    }

    pub fn battery(&self) -> Option<BatteryState> {
        self.battery_fixed.or(self.battery)
    }

    pub fn full_every(&self) -> u32 {
        FULL_CYCLE[self.full_cycle]
    }

    /// The message and press rect of a tap at (x, y) on the current tree.
    #[cfg(test)]
    pub fn hit(&self, x: i32, y: i32) -> Option<(Msg, Rect)> {
        self.tree.as_ref().and_then(|t| t.tap(x, y))
    }

    // ---------------------------------------------------------------- view

    pub fn view(&mut self) -> El<Msg> {
        let mut root = match self.screen.clone() {
            Screen::Root(Tab::Home) => screens::home::view(self),
            Screen::Root(Tab::Library) => screens::library::view(self),
            Screen::Root(Tab::Settings) => screens::settings::view(self),
            Screen::Details(id) => screens::details::view(self, id),
            Screen::Author(name) => screens::library::author_view(self, &name),
            Screen::SeriesBooks(name) => screens::library::series_view(self, &name),
            Screen::Wifi => screens::settings::wifi_view(self),
            Screen::About => screens::settings::about_view(self),
            Screen::Reader(id) => screens::details::reader_view(self, id),
        };
        if self.sort_open && self.screen == Screen::Root(Tab::Library) {
            root = screens::library::with_sort_sheet(self, root);
        }
        root
    }

    // ---------------------------------------------------------------- update

    fn push(&mut self, s: Screen) {
        let prev = std::mem::replace(&mut self.screen, s);
        self.stack.push((prev, self.page));
        self.page = 0;
        self.sort_open = false;
    }

    fn root(&mut self, t: Tab) {
        self.stack.clear();
        self.screen = Screen::Root(t);
        self.page = 0;
        self.sort_open = false;
    }

    pub fn update(&mut self, msg: Msg) -> Change {
        match msg {
            Msg::Noop | Msg::Swallow => Change::Content,
            Msg::Dismiss => {
                self.sort_open = false;
                Change::Content
            }
            Msg::Tab(t) => {
                if self.screen == Screen::Root(t) {
                    self.sort_open = false;
                    return Change::Content;
                }
                self.root(t);
                Change::Screen
            }
            Msg::Back => {
                if self.sort_open {
                    self.sort_open = false;
                    return Change::Content;
                }
                let leaving_book = matches!(self.screen, Screen::Reader(_));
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
                Change::Screen
            }
            Msg::OpenAuthor(a) => {
                self.push(Screen::Author(a));
                Change::Screen
            }
            Msg::OpenSeries(s) => {
                self.push(Screen::SeriesBooks(s));
                Change::Screen
            }
            Msg::SeeAll => {
                self.root(Tab::Library);
                self.view = View::Grid;
                self.filter = Filter::All;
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
            Msg::OpenSort => {
                self.sort_open = true;
                Change::Content
            }
            Msg::SetSort(s) => {
                self.sort = s;
                self.sort_open = false;
                self.page = 0;
                Change::Content
            }
            Msg::ToggleFinished(id) => {
                if let Some(b) = self.lib.get(id) {
                    let now = if self.effective(b).0 == Status::Finished { Status::New } else { Status::Finished };
                    self.status.insert(id, now);
                }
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
            Msg::OpenWifi => {
                self.push(Screen::Wifi);
                Change::Screen
            }
            Msg::OpenAbout => {
                self.push(Screen::About);
                Change::Screen
            }
            Msg::ToggleWifi => {
                self.wifi_on = !self.wifi_on;
                Change::Content
            }
            Msg::Connect(i) => {
                if let Some(n) = self.networks.get_mut(i) {
                    n.saved = true;
                    self.connected = Some(i);
                }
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
        if self.sort_open {
            return Change::Content;
        }
        let max = self.pages.saturating_sub(1);
        self.page = (self.page as i32 + d).clamp(0, max as i32) as usize;
        Change::Content
    }

    // ---------------------------------------------------------------- drawing

    /// Build the tree, draw it, and present what changed.
    pub fn redraw(&mut self, p: &mut Platform, change: Change) -> io::Result<()> {
        if let Some(b) = p.battery.as_ref().and_then(|b| b.state()) {
            self.battery = Some(b);
        }
        let mut tree = self.view();
        let (w, h) = (self.canvas.width, self.canvas.height);
        let mut c = Canvas::new(w, h);
        widget::render(&mut tree, &mut self.text, &mut c);
        let plan = self.planner.plan(&self.shown, &c.pixels, change);
        if !plan.is_empty() {
            p.display.present(&c.frame(), &plan)?;
        }
        self.shown.copy_from_slice(&c.pixels);
        self.canvas = c;
        self.tree = Some(tree);
        self.pressed = None;
        Ok(())
    }

    /// Invert `r` on the panel at once (A2).
    fn press(&mut self, p: &mut Platform, r: Rect) -> io::Result<()> {
        let mut c = Canvas::new(self.canvas.width, self.canvas.height);
        c.pixels.copy_from_slice(&self.canvas.pixels);
        c.invert_rect(r);
        let plan = self.planner.plan_rects(&[r], &c.pixels, Change::Pressed);
        if !plan.is_empty() {
            p.display.present(&c.frame(), &plan)?;
        }
        self.shown = c.pixels;
        self.pressed = Some(r);
        Ok(())
    }

    /// Undo pressed feedback.
    fn unpress(&mut self, p: &mut Platform) -> io::Result<()> {
        let Some(r) = self.pressed.take() else {
            return Ok(());
        };
        let plan = self.planner.plan_rects(&[r], &self.canvas.pixels, Change::Pressed);
        if !plan.is_empty() {
            p.display.present(&self.canvas.frame(), &plan)?;
        }
        self.shown.copy_from_slice(&self.canvas.pixels);
        Ok(())
    }

    fn dispatch(&mut self, p: &mut Platform, msg: Msg) -> io::Result<()> {
        if matches!(msg, Msg::Noop | Msg::Swallow) {
            return self.unpress(p);
        }
        let change = self.update(msg);
        if self.light_dirty {
            self.light_dirty = false;
            let b = if self.light_on { self.brightness } else { 0 };
            if let Some(l) = p.light.as_mut() {
                l.set(b, self.warmth)?;
            }
        }
        self.redraw(p, change)
    }

    // ---------------------------------------------------------------- input

    fn gesture(&mut self, p: &mut Platform, g: Gesture) -> io::Result<()> {
        match g {
            Gesture::Down { x, y } => {
                let hit = self.tree.as_ref().and_then(|t| t.tap(x, y));
                if let Some((m, r)) = hit {
                    if !matches!(m, Msg::Dismiss | Msg::Swallow) {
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
            Gesture::Swipe { dir, .. } => match dir {
                Dir::Left => self.dispatch(p, Msg::PageNext)?,
                Dir::Right => self.dispatch(p, Msg::PagePrev)?,
                _ => {}
            },
        }
        Ok(())
    }

    fn key(&mut self, p: &mut Platform, key: Key) -> io::Result<()> {
        let m = match key {
            Key::PageForward => Msg::PageNext,
            Key::PageBack => Msg::PagePrev,
            Key::Back => Msg::Back,
            Key::Home => Msg::Tab(Tab::Home),
            Key::Menu => Msg::Tab(Tab::Settings),
            _ => return Ok(()),
        };
        self.dispatch(p, m)
    }

    fn now_ms(&self) -> u64 {
        self.last_ms + self.last_at.elapsed().as_millis() as u64 + self.skew_ms
    }

    /// Handle one batch of input (or a timeout). `false` when nothing happened and
    /// nothing is pending: the sim script is exhausted.
    pub fn step(&mut self, p: &mut Platform, timeout: Option<Duration>) -> io::Result<bool> {
        let deadline = self.rec.next_deadline_ms(self.now_ms()).map(Duration::from_millis);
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
            if self.fixed_time.is_some() {
                self.skew_ms += d.as_millis() as u64;
            }
            let gestures = self.rec.tick(self.now_ms());
            let any = !gestures.is_empty();
            for g in gestures {
                self.gesture(p, g)?;
            }
            return Ok(any);
        }
        for ev in events {
            match ev {
                Event::Touch { time_ms, .. } => {
                    self.last_ms = time_ms;
                    self.last_at = Instant::now();
                    self.skew_ms = 0;
                    for g in self.rec.feed(&ev) {
                        self.gesture(p, g)?;
                    }
                }
                Event::Key { key, down, time_ms } => {
                    self.last_ms = time_ms;
                    self.last_at = Instant::now();
                    self.skew_ms = 0;
                    if down {
                        self.key(p, key)?;
                    }
                }
            }
        }
        Ok(true)
    }

    /// Draw the first screen and handle input forever.
    pub fn run(&mut self, p: &mut Platform) -> io::Result<()> {
        self.redraw(p, Change::Screen)?;
        loop {
            self.step(p, None)?;
        }
    }
}
