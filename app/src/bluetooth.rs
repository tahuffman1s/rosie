//! Bluetooth for sound (Settings, Sound, Bluetooth): switch it on, find headphones or a
//! speaker, pair, connect, forget. Through `eros-audio bt ...` (`crate::audio`,
//! `docs/streams/eros-audio-interface.md`); shown only where that says there is an adapter.
//!
//! `bt status` is quick and runs in place. Looking for devices, pairing and connecting
//! take seconds: they run as a child that [`tick`] collects, one at a time, and the page
//! says what is going on meanwhile. A device that connects becomes an output of the
//! Sound page by itself (PipeWire's doing); the outputs are read again after every job.
use std::io;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use crate::app::{App, Msg as AppMsg, Screen};
use crate::settings::parts::*;
use crate::settings::{Msg as SMsg, Page};
use rosie_ui::icons::Icon;
use rosie_ui::refresh::Change;
use rosie_ui::theme::*;
use rosie_ui::widget::*;

type E = El<AppMsg>;

/// Time between looks at a running job.
pub const POLL_JOB: Duration = Duration::from_millis(300);
/// ... and at the device list while the page is open (a device that switches itself off).
pub const POLL: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Device {
    pub addr: String,
    pub name: String,
    pub paired: bool,
    pub connected: bool,
}

/// What a running child is doing (with the device's name).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Job {
    Scan,
    Pair(String),
    Connect(String),
}

#[derive(Default)]
pub struct State {
    /// The device has a Bluetooth adapter.
    pub adapter: bool,
    pub on: bool,
    pub devices: Vec<Device>,
    job: Option<(Child, Job)>,
    pub note: Option<String>,
    next_poll: u64,
}

impl State {
    pub fn job(&self) -> Option<&Job> {
        self.job.as_ref().map(|(_, j)| j)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Msg {
    /// Bluetooth on or off.
    Power,
    /// Look for devices.
    Scan,
    /// A device's row: pair a new one, connect a paired one, disconnect a connected one.
    Tap(String),
    /// Forget a paired device (long press).
    Forget(String),
}

fn m(msg: Msg) -> AppMsg {
    set(SMsg::Audio(crate::audio::Msg::Bt(msg)))
}

/// `eros-audio bt status` as it prints it: `(adapter, on, devices)`.
pub fn parse_status(text: &str) -> (bool, bool, Vec<Device>) {
    let (mut adapter, mut on, mut devices) = (false, false, Vec::new());
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        match k.trim() {
            "bluetooth" => {
                adapter = matches!(v.trim(), "on" | "off");
                on = v.trim() == "on";
            }
            "device" => {
                let mut f = v.splitn(4, '\t');
                if let (Some(addr), Some(p), Some(c), Some(name)) = (f.next(), f.next(), f.next(), f.next()) {
                    if valid_addr(addr.trim()) {
                        devices.push(Device { addr: addr.trim().to_string(), name: name.trim().to_string(), paired: p.trim() == "1", connected: c.trim() == "1" });
                    }
                }
            }
            _ => {}
        }
    }
    // Connected first, then the paired, then what was only seen; by name within each.
    devices.sort_by_key(|d| (!d.connected, !d.paired, d.name.to_lowercase()));
    (adapter, on && adapter, if on && adapter { devices } else { vec![] })
}

/// `AA:BB:CC:DD:EE:FF`.
fn valid_addr(a: &str) -> bool {
    a.len() == 17 && a.split(':').count() == 6 && a.split(':').all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Read the adapter and the devices. `true`: something changed.
pub fn refresh(app: &mut App) -> bool {
    if !app.audio.available {
        return false;
    }
    let (adapter, on, devices) = match app.audio.run(&["bt", "status"]) {
        Ok((true, out, _)) => parse_status(&out),
        // A system whose command knows no Bluetooth yet: none.
        _ => (false, false, vec![]),
    };
    let b = &mut app.audio.bt;
    let changed = (b.adapter, b.on, &b.devices) != (adapter, on, &devices);
    (b.adapter, b.on, b.devices) = (adapter, on, devices);
    changed
}

fn page_open(app: &App) -> bool {
    matches!(app.screen, Screen::Setting(Page::Bluetooth))
}

pub fn on_open(app: &mut App) {
    app.audio.bt.note = None;
    refresh(app);
    app.audio.bt.next_poll = app.now_ms() + POLL.as_millis() as u64;
}

fn spawn(app: &mut App, args: &[&str], job: Job) {
    let mut cmd = Command::new(&app.audio.cmd);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    rosie_platform::end_with_parent(&mut cmd);
    match crate::audio::spawn_retry(&mut cmd) {
        Ok(child) => {
            app.audio.bt.job = Some((child, job));
            app.audio.bt.next_poll = 0;
        }
        Err(e) => app.audio.bt.note = Some(format!("Could not start: {e}")),
    }
}

fn quick(app: &mut App, args: &[&str], what: &str) {
    app.audio.bt.note = match app.audio.run(args) {
        Ok((true, _, _)) => None,
        Ok((false, _, err)) => Some(format!("Could not {what}: {}", crate::audio::complaint(&err))),
        Err(e) => Some(format!("Could not {what}: {e}")),
    };
    refresh(app);
    crate::audio::refresh(app);
}

pub fn update(app: &mut App, msg: Msg) -> Change {
    if !app.audio.available || !app.audio.bt.adapter {
        return Change::Content;
    }
    // One thing at a time: the adapter does not pair while it connects.
    if app.audio.bt.job.is_some() {
        return Change::Content;
    }
    app.audio.bt.note = None;
    match msg {
        Msg::Power => {
            let to = if app.audio.bt.on { "off" } else { "on" };
            quick(app, &["bt", "power", to], &format!("switch Bluetooth {to}"));
        }
        Msg::Scan => {
            if app.audio.bt.on {
                spawn(app, &["bt", "scan"], Job::Scan);
            }
        }
        Msg::Tap(addr) => {
            // An address from the list shown, never anything else.
            let Some(d) = app.audio.bt.devices.iter().find(|d| d.addr == addr).cloned() else { return Change::Content };
            if d.connected {
                quick(app, &["bt", "disconnect", &d.addr], &format!("disconnect {}", d.name));
            } else if d.paired {
                spawn(app, &["bt", "connect", &d.addr], Job::Connect(d.name));
            } else {
                spawn(app, &["bt", "pair", &d.addr], Job::Pair(d.name));
            }
        }
        Msg::Forget(addr) => {
            if let Some(d) = app.audio.bt.devices.iter().find(|d| d.addr == addr && d.paired).cloned() {
                quick(app, &["bt", "forget", &d.addr], &format!("forget {}", d.name));
            }
        }
    }
    Change::Content
}

/// For `App::run`: time to the next look; `None` when there is nothing to watch.
pub fn poll_timeout(app: &App) -> Option<Duration> {
    let b = &app.audio.bt;
    (app.audio.available && (b.job.is_some() || (b.adapter && page_open(app)))).then(|| Duration::from_millis(b.next_poll.saturating_sub(app.now_ms())))
}

/// Collect a finished job; look at the devices when due. `true`: redraw.
pub fn tick(app: &mut App) -> bool {
    if !app.audio.available || (app.audio.bt.job.is_none() && !page_open(app)) {
        return false;
    }
    let now = app.now_ms();
    if now < app.audio.bt.next_poll {
        return false;
    }
    let mut finished = false;
    if let Some((mut child, job)) = app.audio.bt.job.take() {
        match child.try_wait() {
            Ok(None) => {
                app.audio.bt.job = Some((child, job));
                app.audio.bt.next_poll = now + POLL_JOB.as_millis() as u64;
                // While looking, what was found so far shows up.
                return job_is_scan(app) && refresh(app);
            }
            Ok(Some(status)) => {
                finished = true;
                if !status.success() {
                    let mut err = String::new();
                    if let Some(mut e) = child.stderr.take() {
                        let _ = io::Read::read_to_string(&mut e, &mut err);
                    }
                    let why = crate::audio::complaint(&err);
                    app.audio.bt.note = Some(match job {
                        Job::Scan => format!("Could not look for devices: {why}"),
                        Job::Pair(n) => format!("{n} was not paired: {why}"),
                        Job::Connect(n) => format!("{n} was not connected: {why}"),
                    });
                }
            }
            Err(e) => {
                finished = true;
                app.audio.bt.note = Some(e.to_string());
            }
        }
    }
    app.audio.bt.next_poll = now + POLL.as_millis() as u64;
    let changed = refresh(app);
    // A device that connected is an output now.
    let outputs = finished && crate::audio::refresh(app);
    finished || changed || outputs
}

fn job_is_scan(app: &App) -> bool {
    matches!(app.audio.bt.job(), Some(Job::Scan))
}

// ------------------------------------------------------------------ views

/// What the Bluetooth row of the Sound page shows on the right.
pub fn row_value(app: &App) -> String {
    let b = &app.audio.bt;
    if !b.on {
        return "Off".into();
    }
    match b.devices.iter().find(|d| d.connected) {
        Some(d) => d.name.clone(),
        None => "On".into(),
    }
}

/// The row of the Sound page; none without an adapter.
pub fn settings_row(app: &App) -> Option<E> {
    app.audio.bt.adapter.then(|| nav_row("Bluetooth", Some(row_value(app)), set(SMsg::Open(Page::Bluetooth)), false))
}

pub fn view(app: &mut App) -> E {
    let b = &app.audio.bt;
    let mut top = column(vec![header("Bluetooth").back(AppMsg::Back).el(), gap(S as u32)]);
    if !b.adapter {
        top = top.push(note("This device has no Bluetooth.", BODY.color(INK_2)));
        return crate::screens::frame(app, top.el(), None, false);
    }
    top = top.push(list_row("Bluetooth").trailing(Trailing::Toggle(b.on)).on_tap(m(Msg::Power)).el());
    let busy = match b.job() {
        Some(Job::Scan) => Some("Looking for devices\u{2026}".to_string()),
        Some(Job::Pair(n)) => Some(format!("Pairing with {n}\u{2026}")),
        Some(Job::Connect(n)) => Some(format!("Connecting to {n}\u{2026}")),
        None => None,
    };
    let mut rows: Vec<E> = vec![];
    if b.on {
        let n = b.devices.len();
        for (i, d) in b.devices.iter().enumerate() {
            let state = match (d.connected, d.paired) {
                (true, _) => "Connected \u{b7} tap to disconnect",
                (false, true) => "Paired \u{b7} tap to connect, hold to forget",
                (false, false) => "Tap to pair",
            };
            let mut r = list_row(&d.name).subtitle(state).on_tap(m(Msg::Tap(d.addr.clone())));
            if d.paired {
                r = r.on_long(m(Msg::Forget(d.addr.clone())));
            }
            if d.connected {
                r = r.trailing(Trailing::El(icon(Icon::Check).size(32).el()));
            }
            if i + 1 == n {
                r = r.no_divider();
            }
            rows.push(r.el());
        }
        if n == 0 && busy.is_none() {
            rows.push(note("No devices yet. Put the headphones or speaker in pairing mode, then look for devices.", BODY.color(INK_2)));
        }
    }
    let mut foot = column(vec![]);
    if let Some(n) = &b.note {
        foot = foot.push(note(n.clone(), BODY));
    }
    if b.on {
        let action: E = match busy {
            Some(t) => label(t, BODY.color(INK_2)).el(),
            None => secondary("Look for devices", m(Msg::Scan)).icon(Icon::Search).el(),
        };
        foot = foot.push(padding((M, MARGIN, L, MARGIN), action).el());
    }
    let list = crate::screens::paged_list(app).items(rows);
    let body = top.flex(1, list.el()).push(foot.el());
    crate::screens::frame(app, body.el(), None, false)
}
