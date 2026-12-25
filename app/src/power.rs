//! The power menu: hold the power key and a sheet comes up with Sleep, Restart and Power
//! off. (A short press still sleeps at once.)
//!
//! The key is the key map's (`crate::keymap`, `Action::PowerMenu`, bound to a long press of
//! Power unless `keymap.toml` says otherwise). The sheet is drawn over any screen of Rosie;
//! a tap outside it, Back or any other key puts it away. Not over a running app: there the
//! app has the keys, and its SDK sleeps on the power key.
//!
//! Restart and Power off close the open book (its place is saved), draw what the panel is
//! to keep showing (e-ink holds the last picture with the power gone) and wait for the
//! panel before the system is asked. A refusal brings the screen back with a line saying
//! so.
use crate::app::{App, Msg as AppMsg};
use crate::settings::parts::note;
use crate::widgets::panel;
use rosie_platform::Platform;
use rosie_ui::icons::Icon;
use rosie_ui::refresh::Change;
use rosie_ui::theme::*;
use rosie_ui::widget::*;
use std::io;
use std::time::Duration;

type E = El<AppMsg>;

/// How the device is being switched off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Off,
    Restart,
}

/// This feature's state, kept in `App`.
#[derive(Default)]
pub struct State {
    /// The menu is shown over the current screen.
    pub open: bool,
    /// The last picture is up and the system was asked ([`end_view`] is the whole screen).
    pub ending: Option<End>,
    /// Why the last restart or power-off did not happen; shown in the menu.
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    /// The power key was held.
    Open,
    Close,
    Sleep,
    Restart,
    Off,
}

fn m(msg: Msg) -> AppMsg {
    AppMsg::Power(msg)
}

pub fn update(app: &mut App, p: &mut Platform, msg: Msg) -> io::Result<Change> {
    match msg {
        Msg::Open => {
            // The press that woke the device is still held: it is not a request.
            if app.last_wake.is_some_and(|t| t.elapsed() < crate::settings::WAKE_IGNORE) {
                return Ok(Change::Content);
            }
            // Exported to a computer: switching off would pull the drives out from under it.
            if app.usb.locked() {
                return Ok(Change::Content);
            }
            app.quick.open = false;
            app.sort_open = false;
            app.shelf.close();
            app.power.note = None;
            app.power.open = true;
            Ok(Change::Content)
        }
        Msg::Close => {
            app.power.open = false;
            app.power.note = None;
            Ok(Change::Content)
        }
        Msg::Sleep => {
            app.power.open = false;
            app.power.note = None;
            crate::settings::sleep_now(app, p)?;
            Ok(Change::Content)
        }
        Msg::Restart => end(app, p, End::Restart),
        Msg::Off => end(app, p, End::Off),
    }
}

fn end(app: &mut App, p: &mut Platform, how: End) -> io::Result<Change> {
    let what = if how == End::Off { "power off" } else { "restart" };
    if p.power.is_none() {
        app.power.note = Some(format!("This device cannot {what} from here."));
        return Ok(Change::Content);
    }
    app.power.open = false;
    app.power.note = None;
    // The book's place and reading time are saved; with it closed the tab below is what
    // comes back if the system refuses.
    let tab = app.root_tab();
    if app.close_book() {
        app.root(tab);
    }
    app.power.ending = Some(how);
    let asked = app
        .redraw(p, Change::LeaveBook)
        .and_then(|_| p.display.wait_idle(Duration::from_secs(10)))
        .and_then(|_| match p.power.as_mut() {
            Some(pw) if how == End::Off => pw.power_off(),
            Some(pw) => pw.reboot(),
            None => Err(io::Error::from(io::ErrorKind::Unsupported)),
        });
    match asked {
        // The system is going down: the picture stays. (Where it does not really go down,
        // the simulator, the next input brings the screen back: `wake`.)
        Ok(()) => Ok(Change::Content),
        Err(e) => {
            eprintln!("rosie: {what}: {e}");
            app.power.ending = None;
            app.power.open = true;
            app.power.note = Some(format!("Could not {what}: {e}"));
            Ok(Change::Screen)
        }
    }
}

/// Input arrived although the device was switched off or restarted (a platform that only
/// records the request): the screen comes back. `true`: redraw.
pub fn wake(app: &mut App) -> bool {
    app.power.ending.take().is_some()
}

/// What the panel keeps showing: the current book's cover over "Powered off", or
/// "Restarting".
pub fn end_view(app: &mut App, how: End) -> E {
    match how {
        End::Off => crate::settings::still_view(app, "Powered off"),
        End::Restart => center(label("Restarting\u{2026}", DISPLAY).center().el()).el(),
    }
}

/// `root` with the menu over it when it is open.
pub fn overlay(app: &App, root: E) -> E {
    if !app.power.open {
        return root;
    }
    let item = |ic: Icon, name: &str, what: &str, msg: Msg| list_row(name).leading(icon(ic).size(44).el()).subtitle(what).on_tap(m(msg));
    let mut col = column(vec![
        padding((L, MARGIN, S, MARGIN), label("Power", TITLE).el()).el(),
        item(Icon::Moon, "Sleep", "Wakes with the power button, where you were", Msg::Sleep).el(),
        item(Icon::Refresh, "Restart", "Switches off and starts again", Msg::Restart).el(),
        item(Icon::Power, "Power off", "Switches off until the power button is pressed", Msg::Off).no_divider().el(),
    ]);
    if let Some(n) = &app.power.note {
        col = col.push(note(n.clone(), BODY));
    }
    col = col.push(padding((M, MARGIN, L, MARGIN), row(vec![secondary("Cancel", m(Msg::Close)).el()]).justify(Justify::End).el()).el());
    let backdrop = column(vec![]).flex(1, tappable(spacer_el(), m(Msg::Close)).el()).push(panel(col.el(), AppMsg::Swallow).el()).el();
    rosie_ui::widget::overlay(vec![root, backdrop]).el()
}

/// PNGs of the menu for `rosie --sim`.
pub fn sim_shots(app: &mut App, p: &mut Platform, state: &rosie_platform::sim::SimHandle, out: &std::path::Path) -> io::Result<()> {
    let shot = |app: &mut App, p: &mut Platform, name: &str| -> io::Result<()> {
        app.redraw(p, Change::Screen)?;
        let path = out.join(format!("power-{name}.png"));
        state.borrow().save_png(&path)?;
        println!("{}", path.display());
        Ok(())
    };
    app.show(crate::app::Screen::Root(crate::app::Tab::Home));
    app.power.open = true;
    shot(app, p, "menu")?;
    app.power.open = false;
    app.power.ending = Some(End::Off);
    shot(app, p, "off")?;
    app.power.ending = Some(End::Restart);
    shot(app, p, "restarting")?;
    app.power.ending = None;
    app.redraw(p, Change::Screen)
}

#[cfg(test)]
#[path = "power_tests.rs"]
mod tests;
