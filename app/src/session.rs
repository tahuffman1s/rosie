//! Where the user was when the device switched itself off after a long sleep
//! (`crate::overnight`), so the next start opens there instead of on Home: it should feel
//! like waking from sleep.
//!
//! The record is `<data>/session.txt`, `key = value` lines like `settings.txt`:
//!
//! ```text
//! version = 1
//! saved = 1800003600          Unix time of the power-off
//! screen = reader             home | library | apps | settings | reader
//! book = 42                   reader only: the book's id in the library
//! path = /mnt/ext1/Dune.epub  reader only: its file, to check the id still means it
//! ```
//!
//! The place in the book is not in it: the library has it already (saved at every page
//! turn, `screens::reader`), and opening the book goes there. Anything that cannot be
//! restored (a details page, a settings page, an app) is recorded as the tab below it.
//!
//! Written only by [`save_for_power_off`] (temporary file, fsync, rename: the power goes
//! right after), followed by the request for a quick start (`System::quickstart_arm`).
//! [`restore`] deletes the file before it does anything else, so a start that fails while
//! restoring is a normal start the next time.
use crate::app::{App, Msg, Tab};
use rosie_library::BookId;
use rosie_platform::Platform;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const FILE: &str = "session.txt";
const VERSION: u32 = 1;
/// A record older than this is not restored.
pub const MAX_AGE: i64 = 30 * 86_400;
/// The clock may have been set back by this much since the record was written.
const CLOCK_SLACK: i64 = 86_400;
/// How long a start waits for the SD card when the book is on it (the system may mount
/// the card a moment after Rosie starts).
pub const SD_WAIT: Duration = Duration::from_secs(2);
const SD_STEP: Duration = Duration::from_millis(50);

/// What to open at the next start.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    Tab(Tab),
    Reader { id: BookId, path: PathBuf },
}

fn tab_word(t: Tab) -> &'static str {
    match t {
        Tab::Home => "home",
        Tab::Library => "library",
        Tab::Apps => "apps",
        Tab::Settings => "settings",
    }
}

/// The open book, else the tab the current screen belongs to.
pub fn capture(app: &App) -> Place {
    match &app.reader {
        Some(r) if r.doc().is_some() && r.error.is_none() => Place::Reader { id: r.id, path: r.path.clone() },
        _ => Place::Tab(app.root_tab()),
    }
}

fn text(place: &Place, now: i64) -> String {
    let mut s = format!("version = {VERSION}\nsaved = {now}\n");
    match place {
        Place::Tab(t) => s.push_str(&format!("screen = {}\n", tab_word(*t))),
        Place::Reader { id, path } => s.push_str(&format!("screen = reader\nbook = {}\npath = {}\n", id.0, path.display())),
    }
    s
}

/// The place of a record read at `now`; `None`: garbage, another version, or too old.
fn parse(s: &str, now: i64) -> Option<Place> {
    let get = |key: &str| s.lines().filter_map(|l| l.split_once('=')).find(|(k, _)| k.trim() == key).map(|(_, v)| v.trim());
    if get("version")?.parse::<u32>().ok()? != VERSION {
        return None;
    }
    let saved = get("saved")?.parse::<i64>().ok()?;
    if now - saved > MAX_AGE || saved - now > CLOCK_SLACK {
        return None;
    }
    match get("screen")? {
        "reader" => {
            let path = get("path").filter(|p| !p.is_empty())?;
            Some(Place::Reader { id: BookId(get("book")?.parse().ok()?), path: PathBuf::from(path) })
        }
        w => Tab::ALL.into_iter().find(|t| tab_word(*t) == w).map(Place::Tab),
    }
}

pub(crate) fn file(app: &App) -> PathBuf {
    app.data_dir.join(FILE)
}

/// Temporary file, fsync, rename, fsync of the folder.
fn write(path: &Path, text: &str) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    // The rename itself; a file system that cannot sync a folder still has the record.
    let _ = std::fs::File::open(dir).and_then(|d| d.sync_all());
    Ok(())
}

/// Right before the device switches itself off after a long sleep: write the record
/// (`place` as `capture` saw it before the sleep image came up) and ask the system for a
/// quick start. The request is made only with a record written; that the command is
/// missing or fails is no error (an older system).
pub fn save_for_power_off(app: &App, p: &mut Platform, place: &Place) {
    if let Err(e) = write(&file(app), &text(place, p.clock.unix())) {
        eprintln!("rosie: session: {e}");
        return;
    }
    if let Err(e) = p.system.quickstart_arm() {
        eprintln!("rosie: quick start not armed: {e}");
    }
}

/// The device stayed on after all (the power-off was refused): no record.
pub fn discard(app: &App) {
    let _ = std::fs::remove_file(file(app));
}

/// At start: take the record (it is deleted whatever it says) and open what it names.
/// `false`: there was none, or it cannot be restored (unreadable, too old, the book is
/// gone): the start is a normal one, on Home.
pub fn restore(app: &mut App, p: &mut Platform) -> bool {
    restore_with(app, p, &mut std::thread::sleep)
}

/// [`restore`] with the wait between two looks at the SD card as a function (tests).
pub fn restore_with(app: &mut App, p: &mut Platform, sleep: &mut dyn FnMut(Duration)) -> bool {
    let path = file(app);
    let Ok(s) = std::fs::read_to_string(&path) else {
        // Unreadable but there: still consumed.
        let _ = std::fs::remove_file(&path);
        return false;
    };
    if let Err(e) = std::fs::remove_file(&path) {
        // A record that cannot be deleted would be restored at every start.
        eprintln!("rosie: session: {e}");
        return false;
    }
    match parse(&s, p.clock.unix()) {
        Some(Place::Tab(t)) => {
            app.root(t);
            true
        }
        Some(Place::Reader { id, path }) => open_book(app, p, id, &path, sleep),
        None => false,
    }
}

fn open_book(app: &mut App, p: &mut Platform, id: BookId, path: &Path, sleep: &mut dyn FnMut(Duration)) -> bool {
    // A book on the card: the card may be mounted a moment after Rosie starts.
    if app.sd.on_sd(path) {
        let mut waited = Duration::ZERO;
        while !app.sd.mounted() && waited < SD_WAIT {
            sleep(SD_STEP);
            waited += SD_STEP;
            crate::sd::poll(app, p, true);
        }
    }
    if !app.book(id).is_some_and(|b| b.path == path) || !path.is_file() {
        return false;
    }
    // Home below the book, as if it had been opened from there: Back has somewhere to go.
    app.root(Tab::Home);
    app.update(Msg::Read(id));
    if app.reader.as_ref().is_some_and(|r| r.error.is_none()) {
        return true;
    }
    app.close_book();
    app.root(Tab::Home);
    false
}
