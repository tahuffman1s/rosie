//! The app loop: render the view, plan the refresh, present, handle gestures and keys.
//! Same design as Rosie's own loop (`app/src/app.rs`).

use crate::env::AppEnv;
use rosie_platform::{
    retry_busy, sim, BatteryState, Event, Key, Platform, Rect, TouchPhase, SUSPEND_RETRIES, SUSPEND_RETRY_GAP,
};
use rosie_ui::canvas::Canvas;
use rosie_ui::gesture::{Dir, Gesture, Recognizer};
use rosie_ui::refresh::{Change, Planner};
use rosie_ui::text::Text;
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
}

impl Ctx {
    fn new(platform: Platform, env: AppEnv) -> Ctx {
        let (w, h) = platform.display.size();
        let mut planner = Planner::new(w, h);
        // The panel's first update must be a full GC16.
        planner.force_full();
        Ctx {
            platform,
            text: Text::new(),
            env,
            canvas: Canvas::new(w, h),
            shown: vec![255; (w * h) as usize],
            planner,
            pressed: None,
        }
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

    fn write_request(&self, key: &str, path: &std::path::Path) -> io::Result<()> {
        let abs = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir()?.join(path) };
        let file = self.env.request_path();
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // A TOML basic string: escape backslash and quote.
        let v = abs.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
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
        self.show(c, change)
    }

    fn show(&mut self, c: Canvas, change: Change) -> io::Result<()> {
        let plan = self.planner.plan(&self.shown, &c.pixels, change);
        if !plan.is_empty() {
            self.platform.display.present(&c.frame(), &plan)?;
        }
        self.shown.copy_from_slice(&c.pixels);
        self.canvas = c;
        self.pressed = None;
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
        let mut tree = self.app.view(&self.cx);
        let mut c = Canvas::new(self.cx.canvas.width, self.cx.canvas.height);
        widget::render(&mut tree, &mut self.cx.text, &mut c);
        self.cx.show(c, change)?;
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
            let (time_ms, touch) = match ev {
                Event::Touch { time_ms, .. } => (time_ms, true),
                Event::Key { time_ms, .. } => (time_ms, false),
            };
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

/// Start the app the way Rosie does: platform from `ROSIE_PLATFORM`, then exit the
/// process with the app's code. In sim mode, plays `ROSIE_SIM_SCRIPT` and saves the
/// last frame to `ROSIE_SIM_OUT`.
pub fn run<A: RosieApp>(app: A) -> ! {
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
            "wait" => {
                t += num(1)?.max(0) as u64;
                out.push_back(vec![wait_marker(t)]);
            }
            c => return Err(format!("line {}: unknown command {c:?}", n + 1)),
        }
    }
    Ok(out)
}
