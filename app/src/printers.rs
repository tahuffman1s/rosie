//! Printers (Settings, Wi-Fi & connections, Printers): the printers that are set up, which
//! one is the default, what waits to be printed; finding one on the network or setting it
//! up by its address, and removing it. Through the system's `/usr/sbin/eros-print` (CUPS behind it, with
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
//! "Add a printer" looks for printers on the network first (`rosie_platform::mdns`), in a
//! thread that [`tick`] reads from; a tap on one fills in the page an address is typed on.
//! The system's firewall refuses the answers while it is on, so the page says so when
//! nothing was found.
//!
//! This is the setting-up only. Nothing in Rosie prints yet: the system takes PostScript
//! and raster pages, and Rosie does not make either so far.
use std::io;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::Duration;

use crate::app::{App, Msg as AppMsg, Screen};
use crate::settings::parts::*;
use crate::settings::{Msg as SMsg, Page};
use rosie_platform::mdns::Found;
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

/// How long printers on the network are looked for.
pub const FIND: Duration = Duration::from_secs(5);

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
    /// Said instead of the usual hint (a found printer that needs a driver).
    pub hint: Option<String>,
}

impl Default for Draft {
    fn default() -> Self {
        Draft { name: String::new(), addr: "ipp://".into(), model: (DRIVERLESS.into(), "Driverless".into()), focus: Field::Name, kb: Default::default(), err: None, hint: None }
    }
}

/// Looks for printers and hands over the list each time it has changed, until told to stop.
pub type Finder = fn(&mut dyn FnMut(Vec<Found>) -> bool) -> io::Result<()>;

/// What the looking thread says.
enum Heard {
    List(Vec<Found>),
    Done(Option<String>),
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
    /// The printers found on the network, in the order they answered: a row never moves
    /// under a finger.
    pub found: Vec<Found>,
    /// Why nothing could be looked for.
    pub find_err: Option<String>,
    /// What looks for them; `None` is the network.
    finder: Option<Finder>,
    finding: Option<Receiver<Heard>>,
    next_find: u64,
    /// The found printer that was tapped, for the add page to open with.
    picked: Option<Draft>,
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

    /// Printers are being looked for.
    pub fn finding(&self) -> bool {
        self.finding.is_some()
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
    /// Find page: look again.
    Find,
    /// Find page: this printer (its name on the network).
    Pick(String),
    /// Add page: the field the keys go to.
    Focus(Field),
    /// Add page: a key.
    Key(KeyPress),
    /// Add page: set the printer up.
    Add,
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
    app.printers.draft = app.printers.picked.take().unwrap_or_default();
}

/// The find page: look at once.
pub fn on_open_find(app: &mut App) {
    if !app.printers.available {
        return;
    }
    // Which ones are set up already.
    refresh(app);
    find(app);
}

fn find(app: &mut App) {
    let now = app.now_ms();
    let st = &mut app.printers;
    st.found.clear();
    st.find_err = None;
    let look: Finder = st.finder.unwrap_or(|on| rosie_platform::mdns::printers(FIND, on));
    let (tx, rx) = channel();
    let spawned = std::thread::Builder::new().name("rosie-find".into()).spawn(move || {
        // Nobody listens any more once the page looks again.
        let end = look(&mut |l| tx.send(Heard::List(l)).is_ok());
        let _ = tx.send(Heard::Done(end.err().map(|e| e.to_string())));
    });
    match spawned {
        Ok(_) => {
            st.finding = Some(rx);
            st.next_find = now + POLL_JOB.as_millis() as u64;
        }
        Err(e) => {
            st.finding = None;
            st.find_err = Some(e.to_string());
        }
    }
}

/// Take in what was found since the last look. `true`: the find page changed.
fn find_tick(app: &mut App) -> bool {
    let now = app.now_ms();
    let st = &mut app.printers;
    let Some(rx) = &st.finding else { return false };
    if now < st.next_find {
        return false;
    }
    st.next_find = now + POLL_JOB.as_millis() as u64;
    let mut changed = false;
    loop {
        match rx.try_recv() {
            Ok(Heard::List(list)) => {
                for f in list.into_iter().filter(|f| addr_error(&f.uri).is_none()) {
                    match st.found.iter_mut().find(|o| o.name == f.name) {
                        Some(old) => {
                            changed |= *old != f;
                            *old = f;
                        }
                        None => {
                            changed = true;
                            st.found.push(f);
                        }
                    }
                }
            }
            Ok(Heard::Done(err)) => {
                st.find_err = err;
                st.finding = None;
                return true;
            }
            Err(TryRecvError::Empty) => return changed,
            Err(TryRecvError::Disconnected) => {
                st.finding = None;
                return true;
            }
        }
    }
}

/// A name the system takes, made from what a printer calls itself and not `taken` yet.
pub fn name_from(text: &str, taken: &[Printer]) -> String {
    let words: Vec<&str> = text.split(|c: char| !c.is_ascii_alphanumeric() && c != '-').map(|w| w.trim_matches('-')).filter(|w| !w.is_empty()).collect();
    let mut base = words.join("_");
    // Room for a number after it.
    base.truncate(36);
    let base = match base.trim_end_matches(['_', '-']) {
        "" => "Printer",
        b => b,
    };
    // CUPS does not tell names apart by case.
    let free = |n: &str| !taken.iter().any(|p| p.name.eq_ignore_ascii_case(n));
    std::iter::once(base.to_string()).chain((2..).map(|i| format!("{base}_{i}"))).find(|n| free(n)).unwrap_or_default()
}

fn draft_from(f: &Found, taken: &[Printer]) -> Draft {
    let d = Draft { name: name_from(&f.name, taken), addr: f.uri.clone(), ..Default::default() };
    if f.driverless {
        return d;
    }
    let what = if f.model.is_empty() { &f.name } else { &f.model };
    Draft { model: (String::new(), "Choose".into()), hint: Some(format!("This printer needs a driver: tap Driver and look for {what}, or one close to it.")), ..d }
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
        Msg::Find => {
            if !app.printers.finding() {
                app.page = 0;
                find(app);
            }
        }
        Msg::Pick(name) => {
            let st = &mut app.printers;
            if let Some(f) = st.found.iter().find(|f| f.name == name) {
                st.picked = Some(draft_from(f, &st.st.printers));
                return crate::settings::update(app, p, SMsg::Open(Page::PrinterAdd));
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
            if model.is_empty() {
                app.printers.draft.err = Some("Choose the printer's driver first.".into());
                return Ok(Change::Content);
            }
            let mut cmd = Command::new(&app.printers.cmd);
            cmd.args(["add", &name, &addr, &model]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
            rosie_platform::end_with_parent(&mut cmd);
            match crate::audio::spawn_retry(&mut cmd) {
                Ok(child) => {
                    app.printers.job = Some((child, name));
                    app.printers.note = None;
                    app.printers.next_poll = 0;
                    // Back to the list, which says what is going on, past the find page.
                    app.pop();
                    if matches!(app.screen, Screen::Setting(Page::PrinterFind)) {
                        app.pop();
                    }
                    return Ok(Change::Screen);
                }
                Err(e) => app.printers.draft.err = Some(format!("Could not start: {e}")),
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
    let list = (st.available && (st.job.is_some() || page_open(app))).then_some(st.next_poll);
    let find = st.finding().then_some(st.next_find);
    let next = list.into_iter().chain(find).min()?;
    Some(Duration::from_millis(next.saturating_sub(app.now_ms())))
}

/// Collect a printer that was being set up and those found; look at the printers when due.
pub fn tick(app: &mut App, _p: &mut Platform) -> io::Result<Option<Change>> {
    let found = find_tick(app) && matches!(app.screen, Screen::Setting(Page::PrinterFind));
    Ok(list_tick(app)?.or(found.then_some(Change::Content)))
}

fn list_tick(app: &mut App) -> io::Result<Option<Change>> {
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
        col = col.push(padding((M, MARGIN, S, MARGIN), secondary("Add a printer", set(SMsg::Open(Page::PrinterFind))).el()).el());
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

/// A found printer's second line.
fn found_text(f: &Found) -> String {
    let host = f.uri.split_once("://").map_or("", |(_, r)| r).split(['/', ':']).next().unwrap_or("");
    let model = if f.model.eq_ignore_ascii_case(&f.name) { "" } else { &f.model };
    let driver = if f.driverless { "" } else { "needs a driver" };
    [model, &f.place, host, driver].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" \u{b7} ")
}

pub fn find_view(app: &mut App) -> E {
    let st = &app.printers;
    let mut rows: Vec<E> = vec![];
    for f in &st.found {
        let row = list_row(&f.name);
        rows.push(if st.st.printers.iter().any(|p| p.uri == f.uri) {
            row.subtitle("Set up already").el()
        } else {
            row.subtitle(found_text(f)).on_tap(m(Msg::Pick(f.name.clone()))).el()
        });
    }
    if st.finding() {
        rows.push(note("Looking for printers on this network\u{2026}", BODY.color(INK_2)));
    } else if let Some(e) = &st.find_err {
        rows.push(note(format!("Could not look for printers: {e}."), BODY));
    } else if st.found.is_empty() {
        rows.push(note("No printer answered. It has to be switched on and on the same network as this device.", BODY));
        if app.firewall.enabled {
            rows.push(note("The firewall is on, and it keeps printers' answers out. Switch it off while you look (Settings, Wi-Fi & connections, Firewall), or enter the address.", BODY));
        }
    }
    let finding = st.finding();
    let list = crate::screens::paged_list(app).items(rows);
    let mut col = column(vec![header("Add a printer").back(AppMsg::Back).el()]).flex(1, list.el());
    if !finding {
        col = col.push(padding((S, MARGIN, S, MARGIN), secondary("Look again", m(Msg::Find)).el()).el());
    }
    col = col.push(padding((S, MARGIN, M, MARGIN), secondary("Enter an address", set(SMsg::Open(Page::PrinterAdd))).el()).el());
    crate::screens::frame(app, col.el(), None, false)
}

pub fn add_view(app: &mut App) -> E {
    let d = &app.printers.draft;
    let field = |text: &str, hint: &str, f: Field| padding((S, MARGIN, S, MARGIN), tappable(text_field(text, hint).focused(d.focus == f).el(), m(Msg::Focus(f))).el()).el();
    let mut col = column(vec![
        header("Add a printer").back(AppMsg::Back).el(),
        field(&d.name, "Name, for example Office", Field::Name),
        field(&d.addr, "Address, for example ipp://192.168.1.20/ipp/print", Field::Addr),
        nav_row("Driver", Some(d.model.1.clone()), set(SMsg::Open(Page::PrinterModels)), true),
        note(
            d.err.clone().or_else(|| d.hint.clone().filter(|_| d.model.0.is_empty())).unwrap_or_else(|| "Most printers on the network are driverless: leave the driver as it is. The printer has to be switched on and on the same network now.".into()),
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
