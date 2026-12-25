//! Playing sound files (Settings, Sound, Play a file): a folder browser over the storage
//! that lists sound files; a tap plays one, and when it ends the next file of the folder
//! follows (the chapters of an audiobook, the tracks of an album). Only where the device
//! has sound and something to play through (`crate::audio`).
//!
//! Playing is `eros-audio play FILE`, a child that plays to the end; Stop ends it. It goes
//! on while the user reads or uses an app, and it keeps the device from sleeping by itself
//! (the power key still sleeps, which silences it). Which formats play is the system's
//! matter (PipeWire's `pw-play`); a file it cannot play is said and the rest is not tried.
//! There is no pause and no place within a file: stopping and starting begins the file
//! again. An app made for music is the better player; this is what there is without one,
//! and a sound file another app asks Rosie to open comes here when no music app is chosen.
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use crate::app::{App, Msg as AppMsg};
use crate::settings::parts::*;
use crate::settings::{Msg as SMsg, Page};
use rosie_platform::Platform;
use rosie_ui::icons::Icon;
use rosie_ui::refresh::Change;
use rosie_ui::theme::*;
use rosie_ui::widget::*;

type E = El<AppMsg>;

/// Time between looks at the playing child (the next file starts this late at most).
pub const POLL: Duration = Duration::from_millis(500);

/// File name endings offered (the same as `crate::defaults` sends to a music app).
const ENDINGS: [&str; 9] = [".mp3", ".flac", ".ogg", ".oga", ".opus", ".m4a", ".m4b", ".aac", ".wav"];

pub fn is_sound(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ENDINGS.iter().any(|e| n.ends_with(e))
}

#[derive(Default)]
pub struct State {
    /// The storage: the browser does not leave it.
    root: PathBuf,
    /// The folder shown, its sub-folders and its sound files.
    at: PathBuf,
    dirs: Vec<String>,
    files: Vec<String>,
    skip: Vec<PathBuf>,
    playing: Option<(Child, PathBuf)>,
    pub note: Option<String>,
}

impl State {
    /// The file being played.
    pub fn now(&self) -> Option<&Path> {
        self.playing.as_ref().map(|(_, p)| p.as_path())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Msg {
    Enter(String),
    Up,
    /// Play this file of the folder shown.
    Play(String),
    Stop,
}

fn m(msg: Msg) -> AppMsg {
    set(SMsg::Audio(crate::audio::Msg::Play(msg)))
}

pub fn playing(app: &App) -> bool {
    app.audio.player.playing.is_some()
}

fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Sub-folders and sound files of `dir`, each by name.
fn list(dir: &Path, skip: &[PathBuf]) -> (Vec<String>, Vec<String>) {
    let (mut dirs, mut files) = (Vec::new(), Vec::new());
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || skip.contains(&e.path()) {
            continue;
        }
        match e.file_type() {
            Ok(t) if t.is_dir() && !name.ends_with(".sdr") => dirs.push(name),
            Ok(t) if t.is_file() && is_sound(&name) => files.push(name),
            _ => {}
        }
    }
    dirs.sort_by_key(|n| n.to_lowercase());
    files.sort_by_key(|n| n.to_lowercase());
    (dirs, files)
}

fn go(app: &mut App, dir: PathBuf) {
    let s = &mut app.audio.player;
    (s.dirs, s.files) = list(&dir, &s.skip);
    s.at = dir;
    app.page = 0;
}

/// The page was opened: where it was left, else the folder of what is playing, else the
/// books folder.
pub fn on_open(app: &mut App, p: &Platform) {
    let paths = p.system.paths();
    let s = &mut app.audio.player;
    s.skip = crate::sd::exclude_list(&paths);
    s.root = paths.books.clone();
    let at = if s.at.starts_with(&s.root) && s.at.is_dir() { s.at.clone() } else { app.cal.books_dir.clone() };
    go(app, at);
}

/// Stop what plays (nothing is said if nothing does).
pub fn stop(app: &mut App) {
    if let Some((mut child, _)) = app.audio.player.playing.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Play `file` from the start, instead of whatever plays. `false`: it could not be started
/// (the reason is in `note`).
pub fn play_path(app: &mut App, file: &Path) -> bool {
    stop(app);
    app.audio.player.note = None;
    if !app.audio.ready() {
        app.audio.player.note = Some("There is nothing to play through.".into());
        return false;
    }
    let mut cmd = Command::new(&app.audio.cmd);
    cmd.arg("play").arg(file).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    rosie_platform::end_with_parent(&mut cmd);
    match crate::audio::spawn_retry(&mut cmd) {
        Ok(child) => {
            app.audio.player.playing = Some((child, file.to_path_buf()));
            true
        }
        Err(e) => {
            app.audio.player.note = Some(format!("Could not play {}: {e}", name_of(file)));
            false
        }
    }
}

/// The sound file after `file` in its folder, by name.
fn next_after(file: &Path, skip: &[PathBuf]) -> Option<PathBuf> {
    let dir = file.parent()?;
    let (_, files) = list(dir, skip);
    let i = files.iter().position(|f| *f == name_of(file))?;
    files.get(i + 1).map(|f| dir.join(f))
}

pub fn update(app: &mut App, msg: Msg) -> Change {
    match msg {
        Msg::Enter(name) => {
            if app.audio.player.dirs.contains(&name) {
                let d = app.audio.player.at.join(name);
                go(app, d);
            }
        }
        Msg::Up => {
            let s = &app.audio.player;
            if s.at != s.root {
                if let Some(d) = s.at.parent().map(Path::to_path_buf).filter(|d| d.starts_with(&s.root)) {
                    go(app, d);
                }
            }
        }
        Msg::Play(name) => {
            // A name from the list shown, never a path.
            if app.audio.player.files.contains(&name) {
                let f = app.audio.player.at.join(name);
                play_path(app, &f);
            }
        }
        Msg::Stop => stop(app),
    }
    Change::Content
}

pub fn poll_timeout(app: &App) -> Option<Duration> {
    playing(app).then_some(POLL)
}

/// The file ended: the next of its folder, or silence. `true`: redraw.
pub fn tick(app: &mut App) -> bool {
    let Some((mut child, file)) = app.audio.player.playing.take() else { return false };
    let status = match child.try_wait() {
        Ok(None) => {
            app.audio.player.playing = Some((child, file));
            return false;
        }
        Ok(Some(s)) => s,
        Err(e) => {
            app.audio.player.note = Some(e.to_string());
            return true;
        }
    };
    if status.success() {
        if let Some(next) = next_after(&file, &app.audio.player.skip) {
            play_path(app, &next);
        }
    } else {
        let mut err = String::new();
        if let Some(mut e) = child.stderr.take() {
            let _ = io::Read::read_to_string(&mut e, &mut err);
        }
        app.audio.player.note = Some(format!("Could not play {}: {}", name_of(&file), crate::audio::complaint(&err)));
    }
    true
}

// ------------------------------------------------------------------ views

/// "Playing: Chapter 3.mp3" with Stop, for the Sound page and the browser; none in silence.
pub fn now_strip(app: &App) -> Option<E> {
    let f = app.audio.player.now()?;
    Some(
        row(vec![])
            .gap(M)
            .cross(Cross::Center)
            .push(icon(Icon::Hero("musical-note")).size(36).el())
            .flex(1, label(name_of(f), BODY).lines(1).el())
            .push(secondary("Stop", m(Msg::Stop)).el())
            .padding((S, MARGIN, S, MARGIN))
            .el(),
    )
}

/// The row of the Sound page; none unless there is something to play through.
pub fn settings_row(app: &App) -> Option<E> {
    app.audio.ready().then(|| nav_row("Play a file", app.audio.player.now().map(name_of), set(SMsg::Open(Page::Player)), true))
}

pub fn view(app: &mut App) -> E {
    let s = &app.audio.player;
    let at_root = s.at == s.root;
    let here = match s.at.strip_prefix(&s.root) {
        Ok(rel) if !rel.as_os_str().is_empty() => format!("Internal storage / {}", rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join(" / ")),
        _ => "Internal storage".to_string(),
    };
    let mut top = column(vec![header("Play a file").back(AppMsg::Back).el()]);
    if let Some(n) = now_strip(app) {
        top = top.push(n);
    }
    if let Some(n) = &s.note {
        top = top.push(note(n.clone(), BODY));
    }
    top = top.push(padding((M, MARGIN, S, MARGIN), label(here, TITLE).lines(2).el()).el());
    let mut rows: Vec<E> = vec![];
    if !at_root {
        rows.push(list_row("Up one folder").leading(icon(Icon::Back).size(36).el()).on_tap(m(Msg::Up)).el());
    }
    for d in &s.dirs {
        rows.push(nav_row(d, None, m(Msg::Enter(d.clone())), false));
    }
    let now = s.now().map(Path::to_path_buf);
    for f in &s.files {
        let mut r = list_row(f).leading(icon(Icon::Hero("musical-note")).size(36).el()).on_tap(m(Msg::Play(f.clone())));
        if now.as_deref() == Some(&s.at.join(f)) {
            r = r.trailing(Trailing::El(icon(Icon::Hero("speaker-wave")).size(32).el()));
        }
        rows.push(r.el());
    }
    if s.dirs.is_empty() && s.files.is_empty() {
        rows.push(note("No folders or sound files in here.", BODY.color(INK_2)));
    }
    let list = crate::screens::paged_list(app).items(rows);
    crate::screens::frame(app, top.flex(1, list.el()).el(), None, false)
}
