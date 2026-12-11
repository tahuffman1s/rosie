//! Firewall: the system's packet filter, through `/usr/sbin/eros-firewall` (eros 0.2.3 and
//! newer; eros repository, docs/firewall.md).
//!
//! Settings > Wi-Fi & connections > Firewall: a switch, the rules, and a page to add one.
//! While it is on, connections to the device are refused except what the "allow incoming"
//! rules let in, and connections from it are allowed except what the "block outgoing" rules
//! stop. Answers to what the device started, the USB link and Calibre's discovery are always
//! let through by the system.
//!
//! Rosie only runs the command ([`State::cmd`], `EROS_FIREWALL_CMD`) and shows what it
//! says; every call is quick, so all run in place. Where the command does not exist (the
//! simulator, an older eros) the page says so and nothing is run. A rule is removed with
//! two taps on it: the first asks, the second removes.
use std::io;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use crate::app::{App, Msg as AppMsg, Screen};
use crate::settings::parts::*;
use crate::settings::{Msg as SMsg, Page};
use rosie_platform::Platform;
use rosie_ui::refresh::Change;
use rosie_ui::theme::*;
use rosie_ui::widget::*;

type E = El<AppMsg>;

/// Ports people know by name: (port, protocol, name).
pub const COMMON: [(u16, &str, &str); 7] = [
    (22, "tcp", "SSH"),
    (80, "tcp", "Web"),
    (443, "tcp", "Secure web"),
    (8080, "tcp", "Calibre server"),
    (53, "both", "DNS"),
    (25, "tcp", "Mail sending"),
    (123, "udp", "Time (NTP)"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Dir {
    /// Allow connections to the device.
    #[default]
    In,
    /// Block connections from the device.
    Out,
}

impl Dir {
    fn word(self) -> &'static str {
        match self {
            Dir::In => "in",
            Dir::Out => "out",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Dir::In => "Allow incoming",
            Dir::Out => "Block outgoing",
        }
    }
}

/// A rule as the system lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    /// Its number in the system's list (what `del` takes).
    pub n: u32,
    pub dir: Dir,
    /// `tcp`, `udp` or `both`.
    pub proto: String,
    /// A port, a range or `any`.
    pub port: String,
    /// `any`, `lan`, or an address or range.
    pub who: String,
}

/// The rule being made on the "Add a rule" page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub dir: Dir,
    pub proto: &'static str,
    pub port: String,
    pub lan: bool,
    pub kb: KeyboardState,
    pub err: Option<String>,
}

impl Default for Draft {
    fn default() -> Self {
        Draft { dir: Dir::In, proto: "tcp", port: String::new(), lan: false, kb: KeyboardState::default(), err: None }
    }
}

#[derive(Default)]
pub struct State {
    /// The system's command.
    pub cmd: PathBuf,
    /// The command exists.
    pub available: bool,
    /// The owner's choice.
    pub enabled: bool,
    /// The rules are loaded in the kernel.
    pub active: bool,
    pub rules: Vec<Rule>,
    /// What went wrong last.
    pub note: Option<String>,
    /// The rule a first tap asked to remove.
    pub pending: Option<u32>,
    pub draft: Draft,
}

impl State {
    pub fn new(_p: &Platform) -> State {
        let cmd = PathBuf::from(std::env::var("EROS_FIREWALL_CMD").unwrap_or_else(|_| "/usr/sbin/eros-firewall".into()));
        State { available: cmd.is_file(), cmd, ..Default::default() }
    }

    fn run(&self, args: &[&str]) -> io::Result<(bool, String, String)> {
        let out = Command::new(&self.cmd).args(args).stdin(Stdio::null()).output()?;
        Ok((out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Msg {
    /// Switch the firewall on or off.
    Toggle,
    /// A tap on rule N: the first asks, the second removes it.
    Rule(u32),
    /// Add page: allow incoming / block outgoing.
    CycleDir,
    /// Add page: TCP, UDP, both.
    CycleProto,
    /// Add page: anywhere / the local network only.
    CycleWho,
    /// Add page: the next well-known port.
    CycleCommon,
    /// Add page: a key for the port field.
    Key(KeyPress),
    /// Add page: add the rule.
    Add,
}

/// One line of `eros-firewall list`: `N DIR PROTO PORT WHO`.
pub fn parse_rule(line: &str) -> Option<Rule> {
    let mut w = line.split_whitespace();
    let n = w.next()?.parse().ok()?;
    let dir = match w.next()? {
        "in" => Dir::In,
        "out" => Dir::Out,
        _ => return None,
    };
    let proto = w.next()?.to_string();
    let port = w.next()?.to_string();
    let who = w.next().unwrap_or("any").to_string();
    Some(Rule { n, dir, proto, port, who })
}

fn proto_label(p: &str) -> &'static str {
    match p {
        "tcp" => "TCP",
        "udp" => "UDP",
        _ => "TCP and UDP",
    }
}

/// The name people know a port by, if it has one.
pub fn port_name(port: &str, proto: &str) -> Option<&'static str> {
    COMMON.iter().find(|(p, pr, _)| p.to_string() == port && (*pr == proto || *pr == "both" || proto == "both")).map(|c| c.2)
}

/// A rule's row: what it does, and for whom.
pub fn rule_text(r: &Rule) -> (String, String) {
    let what = match (r.port.as_str(), port_name(&r.port, &r.proto)) {
        ("any", _) => format!("all {} ports", proto_label(&r.proto)),
        (p, Some(name)) => format!("{name} ({} {p})", proto_label(&r.proto)),
        (p, None) if p.contains('-') => format!("{} ports {p}", proto_label(&r.proto)),
        (p, None) => format!("{} port {p}", proto_label(&r.proto)),
    };
    let title = match r.dir {
        Dir::In => format!("Allow in: {what}"),
        Dir::Out => format!("Block out: {what}"),
    };
    let side = if r.dir == Dir::In { "From" } else { "To" };
    let who = match r.who.as_str() {
        "any" => format!("{side} anywhere"),
        "lan" => format!("{side} the local network only"),
        a => format!("{side} {a}"),
    };
    (title, who)
}

/// The port field's text as the system takes it, or what is wrong with it.
pub fn port_arg(text: &str) -> Result<String, &'static str> {
    let t = text.trim();
    let ok = |s: &str| s.parse::<u32>().is_ok_and(|n| (1..=65535).contains(&n)) && !s.starts_with('0');
    match t.split_once('-') {
        _ if t.is_empty() => Err("Type a port number (1 to 65535), for example 22."),
        Some((a, b)) if ok(a) && ok(b) && a.parse::<u32>().unwrap_or(0) < b.parse::<u32>().unwrap_or(0) => Ok(t.to_string()),
        None if ok(t) => Ok(t.to_string()),
        _ => Err("A port is a number from 1 to 65535, or a range like 8000-8100."),
    }
}

/// The command's complaint, without its own name in front.
fn complaint(stderr: &str) -> String {
    let line = stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("it did not say why");
    line.trim().trim_start_matches("eros-firewall:").trim().to_string()
}

/// Read the choice, the state and the rules from the system.
pub fn refresh(app: &mut App) {
    let st = &mut app.firewall;
    if !st.available {
        return;
    }
    if let Ok((true, out, _)) = st.run(&["status"]) {
        st.enabled = out.lines().any(|l| l == "enabled=on");
        st.active = out.lines().any(|l| l == "active=yes");
    }
    if let Ok((true, out, _)) = st.run(&["list"]) {
        st.rules = out.lines().filter_map(parse_rule).collect();
    }
}

/// Rosie start: for the row in Wi-Fi & connections.
pub fn start(app: &mut App, _p: &mut Platform) {
    refresh(app);
}

pub fn on_open(app: &mut App) {
    app.firewall.note = None;
    app.firewall.pending = None;
    refresh(app);
}

pub fn on_open_add(app: &mut App) {
    app.firewall.draft = Draft::default();
}

/// What the row in Wi-Fi & connections shows on the right.
pub fn row_value(st: &State) -> String {
    if !st.available {
        "Not available".into()
    } else if !st.enabled {
        "Off".into()
    } else if !st.active {
        "On, not loaded".into()
    } else {
        match st.rules.len() {
            0 => "On".into(),
            1 => "On, 1 rule".into(),
            n => format!("On, {n} rules"),
        }
    }
}

/// The row in Wi-Fi & connections.
pub fn settings_row(app: &App) -> E {
    nav_row("Firewall", Some(row_value(&app.firewall)), set(SMsg::Open(Page::Firewall)), false)
}

fn m(x: Msg) -> AppMsg {
    set(SMsg::Firewall(x))
}

/// A key for the port field (`crate::hwkeys`).
pub(crate) fn key(k: KeyPress) -> AppMsg {
    m(Msg::Key(k))
}

pub fn view(app: &mut App) -> E {
    let st = &app.firewall;
    let mut col = column(vec![header("Firewall").back(AppMsg::Back).el()]);
    if !st.available {
        col = col.push(note("The firewall needs eros 0.2.3 or newer. Update the system in Settings, Device & updates.", BODY.color(INK_2)));
        return crate::screens::frame(app, col.el(), None, false);
    }
    col = col.push(
        list_row("Firewall")
            .subtitle("Refuses connections to this device, except the rules below")
            .trailing(Trailing::Text(crate::eink::on_off(st.enabled).to_string()))
            .on_tap(m(Msg::Toggle))
            .el(),
    );
    if st.enabled && !st.active {
        col = col.push(note("It is switched on, but the system has not loaded it.", BODY));
    }
    col = col.push(section("Rules"));
    if st.rules.is_empty() {
        col = col.push(note("No rules: nothing can connect to this device.", BODY.color(INK_2)));
    }
    for r in &st.rules {
        let (title, who) = rule_text(r);
        let mut row = list_row(title).on_tap(m(Msg::Rule(r.n)));
        row = if st.pending == Some(r.n) {
            row.subtitle("Tap again to remove this rule").trailing(Trailing::Text("Remove".into()))
        } else {
            row.subtitle(who)
        };
        col = col.push(row.el());
    }
    col = col.push(padding((M, MARGIN, S, MARGIN), secondary("Add a rule", set(SMsg::Open(Page::FirewallAdd))).el()).el());
    if let Some(n) = &st.note {
        col = col.push(note(n.clone(), BODY));
    }
    col = col.push(note(
        "Always let through: answers to what this device asked for, the USB cable link, ping, and Calibre finding the device on the local network. The rules are kept while the firewall is off. Tap a rule to remove it.",
        CAPTION.color(INK_2),
    ));
    crate::screens::frame(app, col.el(), None, false)
}

pub fn add_view(app: &mut App) -> E {
    let d = &app.firewall.draft;
    let who = match (d.dir, d.lan) {
        (_, true) => "Local network only",
        (Dir::In, false) => "Anywhere",
        (Dir::Out, false) => "Anywhere",
    };
    let known = port_name(d.port.trim(), d.proto).unwrap_or("Pick");
    let choice = |title: &str, sub: &str, value: &str, msg: Msg| list_row(title).subtitle(sub).trailing(Trailing::Text(value.to_string())).on_tap(m(msg)).el();
    let mut col = column(vec![
        header("Add a rule").back(AppMsg::Back).el(),
        choice("Rule", "Let connections in, or stop them going out", d.dir.label(), Msg::CycleDir),
        choice("Protocol", "Most services use TCP", proto_label(d.proto), Msg::CycleProto),
        choice(if d.dir == Dir::In { "From" } else { "To" }, "Who the rule is for", who, Msg::CycleWho),
        choice("Well-known port", "Tap to step through SSH, Web and others", known, Msg::CycleCommon),
        padding((S, MARGIN, S, MARGIN), text_field(&d.port, "Port, for example 22 or 8000-8100").focused(true).el()).el(),
        note(d.err.clone().unwrap_or_default(), BODY),
        padding((S, MARGIN, S, MARGIN), primary("Add rule", m(Msg::Add)).el()).el(),
    ])
    .flex(1, spacer_el());
    if crate::hwkeys::osk(app) {
        col = col.push(keyboard(d.kb, |k| m(Msg::Key(k))).enter_label("Add").el());
    }
    crate::screens::frame(app, col.el(), None, false)
}

pub fn update(app: &mut App, p: &mut Platform, msg: Msg) -> io::Result<Change> {
    if !app.firewall.available {
        return Ok(Change::Content);
    }
    match msg {
        Msg::Toggle => {
            let arg = if app.firewall.enabled { "off" } else { "on" };
            app.firewall.pending = None;
            app.firewall.note = match app.firewall.run(&[arg]) {
                Ok((true, _, _)) => None,
                Ok((false, _, err)) => Some(format!("Could not switch it {arg}: {}", complaint(&err))),
                Err(e) => Some(e.to_string()),
            };
            refresh(app);
            Ok(Change::Content)
        }
        Msg::Rule(n) => {
            if app.firewall.pending != Some(n) {
                app.firewall.pending = Some(n);
                return Ok(Change::Content);
            }
            app.firewall.pending = None;
            app.firewall.note = match app.firewall.run(&["del", &n.to_string()]) {
                Ok((true, _, _)) => None,
                Ok((false, _, err)) => Some(complaint(&err)),
                Err(e) => Some(e.to_string()),
            };
            refresh(app);
            Ok(Change::Content)
        }
        Msg::CycleDir => {
            let d = &mut app.firewall.draft;
            d.dir = if d.dir == Dir::In { Dir::Out } else { Dir::In };
            Ok(Change::Content)
        }
        Msg::CycleProto => {
            let d = &mut app.firewall.draft;
            d.proto = match d.proto {
                "tcp" => "udp",
                "udp" => "both",
                _ => "tcp",
            };
            Ok(Change::Content)
        }
        Msg::CycleWho => {
            app.firewall.draft.lan = !app.firewall.draft.lan;
            Ok(Change::Content)
        }
        Msg::CycleCommon => {
            let d = &mut app.firewall.draft;
            let at = COMMON.iter().position(|c| c.0.to_string() == d.port.trim());
            let next = COMMON[at.map_or(0, |i| (i + 1) % COMMON.len())];
            d.port = next.0.to_string();
            d.proto = next.1;
            d.err = None;
            Ok(Change::Content)
        }
        Msg::Key(k) => {
            let d = &mut app.firewall.draft;
            d.err = None;
            match d.kb.apply(k, &mut d.port) {
                Some(KeyPress::Enter) => update(app, p, Msg::Add),
                _ => Ok(Change::Content),
            }
        }
        Msg::Add => {
            let d = app.firewall.draft.clone();
            let port = match port_arg(&d.port) {
                Ok(port) => port,
                Err(e) => {
                    app.firewall.draft.err = Some(e.into());
                    return Ok(Change::Content);
                }
            };
            let who = if d.lan { "lan" } else { "any" };
            match app.firewall.run(&["add", d.dir.word(), d.proto, &port, who]) {
                Ok((true, _, _)) => {
                    refresh(app);
                    app.firewall.note = None;
                    if matches!(app.screen, Screen::Setting(Page::FirewallAdd)) {
                        return app.dispatch(p, AppMsg::Back).map(|_| Change::Screen);
                    }
                    Ok(Change::Content)
                }
                Ok((false, _, err)) => {
                    app.firewall.draft.err = Some(complaint(&err));
                    Ok(Change::Content)
                }
                Err(e) => {
                    app.firewall.draft.err = Some(e.to_string());
                    Ok(Change::Content)
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "firewall_tests.rs"]
mod tests;
