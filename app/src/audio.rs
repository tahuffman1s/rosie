//! Sound: volume, mute and the output in use, through the system's `/usr/sbin/eros-audio`
//! (PipeWire and WirePlumber behind it; `docs/streams/eros-audio-interface.md`; the command
//! itself is eros' `rootfs/overlay-own/usr/sbin/eros-audio`, `docs/audio.md` there).
//!
//! The PocketBook has no sound hardware and its system has no such command: then nothing
//! of this is shown anywhere (no Settings row, no slider in the quick settings) and
//! nothing is run. It is here for a device that has sound.
//!
//! eros has the command on every device and answers `state=absent` where the kernel has
//! neither sound nor Bluetooth: that is taken as no command, once, at start.
//!
//! Rosie only runs the command ([`State::cmd`], `EROS_AUDIO_CMD`) and shows what it says.
//! `status` is read at start, when the Sound page or the quick settings open, every
//! [`POLL`] while the Sound page is open (headphones plugged in) and after every change.
//! Three states: the command says sound is not running (`off`), it runs without an output
//! (`none`), or there is one (`ready`): only then are there a volume and a mute.
use std::io;
use std::path::PathBuf;
use std::process::{Command, Stdio};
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

/// Time between looks at the outputs while the Sound page is open.
pub const POLL: Duration = Duration::from_secs(3);

/// Something sound can come out of.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Output {
    pub id: String,
    pub name: String,
    /// The one in use.
    pub in_use: bool,
}

/// What `eros-audio status` said.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// There is an output: `volume` and `muted` mean something.
    pub ready: bool,
    /// PipeWire itself runs (it may have no output).
    pub running: bool,
    /// The system has the command but its kernel has neither sound nor Bluetooth (eros on
    /// the PocketBook): as if there were no command.
    pub absent: bool,
    pub volume: u8,
    pub muted: bool,
    pub outputs: Vec<Output>,
}

#[derive(Default)]
pub struct State {
    /// The system's command.
    pub cmd: PathBuf,
    /// The command exists: the device's system knows sound.
    pub available: bool,
    pub st: Status,
    /// What went wrong last.
    pub note: Option<String>,
    next_poll: u64,
    /// Bluetooth headphones and speakers (`crate::bluetooth`).
    pub bt: crate::bluetooth::State,
    /// The file player (`crate::player`).
    pub player: crate::player::State,
}

/// Start a child, trying again while the file is "busy" (see [`State::run`]).
pub(crate) fn spawn_retry(cmd: &mut Command) -> io::Result<std::process::Child> {
    let mut tries = 0;
    loop {
        match cmd.spawn() {
            Err(e) if e.raw_os_error() == Some(26) && tries < 5 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            r => return r,
        }
    }
}

impl State {
    pub fn new(_p: &Platform) -> State {
        let cmd = PathBuf::from(std::env::var("EROS_AUDIO_CMD").unwrap_or_else(|_| "/usr/sbin/eros-audio".into()));
        State { available: cmd.is_file(), cmd, ..Default::default() }
    }

    /// There is a volume to set.
    pub fn ready(&self) -> bool {
        self.available && self.st.ready
    }

    pub(crate) fn run(&self, args: &[&str]) -> io::Result<(bool, String, String)> {
        // "Text file busy": the file was written a moment ago and another thread's child
        // still holds it open (the tests, which write a stand-in; `apps::run_child` too).
        let mut tries = 0;
        let out = loop {
            match Command::new(&self.cmd).args(args).stdin(Stdio::null()).output() {
                Err(e) if e.raw_os_error() == Some(26) && tries < 5 => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(50));
                }
                r => break r?,
            }
        };
        Ok((out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Msg {
    Volume(u8),
    /// Mute on or off.
    Mute,
    /// Use this output (its id).
    Output(String),
    /// Louder or quieter by this much (the volume keys).
    Step(i8),
    Bt(crate::bluetooth::Msg),
    Play(crate::player::Msg),
}

/// Volume keys step this far.
pub const KEY_STEP: i8 = 5;

/// What a media key of a USB keyboard does (evdev code), where there is sound.
pub fn media_key(app: &App, code: u16) -> Option<AppMsg> {
    if !app.audio.ready() {
        return None;
    }
    match code {
        113 => Some(m(Msg::Mute)),
        114 => Some(m(Msg::Step(-KEY_STEP))),
        115 => Some(m(Msg::Step(KEY_STEP))),
        _ => None,
    }
}

/// The key map's volume actions (`crate::keymap`).
pub fn step_msg(by: i8) -> AppMsg {
    m(Msg::Step(by))
}

pub fn mute_msg() -> AppMsg {
    m(Msg::Mute)
}

fn m(msg: Msg) -> AppMsg {
    set(SMsg::Audio(msg))
}

/// The volume slider's message (the quick settings use it too).
pub fn volume_msg(v: u8) -> AppMsg {
    m(Msg::Volume(v))
}

/// `eros-audio status` as it prints it: `key=value` lines, one `output=<id>\t<*|->\t<name>`
/// per output. Anything else on a line is ignored.
pub fn parse_status(text: &str) -> Status {
    let mut s = Status::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        match k.trim() {
            "state" => {
                s.ready = v.trim() == "ready";
                s.running = matches!(v.trim(), "ready" | "none");
                s.absent = v.trim() == "absent";
            }
            "volume" => s.volume = v.trim().parse::<u32>().unwrap_or(0).min(100) as u8,
            "muted" => s.muted = matches!(v.trim(), "1" | "on" | "yes" | "true"),
            "output" => {
                let mut f = v.splitn(3, '\t');
                if let (Some(id), Some(mark), Some(name)) = (f.next(), f.next(), f.next()) {
                    if !id.trim().is_empty() {
                        s.outputs.push(Output { id: id.trim().to_string(), name: name.trim().to_string(), in_use: mark.trim() == "*" });
                    }
                }
            }
            _ => {}
        }
    }
    // Ready without an output is not ready.
    s.ready &= !s.outputs.is_empty();
    s
}

/// The command's complaint, without its own name in front.
pub(crate) fn complaint(stderr: &str) -> String {
    let line = stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("it did not say why");
    line.trim().trim_start_matches("eros-audio:").trim().to_string()
}

/// Read the state from the system. `true`: it changed.
pub fn refresh(app: &mut App) -> bool {
    if !app.audio.available {
        return false;
    }
    let now = match app.audio.run(&["status"]) {
        Ok((true, out, _)) => parse_status(&out),
        Ok((false, _, err)) => {
            eprintln!("rosie: sound: status: {}", complaint(&err));
            Status::default()
        }
        Err(e) => {
            eprintln!("rosie: sound: {}: {e}", app.audio.cmd.display());
            Status::default()
        }
    };
    let changed = now != app.audio.st;
    app.audio.st = now;
    changed
}

/// Once before the first redraw.
pub fn start(app: &mut App, _p: &mut Platform) {
    refresh(app);
    // The kernel does not change while Rosie runs: no sound for this run.
    if app.audio.st.absent {
        app.audio.available = false;
        app.audio.st = Status::default();
        return;
    }
    crate::bluetooth::refresh(app);
}

fn change(app: &mut App, args: &[&str], what: &str) {
    app.audio.note = match app.audio.run(args) {
        Ok((true, _, _)) => None,
        Ok((false, _, err)) => Some(format!("Could not {what}: {}", complaint(&err))),
        Err(e) => Some(format!("Could not {what}: {e}")),
    };
    refresh(app);
}

pub fn update(app: &mut App, _p: &mut Platform, msg: Msg) -> io::Result<Change> {
    if !app.audio.available {
        return Ok(Change::Content);
    }
    match msg {
        Msg::Bt(b) => return Ok(crate::bluetooth::update(app, b)),
        Msg::Play(pl) => return Ok(crate::player::update(app, pl)),
        Msg::Step(by) => {
            if app.audio.ready() {
                // From what the system has now, not from what the page last showed.
                refresh(app);
                let v = (i16::from(app.audio.st.volume) + i16::from(by)).clamp(0, 100) as u8;
                return update(app, _p, Msg::Volume(v));
            }
        }
        Msg::Volume(v) => {
            let v = v.min(100);
            change(app, &["volume", &v.to_string()], "set the volume");
            // Turning the volume up from silence is asking for sound.
            if app.audio.note.is_none() && app.audio.st.muted && v > 0 {
                change(app, &["mute", "off"], "switch the sound on");
            }
        }
        Msg::Mute => {
            let to = if app.audio.st.muted { "off" } else { "on" };
            change(app, &["mute", to], "change mute");
        }
        Msg::Output(id) => {
            // An id from the list shown, never anything else.
            if app.audio.st.outputs.iter().any(|o| o.id == id) {
                change(app, &["output", &id], "switch the output");
            }
        }
    }
    Ok(Change::Content)
}

fn on_page(app: &App) -> bool {
    app.audio.available && matches!(app.screen, Screen::Setting(Page::Sound))
}

/// The idle timeout for `App::run`: while the Sound page is open, a Bluetooth job runs or
/// its page is open, or a file plays.
pub fn poll_timeout(app: &App) -> Option<Duration> {
    [on_page(app).then_some(POLL), crate::bluetooth::poll_timeout(app), crate::player::poll_timeout(app)].into_iter().flatten().min()
}

/// Look at the outputs when due (the Sound page is open); Bluetooth jobs; the player.
pub fn tick(app: &mut App, _p: &mut Platform) -> io::Result<Option<Change>> {
    if !app.audio.available {
        return Ok(None);
    }
    let shown = matches!(app.screen, Screen::Setting(Page::Sound | Page::Bluetooth | Page::Player));
    let mut changed = crate::bluetooth::tick(app);
    changed |= crate::player::tick(app);
    if on_page(app) {
        let now = app.now_ms();
        if now >= app.audio.next_poll {
            app.audio.next_poll = now + POLL.as_millis() as u64;
            changed |= refresh(app);
        }
    }
    // Elsewhere nothing of this is on the screen.
    Ok((changed && shown).then_some(Change::Content))
}

/// The Sound page was opened.
pub fn on_open(app: &mut App) {
    app.audio.note = None;
    refresh(app);
    crate::bluetooth::refresh(app);
    app.audio.next_poll = app.now_ms() + POLL.as_millis() as u64;
}

// ------------------------------------------------------------------ views

fn speaker(muted: bool) -> Icon {
    Icon::Hero(if muted { "speaker-x-mark" } else { "speaker-wave" })
}

/// "45 %", "Muted", "No output".
pub fn summary(app: &App) -> String {
    let s = &app.audio.st;
    if !s.ready {
        "No output".into()
    } else if s.muted {
        "Muted".into()
    } else {
        format!("{} %", s.volume)
    }
}

/// The row of the Settings tab; none where the system has no sound.
pub fn settings_row(app: &App) -> Option<(Icon, &'static str, &'static str, String, AppMsg)> {
    app.audio.available.then(|| (speaker(app.audio.st.ready && app.audio.st.muted), "Sound", "Volume, mute and output", summary(app), set(SMsg::Open(Page::Sound))))
}

/// The volume row of the quick settings; none unless there is an output.
pub fn quick_row(app: &App) -> Option<E> {
    if !app.audio.ready() {
        return None;
    }
    let s = &app.audio.st;
    let ic = speaker(s.muted);
    Some(padding((0, MARGIN, 0, MARGIN), slider(if s.muted { 0 } else { s.volume }, 5, volume_msg).icons(ic, Icon::Hero("speaker-wave")).el()).el())
}

pub fn view(app: &mut App) -> E {
    let a = &app.audio;
    let s = &a.st;
    let mut col = column(vec![header("Sound").back(AppMsg::Back).el(), gap(S as u32)]);
    if !a.available {
        col = col.push(note("This device has no sound.", BODY.color(INK_2)));
    } else if !s.running {
        col = col.push(note("Sound is not running on this device.", BODY));
        col = col.push(note("The system starts it when there is something to play through.", CAPTION.color(INK_2)));
    } else if !s.ready {
        col = col.push(note("Nothing to play through.", BODY));
        col = col.push(note("Plug in headphones or connect a speaker; it shows up here by itself.", CAPTION.color(INK_2)));
    } else {
        let head = row(vec![label("Volume", BODY).el()]).spacer().push(label(if s.muted { "Muted".to_string() } else { format!("{} %", s.volume) }, BODY.color(INK_2)).el());
        col = col.push(column(vec![head.el(), slider(s.volume, 5, volume_msg).icons(speaker(s.muted), Icon::Hero("speaker-wave")).el()]).gap(S).padding((M, MARGIN, S, MARGIN)).el());
        col = col.push(list_row("Mute").trailing(Trailing::Toggle(s.muted)).on_tap(m(Msg::Mute)).el());
        col = col.push(section("Output"));
        let n = s.outputs.len();
        for (i, o) in s.outputs.iter().enumerate() {
            let mut r = list_row(&o.name).on_tap(m(Msg::Output(o.id.clone())));
            if o.in_use {
                r = r.trailing(Trailing::El(icon(Icon::Check).size(32).el()));
            }
            if i + 1 == n {
                r = r.no_divider();
            }
            col = col.push(r.el());
        }
    }
    if let Some(n) = &a.note {
        col = col.push(note(n.clone(), BODY));
    }
    // Bluetooth is how a device without a socket gets an output: offered in every state.
    let more: Vec<E> = [crate::bluetooth::settings_row(app), crate::player::now_strip(app), crate::player::settings_row(app)].into_iter().flatten().collect();
    if !more.is_empty() {
        col = col.push(section("More"));
        for r in more {
            col = col.push(r);
        }
    }
    crate::screens::frame(app, col.el(), None, false)
}

#[cfg(test)]
#[path = "audio_tests.rs"]
mod tests;
