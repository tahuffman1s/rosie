//! The app loop: render the view, plan the refresh, present, handle gestures and keys.
//! Same design as Rosie's own loop (`app/src/app.rs`).

use crate::env::AppEnv;
use crate::keyboard::{Link, Request};
use rosie_platform::{
    nav_key, retry_busy, sim, BatteryState, Event, Key, Mods, Platform, PointerButton, PointerEv, Rect, Refresh, SoftKey,
    TouchPhase, SOFT_KEY_CODE, SUSPEND_RETRIES, SUSPEND_RETRY_GAP,
};
use rosie_ui::canvas::Canvas;
use rosie_ui::gesture::{Dir, Gesture, Recognizer};
use rosie_ui::refresh::{Change, Planner};
use rosie_ui::text::Text;
use rosie_ui::widget::{KeyPress, Placed};
use rosie_ui::widget::{self, El};
use std::collections::VecDeque;
use std::io;
use std::time::{Duration, Instant};

/// What `update` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    /// Rebuild the view and show it; `Change` picks the refresh (see `rosie_ui::refresh`).
    Redraw(Change),
    /// Nothing changed on screen.
    Stay,
    /// Leave with this exit code.
    Exit(i32),
}

/// One key of a USB keyboard (see `Event::Typed`). `code` is the evdev code, `ch` the
/// character it types under the chosen layout with `mods` (None for Enter, Tab, Backspace,
/// Delete, Esc, arrows, F-keys, modifiers, a pending dead key, and letters while Ctrl or Alt
/// is held). `repeat` is true for auto-repeat key-downs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TypedKey {
    pub code: u16,
    pub down: bool,
    pub repeat: bool,
    pub mods: Mods,
    pub ch: Option<char>,
    pub time_ms: u64,
}

impl TypedKey {
    /// This key as a press of Rosie's on-screen keyboard, for an app whose text fields
    /// are written against `KeyboardState::apply`: a typed character is `Literal` (shift
    /// already applied), Backspace, Enter, Left and Right map to their `KeyPress`. Key-ups,
    /// Ctrl/Alt/Meta combinations and every other key (arrows up/down, Esc, F-keys, Tab,
    /// Delete) are `None`; handle those by `code` if the field needs them.
    pub fn key_press(&self) -> Option<KeyPress> {
        if !self.down || self.mods.ctrl || self.mods.alt || self.mods.meta {
            return None;
        }
        match self.code {
            14 => Some(KeyPress::Backspace),
            28 | 96 => Some(KeyPress::Enter),
            105 => Some(KeyPress::Left),
            106 => Some(KeyPress::Right),
            _ => self.ch.filter(|c| !c.is_control()).map(KeyPress::Literal),
        }
    }
}

pub trait RosieApp {
    type Msg: Clone + 'static;
    /// The screen for the current state.
    fn view(&mut self, cx: &Ctx) -> El<Self::Msg>;
    fn update(&mut self, msg: Self::Msg, cx: &mut Ctx) -> Flow;
    /// A key press. Called first for every key; return `None` to get the default
    /// (Home exits with 0, Power suspends).
    fn key(&mut self, _key: Key, _cx: &mut Ctx) -> Option<Self::Msg> {
        None
    }
    /// Every key edge, down (`down: true`) and up, with the event time in ms. The default
    /// calls [`key`](RosieApp::key) on the down edge and ignores the up edge. Override
    /// it to see releases (hold-to-repeat, games). Return a message to handle the key
    /// yourself; `None` keeps the default (Home exits and Power suspends, on the down
    /// edge only).
    fn key_event(&mut self, key: Key, down: bool, _time_ms: u64, cx: &mut Ctx) -> Option<Self::Msg> {
        if down {
            self.key(key, cx)
        } else {
            None
        }
    }
    /// A key of a USB keyboard, every edge (down, repeat, up). The default maps key-downs
    /// (also repeats) through [`rosie_platform::nav_key`] (page keys, arrows, space, Enter, Esc,
    /// Home, Menu) to [`key`](RosieApp::key), so an app that only knows `key` is
    /// usable from a keyboard. Override it to take text: type `key.ch`, handle Backspace etc.
    /// by `key.code`. Return `None` for the default handling (Home exits).
    fn typed(&mut self, key: TypedKey, cx: &mut Ctx) -> Option<Self::Msg> {
        if !key.down {
            return None;
        }
        nav_key(key.code, key.mods).and_then(|k| self.key(k, cx))
    }
    /// The attached keyboards or mice changed (hot-plug). The counts are also in
    /// [`Ctx::keyboards`] / [`Ctx::pointers`]; return a message to redraw (hide or show an
    /// on-screen keyboard). Default: nothing.
    fn devices_changed(&mut self, _keyboards: u8, _pointers: u8, _cx: &mut Ctx) -> Option<Self::Msg> {
        None
    }
    fn swipe(&mut self, _dir: Dir, _cx: &mut Ctx) -> Option<Self::Msg> {
        None
    }
    /// Called every `tick_every` while the app waits for input.
    fn tick(&mut self, _cx: &mut Ctx) -> Option<Self::Msg> {
        None
    }
    fn tick_every(&self) -> Option<Duration> {
        None
    }
}

/// What an app can reach: the platform, text shaping, the environment and the screen.
pub struct Ctx {
    platform: Platform,
    text: Text,
    env: AppEnv,
    canvas: Canvas,
    shown: Vec<u8>,
    planner: Planner,
    pressed: Option<Rect>,
    keyboards: u8,
    pointers: u8,
    /// Wi-Fi is connected, as of `wifi_at` (asked again before a redraw when older than
    /// [`WIFI_EVERY`]).
    wifi: Option<bool>,
    wifi_at: Option<Instant>,
    /// Rosie draws the keyboard (see [`crate::keyboard`]): how to ask for it.
    link: Option<Link>,
    /// The keyboard Rosie was last asked to show: this app draws nothing in its rows.
    soft: Option<Placed>,
}

/// The rows of the screen a keyboard laid out at `p` takes: the whole width.
fn band(p: &Placed, width: u32) -> Rect {
    Rect::new(0, p.rect.y, width, p.rect.h)
}

/// `plan` without the rows of `band` (whole width): what is above and below stays.
fn without_band(plan: Vec<Refresh>, band: Rect) -> Vec<Refresh> {
    let mut out = Vec::with_capacity(plan.len() + 1);
    for rf in plan {
        let r = rf.rect;
        if r.bottom() <= band.y || r.y >= band.bottom() {
            out.push(rf);
            continue;
        }
        if r.y < band.y {
            out.push(Refresh { rect: Rect::new(r.x, r.y, r.w, (band.y - r.y) as u32), ..rf });
        }
        if r.bottom() > band.bottom() {
            out.push(Refresh { rect: Rect::new(r.x, band.bottom(), r.w, (r.bottom() - band.bottom()) as u32), ..rf });
        }
    }
    out
}

/// How old the Wi-Fi state shown in the status bar may get.
const WIFI_EVERY: Duration = Duration::from_secs(5);

impl Ctx {
    fn new(platform: Platform, env: AppEnv) -> Ctx {
        let (w, h) = platform.display.size();
        let mut planner = Planner::new(w, h);
        // The panel's first update must be a full GC16.
        planner.force_full();
        let link = env.keyboard.as_deref().and_then(|path| match Link::open(path) {
            Ok(l) => Some(l),
            Err(e) => {
                eprintln!("rosie-app: {}: {e}; drawing the keyboard here", path.display());
                None
            }
        });
        widget::set_external(link.is_some());
        Ctx {
            link,
            soft: None,
            platform,
            text: Text::new(),
            env,
            canvas: Canvas::new(w, h),
            shown: vec![255; (w * h) as usize],
            planner,
            pressed: None,
            keyboards: 0,
            pointers: 0,
            wifi: None,
            wifi_at: None,
        }
    }

    /// Ask the system for the Wi-Fi state when what we know is old (before a redraw).
    fn refresh_wifi(&mut self) {
        if self.wifi_at.is_some_and(|t| t.elapsed() < WIFI_EVERY) {
            return;
        }
        self.wifi_at = Some(Instant::now());
        self.wifi = self.platform.wifi.as_mut().map(|w| w.status().is_ok_and(|s| s.state == rosie_platform::WifiState::Connected));
    }

    /// Is Wi-Fi connected (as the status bar shows it)? `None`: this device has no Wi-Fi.
    /// At most a few seconds old at each redraw.
    pub fn wifi_connected(&self) -> Option<bool> {
        self.wifi
    }

    /// The user's clock format (Settings, Date & time): `true` 24-hour, `false` 12-hour
    /// with AM/PM. Use [`clock_text`](Self::clock_text) to write a time of day.
    pub fn hour24(&self) -> bool {
        self.platform.clock.hour24()
    }

    /// A time of day in the user's format: "9:05" / "14:30", or "9:05 AM" / "2:30 PM" with
    /// the 12-hour clock. Use it for every time an app shows (event times, alarms, logs).
    pub fn clock_text(&self, hour: u8, minute: u8) -> String {
        rosie_platform::fmt_clock(hour, minute, self.hour24())
    }

    /// Number of USB keyboards attached (from the platform's `Devices` events; 0 until the
    /// first one arrives).
    pub fn keyboards(&self) -> u8 {
        self.keyboards
    }

    /// Number of mice attached.
    pub fn pointers(&self) -> u8 {
        self.pointers
    }

    /// Is a hardware keyboard attached? Hide the on-screen keyboard while it is.
    pub fn has_keyboard(&self) -> bool {
        self.keyboards > 0
    }

    /// Screen size in pixels (825 x 1200 portrait on the InkPad Lite).
    pub fn size(&self) -> (u32, u32) {
        (self.canvas.width, self.canvas.height)
    }

    pub fn env(&self) -> &AppEnv {
        &self.env
    }

    pub fn platform_mut(&mut self) -> &mut Platform {
        &mut self.platform
    }

    /// The text engine the views are laid out with. Measure with it before building a
    /// view: `text().measure(s, &BODY, Some(width), None)` is (width, height) in px;
    /// `measure_lines` adds the line count; `width(s, &style)` is one line's width.
    pub fn text(&self) -> &Text {
        &self.text
    }

    /// Measuring needs `&mut` (shaping caches); this is the one to call `measure` on.
    pub fn text_mut(&mut self) -> &mut Text {
        &mut self.text
    }

    /// Ask Rosie to open the book at `path` (a file on the device, e.g. under
    /// `env().books`) after this app exits: writes `open = "<absolute path>"` into the
    /// request file ([`AppEnv::request_path`]) and returns `Flow::Exit(0)`. Return it from
    /// `update`. On a write error it logs and returns `Flow::Stay`.
    pub fn open_in_reader(&mut self, path: impl AsRef<std::path::Path>) -> Flow {
        match self.write_request("open", path.as_ref()) {
            Ok(()) => Flow::Exit(0),
            Err(e) => {
                eprintln!("rosie-app: open_in_reader: {e}");
                Flow::Stay
            }
        }
    }

    /// Ask Rosie to open a link (`https://..`, `http://..`, `mailto:..`) after this app
    /// exits, in the app the user chose for it (Settings, Default apps: web browser,
    /// email). Works like [`Ctx::open_in_reader`]: return the `Flow::Exit(0)` from `update`.
    /// Without a chosen app Rosie says so; a Rosie that does not know default apps yet
    /// answers that it could not find the book.
    pub fn open_link(&mut self, link: &str) -> Flow {
        match self.write_request_value("open", link) {
            Ok(()) => Flow::Exit(0),
            Err(e) => {
                eprintln!("rosie-app: open_link: {e}");
                Flow::Stay
            }
        }
    }

    /// What Rosie started this app to open (`ROSIE_OPEN`): the absolute path of a file, or
    /// a link. `None` for an ordinary start. Set when the app is the user's default for
    /// that kind of thing (Settings, Default apps).
    pub fn open_target(&self) -> Option<&str> {
        self.env.open.as_deref()
    }

    fn write_request(&self, key: &str, path: &std::path::Path) -> io::Result<()> {
        let abs = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir()?.join(path) };
        self.write_request_value(key, &abs.to_string_lossy())
    }

    fn write_request_value(&self, key: &str, value: &str) -> io::Result<()> {
        let file = self.env.request_path();
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // A TOML basic string: escape backslash and quote.
        let v = value.replace('\\', "\\\\").replace('"', "\\\"");
        std::fs::write(file, format!("{key} = \"{v}\"\n"))
    }

    /// The next screen update is a GC16 full refresh (clears ghosting).
    pub fn request_full_refresh(&mut self) {
        self.planner.force_full();
    }

    /// Local time as `H:MM`, or `H:MM AM` / `H:MM PM` when the user chose the 12-hour clock.
    pub fn time_text(&self) -> String {
        self.platform.clock.time_text()
    }

    pub fn battery(&self) -> Option<BatteryState> {
        self.platform.battery.as_ref().and_then(|b| b.state())
    }

    /// Paint pixels yourself (games, drawings): `f` gets the canvas as last shown; what
    /// it changes is presented through the planner as `Change::Content`.
    pub fn draw_raw(&mut self, f: impl FnOnce(&mut Canvas)) -> io::Result<()> {
        self.draw_raw_as(Change::Content, f)
    }

    /// `draw_raw` with an explicit kind of change.
    pub fn draw_raw_as(&mut self, change: Change, f: impl FnOnce(&mut Canvas)) -> io::Result<()> {
        let mut c = Canvas::new(self.canvas.width, self.canvas.height);
        c.pixels.copy_from_slice(&self.canvas.pixels);
        f(&mut c);
        let soft = self.soft.clone();
        self.show(c, change, soft)
    }

    /// Show `c`. `soft`: the keyboard laid out in it that Rosie is to draw, if any.
    fn show(&mut self, c: Canvas, change: Change, soft: Option<Placed>) -> io::Result<()> {
        let w = c.width;
        let was = self.soft.as_ref().map(|p| band(p, w));
        let now = soft.as_ref().map(|p| band(p, w));
        if let Some(old) = was.filter(|_| was != now) {
            // The keyboard leaves these rows: Rosie lets go of them first, then they are
            // drawn from this picture whatever this app believes is there.
            if let Some(l) = &mut self.link {
                l.send(&Request::Hide);
            }
            let old = old.intersect(&Rect::new(0, 0, c.width, c.height));
            for y in old.y..old.bottom() {
                let o = y as usize * w as usize;
                for (s, n) in self.shown[o..o + w as usize].iter_mut().zip(&c.pixels[o..o + w as usize]) {
                    *s = !*n;
                }
            }
        }
        let mut plan = self.planner.plan(&self.shown, &c.pixels, change);
        if let Some(b) = now {
            // Rosie's rows: nothing of ours goes there, not even white.
            plan = without_band(plan, b);
        }
        if !plan.is_empty() {
            self.platform.display.present(&c.frame(), &plan)?;
        }
        self.shown.copy_from_slice(&c.pixels);
        self.canvas = c;
        self.pressed = None;
        if soft != self.soft {
            if let (Some(p), Some(l)) = (&soft, &mut self.link) {
                // After the picture: Rosie draws over what is on the panel now.
                l.send(&Request::Show { top: p.rect.y, cursor_keys: p.cursor_keys, enter_label: p.enter_label.clone() });
            }
            self.soft = soft;
        }
        Ok(())
    }

    /// Invert `r` on the panel at once (A2).
    fn press(&mut self, r: Rect) -> io::Result<()> {
        let mut c = Canvas::new(self.canvas.width, self.canvas.height);
        c.pixels.copy_from_slice(&self.canvas.pixels);
        c.invert_rect(r);
        let plan = self.planner.plan_rects(&[r], &c.pixels, Change::Pressed);
        if !plan.is_empty() {
            self.platform.display.present(&c.frame(), &plan)?;
        }
        self.shown = c.pixels;
        self.pressed = Some(r);
        Ok(())
    }

    fn unpress(&mut self) -> io::Result<()> {
        let Some(r) = self.pressed.take() else {
            return Ok(());
        };
        let plan = self.planner.plan_rects(&[r], &self.canvas.pixels, Change::Pressed);
        if !plan.is_empty() {
            self.platform.display.present(&self.canvas.frame(), &plan)?;
        }
        self.shown.copy_from_slice(&self.canvas.pixels);
        Ok(())
    }
}

struct Runner<A: RosieApp> {
    app: A,
    cx: Ctx,
    tree: Option<El<A::Msg>>,
    rec: Recognizer,
    last_ms: u64,
    last_at: Instant,
    skew_ms: u64,
    next_tick: Option<Instant>,
    /// Sim: virtual time (ms) of the next tick.
    vtick: u64,
    exit: Option<i32>,
}

impl<A: RosieApp> Runner<A> {
    fn now_ms(&self) -> u64 {
        self.last_ms + self.last_at.elapsed().as_millis() as u64 + self.skew_ms
    }

    fn redraw(&mut self, change: Change) -> io::Result<()> {
        self.cx.refresh_wifi();
        let mut tree = self.app.view(&self.cx);
        let mut c = Canvas::new(self.cx.canvas.width, self.cx.canvas.height);
        let _ = widget::take_placed();
        widget::render(&mut tree, &mut self.cx.text, &mut c);
        let soft = widget::take_placed().filter(|_| self.cx.link.is_some());
        self.cx.show(c, change, soft)?;
        self.tree = Some(tree);
        Ok(())
    }

    fn flow(&mut self, f: Flow) -> io::Result<()> {
        match f {
            Flow::Redraw(change) => self.redraw(change)?,
            Flow::Stay => self.cx.unpress()?,
            Flow::Exit(code) => self.exit = Some(code),
        }
        Ok(())
    }

    fn dispatch(&mut self, msg: A::Msg) -> io::Result<()> {
        let f = self.app.update(msg, &mut self.cx);
        self.flow(f)
    }

    fn gesture(&mut self, g: Gesture) -> io::Result<()> {
        match g {
            Gesture::Down { x, y } => {
                if let Some((_, r)) = self.tree.as_ref().and_then(|t| t.tap(x, y)) {
                    self.cx.press(r)?;
                }
            }
            Gesture::Cancel => self.cx.unpress()?,
            Gesture::Tap { x, y } => match self.tree.as_ref().and_then(|t| t.tap(x, y)) {
                Some((m, _)) => self.dispatch(m)?,
                None => self.cx.unpress()?,
            },
            Gesture::LongPress { x, y } => match self.tree.as_ref().and_then(|t| t.long_press(x, y)) {
                Some(m) => self.dispatch(m)?,
                None => self.cx.unpress()?,
            },
            // A stroke that began on Rosie's keyboard was not for this app.
            Gesture::Swipe { y, .. } if self.cx.soft.as_ref().is_some_and(|p| y >= p.rect.y && y < p.rect.bottom()) => self.cx.unpress()?,
            Gesture::Swipe { dir, .. } => {
                self.cx.unpress()?;
                if let Some(m) = self.app.swipe(dir, &mut self.cx) {
                    self.dispatch(m)?;
                }
            }
        }
        Ok(())
    }

    fn key(&mut self, key: Key, down: bool, time_ms: u64) -> io::Result<()> {
        if let Some(m) = self.app.key_event(key, down, time_ms, &mut self.cx) {
            return self.dispatch(m);
        }
        if down {
            match key {
                Key::Home => self.exit = Some(0),
                Key::Power => self.suspend()?,
                _ => {}
            }
        }
        Ok(())
    }

    /// A key of the keyboard Rosie shows over this app: to the `keyboard` widget that asked
    /// for it, as if it had been tapped there.
    fn soft_key(&mut self, ch: Option<char>) -> io::Result<()> {
        let press = match ch.and_then(SoftKey::from_char) {
            Some(SoftKey::Char(' ')) => KeyPress::Space,
            Some(SoftKey::Char(c)) => KeyPress::Char(c),
            Some(SoftKey::Backspace) => KeyPress::Backspace,
            Some(SoftKey::Enter) => KeyPress::Enter,
            Some(SoftKey::Left) => KeyPress::Left,
            Some(SoftKey::Right) => KeyPress::Right,
            Some(SoftKey::Hide) => KeyPress::Hide,
            None => return Ok(()),
        };
        let Some(at) = self.cx.soft.as_ref().map(|p| p.rect) else { return Ok(()) };
        match self.tree.as_ref().and_then(|t| widget::deliver(t, at, press)) {
            Some(m) => self.dispatch(m),
            None => Ok(()),
        }
    }

    fn typed(&mut self, key: TypedKey) -> io::Result<()> {
        if key.code == SOFT_KEY_CODE {
            return if key.down { self.soft_key(key.ch) } else { Ok(()) };
        }
        if let Some(m) = self.app.typed(key, &mut self.cx) {
            return self.dispatch(m);
        }
        // The default Home exits, as for a device key (Power has no keyboard equivalent).
        if key.down && nav_key(key.code, key.mods) == Some(Key::Home) {
            self.exit = Some(0);
        }
        Ok(())
    }

    fn devices(&mut self, keyboards: u8, pointers: u8) -> io::Result<()> {
        self.cx.keyboards = keyboards;
        self.cx.pointers = pointers;
        if let Some(m) = self.app.devices_changed(keyboards, pointers, &mut self.cx) {
            self.dispatch(m)?;
        }
        Ok(())
    }

    /// A mouse event: ignored on purpose. Rosie translates the mouse for every app (touches
    /// and page keys through the app's input bridge, the cursor drawn by Rosie; see
    /// `docs/apps.md`, "Mouse and keyboard in apps"), so handling it here too would act twice.
    fn pointer(&mut self, _ev: PointerEv, _time_ms: u64) -> io::Result<()> {
        Ok(())
    }

    /// Sim only: the virtual clock is the script's time. Fire `tick` for every
    /// `tick_every` that has passed since the last one.
    fn sim_ticks(&mut self) -> io::Result<()> {
        let Some(every) = self.app.tick_every() else { return Ok(()) };
        let every = (every.as_millis() as u64).max(1);
        let now = self.last_ms + self.skew_ms;
        let mut n = 0;
        while self.vtick <= now && self.exit.is_none() && n < 100_000 {
            self.vtick += every;
            n += 1;
            if let Some(m) = self.app.tick(&mut self.cx) {
                self.dispatch(m)?;
            }
        }
        // A huge wait does not fire a hundred thousand ticks twice.
        self.vtick = self.vtick.max(now + 1);
        Ok(())
    }

    fn suspend(&mut self) -> io::Result<()> {
        let cx = &mut self.cx;
        let _ = cx.platform.display.wait_idle(Duration::from_secs(2));
        if let Some(p) = cx.platform.power.as_mut() {
            match retry_busy(SUSPEND_RETRIES, SUSPEND_RETRY_GAP, || p.suspend()) {
                Ok(()) | Err(_) => {}
            }
        }
        if cx.platform.name != "sim" {
            // The key that woke the device is still queued.
            let _ = cx.platform.input.poll(Some(Duration::from_millis(50)));
        }
        self.rec = Recognizer::new();
        self.cx.planner.force_full();
        self.redraw(Change::Screen)
    }

    /// One wait for input. `false` when the sim script is used up.
    fn step(&mut self) -> io::Result<bool> {
        let deadline = self.rec.next_deadline_ms(self.now_ms()).map(Duration::from_millis);
        let sim = self.cx.platform.name == "sim";
        let tick_wait = self.next_tick.filter(|_| !sim).map(|t| t.saturating_duration_since(Instant::now()));
        let wait = match (deadline, tick_wait) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let events = self.cx.platform.input.poll(wait)?;
        if events.is_empty() {
            if let Some(d) = deadline {
                // The sim's poll returns at once: advance its clock by the wait instead.
                if sim {
                    self.skew_ms += d.as_millis() as u64;
                }
                for g in self.rec.tick(self.now_ms()) {
                    self.gesture(g)?;
                }
                if sim {
                    self.sim_ticks()?;
                }
                return Ok(true);
            }
            if sim {
                return Ok(false);
            }
        }
        for ev in events {
            let (time_ms, touch) = (ev.time_ms(), matches!(ev, Event::Touch { .. }));
            self.last_ms = time_ms;
            self.last_at = Instant::now();
            self.skew_ms = 0;
            if is_wait(&ev) {
                // `wait` in a sim script: time passes, a pending long press may come due.
                for g in self.rec.tick(self.now_ms()) {
                    self.gesture(g)?;
                }
            } else if touch {
                for g in self.rec.feed(&ev) {
                    self.gesture(g)?;
                    if self.exit.is_some() {
                        return Ok(true);
                    }
                }
            } else if let Event::Key { key, down, time_ms } = ev {
                self.key(key, down, time_ms)?;
            } else if let Event::Typed { code, down, repeat, mods, ch, time_ms } = ev {
                self.typed(TypedKey { code, down, repeat, mods, ch, time_ms })?;
            } else if let Event::Devices { keyboards, pointers, .. } = ev {
                self.devices(keyboards, pointers)?;
            } else if let Event::Pointer { ev, time_ms } = ev {
                self.pointer(ev, time_ms)?;
            }
            if self.exit.is_some() {
                return Ok(true);
            }
        }
        if sim {
            self.sim_ticks()?;
            return Ok(true);
        }
        if let (Some(every), Some(t)) = (self.app.tick_every(), self.next_tick) {
            if Instant::now() >= t {
                self.next_tick = Some(Instant::now() + every);
                if let Some(m) = self.app.tick(&mut self.cx) {
                    self.dispatch(m)?;
                }
            }
        }
        Ok(true)
    }
}

/// Time of the first scripted event (see [`parse_script`]); the sim's virtual clock starts here.
const SCRIPT_START_MS: u64 = 1000;

/// What `wait` in a sim script becomes: a move of a finger that does not exist, stamped
/// with the new time. It tells the runtime that time passed without ending the script.
const WAIT_ID: u32 = u32::MAX;

fn wait_marker(time_ms: u64) -> Event {
    Event::Touch { id: WAIT_ID, phase: TouchPhase::Move, x: -1, y: -1, time_ms }
}

fn is_wait(e: &Event) -> bool {
    matches!(e, Event::Touch { id: WAIT_ID, phase: TouchPhase::Move, .. })
}

/// Run `app` on `platform` until it exits; returns the exit code. In a sim platform
/// the run also ends (with 0) when the scripted input is used up.
pub fn run_with<A: RosieApp>(app: A, platform: Platform, env: AppEnv) -> io::Result<i32> {
    let next_tick = app.tick_every().map(|d| Instant::now() + d);
    let vtick = SCRIPT_START_MS + app.tick_every().map_or(0, |d| d.as_millis() as u64).max(1);
    let mut r = Runner {
        app,
        cx: Ctx::new(platform, env),
        tree: None,
        rec: Recognizer::new(),
        last_ms: 0,
        last_at: Instant::now(),
        skew_ms: 0,
        next_tick,
        vtick,
        exit: None,
    };
    r.redraw(Change::Screen)?;
    let code = loop {
        if let Some(c) = r.exit {
            break c;
        }
        if !r.step()? {
            break 0;
        }
    };
    let _ = r.cx.platform.display.wait_idle(Duration::from_secs(2));
    Ok(code)
}

/// Marks an app binary built with an SDK that takes USB keyboards itself ([`RosieApp::typed`]).
/// Rosie searches the app's executable for it: an app without it gets the keyboard
/// translated into the keys it knows (page keys, Enter, Back, Home, Menu) instead.
pub const SDK_INPUT_MARK: &[u8] = b"rosie-sdk-input:typed:1";

/// Start the app the way Rosie does: platform from `ROSIE_PLATFORM`, then exit the
/// process with the app's code. In sim mode, plays `ROSIE_SIM_SCRIPT` and saves the
/// last frame to `ROSIE_SIM_OUT`.
pub fn run<A: RosieApp>(app: A) -> ! {
    // Kept in the binary: Rosie looks for it to know this app reads USB keyboards itself.
    std::hint::black_box(SDK_INPUT_MARK);
    let env = AppEnv::from_env();
    let code = match run_env(app, env) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("rosie-app: {e}");
            1
        }
    };
    std::process::exit(code)
}

fn run_env<A: RosieApp>(app: A, env: AppEnv) -> io::Result<i32> {
    if env.platform == "sim" {
        let root = env.sim_root.clone().unwrap_or_else(|| std::env::temp_dir().join("rosie-sim"));
        let (platform, handle) = sim::headless_in(&root);
        if let Some(path) = &env.sim_script {
            let text = std::fs::read_to_string(path)?;
            let script = parse_script(&text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            handle.borrow_mut().script = script;
        }
        let out = env.sim_out.clone();
        let code = run_with(app, platform, env)?;
        if let Some(out) = out {
            handle.borrow().save_png(&out)?;
        }
        Ok(code)
    } else {
        let platform = rosie_platform::eros::open()?;
        run_with(app, platform, env)
    }
}

/// The sim script format: one line per batch of input, `#` starts a comment.
///
/// ```text
/// tap X Y            a finger down and up
/// long X Y           a finger held 600 ms
/// swipe X0 Y0 X1 Y1  a finger dragged
/// key NAME           home power back menu enter pageforward pageback
/// wait MS            time passes (the run goes on; the virtual clock moves and `tick` fires)
/// typed CODE CH [shift] [ctrl] [alt] [altgr] [meta] [caps] [up] [repeat]
///                    a USB keyboard key (evdev CODE; CH the typed character or `-` for none,
///                    `space` for ' '); down then up, or only `up`, or a `repeat` down
/// devices KB PTR     the attached keyboards and pointers (hot-plug)
/// pointer move DX DY | pointer button left|right|middle down|up | pointer wheel DY
/// ```
///
/// The sim's clock is the script's: events carry their times, and after every step the
/// runtime calls `tick` once per `tick_every` that has passed. A run ends when the script
/// is used up (also after a trailing `wait`).
pub fn parse_script(text: &str) -> Result<VecDeque<Vec<Event>>, String> {
    let mut out = VecDeque::new();
    let mut t: u64 = SCRIPT_START_MS;
    let touch = |phase, x, y, time_ms| Event::Touch { id: 0, phase, x, y, time_ms };
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let w: Vec<&str> = line.split_whitespace().collect();
        let num = |i: usize| -> Result<i32, String> {
            w.get(i).and_then(|s| s.parse().ok()).ok_or_else(|| format!("line {}: expected a number at word {}", n + 1, i + 1))
        };
        match w[0] {
            "tap" => {
                let (x, y) = (num(1)?, num(2)?);
                out.push_back(vec![touch(TouchPhase::Down, x, y, t)]);
                out.push_back(vec![touch(TouchPhase::Up, x, y, t + 60)]);
                t += 200;
            }
            "long" => {
                let (x, y) = (num(1)?, num(2)?);
                out.push_back(vec![touch(TouchPhase::Down, x, y, t)]);
                out.push_back(vec![touch(TouchPhase::Up, x, y, t + 600)]);
                t += 800;
            }
            "swipe" => {
                let (x0, y0, x1, y1) = (num(1)?, num(2)?, num(3)?, num(4)?);
                out.push_back(vec![touch(TouchPhase::Down, x0, y0, t)]);
                out.push_back(vec![touch(TouchPhase::Move, (x0 + x1) / 2, (y0 + y1) / 2, t + 50)]);
                out.push_back(vec![touch(TouchPhase::Up, x1, y1, t + 100)]);
                t += 300;
            }
            "key" => {
                let key = match w.get(1).copied().unwrap_or("") {
                    "home" => Key::Home,
                    "power" => Key::Power,
                    "back" => Key::Back,
                    "menu" => Key::Menu,
                    "enter" => Key::Enter,
                    "pageforward" => Key::PageForward,
                    "pageback" => Key::PageBack,
                    k => return Err(format!("line {}: unknown key {k:?}", n + 1)),
                };
                out.push_back(vec![
                    Event::Key { key, down: true, time_ms: t },
                    Event::Key { key, down: false, time_ms: t + 50 },
                ]);
                t += 200;
            }
            "typed" => {
                let code = num(1)?;
                let ch = match w.get(2).copied() {
                    Some("-") => None,
                    Some("space") => Some(' '),
                    Some(c) if c.chars().count() == 1 => c.chars().next(),
                    _ => return Err(format!("line {}: typed needs a character or - at word 3", n + 1)),
                };
                let mut mods = Mods::default();
                let (mut up, mut repeat) = (false, false);
                for m in &w[3..] {
                    match *m {
                        "shift" => mods.shift = true,
                        "ctrl" => mods.ctrl = true,
                        "alt" => mods.alt = true,
                        "altgr" => mods.altgr = true,
                        "meta" => mods.meta = true,
                        "caps" => mods.caps_lock = true,
                        "up" => up = true,
                        "repeat" => repeat = true,
                        m => return Err(format!("line {}: unknown typed flag {m:?}", n + 1)),
                    }
                }
                let code = u16::try_from(code).map_err(|_| format!("line {}: bad key code", n + 1))?;
                let ev = |down, repeat, time_ms| Event::Typed { code, down, repeat, mods, ch, time_ms };
                if up {
                    out.push_back(vec![ev(false, false, t)]);
                } else if repeat {
                    out.push_back(vec![ev(true, true, t)]);
                } else {
                    out.push_back(vec![ev(true, false, t), ev(false, false, t + 50)]);
                }
                t += 200;
            }
            "devices" => {
                let (k, p) = (num(1)?, num(2)?);
                let (keyboards, pointers) = (k.clamp(0, 255) as u8, p.clamp(0, 255) as u8);
                out.push_back(vec![Event::Devices { keyboards, pointers, time_ms: t }]);
                t += 100;
            }
            "pointer" => {
                let ev = match (w.get(1).copied(), w.get(2).copied(), w.get(3).copied()) {
                    (Some("move"), _, _) => PointerEv::Move { dx: num(2)?, dy: num(3)? },
                    (Some("wheel"), _, _) => PointerEv::Wheel { dx: 0, dy: num(2)? },
                    (Some("button"), Some(b), Some(d)) => {
                        let button = match b {
                            "left" => PointerButton::Left,
                            "right" => PointerButton::Right,
                            "middle" => PointerButton::Middle,
                            b => return Err(format!("line {}: unknown button {b:?}", n + 1)),
                        };
                        let down = match d {
                            "down" => true,
                            "up" => false,
                            d => return Err(format!("line {}: expected down or up, got {d:?}", n + 1)),
                        };
                        PointerEv::Button { button, down }
                    }
                    _ => return Err(format!("line {}: pointer move|button|wheel ...", n + 1)),
                };
                out.push_back(vec![Event::Pointer { ev, time_ms: t }]);
                t += 100;
            }
            "wait" => {
                t += num(1)?.max(0) as u64;
                out.push_back(vec![wait_marker(t)]);
            }
            c => return Err(format!("line {}: unknown command {c:?}", n + 1)),
        }
    }
    Ok(out)
}
