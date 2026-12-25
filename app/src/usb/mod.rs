//! USB drive mode: with a computer on the cable the books can be shown to it as USB drives
//! (`eros-usbdrive connect`). The rules are the pure state machine in `machine`; this file
//! observes `System::usb_state` (a small file read, polled about once a second while the
//! cable is in), carries out the machine's actions and draws the dialog and the full-screen
//! "Connected to computer" page.
//!
//! While exported Rosie must not touch the books or the SD card (the file systems are
//! unmounted under it): the open book is closed first, library scans and Calibre transfers
//! are stopped, the library database (which lives on the internal storage) is closed, and
//! until the state leaves `exported` every tap and key is ignored but Disconnect. The
//! device does not sleep meanwhile (`idle::keep_awake`). Afterwards the library is opened
//! and scanned again, so books the computer added appear.
//!
//! The setting "USB connection" is `usb.mode` in the prefs (Ask, Always USB storage, Always charge). In Ask the
//! dialog "USB connected" (Charge / USB storage) comes up on every plug-in into a computer (the
//! state going from `idle` to `host`) and goes away by itself when the cable is pulled.
pub mod machine;
#[cfg(test)]
mod tests;

use crate::app::{App, Msg as AppMsg, Tab};
use crate::screens::{frame, gap};
use crate::settings::Msg as SMsg;
use crate::widgets::panel;
use machine::{Action, Input, Machine, Mode, Phase};
use rosie_library::{Config, Library, ThumbSizes};
use rosie_platform::storage::UsbState;
use rosie_platform::Platform;
use rosie_ui::refresh::Change;
use rosie_ui::theme::*;
use rosie_ui::widget::*;
use std::collections::VecDeque;
use std::io;
use std::time::{Duration, Instant};

type E = El<AppMsg>;

/// Settings key of [`Mode`].
pub const PREF: &str = "usb.mode";
/// Poll interval while the cable is in (a plug-in should be answered quickly) and while not.
const POLL_PLUGGED: Duration = Duration::from_secs(1);
const POLL_IDLE: Duration = Duration::from_secs(2);
/// Looks closer together than this are skipped (the busy tick is 1 s).
const MIN_GAP: Duration = Duration::from_millis(800);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Msg {
    /// Dialog: USB storage.
    Connect,
    /// Dialog: Charge.
    Charge,
    /// Connected page: Disconnect.
    Disconnect,
    /// Notice: OK.
    Ok,
    /// Settings: next choice of "USB connection".
    CycleMode,
}

fn m(x: Msg) -> AppMsg {
    AppMsg::Set(SMsg::Usb(x))
}

pub struct State {
    pub m: Machine,
    /// The platform has a USB state file at all.
    supported: bool,
    last_state: Option<UsbState>,
    last: Option<Instant>,
    /// The library was swapped for an empty one (its files are unavailable).
    released: bool,
    /// A rescan was due but the storage is not back yet; retried by `tick`.
    pending: bool,
}

impl State {
    pub fn new(p: &Platform) -> State {
        State { m: Machine::default(), supported: p.system.usb_state().is_some(), last_state: None, last: None, released: false, pending: false }
    }

    /// Taps, keys and sleep are refused: the storage belongs to the computer.
    pub fn locked(&self) -> bool {
        self.m.locked()
    }
}

pub fn mode(app: &App) -> Mode {
    Mode::parse(app.prefs.str(PREF))
}

/// The value on the Settings row.
pub fn mode_label(app: &App) -> String {
    mode(app).label().to_string()
}

/// The Settings row "USB connection" (tap: next choice).
pub fn settings_row(app: &App) -> E {
    list_row("USB connection").subtitle("What happens when plugged into a computer").trailing(Trailing::Text(mode_label(app))).on_tap(m(Msg::CycleMode)).el()
}

/// For `App::run`: how long to wait for input at most, so a plug-in is noticed.
pub fn poll_timeout(app: &App) -> Option<Duration> {
    let u = &app.usb;
    if !u.supported {
        return None;
    }
    Some(if u.m.plugged() || u.pending { POLL_PLUGGED } else { POLL_IDLE })
}

/// For `App::tick`: look at the state file; on a change run the machine.
pub fn tick(app: &mut App, p: &mut Platform) -> io::Result<Option<Change>> {
    if !app.usb.supported {
        return Ok(None);
    }
    if app.usb.last.is_some_and(|t| t.elapsed() < MIN_GAP) {
        return Ok(None);
    }
    app.usb.last = Some(Instant::now());
    let mut actions = vec![];
    if app.usb.pending {
        actions.push(Action::Rescan);
    }
    if let Some(s) = p.system.usb_state() {
        if app.usb.last_state.as_ref() != Some(&s) {
            app.usb.last_state = Some(s.clone());
            let md = mode(app);
            actions.extend(app.usb.m.handle(Input::State(s), md));
        }
    }
    if actions.is_empty() {
        return Ok(None);
    }
    Ok(Some(perform(app, p, actions)))
}

/// A tap in the dialog, the page or the settings.
pub fn update(app: &mut App, p: &mut Platform, msg: Msg) -> io::Result<Change> {
    let md = mode(app);
    let input = match msg {
        Msg::Connect => Input::Connect,
        Msg::Charge => Input::ChargeOnly,
        Msg::Disconnect => Input::Disconnect,
        Msg::Ok => Input::Dismiss,
        Msg::CycleMode => {
            app.prefs.set(PREF, md.next().key());
            return Ok(Change::Content);
        }
    };
    let actions = app.usb.m.handle(input, md);
    Ok(perform(app, p, actions))
}

/// Carry out the machine's actions; the commands' results go back in as inputs.
fn perform(app: &mut App, p: &mut Platform, actions: Vec<Action>) -> Change {
    let mut queue: VecDeque<Action> = actions.into();
    let mut change = Change::Content;
    while let Some(a) = queue.pop_front() {
        let md = mode(app);
        match a {
            Action::ShowAsk | Action::HideAsk | Action::ShowNotice(_) => {}
            Action::ShowConnected => change = Change::Screen,
            Action::Prepare => {
                prepare(app);
                change = Change::Screen;
            }
            Action::RunConnect => {
                // The page says "Connecting" while the command syncs and unmounts.
                let _ = app.redraw(p, Change::Screen);
                let r = p.system.usb_connect().map_err(|e| reason(p, e));
                // Remember what the file says now, so a quick eject is a change too.
                if let Some(s) = p.system.usb_state().filter(|s| s.is_exported()) {
                    app.usb.last_state = Some(s);
                }
                queue.extend(app.usb.m.handle(Input::ConnectDone(r), md));
            }
            Action::RunDisconnect => {
                let _ = app.redraw(p, Change::Screen);
                let r = p.system.usb_disconnect().map_err(|e| e.to_string());
                queue.extend(app.usb.m.handle(Input::DisconnectDone(r), md));
            }
            Action::Rescan => rescan(app, p),
            Action::ReturnToLibrary => {
                app.root(Tab::Library);
                change = Change::LeaveBook;
            }
        }
    }
    change
}

/// Why connecting failed: the state file's reason if it has one, else the command's.
fn reason(p: &Platform, e: io::Error) -> String {
    match p.system.usb_state() {
        Some(UsbState::Busy(r) | UsbState::Error(r)) if !r.is_empty() => r,
        _ => e.to_string(),
    }
}

/// Close the book, stop what touches the library, let go of its files.
fn prepare(app: &mut App) {
    if app.close_book() {
        app.root(Tab::Library);
    }
    app.quick.open = false;
    app.sort_open = false;
    app.shelf.close();
    crate::cal::usb_quiesce(app);
    if !app.usb.released {
        if let Some(empty) = empty_library() {
            // Dropping the real library closes its database file on the internal storage.
            drop(app.swap_library(empty));
            app.usb.released = true;
        }
    }
}

/// A library with nothing in it, in the temporary folder, for while the real one is closed.
pub(crate) fn empty_library() -> Option<Library> {
    let dir = std::env::temp_dir().join(format!("rosie-usb-{}", std::process::id()));
    std::fs::create_dir_all(&dir).ok()?;
    let _ = std::fs::remove_file(dir.join("library.db"));
    Library::open(Config { books_dir: dir.join("books"), db_path: dir.join("library.db"), thumbs_dir: dir.join("thumbs"), thumbs: ThumbSizes { grid: (216, 324), hero: (360, 540) }, exclude: vec![], volume: None }).ok()
}

/// Open the library again and scan it: books the computer added, covers, metadata. Waits
/// (retrying at each tick) until the storage is mounted again, so a scan never sees an
/// empty folder and forgets every book.
fn rescan(app: &mut App, p: &mut Platform) {
    let paths = p.system.paths();
    if app.usb.released {
        if !paths.books.is_dir() || !paths.data.is_dir() {
            app.usb.pending = true;
            return;
        }
        let lib = crate::app::open_library(&paths, &crate::folder::books_dir(&app.prefs, &paths), crate::sd::initial_sources(p));
        drop(app.swap_library(lib));
        app.usb.released = false;
    } else if let Err(e) = crate::index::scan(&mut app.lib) {
        eprintln!("rosie: usb: scan: {e}");
    }
    app.usb.pending = false;
    crate::cal::usb_resume(app);
    // The card comes back with the storage: pick it up now rather than at the next poll.
    crate::sd::poll(app, p, true);
    app.changed();
}

// ------------------------------------------------------------------ views

/// The page while the storage is exported (replaces the whole screen).
pub fn page(app: &mut App) -> E {
    let (title, text, button): (&str, String, Option<E>) = match &app.usb.m.phase {
        Phase::Connecting => ("Connecting\u{2026}", "Saving your place and handing the storage over.".into(), None),
        Phase::Disconnecting => ("Disconnecting\u{2026}", "Taking the storage back.".into(), None),
        Phase::Connected(note) => {
            let t = match note {
                Some(n) => format!("Could not disconnect: {n}"),
                None => "Eject on the computer, or tap Disconnect.".to_string(),
            };
            ("Connected to computer", t, Some(primary("Disconnect", m(Msg::Disconnect)).el()))
        }
        _ => ("Connected to computer", String::new(), None),
    };
    let mut col = column(vec![label(title, DISPLAY).center().el(), gap(M as u32), label(text, BODY.color(INK_2)).lines(6).center().el()]).cross(Cross::Center).padding((0, XL * 2, 0, XL * 2));
    if let Some(b) = button {
        col = col.push(gap(XL as u32)).push(b);
    }
    frame(app, center(col.el()).el(), None, false)
}

/// The dialog or the notice over `page` (none when neither is up).
pub fn overlay_over(app: &App, page: E) -> E {
    let (title, text, buttons): (&str, String, Flex<AppMsg>) = match &app.usb.m.phase {
        Phase::Asking => (
            "USB connected",
            "Charge only, or show your books to the computer as USB storage?".into(),
            row(vec![secondary("Charge", m(Msg::Charge)).el(), primary("USB storage", m(Msg::Connect)).el()]).gap(M).justify(Justify::End),
        ),
        Phase::Notice(why) => ("Could not connect", why.clone(), row(vec![primary("OK", m(Msg::Ok)).el()]).justify(Justify::End)),
        _ => return page,
    };
    let col = column(vec![
        padding((L, MARGIN, S, MARGIN), label(title, TITLE).el()).el(),
        padding((S, MARGIN, S, MARGIN), label(text, BODY).lines(4).el()).el(),
        padding((L, MARGIN, L, MARGIN), buttons.el()).el(),
    ]);
    let backdrop = column(vec![]).flex(1, tappable(spacer_el(), AppMsg::Swallow).el()).push(panel(col.el(), AppMsg::Swallow).el()).el();
    overlay(vec![page, backdrop]).el()
}
