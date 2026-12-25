//! The books folder (Settings, Storage, Books folder): the folder of the internal storage
//! the library is made of. Unless one is chosen it is the whole storage.
//!
//! The choice is `library.folder` in the prefs, the folder's absolute path; no value, or a
//! folder that is gone or not inside the storage, means the whole storage. It is
//! - where the library looks for books (`Config::books_dir`). The books outside it leave
//!   the library but stay in its database (`Config::volume`), so their place and reading
//!   state are back when the folder is widened again;
//! - where new books go: what Calibre sends or Rosie fetches from a Calibre server is
//!   saved below it (`crate::cal`), so it is in the library.
//!
//! The SD card is not part of it: a card is read whole, as before. Fonts, dictionaries,
//! notes and the system's own folders stay where they are in the storage, and apps still
//! get the storage (`ROSIE_BOOKS`), not this folder.
//!
//! The chooser walks the folders of the storage (those the library skips, and hidden
//! ones, are not offered) and "Use this folder" takes the one shown. Taking a folder opens
//! the library again on it, as leaving USB drive mode does.
use crate::app::{App, Msg as AppMsg};
use crate::prefs::Prefs;
use crate::settings::parts::{nav_row, note, set};
use crate::settings::Msg as SMsg;
use rosie_platform::{Paths, Platform};
use rosie_ui::icons::Icon;
use rosie_ui::refresh::Change;
use rosie_ui::theme::*;
use rosie_ui::widget::*;
use std::path::{Path, PathBuf};

type E = El<AppMsg>;

pub const PREF: &str = "library.folder";

/// The chooser's state, kept in `App`.
#[derive(Default)]
pub struct State {
    /// The storage: the chooser does not leave it.
    root: PathBuf,
    /// The folder shown.
    at: PathBuf,
    /// Its sub-folders, by name.
    dirs: Vec<String>,
    /// Folders that are not offered (Rosie's own, the system's).
    skip: Vec<PathBuf>,
    /// Why the last choice was not taken.
    note: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    /// Into this sub-folder of the folder shown.
    Enter(String),
    Up,
    /// The folder shown becomes the books folder.
    Use,
}

fn m(msg: Msg) -> AppMsg {
    set(SMsg::Folder(msg))
}

/// The books folder: the saved one if it is a folder inside the storage, else the storage.
pub fn books_dir(prefs: &Prefs, paths: &Paths) -> PathBuf {
    match prefs.str(PREF).map(PathBuf::from) {
        Some(d) if d != paths.books && d.starts_with(&paths.books) && d.is_dir() => d,
        _ => paths.books.clone(),
    }
}

/// `dir` as the user sees it: "All of the storage", or "Books / Fantasy".
fn shown(root: &Path, dir: &Path) -> String {
    match dir.strip_prefix(root) {
        Ok(rel) if rel.as_os_str().is_empty() => "All of the storage".to_string(),
        Ok(rel) => rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join(" / "),
        Err(_) => dir.display().to_string(),
    }
}

/// The value of the row on the Storage page.
pub fn row_value(app: &App) -> String {
    shown(&app.sd.internal_path, &app.cal.books_dir)
}

fn list(dir: &Path, skip: &[PathBuf]) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .filter(|e| !skip.contains(&e.path()))
                .map(|e| e.file_name().to_string_lossy().into_owned())
                // Hidden folders and KOReader's side folders hold no books.
                .filter(|n| !n.starts_with('.') && !n.ends_with(".sdr"))
                .collect()
        })
        .unwrap_or_default();
    v.sort_by_key(|n| n.to_lowercase());
    v
}

fn go(app: &mut App, dir: PathBuf) {
    app.folder.dirs = list(&dir, &app.folder.skip);
    app.folder.at = dir;
    app.folder.note = None;
    app.page = 0;
}

/// The chooser was opened: it starts in the books folder.
pub fn on_open(app: &mut App, p: &Platform) {
    let paths = p.system.paths();
    app.folder.skip = crate::sd::exclude_list(&paths);
    app.folder.root = paths.books.clone();
    let at = books_dir(&app.prefs, &paths);
    go(app, at);
}

pub fn update(app: &mut App, p: &mut Platform, msg: Msg) -> Change {
    match msg {
        Msg::Enter(name) => {
            // A name from the list shown, never a path.
            if app.folder.dirs.contains(&name) {
                let d = app.folder.at.join(name);
                go(app, d);
            }
            Change::Content
        }
        Msg::Up => {
            if app.folder.at != app.folder.root {
                if let Some(d) = app.folder.at.parent().map(Path::to_path_buf).filter(|d| d.starts_with(&app.folder.root)) {
                    go(app, d);
                }
            }
            Change::Content
        }
        Msg::Use => {
            let dir = app.folder.at.clone();
            match set_books_dir(app, p, &dir) {
                Ok(()) => app.update(AppMsg::Back),
                Err(e) => {
                    app.folder.note = Some(e);
                    Change::Content
                }
            }
        }
    }
}

/// Make `dir` (the storage itself, or a folder inside it) the books folder and open the
/// library on it.
pub fn set_books_dir(app: &mut App, p: &mut Platform, dir: &Path) -> Result<(), String> {
    let paths = p.system.paths();
    if !dir.starts_with(&paths.books) || !dir.is_dir() {
        return Err("That folder is not in the storage any more.".into());
    }
    if app.usb.locked() {
        return Err("Not while the storage is connected to a computer.".into());
    }
    if dir == app.cal.books_dir {
        return Ok(());
    }
    // The old library's files are closed before the same database is opened again.
    let Some(empty) = crate::usb::empty_library() else {
        return Err("Could not open the library again.".into());
    };
    app.close_book();
    drop(app.swap_library(empty));
    if dir == paths.books {
        app.prefs.remove(PREF);
    } else {
        app.prefs.set(PREF, dir.display());
    }
    let lib = crate::app::open_library(&paths, dir, crate::sd::initial_sources(p));
    drop(app.swap_library(lib));
    app.cal.books_dir = dir.to_path_buf();
    // The card's state goes to the new library too.
    crate::sd::poll(app, p, true);
    app.changed();
    Ok(())
}

impl App {
    /// The first sub-folder the chooser shows (the sim's pictures).
    pub(crate) fn folder_first(&self) -> Option<String> {
        self.folder.dirs.first().cloned()
    }
}

pub fn view(app: &mut App) -> E {
    let s = &app.folder;
    let is_now = s.at == app.cal.books_dir;
    let at_root = s.at == s.root;
    let here = if at_root { "Internal storage".to_string() } else { format!("Internal storage / {}", shown(&s.root, &s.at)) };
    let top = column(vec![
        header("Books folder").back(AppMsg::Back).el(),
        note("The library shows the books in this folder and the folders inside it. New books from Calibre are saved here.", BODY.color(INK_2)),
        padding((M, MARGIN, S, MARGIN), label(here, TITLE).lines(2).el()).el(),
    ]);
    let mut rows: Vec<E> = vec![];
    if !at_root {
        rows.push(list_row("Up one folder").leading(icon(Icon::Back).size(36).el()).on_tap(m(Msg::Up)).el());
    }
    let n = s.dirs.len();
    for (i, d) in s.dirs.iter().enumerate() {
        rows.push(nav_row(d, None, m(Msg::Enter(d.clone())), i + 1 == n));
    }
    if n == 0 {
        rows.push(note("No folders in here.", BODY.color(INK_2)));
    }
    let mut foot = column(vec![]);
    if let Some(e) = &s.note {
        foot = foot.push(note(e.clone(), BODY));
    }
    let action: E = if is_now {
        label(if at_root { "The library uses all of the storage." } else { "This is the books folder." }, BODY.color(INK_2)).el()
    } else {
        primary(if at_root { "Use all of the storage" } else { "Use this folder" }, m(Msg::Use)).el()
    };
    foot = foot.push(padding((M, MARGIN, L, MARGIN), action).el());
    let list = crate::screens::paged_list(app).items(rows);
    let body = top.flex(1, list.el()).push(foot.el());
    crate::screens::frame(app, body.el(), None, false)
}

#[cfg(test)]
#[path = "folder_tests.rs"]
mod tests;
