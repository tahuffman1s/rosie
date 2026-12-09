//! Advanced reader controls: zones, PDF view modes, dictionary, annotations, statistics.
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
use std::path::Path;

type E = El<AppMsg>;

/// This feature's state, kept in `App`.
pub struct State {}

impl State {
    pub fn new(_p: &Platform, _prefs: &Prefs) -> State {
        State {}
    }
}

/// Full screens of this feature (`Screen::Readx(Page)`).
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
            app.push(crate::app::Screen::Readx(pg));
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
