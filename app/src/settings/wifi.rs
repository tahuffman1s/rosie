//! Wi-Fi: switch, status, scan, network list, password entry, network details.
use super::parts::*;
use super::{Msg as SMsg, Page, E};
use crate::app::{App, Msg as AppMsg, Screen};
use rosie_platform::{Platform, WifiNetwork, WifiState, WifiStatus};
use rosie_ui::icons::Icon;
use rosie_ui::refresh::Change;
use rosie_ui::theme::*;
use rosie_ui::widget::*;
use std::io;
use std::time::{Duration, Instant};


#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Toggle,
    Scan,
    /// Read status and scan results again.
    Refresh,
    /// A network row was tapped.
    Tap(String),
    /// Long press on a row: its detail page.
    Detail(String),
    Key(KeyPress),
    ToggleMask,
    Connect(String),
    Forget(String),
    Disconnect,
}

pub struct Model {
    pub available: bool,
    pub enabled: bool,
    pub status: Option<WifiStatus>,
    pub nets: Vec<WifiNetwork>,
    pub err: Option<String>,
    pub pw: String,
    pub masked: bool,
    pub kb: KeyboardState,
    pub pw_err: Option<String>,
    /// Waiting for the radio after a switch, scan or connect: what, and until when
    /// `tick` keeps reading the status and results (once a second).
    pub busy: Option<(Busy, Instant)>,
    /// When the status was last re-read by `poll`.
    pub polled: Option<Instant>,
    /// Wi-Fi was missing at start: look for the interface every `PROBE` until this time.
    pub probe_until: Option<Instant>,
    /// When the interface was last looked for.
    pub probed: Option<Instant>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Busy {
    TurningOn,
    Scanning,
    Connecting,
}

impl Busy {
    fn text(self) -> &'static str {
        match self {
            Busy::TurningOn => "Turning on\u{2026}",
            Busy::Scanning => "Scanning\u{2026}",
            Busy::Connecting => "Connecting\u{2026}",
        }
    }
    fn limit(self) -> Duration {
        Duration::from_secs(match self {
            Busy::TurningOn => 20,
            Busy::Scanning => 12,
            Busy::Connecting => 40,
        })
    }
}

impl Model {
    pub fn new(p: &Platform) -> Model {
        let enabled = p.wifi.as_ref().is_some_and(|w| w.enabled());
        Model {
            available: p.wifi.is_some(),
            enabled,
            status: None,
            nets: vec![],
            err: None,
            pw: String::new(),
            masked: true,
            kb: KeyboardState::default(),
            pw_err: None,
            busy: None,
            polled: None,
            probe_until: None,
            probed: None,
        }
    }

    /// Re-read everything from the platform.
    pub fn reload(&mut self, p: &mut Platform) {
        self.err = None;
        self.read(p);
    }

    /// Read status and results without clearing a shown error.
    fn read(&mut self, p: &mut Platform) {
        let Some(w) = p.wifi.as_mut() else {
            self.available = false;
            self.enabled = false;
            return;
        };
        self.enabled = w.enabled();
        if !self.enabled {
            self.status = None;
            self.nets.clear();
            return;
        }
        match w.status() {
            Ok(s) => self.status = Some(s),
            Err(e) => self.err = Some(e.to_string()),
        }
        match w.results() {
            Ok(n) => self.nets = n,
            Err(e) => self.err = Some(e.to_string()),
        }
    }

    pub fn connected(&self) -> Option<&str> {
        let s = self.status.as_ref()?;
        (s.state == WifiState::Connected)
            .then(|| s.ssid.as_deref())
            .flatten()
    }

    /// For the Settings tab: the network name, "On" or "Off".
    pub fn summary(&self) -> String {
        if !self.enabled {
            "Off".into()
        } else {
            self.connected()
                .map(str::to_string)
                .unwrap_or_else(|| "On".into())
        }
    }

    pub fn status_line(&self) -> String {
        if let Some((b, _)) = self.busy {
            if self.status.as_ref().is_some_and(|s| s.state == WifiState::GettingAddress) {
                return "Connected, getting address\u{2026}".into();
            }
            return b.text().into();
        }
        if let Some(e) = &self.err {
            return format!("Failed: {e}");
        }
        let Some(s) = &self.status else {
            return "Not connected".into();
        };
        match &s.state {
            WifiState::Off => "Off".into(),
            WifiState::Disconnected => "Not connected".into(),
            WifiState::Scanning => "Scanning\u{2026}".into(),
            WifiState::Connecting => "Connecting\u{2026}".into(),
            WifiState::GettingAddress => "Connected, getting address\u{2026}".into(),
            WifiState::Connected => format!(
                "Connected to {} \u{b7} {}",
                s.ssid.as_deref().unwrap_or("?"),
                s.ip.as_deref().unwrap_or("no address yet")
            ),
            WifiState::Failed(e) => format!("Failed: {e}"),
        }
    }
}

fn sync_icon(app: &mut App) {
    app.wifi_on = app.settings.wifi.connected().is_some();
}

/// Reload and tell the status bar.
pub fn reload(app: &mut App, p: &mut Platform) {
    app.settings.wifi.reload(p);
    sync_icon(app);
}

pub fn open_password(app: &mut App, ssid: String) {
    let m = &mut app.settings.wifi;
    m.pw.clear();
    m.masked = true;
    m.kb = KeyboardState::default();
    m.pw_err = None;
    app.push(Screen::Setting(Page::WifiPassword(ssid)));
}

/// Back out of the current page, then refresh the list.
fn back(app: &mut App, p: &mut Platform) -> Change {
    let c = app.update(AppMsg::Back);
    reload(app, p);
    c
}

fn connect(app: &mut App, p: &mut Platform, ssid: &str, psk: Option<&str>) {
    let r = p
        .wifi
        .as_mut()
        .map(|w| w.connect(ssid, psk).and_then(|_| w.status()));
    match r {
        Some(Ok(s)) => {
            if s.state != WifiState::Connected {
                start(app, Busy::Connecting);
            }
            app.settings.wifi.status = Some(s);
            app.settings.wifi.err = None;
        }
        Some(Err(e)) => app.settings.wifi.err = Some(e.to_string()),
        None => app.settings.wifi.err = Some("No Wi-Fi on this device".into()),
    }
    if let Some(w) = p.wifi.as_mut() {
        if let Ok(n) = w.results() {
            app.settings.wifi.nets = n;
        }
    }
    sync_icon(app);
}

fn start(app: &mut App, b: Busy) {
    app.settings.wifi.busy = Some((b, Instant::now() + b.limit()));
}

/// Switch the radio (Settings, quick settings, airplane mode). On: start a scan as
/// soon as it is up. Errors (the eros script's message) are shown on the Wi-Fi page.
pub fn set_enabled(app: &mut App, p: &mut Platform, on: bool) {
    if on && app.quick.airplane {
        app.settings.wifi.err = Some("Airplane mode is on: turn it off to use Wi-Fi".into());
        return;
    }
    let r = p.wifi.as_mut().map(|w| w.set_enabled(on));
    // Airplane mode switching the radio off is not the user's own choice: keep that saved.
    if !app.quick.airplane && r.as_ref().is_some_and(Result::is_ok) {
        app.prefs.set("wifi.on", on);
    }
    reload(app, p);
    app.settings.wifi.busy = None;
    match r {
        Some(Err(e)) => app.settings.wifi.err = Some(e.to_string()),
        Some(Ok(())) if on => {
            // The radio may report itself enabled only a moment later.
            app.settings.wifi.enabled = true;
            if let Some(w) = p.wifi.as_mut() {
                if let Err(e) = w.scan() {
                    app.settings.wifi.err = Some(e.to_string());
                }
            }
            start(app, Busy::TurningOn);
        }
        Some(Ok(())) => {
            app.settings.wifi.enabled = false;
            app.settings.wifi.nets.clear();
            app.settings.wifi.status = None;
        }
        None => app.settings.wifi.err = Some("No Wi-Fi on this device".into()),
    }
    app.page = 0;
    sync_icon(app);
}

/// How often `poll` re-reads the status from the platform.
pub const POLL: Duration = Duration::from_secs(30);

/// Re-read the Wi-Fi status (and the Developer page's address) from the platform, for when
/// it changed behind Rosie's back (the radio came up outside Rosie, a resume from sleep).
/// `true` when something shown changed.
pub fn refresh_status(app: &mut App, p: &mut Platform) -> bool {
    let before = (app.settings.wifi.status.clone(), app.settings.wifi.enabled, app.wifi_on, app.settings.dev.ip.clone());
    app.settings.wifi.read(p);
    sync_icon(app);
    app.settings.dev.ip = app.settings.wifi.status.as_ref().and_then(|s| s.ip.clone());
    app.settings.wifi.polled = Some(Instant::now());
    before != (app.settings.wifi.status.clone(), app.settings.wifi.enabled, app.wifi_on, app.settings.dev.ip.clone())
}

/// Every `POLL` (cheap status read): `true` when the screen should be redrawn.
pub fn poll(app: &mut App, p: &mut Platform) -> bool {
    let m = &app.settings.wifi;
    if m.busy.is_some() || m.polled.is_some_and(|t| t.elapsed() < POLL) {
        return false;
    }
    refresh_status(app, p)
}

/// How often a missing Wi-Fi interface is looked for, and for how long after start.
pub const PROBE: Duration = Duration::from_secs(5);
pub const PROBE_WINDOW: Duration = Duration::from_secs(120);

/// Start the probe window (Wi-Fi missing at start).
pub fn start_probe(app: &mut App, p: &Platform) {
    if p.wifi.is_none() && p.wifi_probe.is_some() {
        app.settings.wifi.probe_until = Some(Instant::now() + PROBE_WINDOW);
    }
}

/// The idle loop should wake every `PROBE` to look for the interface.
pub fn wants_probe(app: &App) -> bool {
    let m = &app.settings.wifi;
    !m.available && m.probe_until.is_some_and(|t| Instant::now() < t)
}

/// Look for the interface now (once per `PROBE` at most when `force` is false).
/// When it appears, set Wi-Fi up as at start. `true` when the screen should be redrawn.
pub fn detect(app: &mut App, p: &mut Platform, force: bool) -> bool {
    if p.wifi.is_some() || app.settings.wifi.available {
        return false;
    }
    if !force && app.settings.wifi.probed.is_some_and(|t| t.elapsed() < PROBE) {
        return false;
    }
    app.settings.wifi.probed = Some(Instant::now());
    let Some(w) = p.wifi_probe.as_mut().and_then(|f| f()) else { return false };
    p.wifi = Some(w);
    app.settings.wifi.available = true;
    app.settings.wifi.probe_until = None;
    super::apply_saved(app, p);
    crate::quick::start(app, p);
    reload(app, p);
    true
}

/// Periodic part of `detect`: only inside the start window.
pub fn probe_tick(app: &mut App, p: &mut Platform) -> bool {
    wants_probe(app) && detect(app, p, false)
}

/// The supplicant is joining a network (not yet Connected or Failed).
fn joining(s: &Option<WifiState>) -> bool {
    matches!(s, Some(WifiState::Connecting) | Some(WifiState::GettingAddress))
}

/// Wake-up interval while a switch-on or join is in progress.
pub const FAST: Duration = Duration::from_millis(700);

/// Something is in progress (`tick` wanted).
pub fn busy(app: &App) -> bool {
    app.settings.wifi.busy.is_some()
}

/// While busy: read status and results again; stop when done or out of time.
/// `true` when the screen should be redrawn.
pub fn tick(app: &mut App, p: &mut Platform) -> bool {
    let Some((b, until)) = app.settings.wifi.busy else { return false };
    let before = (app.settings.wifi.status.clone(), app.settings.wifi.nets.clone(), app.settings.wifi.enabled, app.wifi_on);
    let was_enabled = app.settings.wifi.enabled;
    app.settings.wifi.read(p);
    if b == Busy::TurningOn && !app.settings.wifi.enabled && was_enabled && Instant::now() < until {
        // Not up yet: keep showing it as on.
        app.settings.wifi.enabled = true;
    }
    let m = &app.settings.wifi;
    let state = m.status.as_ref().map(|s| s.state.clone());
    let done = match b {
        Busy::TurningOn => m.enabled && !m.nets.is_empty() && !joining(&state) && state != Some(WifiState::Scanning),
        Busy::Scanning => !m.nets.is_empty() && state != Some(WifiState::Scanning),
        Busy::Connecting => matches!(state, Some(WifiState::Connected) | Some(WifiState::Failed(_))),
    };
    if done || Instant::now() >= until {
        app.settings.wifi.busy = None;
        // A join still in progress (after switch-on or a scan): keep re-polling it, bounded.
        if done && b != Busy::Connecting && joining(&state) {
            start(app, Busy::Connecting);
        }
        if !done && b == Busy::TurningOn && !app.settings.wifi.enabled {
            app.settings.wifi.err = Some("The Wi-Fi did not come up".into());
        }
    }
    sync_icon(app);
    let after = (app.settings.wifi.status.clone(), app.settings.wifi.nets.clone(), app.settings.wifi.enabled, app.wifi_on);
    before != after || app.settings.wifi.busy.is_none()
}

pub fn update(app: &mut App, p: &mut Platform, msg: Msg) -> io::Result<Change> {
    match msg {
        Msg::Toggle => {
            let on = !app.settings.wifi.enabled;
            set_enabled(app, p, on);
            Ok(Change::Content)
        }
        Msg::Scan => {
            let r = p.wifi.as_mut().map(|w| w.scan());
            reload(app, p);
            match r {
                Some(Err(e)) => app.settings.wifi.err = Some(e.to_string()),
                Some(Ok(())) => start(app, Busy::Scanning),
                None => {}
            }
            app.page = 0;
            Ok(Change::Content)
        }
        Msg::Refresh => {
            reload(app, p);
            Ok(Change::Content)
        }
        Msg::Tap(ssid) => {
            let m = &app.settings.wifi;
            let net = m.nets.iter().find(|n| n.ssid == ssid).cloned();
            if m.connected() == Some(ssid.as_str()) {
                app.push(Screen::Setting(Page::WifiNetwork(ssid)));
                return Ok(Change::Screen);
            }
            match net {
                Some(n) if n.secured && !n.saved => {
                    open_password(app, ssid);
                    Ok(Change::Screen)
                }
                _ => {
                    connect(app, p, &ssid, None);
                    Ok(Change::Content)
                }
            }
        }
        Msg::Detail(ssid) => {
            app.push(Screen::Setting(Page::WifiNetwork(ssid)));
            Ok(Change::Screen)
        }
        Msg::Key(k) => {
            let Screen::Setting(Page::WifiPassword(ssid)) = app.screen.clone() else {
                return Ok(Change::Content);
            };
            let m = &mut app.settings.wifi;
            m.pw_err = None;
            match m.kb.apply(k, &mut m.pw) {
                Some(KeyPress::Enter) => return update(app, p, Msg::Connect(ssid)),
                _ => Ok(Change::Content),
            }
        }
        Msg::ToggleMask => {
            app.settings.wifi.masked = !app.settings.wifi.masked;
            Ok(Change::Content)
        }
        Msg::Connect(ssid) => {
            let pw = app.settings.wifi.pw.clone();
            if pw.is_empty() {
                app.settings.wifi.pw_err = Some("Enter the password first".into());
                return Ok(Change::Content);
            }
            connect(app, p, &ssid, Some(&pw));
            let failed = match app.settings.wifi.status.as_ref().map(|s| s.state.clone()) {
                Some(WifiState::Failed(e)) => Some(e),
                _ => app.settings.wifi.err.clone(),
            };
            match failed {
                Some(e) => {
                    app.settings.wifi.pw_err = Some(e);
                    Ok(Change::Content)
                }
                None => {
                    app.settings.wifi.pw.clear();
                    Ok(back(app, p))
                }
            }
        }
        Msg::Forget(ssid) => {
            let r = p.wifi.as_mut().map(|w| w.forget(&ssid));
            let c = back(app, p);
            if let Some(Err(e)) = r {
                app.settings.wifi.err = Some(e.to_string());
            }
            Ok(c)
        }
        Msg::Disconnect => {
            let r = p.wifi.as_mut().map(|w| w.disconnect());
            let c = back(app, p);
            if let Some(Err(e)) = r {
                app.settings.wifi.err = Some(e.to_string());
            }
            Ok(c)
        }
    }
}

// ---------------------------------------------------------------- views

fn w(m: Msg) -> AppMsg {
    set(SMsg::Wifi(m))
}

fn net_row(m: &Model, n: &WifiNetwork, last: bool) -> E {
    let connected = m.connected() == Some(n.ssid.as_str());
    let sub = if connected {
        "Connected"
    } else if n.saved {
        "Saved"
    } else if n.secured {
        "Secured"
    } else {
        "Open"
    };
    let mut items: Vec<E> = vec![];
    if n.secured {
        items.push(lock().el());
    }
    items.push(bars(n.signal).el());
    if connected {
        items.push(icon(Icon::Check).size(32).el());
    }
    let mut r = list_row(n.ssid.clone())
        .subtitle(sub)
        .leading(icon(Icon::Wifi).el())
        .trailing(Trailing::El(row(items).gap(M).el()))
        .on_tap(w(Msg::Tap(n.ssid.clone())));
    if last {
        r = r.no_divider();
    }
    tappable(r.el(), w(Msg::Tap(n.ssid.clone())))
        .on_long(w(Msg::Detail(n.ssid.clone())))
        .el()
}

pub fn view(app: &mut App) -> E {
    let m = &app.settings.wifi;
    let mut col = column(vec![
        header("Wi-Fi").back(AppMsg::Back).el(),
        gap(S as u32),
        list_row("Wi-Fi")
            .trailing(Trailing::Toggle(m.enabled))
            .on_tap(w(Msg::Toggle))
            .el(),
    ]);
    if !m.available {
        col = col.push(note("This device has no Wi-Fi.", BODY.color(INK_2)));
        let body = col.el();
        return crate::screens::frame(app, body, None, false);
    }
    let mut list = crate::screens::paged_list(app);
    if m.enabled {
        col = col.push(note(m.status_line(), BODY.color(INK_2)));
        let btns = row(vec![])
            .gap(M)
            .flex(1, secondary("Scan", w(Msg::Scan)).icon(Icon::Search).el())
            .flex(1, secondary("Refresh", w(Msg::Refresh)).el());
        col = col.push(padding((S, MARGIN, 0, MARGIN), btns.el()).el());
        list = list.section(section("Networks"), Some(section_cont("Networks")));
        if m.nets.is_empty() {
            list = list.item(note("No networks found. Tap Scan.", BODY.color(INK_2)));
        }
        let n = m.nets.len();
        list = list.items(m.nets.iter().enumerate().map(|(i, net)| net_row(m, net, i + 1 == n)));
    } else if app.quick.airplane {
        col = col.push(note("Airplane mode is on. Turn it off in the quick settings to use Wi-Fi.", BODY.color(INK_2)));
    }
    let body = col.flex(1, list.el());
    crate::screens::frame(app, body.el(), None, false)
}

pub fn password_view(app: &mut App, ssid: &str) -> E {
    let m = &app.settings.wifi;
    let eye = if m.masked { Icon::Eye } else { Icon::EyeOff };
    let field = text_field(&m.pw, "Password")
        .masked(m.masked)
        .focused(true)
        .trailing_icon(eye, w(Msg::ToggleMask));
    let err = m
        .pw_err
        .as_ref()
        .map(|e| format!("Failed: {e}"))
        .unwrap_or_default();
    let col = column(vec![
        header(format!("Join {ssid}")).back(AppMsg::Back).el(),
        gap(S as u32),
        note(format!("Enter the password for {ssid}."), BODY.color(INK_2)),
        padding((S, MARGIN, S, MARGIN), field.el()).el(),
        note(err, BODY),
    ])
    .flex(1, spacer_el())
    .push(
        keyboard(m.kb, |k| w(Msg::Key(k)))
            .enter_label("Connect")
            .el(),
    );
    crate::screens::frame(app, col.el(), None, false)
}

pub fn detail_view(app: &mut App, ssid: &str) -> E {
    let m = &app.settings.wifi;
    let net = m.nets.iter().find(|n| n.ssid == ssid);
    let connected = m.connected() == Some(ssid);
    let saved = net.is_some_and(|n| n.saved) || connected;
    let mut col = column(vec![
        header(ssid.to_string()).back(AppMsg::Back).el(),
        gap(S as u32),
    ]);
    let state = if connected {
        "Connected".to_string()
    } else if saved {
        "Saved".to_string()
    } else {
        "Not saved".to_string()
    };
    col = col.push(kv("Status", &state));
    if let Some(n) = net {
        col = col.push(kv("Signal", &format!("{} %", n.signal)));
        col = col.push(kv(
            "Security",
            if n.secured {
                "Password protected"
            } else {
                "Open"
            },
        ));
    }
    if connected {
        if let Some(ip) = m.status.as_ref().and_then(|s| s.ip.clone()) {
            col = col.push(kv("Address", &ip));
        }
    }
    col = col.push(gap(M as u32));
    if connected {
        col = col.push(
            list_row("Disconnect")
                .subtitle("Stay saved, but leave the network")
                .on_tap(w(Msg::Disconnect))
                .el(),
        );
    } else if saved {
        col = col.push(
            list_row("Connect")
                .on_tap(w(Msg::Tap(ssid.to_string())))
                .el(),
        );
    }
    if saved {
        col = col.push(
            list_row("Forget this network")
                .subtitle("Removes the saved password")
                .on_tap(w(Msg::Forget(ssid.to_string())))
                .no_divider()
                .el(),
        );
    }
    crate::screens::frame(app, col.el(), None, false)
}
