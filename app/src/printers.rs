//! Printers (Settings, Wi-Fi & connections, Printers): the printers that are set up, which
//! one is the default, what waits to be printed; setting one up by its address and
//! removing it. Through the system's `/usr/sbin/eros-print` (CUPS behind it, with
//! Gutenprint's drivers; `docs/printing.md` in eros), as `crate::vpn` and `crate::audio`
//! do with theirs: Rosie runs the command ([`State::cmd`], `EROS_PRINT_CMD`) and shows
//! what it says.
//!
//! A system without the command, or whose command answers `state=absent`, has no
//! printing: no row in Settings and nothing is run. `status` is cheap while no printer is
//! set up (the system starts CUPS only once there is one).
//!
//! Setting a printer up can take long (a driverless printer is asked what it takes; one
//! that is switched off is waited for): it runs as a child that [`tick`] collects.
//! Everything else answers at once and runs in place.
//!
//! Find printers (from the add page) asks the Wi-Fi network which printers there are
//! (`crate::mdns`, on a thread that [`tick`] listens to); a tap on one fills the add page in.
//!
//! This is the setting-up only. Nothing in Rosie prints yet: the system takes PostScript
//! and raster pages, and Rosie does not make either so far.
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::Duration;

use crate::app::{App, Msg as AppMsg, Screen};
use crate::mdns::{self, Found};
use crate::settings::parts::*;
use crate::settings::{Msg as SMsg, Page};
use rosie_platform::Platform;
use rosie_ui::icons::Icon;
use rosie_ui::refresh::Change;
use rosie_ui::theme::*;
use rosie_ui::widget::*;

type E = El<AppMsg>;

/// Time between looks at a printer being set up.
pub const POLL_JOB: Duration = Duration::from_millis(300);
/// ... and at the printers and their jobs while the page is open.
pub const POLL: Duration = Duration::from_secs(5);

/// The model of a printer that says itself what it takes.
pub const DRIVERLESS: &str = "everywhere";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Printer {
    pub name: String,
    /// `idle`, `printing` or `stopped`.
    pub state: String,
    pub uri: String,
}

/// What `eros-print status` said.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// This system cannot print.
    pub absent: bool,
    pub default: Option<String>,
    pub printers: Vec<Printer>,
    /// Waiting jobs: id and printer.
    pub jobs: Vec<(String, String)>,
}

/// Which field of the add page the keys go to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Field {
    #[default]
    Name,
    Addr,
}

/// The printer being set up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub name: String,
    pub addr: String,
    /// A model id from `models`, and what the list called it.
    pub model: (String, String),
    pub focus: Field,
    pub kb: KeyboardState,
    pub err: Option<String>,
    /// The name a found printer was given here, as long as nobody typed another.
    pub suggested: String,
}

impl Default for Draft {
    fn default() -> Self {
        Draft { name: String::new(), addr: "ipp://".into(), model: (DRIVERLESS.into(), "Driverless".into()), focus: Field::Name, kb: Default::default(), err: None, suggested: String::new() }
    }
}

#[derive(Default)]
pub struct State {
    /// The system's command.
    pub cmd: PathBuf,
    /// The command exists and the system can print.
    pub available: bool,
    pub st: Status,
    /// A printer that was long-pressed: the next tap removes it.
    pub pending: Option<String>,
    pub note: Option<String>,
    pub draft: Draft,
    /// The drivers, read once: model id and description.
    pub models: Vec<(String, String)>,
    /// What is typed on the drivers page.
    pub query: String,
    pub query_kb: KeyboardState,
    /// A printer being set up, and its name.
    job: Option<(Child, String)>,
    next_poll: u64,
    /// The printers found on the network.
    pub found: Vec<Found>,
    /// Why there was no search, or what ended it.
    pub find_err: Option<String>,
    /// A search that is running.
    search: Option<Receiver<io::Result<Vec<Found>>>>,
    /// Search from and at these instead of the Wi-Fi's address and everybody (tests).
    search_at: Option<(Ipv4Addr, SocketAddr)>,
}

impl State {
    pub fn new(_p: &Platform) -> State {
        let cmd = PathBuf::from(std::env::var("EROS_PRINT_CMD").unwrap_or_else(|_| "/usr/sbin/eros-print".into()));
        State { available: cmd.is_file(), cmd, ..Default::default() }
    }

    /// The name of a printer being set up.
    pub fn adding(&self) -> Option<&str> {
        self.job.as_ref().map(|(_, n)| n.as_str())
    }

    /// The network is being asked for printers.
    pub fn searching(&self) -> bool {
        self.search.is_some()
    }

    fn run(&self, args: &[&str]) -> io::Result<(bool, String, String)> {
        let mut cmd = Command::new(&self.cmd);
        cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let out = crate::audio::spawn_retry(&mut cmd)?.wait_with_output()?;
        Ok((out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Msg {
    /// A printer's row: make it the default; after a long press, remove it.
    Tap(String),
    /// A long press on a printer: ask before removing.
    Ask(String),
    /// A waiting job's row: cancel it.
    Cancel(String),
    /// Add page: the field the keys go to.
    Focus(Field),
    /// Add page: a key.
    Key(KeyPress),
    /// Add page: set the printer up.
    Add,
    /// Find page: search again.
    Search,
    /// Find page: use the printer at this address.
    Use(String),
    /// Drivers page: a key for the search field.
    QueryKey(KeyPress),
    /// Drivers page: this model (its id).
    Model(String),
}

fn m(x: Msg) -> AppMsg {
    set(SMsg::Printers(x))
}

/// A key for the focused field (`crate::hwkeys`).
pub(crate) fn key(app: &App, k: KeyPress) -> AppMsg {
    if matches!(app.screen, Screen::Setting(Page::PrinterModels)) {
        m(Msg::QueryKey(k))
    } else {
        m(Msg::Key(k))
    }
}

/// `eros-print status` as it prints it. Lines it does not know are ignored.
pub fn parse_status(text: &str) -> Status {
    let mut s = Status::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        match k.trim() {
            "state" => s.absent = v.trim() == "absent",
            "default" if !v.trim().is_empty() => s.default = Some(v.trim().to_string()),
            "printer" => {
                let mut f = v.splitn(3, '\t');
                if let (Some(name), Some(state), Some(uri)) = (f.next(), f.next(), f.next()) {
                    if name_error(name.trim()).is_none() {
                        s.printers.push(Printer { name: name.trim().into(), state: state.trim().into(), uri: uri.trim().into() });
                    }
                }
            }
            "job" => {
                if let Some((id, printer)) = v.split_once('\t') {
                    if !id.trim().is_empty() {
                        s.jobs.push((id.trim().into(), printer.trim().into()));
                    }
                }
            }
            _ => {}
        }
    }
    s.printers.sort_by_key(|p| p.name.to_lowercase());
    s
}

/// What is wrong with a printer's name, as the system would say it.
pub fn name_error(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        Some("Give the printer a name.")
    } else if name.chars().count() > 40 {
        Some("The name can be 40 letters at most.")
    } else if name.starts_with('-') || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        Some("The name can have letters, digits, _ and - only (no spaces).")
    } else {
        None
    }
}

/// What is wrong with a printer's address.
pub fn addr_error(addr: &str) -> Option<&'static str> {
    let rest = ["ipp://", "http://", "socket://", "lpd://"].iter().find_map(|s| addr.strip_prefix(s));
    match rest {
        None => Some("The address starts with ipp://, http://, socket:// or lpd://."),
        Some("") => Some("Type the printer's address, for example ipp://192.168.1.20/ipp/print."),
        Some(_) if !addr.chars().all(|c| c.is_ascii_alphanumeric() || ":/._~%?=&@+-".contains(c)) => Some("That address has a character an address cannot have."),
        Some(_) => None,
    }
}

/// The command's complaint, without its own name in front.
fn complaint(stderr: &str) -> String {
    let line = stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("it did not say why");
    line.trim().trim_start_matches("eros-print:").trim().to_string()
}

/// Read the printers and jobs from the system. `true`: something changed.
pub fn refresh(app: &mut App) -> bool {
    if !app.printers.available {
        return false;
    }
    let now = match app.printers.run(&["status"]) {
        Ok((true, out, _)) => parse_status(&out),
        Ok((false, _, err)) => {
            eprintln!("rosie: printers: status: {}", complaint(&err));
            Status::default()
        }
        Err(e) => {
            eprintln!("rosie: printers: {}: {e}", app.printers.cmd.display());
            Status::default()
        }
    };
    let changed = now != app.printers.st;
    app.printers.st = now;
    changed
}

/// Once before the first redraw.
pub fn start(app: &mut App, _p: &mut Platform) {
    refresh(app);
    // An image without CUPS (it does not change while Rosie runs): no printing.
    if app.printers.st.absent {
        app.printers.available = false;
        app.printers.st = Status::default();
    }
}

fn page_open(app: &App) -> bool {
    matches!(app.screen, Screen::Setting(Page::Printers))
}

pub fn on_open(app: &mut App) {
    app.printers.note = None;
    app.printers.pending = None;
    refresh(app);
    app.printers.next_poll = app.now_ms() + POLL.as_millis() as u64;
}

pub fn on_open_add(app: &mut App) {
    app.printers.draft = Draft::default();
}

/// The drivers page: the list is read once (it is long, and the same until an update).
pub fn on_open_models(app: &mut App) {
    app.printers.query.clear();
    app.printers.query_kb = Default::default();
    app.page = 0;
    if app.printers.available && app.printers.models.is_empty() {
        if let Ok((true, out, _)) = app.printers.run(&["models"]) {
            app.printers.models = out.lines().filter_map(|l| l.split_once('\t')).map(|(id, text)| (id.trim().to_string(), text.trim().to_string())).filter(|(id, _)| !id.is_empty() && id != DRIVERLESS).collect();
        }
    }
}

/// The find page: search at once.
pub fn on_open_find(app: &mut App, p: &mut Platform) {
    app.page = 0;
    search(app, p);
}

/// Ask the network for printers, unless that is going on already.
fn search(app: &mut App, p: &mut Platform) {
    if !app.printers.available || app.printers.searching() {
        return;
    }
    app.printers.found.clear();
    app.printers.find_err = None;
    let (from, to) = match app.printers.search_at {
        Some(at) => at,
        None => {
            crate::settings::wifi::refresh_status(app, p);
            let wifi = &app.settings.wifi;
            // By the Wi-Fi's own address: a VPN or the USB link may be the usual way out.
            let ip = wifi.connected().and(wifi.status.as_ref()).and_then(|s| s.ip.as_deref()).and_then(|ip| ip.split('/').next()?.trim().parse().ok());
            match ip {
                Some(ip) => (ip, mdns::GROUP),
                None => {
                    app.printers.find_err = Some("Wi-Fi is not connected. Connect to the network the printer is on, then search again.".into());
                    return;
                }
            }
        }
    };
    // "Nothing found" says so when the firewall may be why.
    crate::firewall::refresh(app);
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        if let Err(e) = mdns::search(from, to, &tx) {
            let _ = tx.send(Err(e));
        }
    });
    app.printers.search = Some(rx);
}

/// Take what the search has found. `true`: the find page shows something else now.
fn collect(app: &mut App) -> bool {
    let st = &mut app.printers;
    let Some(rx) = &st.search else { return false };
    let (mut changed, mut over) = (false, false);
    loop {
        match rx.try_recv() {
            Ok(Ok(mut found)) => {
                // Only what the add page would take.
                found.retain(|f| addr_error(&f.addr).is_none());
                changed |= found != st.found;
                st.found = found;
            }
            Ok(Err(e)) => st.find_err = Some(format!("Could not search: {e}")),
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => {
                over = true;
                break;
            }
        }
    }
    if over {
        st.search = None;
    }
    changed || over
}

/// A name the system takes, from what a printer calls itself, that no printer here has.
fn suggest(called: &str, taken: &[Printer]) -> String {
    let mut name = String::new();
    for c in called.chars() {
        if c.is_ascii_alphanumeric() || c == '-' {
            name.push(c);
        } else if !name.ends_with('_') {
            name.push('_');
        }
    }
    let name: String = name.trim_matches(['_', '-']).chars().take(36).collect();
    let name = match name.trim_end_matches(['_', '-']) {
        "" => "Printer",
        n => n,
    };
    let free = |n: &String| !taken.iter().any(|p| p.name.eq_ignore_ascii_case(n));
    std::iter::once(name.to_string()).chain((2..).map(|i| format!("{name}_{i}"))).find(free).unwrap_or_default()
}

fn quick(app: &mut App, args: &[&str], what: &str) {
    app.printers.note = match app.printers.run(args) {
        Ok((true, _, _)) => None,
        Ok((false, _, err)) => Some(format!("Could not {what}: {}", complaint(&err))),
        Err(e) => Some(format!("Could not {what}: {e}")),
    };
    refresh(app);
}

pub fn update(app: &mut App, p: &mut Platform, msg: Msg) -> io::Result<Change> {
    if !app.printers.available {
        return Ok(Change::Content);
    }
    match msg {
        Msg::Tap(name) => {
            // A name from the list shown, never anything else.
            if !app.printers.st.printers.iter().any(|p| p.name == name) {
                return Ok(Change::Content);
            }
            if app.printers.pending.take().as_deref() == Some(&name) {
                quick(app, &["remove", &name], &format!("remove {name}"));
            } else if app.printers.st.default.as_deref() != Some(&name) {
                quick(app, &["default", &name], &format!("make {name} the default"));
            }
        }
        Msg::Ask(name) => {
            if app.printers.st.printers.iter().any(|p| p.name == name) {
                app.printers.pending = Some(name);
            }
        }
        Msg::Cancel(id) => {
            app.printers.pending = None;
            if app.printers.st.jobs.iter().any(|(j, _)| *j == id) {
                quick(app, &["cancel", &id], "cancel it");
            }
        }
        Msg::Focus(f) => app.printers.draft.focus = f,
        Msg::Key(k) => {
            let d = &mut app.printers.draft;
            d.err = None;
            let text = match d.focus {
                Field::Name => &mut d.name,
                Field::Addr => &mut d.addr,
            };
            if let Some(KeyPress::Enter) = d.kb.apply(k, text) {
                match d.focus {
                    Field::Name => d.focus = Field::Addr,
                    Field::Addr => return update(app, p, Msg::Add),
                }
            }
        }
        Msg::Add => {
            if app.printers.job.is_some() {
                return Ok(Change::Content);
            }
            let d = &mut app.printers.draft;
            let (name, addr) = (d.name.trim().to_string(), d.addr.trim().to_string());
            if let Some(e) = name_error(&name).or_else(|| addr_error(&addr)) {
                d.err = Some(e.to_string());
                return Ok(Change::Content);
            }
            if app.printers.st.printers.iter().any(|p| p.name == name) {
                app.printers.draft.err = Some(format!("There is a printer called {name} already."));
                return Ok(Change::Content);
            }
            let model = app.printers.draft.model.0.clone();
            let mut cmd = Command::new(&app.printers.cmd);
            cmd.args(["add", &name, &addr, &model]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
            rosie_platform::end_with_parent(&mut cmd);
            match crate::audio::spawn_retry(&mut cmd) {
                Ok(child) => {
                    app.printers.job = Some((child, name));
                    app.printers.note = None;
                    app.printers.next_poll = 0;
                    // Back to the list, which says what is going on.
                    return app.dispatch(p, AppMsg::Back).map(|_| Change::Screen);
                }
                Err(e) => app.printers.draft.err = Some(format!("Could not start: {e}")),
            }
        }
        Msg::Search => {
            app.page = 0;
            search(app, p);
        }
        Msg::Use(addr) => {
            let st = &mut app.printers;
            // A printer from the list, never anything else.
            if let Some(f) = st.found.iter().find(|f| f.addr == addr) {
                let d = &mut st.draft;
                if d.name.is_empty() || d.name == d.suggested {
                    d.name = suggest(&f.name, &st.st.printers);
                    d.suggested = d.name.clone();
                }
                d.addr = addr;
                d.model = Draft::default().model;
                d.focus = Field::Name;
                d.err = (!f.driverless).then(|| "This printer needs a driver: choose its model under Driver.".into());
                return app.dispatch(p, AppMsg::Back).map(|_| Change::Screen);
            }
        }
        Msg::QueryKey(k) => {
            let st = &mut app.printers;
            st.query_kb.apply(k, &mut st.query);
            app.page = 0;
        }
        Msg::Model(id) => {
            let label = if id == DRIVERLESS { Some("Driverless".to_string()) } else { app.printers.models.iter().find(|(m, _)| *m == id).map(|(_, t)| short(t)) };
            // A model from the list, never anything else.
            if let Some(label) = label {
                app.printers.draft.model = (id, label);
                return app.dispatch(p, AppMsg::Back).map(|_| Change::Screen);
            }
        }
    }
    Ok(Change::Content)
}

/// For `App::run`: time to the next look; `None` when there is nothing to watch.
pub fn poll_timeout(app: &App) -> Option<Duration> {
    let st = &app.printers;
    if st.searching() {
        return Some(POLL_JOB);
    }
    (st.available && (st.job.is_some() || page_open(app))).then(|| Duration::from_millis(st.next_poll.saturating_sub(app.now_ms())))
}

/// Collect a printer that was being set up; look at the printers when due.
pub fn tick(app: &mut App, _p: &mut Platform) -> io::Result<Option<Change>> {
    if collect(app) && matches!(app.screen, Screen::Setting(Page::PrinterFind)) {
        return Ok(Some(Change::Content));
    }
    if !app.printers.available || (app.printers.job.is_none() && !page_open(app)) {
        return Ok(None);
    }
    let now = app.now_ms();
    if now < app.printers.next_poll {
        return Ok(None);
    }
    let mut finished = false;
    if let Some((mut child, name)) = app.printers.job.take() {
        match child.try_wait() {
            Ok(None) => {
                app.printers.job = Some((child, name));
                app.printers.next_poll = now + POLL_JOB.as_millis() as u64;
                return Ok(None);
            }
            Ok(Some(status)) => {
                finished = true;
                if !status.success() {
                    let mut err = String::new();
                    if let Some(mut e) = child.stderr.take() {
                        let _ = io::Read::read_to_string(&mut e, &mut err);
                    }
                    app.printers.note = Some(format!("{name} was not set up: {}", complaint(&err).trim_start_matches("the printer was not set up:").trim()));
                }
            }
            Err(e) => {
                finished = true;
                app.printers.note = Some(format!("{name} was not set up: {e}"));
            }
        }
    }
    app.printers.next_poll = now + POLL.as_millis() as u64;
    let changed = refresh(app);
    Ok(((finished || changed) && page_open(app)).then_some(Change::Content))
}

// ------------------------------------------------------------------ views

/// "Epson ET-2750" from "Epson ET-2750 - CUPS+Gutenprint v5.3.4".
fn short(text: &str) -> String {
    text.split(" - CUPS+Gutenprint").next().unwrap_or(text).trim().to_string()
}

/// What the row in Wi-Fi & connections shows on the right.
pub fn row_value(st: &State) -> String {
    match (&st.st.default, st.st.printers.len()) {
        (_, 0) => "None".into(),
        (Some(d), _) => d.clone(),
        (None, n) => n.to_string(),
    }
}

/// The row in Wi-Fi & connections; none where the system cannot print.
pub fn settings_row(app: &App) -> Option<E> {
    app.printers.available.then(|| nav_row("Printers", Some(row_value(&app.printers)), set(SMsg::Open(Page::Printers)), false))
}

fn state_text(state: &str) -> &'static str {
    match state {
        "idle" => "Ready",
        "printing" => "Printing",
        _ => "Stopped",
    }
}

pub fn view(app: &mut App) -> E {
    let st = &app.printers;
    let mut col = column(vec![header("Printers").back(AppMsg::Back).el()]);
    if !st.available {
        col = col.push(note("This system cannot print.", BODY.color(INK_2)));
        return crate::screens::frame(app, col.el(), None, false);
    }
    if st.st.printers.is_empty() && st.adding().is_none() {
        col = col.push(note("No printer is set up.", BODY.color(INK_2)));
    }
    for p in &st.st.printers {
        let is_default = st.st.default.as_deref() == Some(&p.name);
        let mut row = list_row(&p.name).on_tap(m(Msg::Tap(p.name.clone()))).on_long(m(Msg::Ask(p.name.clone())));
        row = if st.pending.as_deref() == Some(&p.name) {
            row.subtitle("Tap again to remove this printer").trailing(Trailing::Text("Remove".into()))
        } else {
            let row = row.subtitle(format!("{} \u{b7} {}", state_text(&p.state), p.uri));
            if is_default {
                row.trailing(Trailing::El(icon(Icon::Check).size(32).el()))
            } else {
                row
            }
        };
        col = col.push(row.el());
    }
    if let Some(name) = st.adding() {
        col = col.push(list_row(name).subtitle("Setting it up\u{2026} a printer that is off is waited for").el());
    } else {
        col = col.push(padding((M, MARGIN, S, MARGIN), secondary("Add a printer", set(SMsg::Open(Page::PrinterAdd))).el()).el());
    }
    if let Some(n) = &st.note {
        col = col.push(note(n.clone(), BODY));
    }
    if !st.st.jobs.is_empty() {
        col = col.push(section("Waiting to print"));
        for (id, printer) in &st.st.jobs {
            col = col.push(list_row(id).subtitle(format!("On {printer} \u{b7} tap to cancel")).on_tap(m(Msg::Cancel(id.clone()))).el());
        }
    }
    if !st.st.printers.is_empty() {
        col = col.push(note("The ticked printer is the default. Tap another to make it the default; hold one to remove it.", CAPTION.color(INK_2)));
    }
    crate::screens::frame(app, col.el(), None, false)
}

pub fn add_view(app: &mut App) -> E {
    let d = &app.printers.draft;
    let field = |text: &str, hint: &str, f: Field| padding((S, MARGIN, S, MARGIN), tappable(text_field(text, hint).focused(d.focus == f).el(), m(Msg::Focus(f))).el()).el();
    let mut col = column(vec![
        header("Add a printer").back(AppMsg::Back).el(),
        nav_row("Find printers on the network", None, set(SMsg::Open(Page::PrinterFind)), true),
        field(&d.name, "Name, for example Office", Field::Name),
        field(&d.addr, "Address, for example ipp://192.168.1.20/ipp/print", Field::Addr),
        nav_row("Driver", Some(d.model.1.clone()), set(SMsg::Open(Page::PrinterModels)), true),
        note(
            d.err.clone().unwrap_or_else(|| "Most printers on the network are driverless: leave the driver as it is. The printer has to be switched on and on the same network now.".into()),
            if d.err.is_some() { BODY } else { CAPTION.color(INK_2) },
        ),
        padding((S, MARGIN, S, MARGIN), primary("Add printer", m(Msg::Add)).el()).el(),
    ])
    .flex(1, spacer_el());
    if crate::hwkeys::osk(app) {
        col = col.push(keyboard(d.kb, |k| m(Msg::Key(k))).enter_label(if d.focus == Field::Name { "Next" } else { "Add" }).el());
    }
    crate::screens::frame(app, col.el(), None, false)
}

pub fn find_view(app: &mut App) -> E {
    let st = &app.printers;
    let mut rows: Vec<E> = vec![];
    for f in &st.found {
        let mut about = vec![f.host.to_string()];
        if !f.place.is_empty() {
            about.push(f.place.clone());
        }
        if st.st.printers.iter().any(|p| p.uri == f.addr) {
            about.push("set up already".into());
        } else if !f.driverless {
            about.push("needs a driver".into());
        }
        rows.push(list_row(&f.name).subtitle(about.join(" \u{b7} ")).on_tap(m(Msg::Use(f.addr.clone()))).el());
    }
    if let Some(e) = &st.find_err {
        rows.push(note(e.clone(), BODY));
    } else if st.searching() {
        rows.push(note("Searching\u{2026}", BODY.color(INK_2)));
    } else if st.found.is_empty() {
        rows.push(note("No printer answered. It has to be switched on and on the same Wi-Fi network; some guest networks keep devices apart.", BODY.color(INK_2)));
        if app.firewall.enabled {
            rows.push(note("The firewall is on and may keep the answers out: switch it off for the search.", BODY.color(INK_2)));
        }
    }
    let again = !st.searching();
    let list = crate::screens::paged_list(app).items(rows);
    let mut body = column(vec![header("Find printers").back(AppMsg::Back).el()]).flex(1, list.el());
    if again {
        body = body.push(padding((S, MARGIN, M, MARGIN), secondary("Search again", m(Msg::Search)).el()).el());
    }
    crate::screens::frame(app, body.el(), None, false)
}

/// The models whose description has every word typed.
pub fn matching<'a>(models: &'a [(String, String)], query: &str) -> Vec<&'a (String, String)> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    models.iter().filter(|(_, text)| words.iter().all(|w| text.to_lowercase().contains(w))).collect()
}

pub fn models_view(app: &mut App) -> E {
    let st = &app.printers;
    let top = column(vec![
        header("Driver").back(AppMsg::Back).el(),
        padding((S, MARGIN, S, MARGIN), text_field(&st.query, "Make or model, for example Epson ET").focused(true).el()).el(),
    ]);
    let mut rows: Vec<E> = vec![];
    if st.query.trim().is_empty() {
        rows.push(list_row("Driverless").subtitle("For printers that say themselves what they take (IPP Everywhere, AirPrint)").on_tap(m(Msg::Model(DRIVERLESS.into()))).el());
    }
    let found = matching(&st.models, &st.query);
    for (id, text) in &found {
        rows.push(list_row(short(text)).on_tap(m(Msg::Model(id.clone()))).el());
    }
    if found.is_empty() && !st.query.trim().is_empty() {
        rows.push(note("No driver with that name. Try fewer letters, or Driverless.", BODY.color(INK_2)));
    }
    let kb = st.query_kb;
    let list = crate::screens::paged_list(app).items(rows);
    let mut body = top.flex(1, list.el());
    if crate::hwkeys::osk(app) {
        body = body.push(keyboard(kb, |k| m(Msg::QueryKey(k))).enter_label("Done").el());
    }
    crate::screens::frame(app, body.el(), None, false)
}

#[cfg(test)]
#[path = "printers_tests.rs"]
mod tests;
