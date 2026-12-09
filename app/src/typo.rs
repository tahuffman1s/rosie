//! Font and reading-typography settings (reader font, size, weight, spacing, margins, justification, hyphenation; UI font size).
//!
//! Seam contract (called from app.rs / settings / main.rs; keep these signatures):
//! `State::new`, `Page`, `Msg`, `view`, `update`, `wants_tick`, `tick`,
//! `settings_rows`, `sim_shots`. Saved values go through `app.prefs` (crate::prefs).
use crate::app::{App, Msg as AppMsg};
use crate::prefs::Prefs;
use rosie_platform::sim::SimHandle;
use rosie_platform::Platform;
use rosie_ui::refresh::Change;
use rosie_ui::widget::*;
use std::io;
use std::path::{Path, PathBuf};

type E = El<AppMsg>;

/// This feature's state, kept in `App`.
pub struct State {}

impl State {
    pub fn new(_p: &Platform, _prefs: &Prefs) -> State {
        State {}
    }
}

/// Full screens of this feature (`Screen::Typo(Page)`).
#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    Main,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Open(Page),
}

pub fn view(app: &mut App, _page: Page) -> E {
    crate::screens::frame(app, spacer_el(), None, false)
}

pub fn update(app: &mut App, _p: &mut Platform, msg: Msg) -> io::Result<Change> {
    match msg {
        Msg::Open(pg) => {
            app.push(crate::app::Screen::Typo(pg));
            Ok(Change::Screen)
        }
    }
}

/// True while this feature needs `tick` about once a second (background work).
pub fn wants_tick(_app: &App) -> bool {
    false
}

/// Called about once a second while `wants_tick`, and after each input batch.
/// `Some(change)`: redraw.
pub fn tick(_app: &mut App, _p: &mut Platform) -> io::Result<Option<Change>> {
    Ok(None)
}

/// Rows this feature adds to the Settings tab (a section title and nav rows).
pub fn settings_rows(_app: &App) -> Vec<E> {
    vec![]
}

/// PNGs of this feature's screens for `rosie --sim`.
pub fn sim_shots(_app: &mut App, _p: &mut Platform, _state: &SimHandle, _out: &Path) -> io::Result<()> {
    Ok(())
}

/// The body font, written to the data folder for the reader (it wants a file).
const FONT: &[u8] = include_bytes!("../../assets/fonts/Literata-Regular.ttf");
const FONT_FILE: &str = "Literata-Regular.ttf";

fn write_font(dir: &Path) -> Option<PathBuf> {
    let path = dir.join(FONT_FILE);
    if std::fs::metadata(&path).map(|m| m.len() as usize).ok() != Some(FONT.len()) {
        std::fs::create_dir_all(dir).ok()?;
        std::fs::write(&path, FONT).ok()?;
    }
    Some(path)
}

/// The reader's layout for a `w` x `h` page from the saved typography settings.
/// Called by `screens::reader` on opening a book and by `reader::relayout`.
pub fn reflow(app: &App, w: u32, h: u32) -> rosie_reader::Reflow {
    rosie_reader::Reflow {
        width: w,
        height: h,
        dpi: 150,
        font_size: app.font_pt,
        margin: 18.0,
        line_spacing: 1.4,
        font: write_font(&app.data_dir),
    }
}

/// `app.font_pt` changed (reader menu or quick settings): save it.
pub fn font_pt_changed(app: &mut App) {
    let pt = app.font_pt;
    app.prefs.set("reader.font_pt", pt);
}
