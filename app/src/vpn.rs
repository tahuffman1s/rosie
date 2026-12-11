//! VPN: WireGuard tunnels, through the system's `/usr/sbin/eros-vpn` (eros 0.2.3 and newer;
//! eros repository, docs/vpn.md).
//!
//! A tunnel is a WireGuard file `NAME.conf` the owner copies into `eros/wireguard` on the
//! device. Settings > Wi-Fi & connections > VPN lists them: a tap connects or disconnects,
//! and one of them can be marked to come up by itself whenever the network does (the
//! system's DHCP script does that, also while Rosie is not looking).
//!
//! Rosie only runs the command ([`State::cmd`], `EROS_VPN_CMD`) and shows what it says:
//! `list`, `status` and `auto` are quick and run in place; `up` may wait for the server's
//! name to be looked up, so it runs as a child that [`tick`] collects. Where the command
//! does not exist (the simulator, an older eros) the page says so and nothing is run.
//! While a tunnel is up or one is marked automatic, the state is looked at every
//! [`POLL`]; the status bar shows "VPN" while one is up.
//!
//! The kill switch ("Block traffic without VPN") is the system's too: while it is on the
//! device has no route to the internet of its own, so nothing leaves it except through a
//! tunnel; the local network stays reachable. With it on and no tunnel up there is no
//! internet at all, which the page says.
use std::io;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use crate::app::{App, Msg as AppMsg, Screen};
use crate::settings::parts::*;
use crate::settings::{Msg as SMsg, Page};
use rosie_platform::Platform;
use rosie_ui::icons::Icon;
use rosie_ui::refresh::Change;
use rosie_ui::theme::*;
use rosie_ui::widget::*;

type E = El<AppMsg>;

/// Time between looks at the tunnel while one is up or automatic.
pub const POLL: Duration = Duration::from_secs(60);
/// ... while the VPN page is open (the "last contact" line) or a tunnel is coming up.
pub const POLL_OPEN: Duration = Duration::from_secs(5);
pub const POLL_JOB: Duration = Duration::from_millis(300);
/// A server that has not answered for this long is shown as silent (WireGuard renews its
/// keys every two minutes while there is traffic; three minutes without is "no contact").
pub const SILENT_SECS: i64 = 180;

/// The tunnel that is up.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Up {
    pub name: String,
    pub endpoint: String,
    /// Unix time of the last handshake; 0: none yet.
    pub handshake: i64,
    pub rx: u64,
    pub tx: u64,
}

#[derive(Default)]
pub struct State {
    /// The system's command.
    pub cmd: PathBuf,
    /// The command exists.
    pub available: bool,
    pub tunnels: Vec<String>,
    pub up: Option<Up>,
    /// The tunnel that comes up by itself.
    pub auto: Option<String>,
    /// The kill switch is on: nothing leaves the device outside a tunnel.
    pub kill: bool,
    /// What went wrong last.
    pub note: Option<String>,
    /// The tunnel being brought up.
    job: Option<(Child, String)>,
    next_poll: u64,
}

impl State {
    pub fn new(_p: &Platform) -> State {
        let cmd = PathBuf::from(std::env::var("EROS_VPN_CMD").unwrap_or_else(|_| "/usr/sbin/eros-vpn".into()));
        State { available: cmd.is_file(), cmd, ..Default::default() }
    }

    /// The tunnel being brought up, if any.
    pub fn connecting(&self) -> Option<&str> {
        self.job.as_ref().map(|(_, n)| n.as_str())
    }

    fn run(&self, args: &[&str]) -> io::Result<(bool, String, String)> {
        let out = Command::new(&self.cmd).args(args).stdin(Stdio::null()).output()?;
        Ok((out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Msg {
    /// Connect this tunnel, or disconnect it if it is the one that is up.
    Toggle(String),
    /// Next choice for "Connect automatically": off, then each tunnel.
    Auto,
    /// Turn the kill switch on or off.
    Kill,
}

/// `eros-vpn status` as it prints it (`key=value` lines).
pub fn parse_status(text: &str) -> Option<Up> {
    let mut up = Up::default();
    let mut on = false;
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        match k {
            "state" => on = v == "up",
            "name" => up.name = v.to_string(),
            "endpoint" => up.endpoint = v.to_string(),
            "handshake" => up.handshake = v.parse().unwrap_or(0),
            "rx" => up.rx = v.parse().unwrap_or(0),
            "tx" => up.tx = v.parse().unwrap_or(0),
            _ => {}
        }
    }
    (on && !up.name.is_empty()).then_some(up)
}

/// The command's complaint, without its own name in front.
fn complaint(stderr: &str) -> String {
    let line = stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("it did not say why");
    line.trim().trim_start_matches("eros-vpn:").trim().to_string()
}

/// What a tunnel's row says under its name. `now` is Unix time.
pub fn state_text(up: &Up, now: i64) -> String {
    if up.handshake == 0 {
        return "On, no answer from the server yet".into();
    }
    let ago = (now - up.handshake).max(0);
    if ago > SILENT_SECS {
        return format!("On, but the server has been silent for {} min", ago / 60);
    }
    "Connected".into()
}

/// With the kill switch on and no tunnel up: what that means, said plainly.
pub fn blocked_text(st: &State) -> Option<&'static str> {
    (st.kill && st.up.is_none() && st.connecting().is_none())
        .then_some("The internet is blocked until a tunnel is up. Updates, the clock and the app store wait too; the local network still works.")
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Read the tunnels, the state and the automatic one from the system.
pub fn refresh(app: &mut App) {
    let st = &mut app.vpn;
    if !st.available {
        return;
    }
    if let Ok((true, out, _)) = st.run(&["list"]) {
        st.tunnels = out.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect();
        st.tunnels.sort_by_key(|n| n.to_lowercase());
    }
    if let Ok((true, out, _)) = st.run(&["status"]) {
        st.up = parse_status(&out);
        st.kill = out.lines().any(|l| l == "killswitch=on");
    }
    if let Ok((true, out, _)) = st.run(&["auto"]) {
        let name = out.trim();
        st.auto = (!name.is_empty()).then(|| name.to_string());
    }
}

/// Rosie start: what is up already (the system may have brought the automatic one up).
pub fn start(app: &mut App, _p: &mut Platform) {
    refresh(app);
}

pub fn on_open(app: &mut App) {
    app.vpn.note = None;
    app.vpn.next_poll = 0;
    refresh(app);
}

fn page_open(app: &App) -> bool {
    matches!(app.screen, Screen::Setting(Page::Vpn))
}

/// What the row in Wi-Fi & connections shows on the right.
pub fn row_value(st: &State) -> String {
    if !st.available {
        "Not available".to_string()
    } else if let Some(n) = st.connecting() {
        format!("Connecting to {n}\u{2026}")
    } else if let Some(u) = &st.up {
        u.name.clone()
    } else if st.kill {
        "Off, internet blocked".to_string()
    } else {
        "Off".to_string()
    }
}

/// The row in Wi-Fi & connections.
pub fn settings_row(app: &App) -> E {
    nav_row("VPN", Some(row_value(&app.vpn)), set(SMsg::Open(Page::Vpn)), false)
}

pub fn view(app: &mut App) -> E {
    let st = &app.vpn;
    let mut col = column(vec![header("VPN").back(AppMsg::Back).el()]);
    if !st.available {
        col = col.push(note("WireGuard needs eros 0.2.3 or newer. Update the system in Settings, Device & updates.", BODY.color(INK_2)));
        return crate::screens::frame(app, col.el(), None, false);
    }
    let kill_row = list_row("Block traffic without VPN")
        .subtitle("Kill switch: only a tunnel reaches the internet")
        .trailing(Trailing::Text(crate::eink::on_off(st.kill).to_string()))
        .on_tap(set(SMsg::Vpn(Msg::Kill)))
        .no_divider()
        .el();
    if st.tunnels.is_empty() {
        col = col.push(note("No tunnels yet.", BODY));
        col = col.push(kill_row);
    } else {
        col = col.push(section("Tunnels"));
        let now = unix_now();
        for name in &st.tunnels {
            let mut r = list_row(name.as_str()).on_tap(set(SMsg::Vpn(Msg::Toggle(name.clone()))));
            if st.connecting() == Some(name.as_str()) {
                r = r.subtitle("Connecting\u{2026}");
            } else if let Some(u) = st.up.as_ref().filter(|u| &u.name == name) {
                r = r.subtitle(state_text(u, now)).trailing(Trailing::El(icon(Icon::Check).size(32).el()));
            } else {
                r = r.subtitle("Off. Tap to connect");
            }
            col = col.push(r.el());
        }
        let auto = st.auto.clone().unwrap_or_else(|| "Off".into());
        col = col.push(
            list_row("Connect automatically")
                .subtitle("Comes up by itself whenever Wi-Fi connects")
                .trailing(Trailing::Text(auto))
                .on_tap(set(SMsg::Vpn(Msg::Auto)))
                .el(),
        );
        col = col.push(kill_row);
    }
    if let Some(text) = blocked_text(st) {
        col = col.push(note(text, BODY));
    }
    if let Some(n) = &st.note {
        col = col.push(note(n.clone(), BODY));
    }
    col = col.push(note(
        "To add a tunnel, connect the device to a computer and copy its WireGuard file (for example home.conf) into the folder eros/wireguard. The file holds the tunnel's private key, and anyone who has the device can read it.",
        CAPTION.color(INK_2),
    ));
    crate::screens::frame(app, col.el(), None, false)
}

pub fn update(app: &mut App, _p: &mut Platform, msg: Msg) -> io::Result<Change> {
    if !app.vpn.available {
        return Ok(Change::Content);
    }
    match msg {
        Msg::Toggle(name) => {
            if app.vpn.job.is_some() {
                return Ok(Change::Content);
            }
            app.vpn.note = None;
            if app.vpn.up.as_ref().is_some_and(|u| u.name == name) {
                if let Ok((false, _, err)) = app.vpn.run(&["down"]) {
                    app.vpn.note = Some(format!("Could not disconnect: {}", complaint(&err)));
                }
                refresh(app);
                return Ok(Change::Screen);
            }
            match Command::new(&app.vpn.cmd).args(["up", &name]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn() {
                Ok(child) => {
                    app.vpn.job = Some((child, name));
                    app.vpn.next_poll = 0;
                }
                Err(e) => app.vpn.note = Some(format!("Could not start the tunnel: {e}")),
            }
            Ok(Change::Content)
        }
        Msg::Kill => {
            let arg = if app.vpn.kill { "off" } else { "on" };
            match app.vpn.run(&["killswitch", arg]) {
                Ok((true, _, _)) => app.vpn.kill = !app.vpn.kill,
                Ok((false, _, err)) => app.vpn.note = Some(complaint(&err)),
                Err(e) => app.vpn.note = Some(e.to_string()),
            }
            Ok(Change::Content)
        }
        Msg::Auto => {
            // off, then each tunnel in turn, then off again
            let next = match &app.vpn.auto {
                None => app.vpn.tunnels.first().cloned(),
                Some(cur) => app.vpn.tunnels.iter().position(|t| t == cur).and_then(|i| app.vpn.tunnels.get(i + 1)).cloned(),
            };
            let arg = next.as_deref().unwrap_or("off");
            match app.vpn.run(&["auto", arg]) {
                Ok((true, _, _)) => app.vpn.auto = next,
                Ok((false, _, err)) => app.vpn.note = Some(complaint(&err)),
                Err(e) => app.vpn.note = Some(e.to_string()),
            }
            Ok(Change::Content)
        }
    }
}

/// For `App::run`: time to the next look; `None` when there is nothing to watch.
pub fn poll_timeout(app: &App) -> Option<Duration> {
    let st = &app.vpn;
    let watching = st.job.is_some() || st.up.is_some() || st.auto.is_some() || page_open(app);
    (st.available && watching).then(|| Duration::from_millis(st.next_poll.saturating_sub(app.now_ms())))
}

/// Collect a tunnel that was coming up; look at the state when due.
pub fn tick(app: &mut App, _p: &mut Platform) -> io::Result<Option<Change>> {
    if !app.vpn.available {
        return Ok(None);
    }
    let now = app.now_ms();
    if now < app.vpn.next_poll {
        return Ok(None);
    }
    let was_up = app.vpn.up.is_some();
    let before = (app.vpn.up.clone(), app.vpn.tunnels.clone(), app.vpn.note.clone());
    let mut finished = false;
    if let Some((mut child, name)) = app.vpn.job.take() {
        match child.try_wait() {
            Ok(None) => {
                app.vpn.job = Some((child, name));
                app.vpn.next_poll = now + POLL_JOB.as_millis() as u64;
                return Ok(None);
            }
            Ok(Some(status)) => {
                finished = true;
                if !status.success() {
                    let mut err = String::new();
                    if let Some(mut e) = child.stderr.take() {
                        let _ = io::Read::read_to_string(&mut e, &mut err);
                    }
                    app.vpn.note = Some(format!("{name} did not come up: {}", complaint(&err)));
                }
            }
            Err(e) => {
                finished = true;
                app.vpn.note = Some(format!("{name} did not come up: {e}"));
            }
        }
    }
    let watching = app.vpn.up.is_some() || app.vpn.auto.is_some() || page_open(app) || finished;
    if !watching {
        app.vpn.next_poll = now + POLL.as_millis() as u64;
        return Ok(None);
    }
    refresh(app);
    app.vpn.next_poll = now + if page_open(app) { POLL_OPEN } else { POLL }.as_millis() as u64;
    let changed = finished || before != (app.vpn.up.clone(), app.vpn.tunnels.clone(), app.vpn.note.clone());
    Ok(if page_open(app) && changed {
        Some(Change::Content)
    } else if was_up != app.vpn.up.is_some() {
        Some(Change::Status)
    } else {
        None
    })
}

#[cfg(test)]
#[path = "vpn_tests.rs"]
mod tests;
