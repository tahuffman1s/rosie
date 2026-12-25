//! Timers of an idle reader: the status bar clock (once a minute) and auto-sleep.
//!
//! `App::run` waits for input with a timeout; [`next_wake`] is the time to the next minute
//! boundary (while a screen with a clock is showing) or to the auto-sleep deadline, so an
//! idle device wakes for nothing else. [`tick`] then redraws the clock when its text
//! changed (a partial update of the clock's area only) or sleeps when the delay has passed.
use std::io;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use crate::app::{App, Screen};
use rosie_platform::Platform;
use rosie_ui::refresh::Change;

/// Settings key: minutes without input before sleeping (0: never).
pub const PREF: &str = "power.sleep_min";
pub const CHOICES: [u32; 7] = [0, 1, 2, 5, 10, 15, 30];
pub const DEFAULT_MIN: u32 = 10;
/// Wake this long after the minute starts, so the clock has surely changed.
const SLACK: Duration = Duration::from_millis(50);

/// The launcher heartbeat (inert unless started by `rosie-launch`). `tick` runs only after
/// `App::run` drew the first screen, so its first call is the first drawn screen.
fn heartbeat() -> MutexGuard<'static, rosie_update::launch::Heartbeat> {
    static H: OnceLock<Mutex<rosie_update::launch::Heartbeat>> = OnceLock::new();
    H.get_or_init(|| Mutex::new(rosie_update::launch::Heartbeat::from_env())).lock().unwrap_or_else(|e| e.into_inner())
}

/// Tell the launcher an intentional exit follows (restart after an update); no-op without it.
pub fn announce_restart() {
    heartbeat().restart();
}

#[cfg(test)]
thread_local! {
    /// How often this thread called [`beat`].
    pub static BEATS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Send the launcher what is due, from a loop that is not `App::run` (a hosted app is
/// running, the quick settings are over it). Without this the launcher hears nothing for
/// as long as the app runs, takes Rosie for hung after 180 s and kills it.
pub fn beat() {
    #[cfg(test)]
    BEATS.with(|b| b.set(b.get() + 1));
    heartbeat().tick(Instant::now());
}

pub fn minutes(app: &App) -> u32 {
    app.prefs.get_or(PREF, DEFAULT_MIN)
}

pub fn label(app: &App) -> String {
    match minutes(app) {
        0 => "never".to_string(),
        1 => "1 minute".to_string(),
        n => format!("{n} minutes"),
    }
}

pub fn cycle(app: &mut App) {
    let i = CHOICES.iter().position(|&m| m == minutes(app)).map_or(0, |i| (i + 1) % CHOICES.len());
    app.prefs.set(PREF, CHOICES[i]);
}

/// Does the current screen show the status bar clock? (Book pages do not.)
fn clock_visible(app: &App) -> bool {
    !matches!(app.screen, Screen::Reader(_) | Screen::Setting(crate::settings::Page::Sleeping))
}

/// Background work, a running install and USB drive mode (a sleeping device would drop the
/// drives from under the computer) keep the device awake. (Add apps that ask to stay awake
/// here.)
fn keep_awake(app: &App) -> bool {
    crate::settings::wants_tick(app) || crate::apps::wants_tick(app) || crate::cal::syncing(app) || app.usb.locked() || crate::player::playing(app)
}

/// Time until the clock must be redrawn or the device must sleep; `None`: no deadline.
pub fn next_wake(app: &App, p: &Platform) -> Option<Duration> {
    let clock = clock_visible(app).then(|| {
        let into = p.clock.unix().rem_euclid(60) as u64;
        Duration::from_secs(60 - into) + SLACK
    });
    let sleep = sleep_in(app);
    let beat = heartbeat().next_due(Instant::now());
    let wake = match (clock, sleep) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    match (wake, beat) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// Time left before auto-sleep; `None` when it is off or something keeps us awake.
fn sleep_in(app: &App) -> Option<Duration> {
    let m = minutes(app);
    if m == 0 || keep_awake(app) {
        return None;
    }
    let due = app.idle_from + u64::from(m) * 60_000;
    Some(Duration::from_millis(due.saturating_sub(app.now_ms())))
}

/// Redraw the clock if the minute changed; sleep if the idle delay has passed.
pub fn tick(app: &mut App, p: &mut Platform) -> io::Result<()> {
    heartbeat().tick(Instant::now());
    if sleep_in(app) == Some(Duration::ZERO) {
        return crate::settings::sleep_now(app, p);
    }
    if clock_visible(app) && crate::timeset::clock_text(&app.timeset, p) != app.time() {
        app.redraw(p, Change::Status)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock;
    use rosie_platform::sim::{self, SimHandle};

    fn rig() -> (mock::TempRoot, Platform, SimHandle, App) {
        let root = mock::TempRoot::new("idle");
        let (mut p, st) = sim::headless_in(root.path());
        mock::write_demo_library(&p.system.paths().books).unwrap();
        let mut app = App::new(&p, true);
        app.redraw(&mut p, Change::Screen).unwrap();
        (root, p, st, app)
    }

    /// Advance virtual time (app monotonic clock and wall clock together).
    fn advance(app: &mut App, p: &mut Platform, secs: u64) {
        app.skew_ms += secs * 1000;
        let t = p.clock.unix();
        p.clock.set_unix(t + secs as i64).unwrap();
    }

    #[test]
    fn clock_redraws_at_the_minute_without_input() {
        let (_r, mut p, st, mut app) = rig();
        let t = p.clock.unix();
        p.clock.set_unix(t - t.rem_euclid(60) + 30).unwrap();
        app.redraw(&mut p, Change::Screen).unwrap();
        let before = app.time();
        // Wakes at the minute boundary, not before and not every second.
        assert_eq!(next_wake(&app, &p), Some(Duration::from_millis(30_050)));
        let n = st.borrow().refreshes.len();
        advance(&mut app, &mut p, 20);
        tick(&mut app, &mut p).unwrap();
        assert_eq!(st.borrow().refreshes.len(), n, "same minute: nothing drawn");
        advance(&mut app, &mut p, 11);
        tick(&mut app, &mut p).unwrap();
        assert_ne!(app.time(), before);
        let new = st.borrow().refreshes[n..].to_vec();
        assert!(!new.is_empty());
        assert!(new.iter().all(|r| !r.full && r.rect.w * r.rect.h < 825 * 1200 / 10), "{new:?}");
        // The next deadline is a full minute away again.
        assert!(next_wake(&app, &p).unwrap() > Duration::from_secs(55));
    }

    #[test]
    fn sleeps_after_the_idle_delay_and_not_before() {
        let (_r, mut p, st, mut app) = rig();
        app.prefs.set(PREF, 2);
        app.idle_from = app.now_ms();
        advance(&mut app, &mut p, 119);
        tick(&mut app, &mut p).unwrap();
        assert!(!st.borrow().power_log.iter().any(|l| l == "suspend"));
        assert!(sleep_in(&app).unwrap() <= Duration::from_secs(1));
        advance(&mut app, &mut p, 2);
        tick(&mut app, &mut p).unwrap();
        assert_eq!(st.borrow().power_log.iter().filter(|l| *l == "suspend").count(), 1);
        // Counting restarts after waking: no second sleep right away, no busy loop.
        tick(&mut app, &mut p).unwrap();
        assert_eq!(st.borrow().power_log.iter().filter(|l| *l == "suspend").count(), 1);
        assert!(sleep_in(&app).unwrap() > Duration::from_secs(100));
    }

    #[test]
    fn never_means_no_deadline_but_the_clock() {
        let (_r, p, _st, mut app) = rig();
        app.prefs.set(PREF, 0);
        assert_eq!(sleep_in(&app), None);
        assert!(next_wake(&app, &p).unwrap() <= Duration::from_secs(61));
    }
}
