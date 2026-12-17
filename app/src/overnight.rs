//! Overnight tasks: wake at night by the RTC alarm, check for updates and sync Calibre with
//! the screen untouched, then sleep again.
//!
//! Off by default (`overnight.enabled`). Before every sleep [`sleep`] arms the alarm for the
//! next `overnight.hour`:07 local time (unless it ran in the last 20 hours). When the alarm
//! ends the sleep the device runs "headless": `App::redraw` draws nothing (the sleep image
//! stays on the e-ink), the frontlight stays off (`ErosPower` keeps it off after an alarm
//! wake), Wi-Fi comes on, and the normal ticks of the update check (the daily rule,
//! `update::auto_due`) and of Calibre's auto-connect run, polled once a second from here.
//! They end after at most [`HARD`] (5 minutes, measured with `Instant`), or earlier when
//! nothing is left to do; then Wi-Fi goes back to how it was and the device sleeps again.
//!
//! Any key or touch in between, USB drive mode, or a running download/install ends the
//! maintenance at once and Rosie carries on as awake (the caller redraws).
//!
//! Power off after a long sleep (`power.off_after_h`, 1 hour unless changed, 0: never):
//! the same alarm also wakes the device that long after it went to sleep, and it then
//! switches itself off with the sleep image still on the screen. A key press in between
//! starts the count again at the next sleep. On the charger it sleeps on and looks again
//! after the same time. A device that is off cannot run the overnight tasks. Right before
//! it switches off, where the user was is recorded for the next start and the system is
//! asked for a quick one (`crate::session`).
use std::time::{Duration, Instant};

use crate::app::App;
use crate::settings::update;
use rosie_platform::{Platform, WakeReason};
use rosie_ui::widget::*;

pub const PREF_ENABLED: &str = "overnight.enabled";
pub const PREF_HOUR: &str = "overnight.hour";
pub const PREF_LAST: &str = "overnight.last_run";
pub const DEFAULT_HOUR: u32 = 3;
/// Settings key: hours asleep before the device switches itself off (0: never).
pub const PREF_OFF: &str = "power.off_after_h";
pub const OFF_CHOICES: [u32; 5] = [1, 2, 4, 8, 0];
pub const DEFAULT_OFF_H: u32 = 1;
pub const HOURS: [u32; 5] = [1, 2, 3, 4, 5];

/// Minutes after the hour (a constant spread of devices would need a device id).
const JITTER_MIN: u32 = 7;
/// Not again within this long after a run.
const RECENT: i64 = 20 * 3600;
/// The update check's own rule is "24 h since the last check": land just after it.
const DAY: i64 = 86_400;
const MAX_DRIFT: i64 = 30 * 60;
/// 2024-01-01: an earlier clock was never set.
const SANE: i64 = 1_704_067_200;

/// Everything ends after this long, whatever is still running.
pub const HARD: Duration = Duration::from_secs(5 * 60);
/// Calibre's auto-connect gets at least this long to start.
const MIN_CAL: Duration = Duration::from_secs(60);
/// Without a network by then there is nothing to wait for.
const NO_NET: Duration = Duration::from_secs(90);
/// How long one wait for input lasts (the loop's heartbeat).
const POLL: Duration = Duration::from_secs(1);

#[derive(Default)]
pub struct State {
    /// Maintenance is running: `App::redraw` returns without drawing.
    pub headless: bool,
    /// An alarm is armed in the RTC (so a disabled setting clears it once).
    armed: bool,
    /// Where the user was when the sleep image came up (`settings::sleep_now`): recorded
    /// for the next start if this sleep ends in a power-off (`crate::session`).
    pub(crate) place: Option<crate::session::Place>,
}

// ---------------------------------------------------------------- settings

pub fn enabled(app: &App) -> bool {
    app.prefs.bool(PREF_ENABLED, false)
}

pub fn hour(app: &App) -> u32 {
    app.prefs.get_or(PREF_HOUR, DEFAULT_HOUR).min(23)
}

pub fn label(app: &App) -> String {
    if enabled(app) {
        format!("{}:00", hour(app))
    } else {
        "off".to_string()
    }
}

/// Off, 1:00, 2:00 ... 5:00, off.
pub fn cycle(app: &mut App) {
    if !enabled(app) {
        app.prefs.set(PREF_ENABLED, true);
        app.prefs.set(PREF_HOUR, HOURS[0]);
        return;
    }
    match HOURS.iter().position(|&h| h == hour(app)) {
        Some(i) if i + 1 < HOURS.len() => app.prefs.set(PREF_HOUR, HOURS[i + 1]),
        _ => app.prefs.set(PREF_ENABLED, false),
    }
}

/// The Settings row (tap: next choice).
pub fn settings_row(app: &App, on_tap: crate::app::Msg) -> El<crate::app::Msg> {
    list_row("Overnight tasks")
        .subtitle("Wakes to check for updates and sync Calibre, then sleeps again")
        .trailing(Trailing::Text(label(app)))
        .on_tap(on_tap)
        .el()
}

pub fn off_hours(app: &App) -> u32 {
    app.prefs.get_or(PREF_OFF, DEFAULT_OFF_H)
}

pub fn off_label(app: &App) -> String {
    match off_hours(app) {
        0 => "never".to_string(),
        1 => "1 hour".to_string(),
        n => format!("{n} hours"),
    }
}

/// 1, 2, 4, 8 hours, never.
pub fn off_cycle(app: &mut App) {
    let i = OFF_CHOICES.iter().position(|&h| h == off_hours(app)).map_or(0, |i| (i + 1) % OFF_CHOICES.len());
    app.prefs.set(PREF_OFF, OFF_CHOICES[i]);
}

/// The Settings row (tap: next choice).
pub fn off_row(app: &App, on_tap: crate::app::Msg) -> El<crate::app::Msg> {
    list_row("Power off after")
        .subtitle("Switches off when it has slept this long")
        .trailing(Trailing::Text(off_label(app)))
        .on_tap(on_tap)
        .el()
}

// ---------------------------------------------------------------- scheduling

pub struct Plan {
    pub enabled: bool,
    /// Local hour 0..=23.
    pub hour: u32,
    /// Local time minus UTC, seconds.
    pub offset_s: i32,
    pub jitter_min: u32,
    pub now: i64,
    /// Unix time of the last overnight run (0: never).
    pub last_run: i64,
    /// Unix time of the last update check (0: never).
    pub last_check: i64,
}

/// When to wake next (Unix time); `None`: disabled, or the clock was never set.
pub fn next_alarm(pl: &Plan) -> Option<i64> {
    if !pl.enabled || pl.now < SANE {
        return None;
    }
    let local = pl.now + pl.offset_s as i64;
    let day_start = local.div_euclid(DAY) * DAY;
    let slot = i64::from(pl.hour.min(23)) * 3600 + i64::from(pl.jitter_min) * 60;
    let mut at = day_start + slot - pl.offset_s as i64;
    // Not in the next minute: too late to arm for.
    while at <= pl.now + 60 {
        at += DAY;
    }
    // Not again so soon after a run.
    if pl.last_run > 0 {
        while at < pl.last_run + RECENT {
            at += DAY;
        }
    }
    // The update check runs only 24 h after the last one: a little later when the last
    // check was a little after the same time yesterday.
    if pl.last_check > 0 {
        let ready = pl.last_check + DAY + 30;
        if ready > at && ready - at <= MAX_DRIFT {
            at = ready;
        }
    }
    Some(at)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Continue,
    /// Nothing left to do (or no network).
    Finish,
    /// Out of time with work left: stop it.
    Timeout,
}

pub struct Inputs {
    pub elapsed: Duration,
    pub connected: bool,
    /// An update check is running or due.
    pub update_pending: bool,
    pub cal_auto: bool,
    pub cal_running: bool,
}

pub fn decide(i: &Inputs) -> Step {
    if i.elapsed >= HARD {
        return Step::Timeout;
    }
    if !i.update_pending && !i.cal_auto && !i.cal_running {
        return Step::Finish;
    }
    if !i.connected && !i.cal_running {
        return if i.elapsed >= NO_NET { Step::Finish } else { Step::Continue };
    }
    if i.update_pending || i.cal_running || i.elapsed < MIN_CAL {
        return Step::Continue;
    }
    Step::Finish
}

fn plan(app: &App, p: &Platform) -> Plan {
    Plan {
        enabled: enabled(app),
        hour: hour(app),
        offset_s: p.clock.utc_offset(),
        jitter_min: JITTER_MIN,
        now: p.clock.unix(),
        last_run: app.prefs.get_or::<i64>(PREF_LAST, 0),
        last_check: app.prefs.get_or::<i64>(update::PREF_LAST, 0),
    }
}

/// Arm the alarm for the coming sleep, or clear one armed before: the overnight time or
/// the power-off time (`off_at`), whichever comes first.
fn arm(app: &mut App, p: &mut Platform, off_at: Option<i64>) {
    let at = match (next_alarm(&plan(app, p)), off_at) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    let Some(pw) = p.power.as_mut() else { return };
    match at {
        Some(t) => app.overnight.armed = pw.set_wake_alarm(Some(t)).is_ok(),
        None if app.overnight.armed => {
            let _ = pw.set_wake_alarm(None);
            app.overnight.armed = false;
        }
        None => {}
    }
}

// ---------------------------------------------------------------- sleeping

enum Outcome {
    /// Done (or out of time): sleep again.
    Resleep,
    /// Input, USB or an install: carry on awake.
    Stay,
}

/// The alarm may be this early and still count as the power-off time (RTC rounding).
const OFF_SLACK: i64 = 2;

fn on_charger(p: &Platform) -> bool {
    p.battery.as_ref().and_then(|b| b.state()).is_some_and(|s| s.charging)
}

/// Suspend as `settings::sleep_now` needs it: arms the alarm first, and when the alarm ends
/// the sleep runs the maintenance and sleeps again, or switches the device off when it has
/// slept for the power-off time. Returns when a key (or a failure, or input during the
/// maintenance) ends the sleep, as `Power::suspend` does.
pub fn sleep(app: &mut App, p: &mut Platform) -> std::io::Result<()> {
    let mut maintained = false;
    let off_s = i64::from(off_hours(app)) * 3600;
    let mut off_at = (off_s > 0).then(|| p.clock.unix() + off_s);
    let r = loop {
        // Slept long enough (the alarm, or the maintenance ran past the time): off, unless
        // it is charging; a refused power-off is not tried again.
        if off_at.is_some_and(|t| p.clock.unix() >= t - OFF_SLACK) {
            if on_charger(p) {
                off_at = Some(p.clock.unix() + off_s);
            } else {
                off_at = None;
                if p.power.is_some() {
                    // The next start opens where the user was, and is asked to be quick.
                    let place = app.overnight.place.clone().unwrap_or_else(|| crate::session::capture(app));
                    crate::session::save_for_power_off(app, p, &place);
                }
                match p.power.as_mut().map(|pw| pw.power_off()) {
                    // Only a platform that does not really switch off comes back from this
                    // (or one whose power-off command returns before the power goes: the
                    // record must stay).
                    Some(Ok(())) => break Ok(()),
                    Some(Err(e)) => {
                        eprintln!("rosie: power off after sleep: {e}");
                        // Still on: the next start is whatever comes, not a wake.
                        crate::session::discard(app);
                    }
                    None => {}
                }
            }
        }
        arm(app, p, off_at);
        let Some(pw) = p.power.as_mut() else { break Err(std::io::Error::from(std::io::ErrorKind::Unsupported)) };
        let r = pw.suspend();
        if r.is_err() || pw.last_wake() != WakeReason::Alarm {
            break r;
        }
        // The lights stay off after an alarm wake: put them back on any way out but off.
        maintained = true;
        if off_at.is_some_and(|t| p.clock.unix() >= t - OFF_SLACK) {
            continue;
        }
        if !enabled(app) {
            break r;
        }
        if let Outcome::Stay = maintain(app, p) {
            break r;
        }
    };
    app.overnight.headless = false;
    if maintained {
        if let Some(pw) = p.power.as_mut() {
            pw.restore_lights();
        }
    }
    r
}

/// Is a download or an install running (the update page's own work)?
fn installing(app: &App) -> bool {
    matches!(app.settings.upd.phase, update::Phase::Downloading { .. } | update::Phase::Verifying | update::Phase::Installing(_))
}

/// The maintenance after an alarm wake. Never blocks past `HARD` (plus the few seconds
/// Calibre's `usb_quiesce` waits for its threads): the network work runs on workers and is
/// only polled here.
fn maintain(app: &mut App, p: &mut Platform) -> Outcome {
    if app.usb.locked() || installing(app) {
        return Outcome::Stay;
    }
    app.overnight.headless = true;
    let start = Instant::now();
    // The simulator's input returns at once: it counts virtual seconds instead.
    let sim = p.name == "sim";
    let mut virt = Duration::ZERO;
    crate::settings::refresh(app, p);
    let wifi_was = p.wifi.as_ref().map_or(false, |w| w.enabled());
    let can_wifi = p.wifi.is_some() && !app.quick.airplane;
    if can_wifi && !wifi_was {
        crate::settings::wifi_set_enabled(app, p, true);
    }
    let step = loop {
        match p.input.poll(Some(POLL)) {
            Ok(ev) if ev.is_empty() => {}
            // A key or a touch (or a broken input): the user is here.
            _ => return leave(app, p, wifi_was && can_wifi, false),
        }
        if sim {
            virt += POLL;
        }
        if app.usb.locked() || installing(app) {
            return leave(app, p, wifi_was && can_wifi, false);
        }
        let _ = crate::settings::tick(app, p);
        let _ = crate::cal::tick(app, p);
        let now = p.clock.unix();
        let st = decide(&Inputs {
            elapsed: start.elapsed().max(virt),
            connected: app.wifi_on,
            update_pending: app.settings.upd.phase.busy() || app.settings.upd.wants_tick() || update::auto_due(app, now, true),
            cal_auto: app.prefs.bool("calibre.auto", false),
            cal_running: crate::cal::syncing(app),
        });
        if st != Step::Continue {
            break st;
        }
    };
    if step == Step::Timeout && crate::cal::syncing(app) {
        crate::cal::usb_quiesce(app);
    }
    app.prefs.set(PREF_LAST, p.clock.unix());
    // Calibre may connect again at the next normal wake.
    crate::cal::usb_resume(app);
    leave(app, p, wifi_was && can_wifi, true)
}

/// End the maintenance: Wi-Fi back to how it was. `done`: sleep again; otherwise the
/// user stays (the caller redraws and the lights come back).
fn leave(app: &mut App, p: &mut Platform, wifi_stays: bool, done: bool) -> Outcome {
    let on = p.wifi.as_ref().map_or(false, |w| w.enabled());
    if on && !wifi_stays {
        crate::settings::wifi_set_enabled(app, p, false);
    }
    if done {
        Outcome::Resleep
    } else {
        app.overnight.headless = false;
        Outcome::Stay
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock;
    use rosie_platform::sim::{self, SimHandle};
    use rosie_ui::refresh::Change;

    const T0: i64 = 1_800_000_000; // 2027-01-15 08:00:00 UTC

    fn plan0() -> Plan {
        Plan { enabled: true, hour: 3, offset_s: 0, jitter_min: 7, now: T0, last_run: 0, last_check: 0 }
    }
    fn day_start(t: i64, off: i64) -> i64 {
        (t + off).div_euclid(DAY) * DAY - off
    }

    #[test]
    fn next_night_and_midnight_wrap() {
        let mut pl = plan0();
        let d = day_start(T0, 0);
        // 08:00: tonight's 3:07 is tomorrow.
        assert_eq!(next_alarm(&pl), Some(d + DAY + 3 * 3600 + 420));
        // 01:00: still tonight, same calendar day.
        pl.now = d + 3600;
        assert_eq!(next_alarm(&pl), Some(d + 3 * 3600 + 420));
        // 23:50 wraps past midnight.
        pl.now = d + 23 * 3600 + 3000;
        assert_eq!(next_alarm(&pl), Some(d + DAY + 3 * 3600 + 420));
        // Local time: UTC-5 at 22:00 local (03:00 UTC): 3:07 local is 8:07 UTC the next day.
        pl.offset_s = -5 * 3600;
        pl.now = d + 3 * 3600;
        assert_eq!(next_alarm(&pl), Some(d + 8 * 3600 + 420));
        // A minute before: too late to arm, next day.
        pl.offset_s = 0;
        pl.now = d + 3 * 3600 + 420 - 30;
        assert_eq!(next_alarm(&pl), Some(d + DAY + 3 * 3600 + 420));
    }

    #[test]
    fn disabled_or_unset_clock_arms_nothing() {
        let mut pl = plan0();
        pl.enabled = false;
        assert_eq!(next_alarm(&pl), None);
        let mut pl = plan0();
        pl.now = 86_400 * 365; // 1971
        assert_eq!(next_alarm(&pl), None);
        pl.now = SANE - 1;
        assert_eq!(next_alarm(&pl), None);
    }

    #[test]
    fn ran_recently_skips_a_night() {
        let d = day_start(T0, 0);
        // Ran at 03:10 today; at 04:00 the next slot (tomorrow 3:07) is 23 h away: fine.
        let mut pl = plan0();
        pl.now = d + 4 * 3600;
        pl.last_run = d + 3 * 3600 + 600;
        assert_eq!(next_alarm(&pl), Some(d + DAY + 3 * 3600 + 420));
        // Ran at 23:00 yesterday-evening style: slot at 3:07 is only 4 h later: skipped.
        pl.now = d + 23 * 3600 + 1800;
        pl.last_run = d + 23 * 3600;
        assert_eq!(next_alarm(&pl), Some(d + 2 * DAY + 3 * 3600 + 420));
    }

    #[test]
    fn waits_for_the_updates_daily_rule_without_drifting_far() {
        let d = day_start(T0, 0);
        let mut pl = plan0();
        pl.now = d + 4 * 3600;
        // The last check ended 3:08:30; the 24 h rule is met at 3:08:30 tomorrow.
        pl.last_check = d + 3 * 3600 + 510;
        assert_eq!(next_alarm(&pl), Some(d + DAY + 3 * 3600 + 510 + 30));
        // A check at noon does not move the night.
        pl.last_check = d + 12 * 3600;
        assert_eq!(next_alarm(&pl), Some(d + DAY + 3 * 3600 + 420));
    }

    fn inp(secs: u64) -> Inputs {
        Inputs { elapsed: Duration::from_secs(secs), connected: true, update_pending: false, cal_auto: true, cal_running: false }
    }

    #[test]
    fn done_or_timeout() {
        // Calibre gets a minute to connect.
        assert_eq!(decide(&inp(10)), Step::Continue);
        assert_eq!(decide(&inp(60)), Step::Finish);
        // An update check running keeps going; a session too.
        let mut i = inp(100);
        i.update_pending = true;
        assert_eq!(decide(&i), Step::Continue);
        let mut i = inp(100);
        i.cal_running = true;
        assert_eq!(decide(&i), Step::Continue);
        // Hard timeout beats everything.
        i.elapsed = HARD;
        assert_eq!(decide(&i), Step::Timeout);
        // Nothing to do at all: at once.
        let mut i = inp(0);
        i.cal_auto = false;
        assert_eq!(decide(&i), Step::Finish);
        // No network: wait for it a while, then give up.
        let mut i = inp(30);
        i.connected = false;
        i.update_pending = true;
        assert_eq!(decide(&i), Step::Continue);
        i.elapsed = NO_NET;
        assert_eq!(decide(&i), Step::Finish);
    }

    #[test]
    fn cycle_and_label() {
        let (p, _st) = sim::headless();
        let mut app = App::new(&p, true);
        assert_eq!(label(&app), "off");
        let mut seen = vec![];
        for _ in 0..6 {
            cycle(&mut app);
            seen.push(label(&app));
        }
        assert_eq!(seen, ["1:00", "2:00", "3:00", "4:00", "5:00", "off"]);
    }

    fn rig() -> (mock::TempRoot, Platform, SimHandle, App) {
        let root = mock::TempRoot::new("overnight");
        let (mut p, st) = sim::headless_in(root.path());
        let mut app = App::new(&p, true);
        // Nothing to run: no update check, no Calibre.
        app.prefs.set(update::PREF_AUTO, false);
        p.clock.set_unix(T0).unwrap();
        app.redraw(&mut p, Change::Screen).unwrap();
        (root, p, st, app)
    }

    fn log(st: &SimHandle) -> Vec<String> {
        st.borrow().power_log.clone()
    }

    #[test]
    fn disabled_arms_and_logs_nothing() {
        let (_r, mut p, st, mut app) = rig();
        app.prefs.set(PREF_OFF, 0u32);
        crate::settings::sleep_now(&mut app, &mut p).unwrap();
        assert_eq!(log(&st), ["suspend"]);
    }

    /// A clock that moves on by `step` seconds with every sleep (the sim's stands still).
    struct SleepClock {
        st: SimHandle,
        base: i64,
        step: i64,
    }
    impl rosie_platform::Clock for SleepClock {
        fn unix(&self) -> i64 {
            let slept = self.st.borrow().power_log.iter().filter(|l| *l == "suspend").count() as i64;
            self.base + self.step * slept
        }
        fn utc_offset(&self) -> i32 {
            0
        }
        fn set_utc_offset(&mut self, _offset_s: i32) -> std::io::Result<()> {
            Ok(())
        }
    }
    fn sleep_clock(p: &mut Platform, st: &SimHandle, base: i64, step: i64) {
        p.clock = Box::new(SleepClock { st: st.clone(), base, step });
    }
    fn charger(p: &mut Platform, charging: bool) {
        p.battery = Some(Box::new(sim::SimBattery { state: rosie_platform::BatteryState { percent: 50, charging } }));
    }

    #[test]
    fn off_cycle_and_label() {
        // its own folder: the choice is saved, and a shared one would carry it over
        let dir = tempfile::tempdir().unwrap();
        let (p, _st) = sim::headless_in(dir.path());
        let mut app = App::new(&p, true);
        assert_eq!(off_label(&app), "1 hour");
        let mut seen = vec![];
        for _ in 0..5 {
            off_cycle(&mut app);
            seen.push(off_label(&app));
        }
        assert_eq!(seen, ["2 hours", "4 hours", "8 hours", "never", "1 hour"]);
    }

    #[test]
    fn a_key_before_the_power_off_time_just_wakes() {
        let (_r, mut p, st, mut app) = rig();
        crate::settings::sleep_now(&mut app, &mut p).unwrap();
        assert_eq!(log(&st), [format!("alarm {}", T0 + 3600), "suspend".into()]);
    }

    #[test]
    fn slept_for_the_power_off_time_switches_off() {
        let (_r, mut p, st, mut app) = rig();
        app.prefs.set(PREF_OFF, 1u32);
        st.borrow_mut().alarm_wakes = 1;
        charger(&mut p, false);
        sleep_clock(&mut p, &st, T0, 3600);
        crate::settings::sleep_now(&mut app, &mut p).unwrap();
        assert_eq!(log(&st), [format!("alarm {}", T0 + 3600), "suspend".into(), "quickstart arm".into(), "power_off".into(), "lights".into()]);
    }

    #[test]
    fn on_the_charger_it_sleeps_on() {
        let (_r, mut p, st, mut app) = rig();
        app.prefs.set(PREF_OFF, 1u32);
        st.borrow_mut().alarm_wakes = 1;
        charger(&mut p, true);
        sleep_clock(&mut p, &st, T0, 3600);
        crate::settings::sleep_now(&mut app, &mut p).unwrap();
        assert_eq!(
            log(&st),
            [format!("alarm {}", T0 + 3600), "suspend".into(), format!("alarm {}", T0 + 7200), "suspend".into(), "lights".into()]
        );
    }

    #[test]
    fn an_overnight_wake_before_the_power_off_time_still_runs() {
        let (_r, mut p, st, mut app) = rig();
        app.prefs.set(PREF_ENABLED, true);
        app.prefs.set(PREF_HOUR, 3u32);
        app.prefs.set(PREF_OFF, 8u32);
        // 23:00: the overnight time (3:07) comes before the eight hours are over.
        let d = day_start(T0, 0);
        sleep_clock(&mut p, &st, d + 23 * 3600, 4 * 3600 + 420);
        st.borrow_mut().alarm_wakes = 1;
        crate::settings::sleep_now(&mut app, &mut p).unwrap();
        let l = log(&st);
        assert_eq!(l[0], format!("alarm {}", d + DAY + 3 * 3600 + 420));
        assert_eq!(l[1], "suspend");
        // After the maintenance it sleeps again, now towards the power-off time.
        assert_eq!(l[2], format!("alarm {}", d + 31 * 3600));
        assert_eq!(l[3], "suspend");
        assert!(!l.contains(&"power_off".to_string()), "{l:?}");
    }

    #[test]
    fn alarm_wake_runs_headless_and_sleeps_again() {
        let (_r, mut p, st, mut app) = rig();
        app.prefs.set(PREF_OFF, 0u32);
        app.prefs.set(PREF_ENABLED, true);
        app.prefs.set(PREF_HOUR, 3u32);
        st.borrow_mut().alarm_wakes = 1;
        let before = st.borrow().refreshes.len();
        crate::settings::sleep_now(&mut app, &mut p).unwrap();
        let d = day_start(T0, 0);
        let want = d + DAY + 3 * 3600 + 420;
        assert_eq!(log(&st), [format!("alarm {want}"), "suspend".into(), format!("alarm {}", plan_after(&app, &p)), "suspend".into(), "lights".into()]);
        assert!(!app.overnight.headless);
        assert!(app.prefs.get_or::<i64>(PREF_LAST, 0) >= T0);
        assert!(st.borrow().refreshes.len() > before);
    }

    fn plan_after(app: &App, p: &Platform) -> i64 {
        next_alarm(&plan(app, p)).unwrap()
    }

    #[test]
    fn nothing_is_drawn_while_headless() {
        let (_r, mut p, st, mut app) = rig();
        app.overnight.headless = true;
        let n = st.borrow().refreshes.len();
        app.redraw(&mut p, Change::Screen).unwrap();
        assert_eq!(st.borrow().refreshes.len(), n);
        app.overnight.headless = false;
        app.redraw(&mut p, Change::Screen).unwrap();
    }

    #[test]
    fn input_during_maintenance_stays_awake_with_the_light() {
        use rosie_platform::{Event, Key};
        let (_r, mut p, st, mut app) = rig();
        app.prefs.set(PREF_OFF, 0u32);
        app.prefs.set(PREF_ENABLED, true);
        st.borrow_mut().alarm_wakes = 1;
        st.borrow_mut().script.push_back(vec![Event::Key { key: Key::Power, down: true, time_ms: 1 }]);
        crate::settings::sleep_now(&mut app, &mut p).unwrap();
        let l = log(&st);
        assert_eq!(l.iter().filter(|s| *s == "suspend").count(), 1, "{l:?}");
        assert_eq!(l.last().unwrap(), "lights");
        assert!(!app.overnight.headless);
    }
}
