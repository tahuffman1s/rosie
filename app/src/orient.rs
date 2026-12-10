//! Auto-rotate: turn the UI by 180 degrees when the accelerometer says the device is held
//! upside down (the same switch as the Rotate tile in quick settings).
//!
//! It is OFF by default (`display.auto_rotate`). E-readers are often read lying down or flat,
//! where gravity says nothing about "up", and an unexpected flip of an e-ink page (a full
//! refresh, a page that turns under the reader's eyes) is worse than a missing one. Turning
//! it on is one tap in quick settings; tapping Rotate by hand turns it off again (the lock).
//!
//! It needs a one-time calibration (Settings, Developer, Orientation): `orient.axis` (0, 1,
//! 2) is the raw sensor axis that points down the screen when the device is held upright in
//! portrait, `orient.sign` (+1 or -1) is the sign its reading has then. Without it nothing
//! happens.
//!
//! The decision is pure ([`classify`], [`decide`], [`Streak`]); [`tick`] reads the sensor
//! every [`POLL`] while auto-rotate is on, calibration is set and the device is awake. It is
//! not in `idle::keep_awake`: the device still falls asleep, and a sleeping device is not
//! polled (nothing runs while suspended).
use crate::app::{App, Screen};
use rosie_platform::{Key, Platform};
use rosie_ui::refresh::Change;
use std::collections::VecDeque;
use std::io;
use std::time::Duration;

pub const AUTO_PREF: &str = "display.auto_rotate";
pub const AXIS_PREF: &str = "orient.axis";
pub const SIGN_PREF: &str = "orient.sign";

/// Standard gravity, m/s^2.
pub const G: f32 = 9.806_65;
/// Time between sensor reads.
pub const POLL: Duration = Duration::from_millis(1500);
/// Along-screen gravity must be at least this many g (about 49 degrees past horizontal).
pub const MIN_ALONG: f32 = 0.75;
/// Out-of-screen gravity above this many g: lying flat or tilted back.
pub const MAX_FLAT: f32 = 0.6;
/// Total magnitude must be within this many g of 1 (otherwise: shaking).
pub const MAG_RANGE: (f32, f32) = (0.8, 1.2);
/// A new orientation must be seen in this many consecutive samples...
pub const SAMPLES: u32 = 3;
/// ...spanning at least this long.
pub const SPAN_MS: u64 = 2000;
/// No flip within this long after the last key or touch.
pub const QUIET_MS: u64 = 1500;
/// A calibration reading must have an axis beyond this many g.
pub const CALIB_MIN: f32 = 0.8;
/// Key test page: lines kept.
pub const KEY_LINES: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Calib {
    pub axis: usize,
    pub sign: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pose {
    Upright,
    UpsideDown,
    /// Lying flat or tilted back: gravity is mostly out of the screen.
    Flat,
    /// Near horizontal, shaken, or otherwise no clear answer.
    Unsure,
}

impl Pose {
    pub fn name(self) -> &'static str {
        match self {
            Pose::Upright => "upright",
            Pose::UpsideDown => "upside down",
            Pose::Flat => "flat",
            Pose::Unsure => "unsure",
        }
    }
}

/// The saved calibration, if any.
pub fn calib(app: &App) -> Option<Calib> {
    let axis: usize = app.prefs.get(AXIS_PREF).filter(|a| *a < 3)?;
    let sign: i32 = app.prefs.get(SIGN_PREF)?;
    (sign == 1 || sign == -1).then_some(Calib { axis, sign: sign as f32 })
}

pub fn auto_on(app: &App) -> bool {
    app.prefs.bool(AUTO_PREF, false)
}

/// What a reading (m/s^2, raw axes) says about the device's pose.
pub fn classify(v: [f32; 3], c: Calib) -> Pose {
    let mag = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt() / G;
    if mag < MAG_RANGE.0 || mag > MAG_RANGE.1 {
        return Pose::Unsure;
    }
    // The axis out of the screen is z (the sensor lies flat on the board), or y when z is
    // the calibrated one.
    let out = if c.axis == 2 { 1 } else { 2 };
    if v[out].abs() / G > MAX_FLAT {
        return Pose::Flat;
    }
    let along = c.sign * v[c.axis] / G;
    if along >= MIN_ALONG {
        Pose::Upright
    } else if along <= -MIN_ALONG {
        Pose::UpsideDown
    } else {
        Pose::Unsure
    }
}

/// The wanted `rotated` for a pose, `None` to leave things as they are.
pub fn decide(pose: Pose, rotated: bool) -> Option<bool> {
    let want = match pose {
        Pose::Upright => false,
        Pose::UpsideDown => true,
        Pose::Flat | Pose::Unsure => return None,
    };
    (want != rotated).then_some(want)
}

/// Debounce: how long a wish for a flip has been seen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Streak {
    want: Option<(bool, u64, u32)>,
}

impl Streak {
    /// One sample at `now` (ms). `Some(rotated)` when the flip is due: seen in [`SAMPLES`]
    /// consecutive samples over [`SPAN_MS`] and no input within [`QUIET_MS`] (`last_input`).
    pub fn feed(&mut self, now: u64, wish: Option<bool>, last_input: u64) -> Option<bool> {
        let Some(w) = wish else {
            self.want = None;
            return None;
        };
        let (since, n) = match self.want {
            Some((x, since, n)) if x == w => (since, n + 1),
            _ => (now, 1),
        };
        self.want = Some((w, since, n));
        let due = n >= SAMPLES && now.saturating_sub(since) >= SPAN_MS && now.saturating_sub(last_input) >= QUIET_MS;
        if due {
            self.want = None;
        }
        due.then_some(w)
    }
}

/// Calibration from a reading taken with the device held upright: the axis with the largest
/// absolute value and its sign. Refused when no axis beyond [`CALIB_MIN`] g, or when that is
/// z (lying flat says nothing about which way is down the screen).
pub fn calibrate(v: [f32; 3]) -> Result<Calib, &'static str> {
    let axis = (0..3).max_by(|&a, &b| v[a].abs().total_cmp(&v[b].abs())).unwrap_or(0);
    if v[axis].abs() / G < CALIB_MIN {
        return Err("Hold the device still and upright: no axis shows gravity.");
    }
    if axis == 2 {
        return Err("The device looks flat. Hold it upright, as you read it.");
    }
    Ok(Calib { axis, sign: if v[axis] < 0.0 { -1.0 } else { 1.0 } })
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

/// evdev name of the codes eros uses.
pub fn code_name(code: u16) -> &'static str {
    match code {
        28 => "ENTER",
        102 => "HOME",
        104 => "PAGEUP",
        109 => "PAGEDOWN",
        114 => "VOLUMEDOWN",
        115 => "VOLUMEUP",
        116 => "POWER",
        139 => "MENU",
        158 => "BACK",
        402 => "CHANNELUP",
        403 => "CHANNELDOWN",
        _ => "?",
    }
}

#[derive(Default)]
pub struct State {
    /// The platform has an accelerometer (decided at start: `poll_timeout` has no platform).
    pub has_accel: bool,
    next_poll: u64,
    streak: Streak,
    /// Last reading and its error, for the Orientation page.
    pub last: Option<[f32; 3]>,
    pub err: Option<String>,
    /// Message under the Calibrate button.
    pub note: Option<String>,
    /// Key test page, newest first.
    pub keys: VecDeque<KeyLine>,
    raw_on: bool,
}

impl State {
    pub fn new(p: &Platform) -> State {
        State { has_accel: p.accel.is_some(), ..Default::default() }
    }
}

/// Auto-rotate is polling the sensor.
fn active(app: &App) -> bool {
    app.orient.has_accel && auto_on(app) && calib(app).is_some()
}

/// Time to the next sensor read; `None` when auto-rotate is not active.
pub fn poll_timeout(app: &App) -> Option<Duration> {
    active(app).then(|| Duration::from_millis(app.orient.next_poll.saturating_sub(app.now_ms())))
}

/// Read the sensor when due and flip the UI when the pose has held.
pub fn tick(app: &mut App, p: &mut Platform) -> io::Result<Option<Change>> {
    if !active(app) {
        app.orient.streak = Streak::default();
        return Ok(None);
    }
    let now = app.now_ms();
    if now < app.orient.next_poll {
        return Ok(None);
    }
    app.orient.next_poll = now + POLL.as_millis() as u64;
    let (Some(c), Some(a)) = (calib(app), p.accel.as_mut()) else { return Ok(None) };
    let wish = match a.read() {
        Ok(v) => {
            app.orient.last = Some(v);
            decide(classify(v, c), app.quick.rotated)
        }
        Err(_) => None,
    };
    let last_input = app.idle_from;
    Ok(app.orient.streak.feed(now, wish, last_input).map(|r| {
        crate::quick::set_rotated(app, r);
        Change::Screen
    }))
}

// ---------------------------------------------------------------- developer pages

/// Read the sensor now (Orientation page).
pub fn refresh(app: &mut App, p: &mut Platform) {
    let (last, err) = match p.accel.as_mut() {
        Some(a) => match a.read() {
            Ok(v) => (Some(v), None),
            Err(e) => (None, Some(e.to_string())),
        },
        None => (None, None),
    };
    app.orient.last = last;
    app.orient.err = err;
}

/// The Calibrate button: record the axis and sign from a fresh reading.
pub fn calibrate_now(app: &mut App, p: &mut Platform) {
    refresh(app, p);
    let msg = match app.orient.last.map(calibrate) {
        None => "No reading available.".to_string(),
        Some(Err(e)) => e.to_string(),
        Some(Ok(c)) => {
            app.prefs.set(AXIS_PREF, c.axis);
            app.prefs.set(SIGN_PREF, c.sign as i32);
            format!("Calibrated: axis {} ({}), sign {:+}.", c.axis, ["x", "y", "z"][c.axis], c.sign as i32)
        }
    };
    app.orient.note = Some(msg);
}

pub fn reset_calibration(app: &mut App) {
    app.prefs.remove(AXIS_PREF);
    app.prefs.remove(SIGN_PREF);
    app.orient.note = Some("Calibration cleared.".into());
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
