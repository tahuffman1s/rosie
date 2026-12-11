//! Auto-rotate: the sensor side and the decision. (What turning does is `crate::rotate`.)
//!
//! The accelerometer (SC7A20, IIO sysfs) is slow to read, so it is never touched on the UI
//! thread: [`Worker`] owns it on its own thread, which runs only while it is wanted (auto
//! mode on, or the Developer Orientation page open, and the device awake: `settings::
//! sleep_now` calls [`pause`] before it suspends). It samples at 4 Hz while the readings
//! move and 1 Hz when still, runs every sample through the pure [`Detector`] and publishes a
//! small [`Snapshot`]. The UI thread's [`tick`] only compares the stable rotation in it with
//! the one shown ([`crate::rotate::current`]) and, if the gate allows, applies it.
//!
//! Frames: the detector works in the screen frame (x right, y up, z out of the screen, at
//! rest the reading points up: +y is R0, +x R90, -y R180, -x R270; see `crate::rotate`).
//! [`AxisMap`] turns the raw sensor axes into it, from, in this order:
//! 1. the kernel's mount matrix, when it is not the identity (`Accel::screen_frame`);
//! 2. `orient.map`, learned earlier;
//! 3. nothing yet: auto-rotate does nothing, and [`page_turn`] learns it. At a reader page
//!    turn the user holds the device the way the UI is drawn, so the in-plane axis that
//!    reads positive is the UI's up (given [`crate::rotate::current`]) and the out-of-plane
//!    axis reads positive too (screen tilted back to the reader); x is y cross z. The sensor
//!    is assumed flat on the board (raw z out of the screen). Five agreeing samples store
//!    `orient.map`. The 0.2.x `orient.axis`/`orient.sign` (the raw axis pointing up the
//!    screen) are kept as a hint that must agree with what is learned, never deleted.
//! A device tree mount matrix added later makes 3 unnecessary.
use crate::app::{App, Screen};
use crate::rotate::{self, Rotation};
use rosie_platform::{Accel, Key, Mods, Platform};
use rosie_ui::refresh::Change;
use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const MAP_PREF: &str = "orient.map";
/// 0.2.x calibration, read only as a hint while `orient.map` is missing.
pub const AXIS_PREF: &str = "orient.axis";
pub const SIGN_PREF: &str = "orient.sign";

/// Standard gravity, m/s^2.
pub const G: f32 = 9.806_65;
/// Total magnitude outside this many g: shaking or being moved, no opinion.
pub const MAG_RANGE: (f32, f32) = (0.8, 1.2);
/// In-plane gravity below this many g: flat or face down (tilt under 30 degrees), no opinion.
pub const FLAT_G: f32 = 0.5;
/// A rotation is a candidate within this many degrees of its centre (60/30 split: the 45
/// degree line plus 15 degrees of hysteresis on each side).
pub const HALF_SECTOR: f32 = 30.0;
/// A candidate becomes the stable rotation after this many consecutive samples...
pub const SETTLE_SAMPLES: u32 = 3;
/// ...spanning at least this long.
pub const SETTLE_MS: u64 = 800;
/// Readings are "changing" when an axis moved more than this many g within [`MOVE_WINDOW_MS`].
pub const MOVE_G: f32 = 0.15;
pub const MOVE_WINDOW_MS: u64 = 2000;
/// The UI looks at the worker's state this often while auto-rotate runs.
pub const POLL: Duration = Duration::from_millis(500);
/// Gate: no rotation within this long after the last input...
pub const QUIET_MS: u64 = 1000;
/// ...nor within this long after the previous automatic rotation.
pub const COOLDOWN_MS: u64 = 2000;
/// Page-turn samples that must agree to store the mapping.
pub const LEARN_SAMPLES: u32 = 5;
/// Key test page: lines kept.
pub const KEY_LINES: usize = 12;

// ---------------------------------------------------------------- the detector (pure)

/// What one sample says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Magnitude far from 1 g: shaking or being moved.
    Shaking,
    /// Lying flat or face down.
    Flat,
    /// Between two rotations.
    Between,
    Sector(Rotation),
}

impl Verdict {
    pub fn name(self) -> &'static str {
        match self {
            Verdict::Shaking => "moving",
            Verdict::Flat => "flat",
            Verdict::Between => "between",
            Verdict::Sector(r) => rotation_name(r),
        }
    }
}

pub fn rotation_name(r: Rotation) -> &'static str {
    match r {
        Rotation::R0 => "portrait",
        Rotation::R90 => "landscape (R90)",
        Rotation::R180 => "upside down",
        Rotation::R270 => "landscape (R270)",
    }
}

/// What a reading in the screen frame (m/s^2) says.
pub fn classify(v: [f32; 3]) -> Verdict {
    let mag = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt() / G;
    if mag < MAG_RANGE.0 || mag > MAG_RANGE.1 {
        return Verdict::Shaking;
    }
    if v[0].hypot(v[1]) / G < FLAT_G {
        return Verdict::Flat;
    }
    // Angle of the "up" reading from +y, towards +x: R0 0, R90 90, R180 180, R270 270.
    let deg = v[0].atan2(v[1]).to_degrees();
    for r in Rotation::ALL {
        let d = (deg - r.degrees() as f32 + 180.0).rem_euclid(360.0) - 180.0;
        if d.abs() <= HALF_SECTOR {
            return Verdict::Sector(r);
        }
    }
    Verdict::Between
}

/// Settles on a stable rotation: a candidate seen in consecutive samples over `settle_ms`
/// (and at least [`SETTLE_SAMPLES`]); any other sample, including "no opinion", restarts.
/// `None` until the first settle; flat samples never change a settled rotation.
#[derive(Clone, Debug)]
pub struct Detector {
    settle_ms: u64,
    cand: Option<(Rotation, u64, u32)>,
    stable: Option<Rotation>,
}

impl Detector {
    pub fn new(settle_ms: u64) -> Detector {
        Detector { settle_ms, cand: None, stable: None }
    }

    /// One sample (screen frame) at `now` ms.
    pub fn feed(&mut self, now: u64, v: [f32; 3]) -> Verdict {
        let verdict = classify(v);
        match verdict {
            Verdict::Sector(r) => {
                let (since, n) = match self.cand {
                    Some((c, since, n)) if c == r => (since, n + 1),
                    _ => (now, 1),
                };
                self.cand = Some((r, since, n));
                if n >= SETTLE_SAMPLES && now.saturating_sub(since) >= self.settle_ms {
                    self.stable = Some(r);
                }
            }
            _ => self.cand = None,
        }
        verdict
    }

    /// A sample was missing (read error): the streak is broken.
    pub fn gap(&mut self) {
        self.cand = None;
    }

    pub fn stable(&self) -> Option<Rotation> {
        self.stable
    }

    /// Forget everything (after a pause, or when the mapping changed).
    pub fn reset(&mut self) {
        self.cand = None;
        self.stable = None;
    }
}

/// Are the readings changing? (Decides 4 Hz or 1 Hz.) Works on raw axes.
#[derive(Clone, Debug, Default)]
pub struct Activity {
    win: VecDeque<(u64, [f32; 3])>,
}

impl Activity {
    /// Add a sample; `true` when any axis moved more than [`MOVE_G`] within the window.
    pub fn feed(&mut self, now: u64, v: [f32; 3]) -> bool {
        self.win.push_back((now, v));
        while self.win.front().is_some_and(|f| now.saturating_sub(f.0) > MOVE_WINDOW_MS) {
            self.win.pop_front();
        }
        (0..3).any(|a| {
            let lo = self.win.iter().map(|s| s.1[a]).fold(f32::MAX, f32::min);
            let hi = self.win.iter().map(|s| s.1[a]).fold(f32::MIN, f32::max);
            hi - lo > MOVE_G * G
        })
    }

    pub fn clear(&mut self) {
        self.win.clear();
    }
}

// ---------------------------------------------------------------- axis mapping

/// Raw sensor axes to the screen frame: row `i` is the screen axis `i` (x, y, z) as a signed
/// unit vector in raw coordinates, so `screen[i] = row[i] . raw`. Always a proper rotation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AxisMap(pub [[i8; 3]; 3]);

fn cross(a: [i8; 3], b: [i8; 3]) -> [i8; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn unit(axis: usize, sign: i8) -> [i8; 3] {
    let mut v = [0; 3];
    v[axis] = sign;
    v
}

impl AxisMap {
    pub const IDENTITY: AxisMap = AxisMap([[1, 0, 0], [0, 1, 0], [0, 0, 1]]);

    pub fn apply(&self, v: [f32; 3]) -> [f32; 3] {
        self.0.map(|r| r[0] as f32 * v[0] + r[1] as f32 * v[1] + r[2] as f32 * v[2])
    }

    /// `x=+y,y=-x,z=+z`: which raw axis (and sign) each screen axis is.
    pub fn to_pref(&self) -> String {
        let row = |i: usize| {
            let r = self.0[i];
            let a = (0..3).find(|&a| r[a] != 0).unwrap_or(0);
            format!("{}={}{}", ["x", "y", "z"][i], if r[a] < 0 { '-' } else { '+' }, ["x", "y", "z"][a])
        };
        format!("{},{},{}", row(0), row(1), row(2))
    }

    /// `None` unless it is three distinct axes forming a right-handed frame.
    pub fn parse(s: &str) -> Option<AxisMap> {
        let mut m = [[0i8; 3]; 3];
        let parts: Vec<&str> = s.trim().split(',').collect();
        if parts.len() != 3 {
            return None;
        }
        for (i, part) in parts.iter().enumerate() {
            let (name, val) = part.trim().split_once('=')?;
            if name.trim() != ["x", "y", "z"][i] {
                return None;
            }
            let val = val.trim();
            let (sign, axis) = match (val.len(), val.chars().next()?) {
                (2, '+') => (1, &val[1..]),
                (2, '-') => (-1, &val[1..]),
                _ => return None,
            };
            let a = ["x", "y", "z"].iter().position(|n| *n == axis)?;
            m[i] = unit(a, sign);
        }
        (cross(m[0], m[1]) == m[2]).then_some(AxisMap(m))
    }

    /// From the raw "up" axis (`up` is `+-e_u`), the raw out-of-screen direction `z` and the
    /// UI rotation the device was held in.
    fn from_up(up: [i8; 3], z: [i8; 3], cur: Rotation) -> AxisMap {
        let neg = |v: [i8; 3]| v.map(|c| -c);
        let (x, y) = match cur {
            Rotation::R0 => (cross(up, z), up),
            Rotation::R180 => (cross(neg(up), z), neg(up)),
            Rotation::R90 => (up, cross(z, up)),
            Rotation::R270 => (neg(up), cross(z, neg(up))),
        };
        AxisMap([x, y, z])
    }
}

/// The 0.2.x calibration: the raw axis and sign that point up the screen in portrait.
fn hint(app: &App) -> Option<[i8; 3]> {
    let axis: usize = app.prefs.get(AXIS_PREF).filter(|a| *a < 3)?;
    let sign: i32 = app.prefs.get(SIGN_PREF)?;
    (sign == 1 || sign == -1).then(|| unit(axis, sign as i8))
}

/// Where the mapping comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Kernel,
    Learned,
    /// Only the 0.2.x calibration exists (it lacks the out-of-screen axis): still learning.
    Migrated,
    Unknown,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Source::Kernel => "kernel mount matrix",
            Source::Learned => "learned",
            Source::Migrated => "0.2.x calibration, learning the rest",
            Source::Unknown => "unknown",
        }
    }
}

/// The axis mapping in force and where it comes from.
pub fn resolve(app: &App) -> (Option<AxisMap>, Source) {
    if app.orient.kernel_frame {
        return (Some(AxisMap::IDENTITY), Source::Kernel);
    }
    if let Some(m) = app.prefs.str(MAP_PREF).and_then(AxisMap::parse) {
        return (Some(m), Source::Learned);
    }
    (None, if hint(app).is_some() { Source::Migrated } else { Source::Unknown })
}

/// Learns the mapping from reading-posture samples.
#[derive(Clone, Debug, Default)]
pub struct Learner {
    cand: Option<AxisMap>,
    /// Agreeing samples so far.
    pub n: u32,
}

impl Learner {
    /// What one raw sample, taken while the UI is drawn in `cur`, says about the mapping;
    /// `None` when it is no good (not 1 g, flat, tilted too far or not tilted at all, no clear
    /// up axis).
    pub fn candidate(raw: [f32; 3], cur: Rotation) -> Option<AxisMap> {
        let mag = (raw[0] * raw[0] + raw[1] * raw[1] + raw[2] * raw[2]).sqrt() / G;
        if !(0.9..=1.1).contains(&mag) {
            return None;
        }
        // The sensor lies flat on the board: raw z is out of the screen, x and y are in it.
        let (a, b) = (raw[0].abs(), raw[1].abs());
        if a.hypot(b) / G < FLAT_G {
            return None;
        }
        let u = if a >= b { 0 } else { 1 };
        if a.max(b) < 2.0 * a.min(b) {
            return None;
        }
        // Screen tilted back: the out-of-screen axis reads positive. Level says nothing.
        if raw[2].abs() < 0.1 * G {
            return None;
        }
        let up = unit(u, if raw[u] < 0.0 { -1 } else { 1 });
        let z = unit(2, if raw[2] < 0.0 { -1 } else { 1 });
        Some(AxisMap::from_up(up, z, cur))
    }

    /// One sample; `Some(map)` after [`LEARN_SAMPLES`] agreeing ones. `hint` (0.2.x) must
    /// agree with the screen's y row.
    pub fn feed(&mut self, raw: [f32; 3], cur: Rotation, hint: Option<[i8; 3]>) -> Option<AxisMap> {
        let c = Learner::candidate(raw, cur)?;
        if hint.is_some_and(|h| h != c.0[1]) {
            // The old calibration disagrees: not the posture it was made in.
            self.cand = None;
            self.n = 0;
            return None;
        }
        if self.cand == Some(c) {
            self.n += 1;
        } else {
            self.cand = Some(c);
            self.n = 1;
        }
        (self.n >= LEARN_SAMPLES).then_some(c)
    }

    pub fn reset(&mut self) {
        *self = Learner::default();
    }
}

/// One key event on the Key test page.
#[derive(Clone, Debug, PartialEq)]
pub struct KeyLine {
    pub code: u16,
    pub key: Key,
    pub down: bool,
}

impl KeyLine {
    pub fn text(&self) -> String {
        format!("code {} ({}) {}, Rosie: {:?}", self.code, code_name(self.code), if self.down { "down" } else { "up" }, self.key)
    }
}

/// evdev name of a key code: the codes eros uses and the keys of a USB keyboard.
pub fn code_name(code: u16) -> &'static str {
    const LETTERS: [&str; 26] = [
        "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z",
    ];
    const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
    const FKEYS: [&str; 12] = ["F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12"];
    // evdev letter codes are not in alphabetical order: QWERTY rows.
    const QWERTY: [(u16, usize); 26] = [
        (30, 0), (48, 1), (46, 2), (32, 3), (18, 4), (33, 5), (34, 6), (35, 7), (23, 8), (36, 9), (37, 10), (38, 11), (50, 12),
        (49, 13), (24, 14), (25, 15), (16, 16), (19, 17), (31, 18), (20, 19), (22, 20), (47, 21), (17, 22), (45, 23), (21, 24), (44, 25),
    ];
    if let Some(&(_, i)) = QWERTY.iter().find(|(c, _)| *c == code) {
        return LETTERS[i];
    }
    match code {
        2..=10 => DIGITS[(code - 1) as usize % 10],
        11 => "0",
        59..=68 => FKEYS[(code - 59) as usize],
        87 => "F11",
        88 => "F12",
        1 => "ESC",
        12 => "MINUS",
        13 => "EQUAL",
        14 => "BACKSPACE",
        15 => "TAB",
        26 => "LEFTBRACE",
        27 => "RIGHTBRACE",
        28 => "ENTER",
        29 => "LEFTCTRL",
        39 => "SEMICOLON",
        40 => "APOSTROPHE",
        41 => "GRAVE",
        42 => "LEFTSHIFT",
        43 => "BACKSLASH",
        51 => "COMMA",
        52 => "DOT",
        53 => "SLASH",
        54 => "RIGHTSHIFT",
        55 => "KPASTERISK",
        56 => "LEFTALT",
        57 => "SPACE",
        58 => "CAPSLOCK",
        69 => "NUMLOCK",
        70 => "SCROLLLOCK",
        71 => "KP7",
        72 => "KP8",
        73 => "KP9",
        74 => "KPMINUS",
        75 => "KP4",
        76 => "KP5",
        77 => "KP6",
        78 => "KPPLUS",
        79 => "KP1",
        80 => "KP2",
        81 => "KP3",
        82 => "KP0",
        83 => "KPDOT",
        86 => "102ND",
        96 => "KPENTER",
        97 => "RIGHTCTRL",
        98 => "KPSLASH",
        99 => "SYSRQ",
        100 => "RIGHTALT",
        102 => "HOME",
        103 => "UP",
        104 => "PAGEUP",
        105 => "LEFT",
        106 => "RIGHT",
        107 => "END",
        108 => "DOWN",
        109 => "PAGEDOWN",
        110 => "INSERT",
        111 => "DELETE",
        113 => "MUTE",
        114 => "VOLUMEDOWN",
        115 => "VOLUMEUP",
        116 => "POWER",
        119 => "PAUSE",
        125 => "LEFTMETA",
        126 => "RIGHTMETA",
        127 => "COMPOSE",
        139 => "MENU",
        158 => "BACK",
        402 => "CHANNELUP",
        403 => "CHANNELDOWN",
        _ => "?",
    }
}

/// One line for a `Typed` event on the Key test page: the key, its character and modifiers.
pub fn typed_text(code: u16, down: bool, repeat: bool, mods: Mods, ch: Option<char>) -> String {
    let mut m = String::new();
    for (on, n) in [(mods.shift, "Shift"), (mods.ctrl, "Ctrl"), (mods.alt, "Alt"), (mods.altgr, "AltGr"), (mods.meta, "Meta"), (mods.caps_lock, "Caps")] {
        if on {
            if !m.is_empty() {
                m.push('+');
            }
            m.push_str(n);
        }
    }
    let state = if repeat { "repeat" } else if down { "down" } else { "up" };
    let c = ch.map_or(String::new(), |c| format!(" char {:?}", c));
    let m = if m.is_empty() { String::new() } else { format!(" [{m}]") };
    format!("USB {} ({}) {state}{m}{c}", code, code_name(code))
}

/// A `Typed` event on the Key test page: shown, not acted on.
pub fn note_typed(app: &mut App, code: u16, down: bool, repeat: bool, mods: Mods, ch: Option<char>) {
    app.orient.typed.push_front(typed_text(code, down, repeat, mods, ch));
    app.orient.typed.truncate(KEY_LINES);
}

// ---------------------------------------------------------------- the worker

/// Sampling periods and the settle time (tests use short ones).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    /// Period while the readings change, ms.
    pub fast_ms: u64,
    /// Period when still, ms.
    pub slow_ms: u64,
    pub settle_ms: u64,
}

impl Default for Timing {
    fn default() -> Timing {
        Timing { fast_ms: 250, slow_ms: 1000, settle_ms: SETTLE_MS }
    }
}

/// What the worker publishes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// Last reading, raw sensor axes (m/s^2).
    pub raw: Option<[f32; 3]>,
    /// The same in the screen frame (once the mapping is known).
    pub screen: Option<[f32; 3]>,
    pub verdict: Option<Verdict>,
    /// The settled rotation; `None` until the first settle.
    pub stable: Option<Rotation>,
    /// Successful samples so far.
    pub count: u64,
    pub err: Option<String>,
}

/// One sample's work: read, detect, decide the next period. No threads, no clock of its own.
struct Core {
    accel: Box<dyn Accel>,
    det: Detector,
    act: Activity,
    timing: Timing,
    snap: Snapshot,
}

impl Core {
    fn new(accel: Box<dyn Accel>, timing: Timing) -> Core {
        Core { accel, det: Detector::new(timing.settle_ms), act: Activity::default(), timing, snap: Snapshot::default() }
    }

    fn reset(&mut self) {
        self.det.reset();
        self.act.clear();
        self.snap.stable = None;
        self.snap.verdict = None;
    }

    /// Take one sample at `now` ms; the snapshot to publish and the time to the next one.
    fn step(&mut self, now: u64, map: Option<AxisMap>) -> (Snapshot, u64) {
        let moving = match self.accel.read() {
            Ok(v) => {
                let moving = self.act.feed(now, v);
                let screen = map.map(|m| m.apply(v));
                self.snap.verdict = match screen {
                    Some(s) => Some(self.det.feed(now, s)),
                    None => {
                        self.det.reset();
                        None
                    }
                };
                self.snap.stable = self.det.stable();
                self.snap.raw = Some(v);
                self.snap.screen = screen;
                self.snap.count += 1;
                self.snap.err = None;
                moving
            }
            Err(e) => {
                self.det.gap();
                self.snap.err = Some(e.to_string());
                false
            }
        };
        (self.snap.clone(), if moving { self.timing.fast_ms } else { self.timing.slow_ms })
    }
}

#[derive(Default)]
struct Ctl {
    wanted: bool,
    quit: bool,
    busy: bool,
    map: Option<AxisMap>,
    /// Bumped by `set_map`.
    epoch: u64,
}

#[derive(Default)]
struct Shared {
    ctl: Mutex<Ctl>,
    cv: Condvar,
    snap: Mutex<Snapshot>,
}

/// The accelerometer on its own thread. It reads only while wanted; dropping it ends the thread.
pub struct Worker {
    shared: Arc<Shared>,
}

impl Worker {
    pub fn spawn(accel: Box<dyn Accel>, timing: Timing) -> Worker {
        let shared = Arc::new(Shared::default());
        let s = shared.clone();
        let mut core = Core::new(accel, timing);
        let spawned = std::thread::Builder::new().name("rosie-accel".into()).spawn(move || {
            let t0 = Instant::now();
            let mut epoch = 0;
            loop {
                let map;
                {
                    let mut c = s.ctl.lock().unwrap();
                    let mut paused = false;
                    while !c.wanted && !c.quit {
                        paused = true;
                        c = s.cv.wait(c).unwrap();
                    }
                    if c.quit {
                        return;
                    }
                    if paused || c.epoch != epoch {
                        // Old readings say nothing after a pause or with another mapping.
                        core.reset();
                        epoch = c.epoch;
                    }
                    c.busy = true;
                    map = c.map;
                }
                let (snap, period) = core.step(t0.elapsed().as_millis() as u64, map);
                *s.snap.lock().unwrap() = snap;
                let mut c = s.ctl.lock().unwrap();
                c.busy = false;
                s.cv.notify_all();
                let _ = s.cv.wait_timeout_while(c, Duration::from_millis(period), |c| c.wanted && !c.quit && c.epoch == epoch).unwrap();
            }
        });
        if let Err(e) = spawned {
            eprintln!("rosie: accelerometer thread: {e}");
        }
        Worker { shared }
    }

    pub fn set_wanted(&self, on: bool) {
        let mut c = self.shared.ctl.lock().unwrap();
        if c.wanted != on {
            c.wanted = on;
            self.shared.cv.notify_all();
        }
    }

    pub fn set_map(&self, map: Option<AxisMap>) {
        let mut c = self.shared.ctl.lock().unwrap();
        if c.map != map {
            c.map = map;
            c.epoch += 1;
            self.shared.cv.notify_all();
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        self.shared.snap.lock().unwrap().clone()
    }

    /// Stop reading and wait (up to a second) for a read in progress to end.
    pub fn pause(&self) {
        let mut c = self.shared.ctl.lock().unwrap();
        if c.wanted {
            c.wanted = false;
            self.shared.cv.notify_all();
        }
        let _ = self.shared.cv.wait_timeout_while(c, Duration::from_secs(1), |c| c.busy).unwrap();
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.shared.ctl.lock().unwrap().quit = true;
        self.shared.cv.notify_all();
    }
}

// ---------------------------------------------------------------- UI side

/// What the Orientation page shows (rounded, so a still device does not redraw it).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub raw: Option<[i32; 3]>,
    pub screen: Option<[i32; 3]>,
    pub verdict: Option<Verdict>,
    pub stable: Option<Rotation>,
    pub err: Option<String>,
    pub learned: u32,
}

impl View {
    fn tenths(v: Option<[f32; 3]>) -> Option<[i32; 3]> {
        v.map(|v| v.map(|c| (c * 10.0).round() as i32))
    }
}

pub struct State {
    /// The platform has an accelerometer (decided at start: `poll_timeout` has no platform).
    pub has_accel: bool,
    /// The kernel's mount matrix puts the readings in the screen frame.
    kernel_frame: bool,
    /// Started on first need (`Platform.accel` moves into it).
    worker: Option<Worker>,
    /// What the worker was last told.
    wanted: bool,
    sent_map: Option<AxisMap>,
    pub timing: Timing,
    /// When the last automatic rotation was applied (`App::now_ms`).
    last_auto: Option<u64>,
    pub learner: Learner,
    last_count: u64,
    /// For the Orientation page.
    pub view: View,
    /// Message on the Orientation page.
    pub note: Option<String>,
    /// Key test page, newest first.
    pub keys: VecDeque<KeyLine>,
    /// Key test page: events of a USB keyboard, newest first.
    pub typed: VecDeque<String>,
    raw_on: bool,
}

impl Default for State {
    fn default() -> State {
        State {
            has_accel: false,
            kernel_frame: false,
            worker: None,
            wanted: false,
            sent_map: None,
            timing: Timing::default(),
            last_auto: None,
            learner: Learner::default(),
            last_count: 0,
            view: View::default(),
            note: None,
            keys: VecDeque::new(),
            typed: VecDeque::new(),
            raw_on: false,
        }
    }
}

impl State {
    pub fn new(p: &Platform) -> State {
        State {
            has_accel: p.accel.is_some(),
            kernel_frame: p.accel.as_ref().is_some_and(|a| a.screen_frame()),
            ..Default::default()
        }
    }

    /// The worker's latest state (default before it exists).
    pub fn snapshot(&self) -> Snapshot {
        self.worker.as_ref().map(|w| w.snapshot()).unwrap_or_default()
    }

    #[cfg(test)]
    pub fn worker_started(&self) -> bool {
        self.worker.is_some()
    }
}

/// Should the sensor be read now: auto-rotate on, or the Orientation page open.
fn want(app: &App) -> bool {
    app.orient.has_accel && (rotate::auto(app) || on_orientation_page(app))
}

/// Start the worker when first needed (`p` given), tell it what is wanted and the mapping.
/// Cheap when nothing changed.
fn sync(app: &mut App, p: Option<&mut Platform>) {
    let want = want(app);
    if app.orient.worker.is_none() {
        if !want {
            return;
        }
        let Some(a) = p.and_then(|p| p.accel.take()) else { return };
        app.orient.worker = Some(Worker::spawn(a, app.orient.timing));
        app.orient.wanted = false;
        app.orient.sent_map = None;
    }
    let (map, _) = resolve(app);
    let o = &mut app.orient;
    let Some(w) = &o.worker else { return };
    if o.sent_map != map {
        w.set_map(map);
        o.sent_map = map;
    }
    if o.wanted != want {
        w.set_wanted(want);
        o.wanted = want;
    }
}

/// Before the device suspends: stop reading and wait for a read in progress (the next
/// `tick` wakes the worker again).
pub fn pause(app: &mut App) {
    if let Some(w) = &app.orient.worker {
        w.pause();
        app.orient.wanted = false;
    }
}

/// Auto-rotate has something to watch: the UI wakes every [`POLL`] to look.
pub fn poll_timeout(app: &App) -> Option<Duration> {
    (app.orient.has_accel && rotate::auto(app) && resolve(app).0.is_some()).then_some(POLL)
}

/// The gate: may the UI turn now? (If not, the worker's state stays and is looked at again.)
fn gate(app: &App, now: u64) -> bool {
    rotate::auto_allowed(app)
        && !app.finger_down()
        && now.saturating_sub(app.idle_from) >= QUIET_MS
        && app.orient.last_auto.is_none_or(|t| now.saturating_sub(t) >= COOLDOWN_MS)
}

/// Compare the worker's stable rotation with the one shown and turn when the gate allows.
pub fn tick(app: &mut App, p: &mut Platform) -> io::Result<Option<Change>> {
    sync(app, Some(p));
    if poll_timeout(app).is_none() || app.orient.worker.is_none() {
        return Ok(None);
    }
    let Some(r) = app.orient.snapshot().stable else { return Ok(None) };
    if r == rotate::current(app) {
        return Ok(None);
    }
    let now = app.now_ms();
    if !gate(app, now) {
        return Ok(None);
    }
    app.orient.last_auto = Some(now);
    Ok(rotate::apply(app, p, r))
}

/// A reader page was turned: the user holds the device as the UI is drawn. Learn the mapping
/// from the latest reading while it is unknown (auto-rotate on).
pub fn page_turn(app: &mut App) {
    if !app.orient.has_accel || !rotate::auto(app) || resolve(app).0.is_some() {
        return;
    }
    let snap = app.orient.snapshot();
    let Some(raw) = snap.raw else { return };
    if snap.count == app.orient.last_count {
        return;
    }
    app.orient.last_count = snap.count;
    let cur = rotate::current(app);
    let h = hint(app);
    if let Some(m) = app.orient.learner.feed(raw, cur, h) {
        app.prefs.set(MAP_PREF, m.to_pref());
        app.orient.learner.reset();
        app.orient.note = Some("Learned the sensor's axes.".into());
    }
}

// ---------------------------------------------------------------- developer pages

/// Copy the worker's state for the Orientation page (and start the worker). `true` when what
/// the page shows changed.
pub fn refresh(app: &mut App, p: &mut Platform) -> bool {
    sync(app, Some(p));
    let s = app.orient.snapshot();
    let v = View {
        raw: View::tenths(s.raw),
        screen: View::tenths(s.screen),
        verdict: s.verdict,
        stable: s.stable,
        err: s.err,
        learned: app.orient.learner.n,
    };
    let changed = v != app.orient.view;
    app.orient.view = v;
    changed
}

/// The Forget button: drop the learned mapping (the old prefs stay).
pub fn forget_mapping(app: &mut App) {
    app.prefs.remove(MAP_PREF);
    app.orient.learner.reset();
    app.orient.note = Some("Forgot the learned mapping.".into());
}

pub fn on_orientation_page(app: &App) -> bool {
    app.orient.has_accel && matches!(app.screen, Screen::Setting(crate::settings::Page::Orientation))
}

fn on_key_test(app: &App) -> bool {
    matches!(app.screen, Screen::Setting(crate::settings::Page::KeyTest))
}

/// Key test page opened: start recording raw codes, clear the list.
pub fn key_test_open(app: &mut App) {
    app.orient.keys.clear();
    app.orient.typed.clear();
    rosie_platform::eros::input::raw_log(true);
    app.orient.raw_on = true;
}

/// Before a batch of key events is handled: stop recording when the page was left; else the
/// raw codes of this batch, in order.
pub fn raw_codes(app: &mut App) -> std::vec::IntoIter<(u16, bool)> {
    if on_key_test(app) {
        return rosie_platform::eros::input::raw_log_take().into_iter();
    }
    if app.orient.raw_on {
        rosie_platform::eros::input::raw_log(false);
        app.orient.raw_on = false;
    }
    Vec::new().into_iter()
}

/// A key event while the Key test page is open: shown, not acted on (except Power, which
/// the caller still passes on). `raw` is the next recorded evdev code, if any.
pub fn note_key(app: &mut App, raw: Option<(u16, bool)>, key: Key, down: bool) {
    let code = match raw {
        Some((c, d)) if d == down => c,
        _ => rosie_platform::eros::input::canonical_code(key).unwrap_or(0),
    };
    app.orient.keys.push_front(KeyLine { code, key, down });
    app.orient.keys.truncate(KEY_LINES);
}

/// Does the Key test page swallow this key?
pub fn swallows(app: &App, key: Key) -> bool {
    on_key_test(app) && key != Key::Power
}

#[cfg(test)]
#[path = "orient_tests.rs"]
mod tests;
