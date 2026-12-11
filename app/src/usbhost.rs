//! USB accessories: power keyboards, mice and page-turn pedals from the USB-C port.
//!
//! The setting `usb.accessories` (default on, [`DEFAULT`]) is applied to the kernel gate
//! (`Platform::usbhost`, eros: `/sys/module/wusb3801/parameters/allow_source`) at start and
//! on every change. The board has no over-current signal, so while an accessory is powered
//! Rosie watches the battery's discharge current once a second: above [`LIMIT_MA`] on
//! [`TRIP_READS`] reads in a row (and not on external power) the gate is closed, the stored
//! setting stays as it is but is "tripped" for this run, and a notice says so. Turning the
//! setting off and on again re-arms it.
//!
//! Nothing runs while the setting is off or the feature is unavailable; while it is on the
//! state is looked at every [`STATE_POLL`] (and every [`LOAD_POLL`] while powered). The
//! status bar shows "USB" while an accessory is powered and redraws only when that changes.
use std::io;
use std::time::Duration;

use crate::app::{App, Msg as AppMsg};
use crate::settings::Msg as SMsg;
use crate::widgets::panel;
use rosie_platform::Platform;
use rosie_ui::refresh::Change;
use rosie_ui::theme::*;
use rosie_ui::widget::*;

type E = El<AppMsg>;

pub const PREF: &str = "usb.accessories";
/// On by default: the kernel powers the port only for an accessory (a Type-C sink); with
/// nothing plugged in the boost and the port switch stay off (measured 2026-12-10), and a
/// computer or charger is never powered (it is the source). So "on" costs nothing until a
/// keyboard or mouse is plugged in, which is when the owner wants it to work.
pub const DEFAULT: bool = true;
/// Discharge current above which the accessory is cut off, mA.
pub const LIMIT_MA: u32 = 1200;
/// Consecutive reads above the limit that trip the guard.
pub const TRIP_READS: u32 = 2;
/// Time between looks at the port while the setting is on and nothing is powered.
/// (The kernel powers an accessory by itself; this only updates the status bar and arms the
/// guard, so it can be slow.)
pub const STATE_POLL: Duration = Duration::from_secs(5);
/// Time between current reads while an accessory is powered.
pub const LOAD_POLL: Duration = Duration::from_secs(1);
pub const TRIPPED_TEXT: &str = "USB accessory drew too much power and was switched off";

#[derive(Default)]
pub struct State {
    /// The kernel has host mode (decided at start).
    pub available: bool,
    /// An accessory is powered (last look).
    pub powered: bool,
    /// The guard cut the accessory off in this run.
    pub tripped: bool,
    /// The notice about it is on screen.
    pub notice: bool,
    over: u32,
    next_poll: u64,
}

impl State {
    pub fn new(p: &Platform) -> State {
        State { available: p.usbhost.as_ref().is_some_and(|u| u.available()), ..Default::default() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Msg {
    /// Settings: turn the setting on or off.
    Toggle,
    /// Notice: OK.
    Ok,
}

pub fn enabled(app: &App) -> bool {
    app.prefs.bool(PREF, DEFAULT)
}

/// Should the gate be open: the setting is on and the guard has not cut it off.
pub fn wanted(app: &App) -> bool {
    app.usbhost.available && enabled(app) && !app.usbhost.tripped
}

/// The guard's rule. `over` is how many reads in a row were above the limit; `sample` is
/// the discharge current in mA (`None`: not discharging or not readable). Returns the new
/// count and whether to cut the accessory off.
pub fn guard(over: u32, sample: Option<u32>) -> (u32, bool) {
    match sample {
        Some(ma) if ma > LIMIT_MA => {
            let n = over + 1;
            (n, n >= TRIP_READS)
        }
        _ => (0, false),
    }
}

/// Apply the stored setting to the kernel (Rosie start).
pub fn start(app: &mut App, p: &mut Platform) {
    if !app.usbhost.available {
        return;
    }
    let on = wanted(app);
    if let Some(u) = p.usbhost.as_mut() {
        if let Err(e) = u.set_allowed(on) {
            eprintln!("rosie: usb host: {e}");
        }
        app.usbhost.powered = u.powered();
    }
}

/// The settings row: tap to turn on or off.
pub fn settings_row(app: &App) -> E {
    let st = &app.usbhost;
    let value = if !st.available {
        "Not available"
    } else if st.tripped && enabled(app) {
        "Off (overload)"
    } else {
        crate::eink::on_off(enabled(app))
    };
    list_row("USB accessories")
        .subtitle("Power a keyboard, mouse or page-turn pedal plugged into the USB-C port (with a USB-C adapter). Uses battery while one is plugged in.")
        .trailing(Trailing::Text(value.into()))
        .on_tap(AppMsg::Set(SMsg::UsbHost(Msg::Toggle)))
        .el()
}

pub fn update(app: &mut App, p: &mut Platform, msg: Msg) -> io::Result<Change> {
    match msg {
        Msg::Toggle => {
            if !app.usbhost.available {
                return Ok(Change::Content);
            }
            let on = !enabled(app);
            app.prefs.set(PREF, on);
            // A fresh choice re-arms the guard.
            app.usbhost.tripped = false;
            app.usbhost.notice = false;
            app.usbhost.over = 0;
            app.usbhost.next_poll = 0;
            start(app, p);
            Ok(Change::Content)
        }
        Msg::Ok => {
            app.usbhost.notice = false;
            Ok(Change::Menu)
        }
    }
}

/// For `App::run`: time to the next look; `None` when the setting is off (no wake-ups).
pub fn poll_timeout(app: &App) -> Option<Duration> {
    wanted(app).then(|| Duration::from_millis(app.usbhost.next_poll.saturating_sub(app.now_ms())))
}

/// Look at the port when due; guard the current while powered.
pub fn tick(app: &mut App, p: &mut Platform) -> io::Result<Option<Change>> {
    if !wanted(app) {
        return Ok(None);
    }
    let now = app.now_ms();
    if now < app.usbhost.next_poll {
        return Ok(None);
    }
    let Some(u) = p.usbhost.as_mut() else { return Ok(None) };
    let mut powered = u.powered();
    let mut change = None;
    if powered {
        let (over, trip) = guard(app.usbhost.over, u.discharge_ma());
        app.usbhost.over = over;
        if trip {
            if let Err(e) = u.set_allowed(false) {
                eprintln!("rosie: usb host: {e}");
            }
            app.usbhost.tripped = true;
            app.usbhost.notice = true;
            app.usbhost.over = 0;
            powered = u.powered();
            change = Some(Change::Menu);
        }
    } else {
        app.usbhost.over = 0;
    }
    app.usbhost.next_poll = now + if powered { LOAD_POLL } else { STATE_POLL }.as_millis() as u64;
    if powered != app.usbhost.powered {
        app.usbhost.powered = powered;
        change = change.or(Some(Change::Status));
    }
    Ok(change)
}

/// The notice over `page` (none when it is not up).
pub fn overlay_over(app: &App, page: E) -> E {
    if !app.usbhost.notice {
        return page;
    }
    let col = column(vec![
        padding((L, MARGIN, S, MARGIN), label("USB accessory off", TITLE).el()).el(),
        padding((S, MARGIN, S, MARGIN), label(TRIPPED_TEXT, BODY).lines(4).el()).el(),
        padding((L, MARGIN, L, MARGIN), row(vec![primary("OK", AppMsg::Set(SMsg::UsbHost(Msg::Ok))).el()]).justify(Justify::End).el()).el(),
    ]);
    let backdrop = column(vec![]).flex(1, tappable(spacer_el(), AppMsg::Swallow).el()).push(panel(col.el(), AppMsg::Swallow).el()).el();
    overlay(vec![page, backdrop]).el()
}

#[cfg(test)]
#[path = "usbhost_tests.rs"]
mod tests;
