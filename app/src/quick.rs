//! Quick settings panel (KOReader-like, over any screen), airplane mode, display rotation.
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
pub struct State {
    /// The panel is shown over the current screen.
    pub open: bool,
}

impl State {
    pub fn new(_p: &Platform, _prefs: &Prefs) -> State {
        State { open: false }
    }
}

/// Full screens of this feature (`Screen::Quick(Page)`).
#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    Main,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Open(Page),
    /// Show or hide the panel (Menu key, swipe down from the top, status bar tap).
    Toggle,
    Close,
}

pub fn view(app: &mut App, _page: Page) -> E {
    crate::screens::frame(app, spacer_el(), None, false)
}

pub fn update(app: &mut App, _p: &mut Platform, msg: Msg) -> io::Result<Change> {
    match msg {
        Msg::Open(pg) => {
            app.push(crate::app::Screen::Quick(pg));
            Ok(Change::Screen)
        }
        Msg::Toggle => {
            app.quick.open = !app.quick.open;
            Ok(Change::Content)
        }
        Msg::Close => {
            app.quick.open = false;
            Ok(Change::Content)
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

/// `root` with the panel over it when it is open.
pub fn overlay(app: &mut App, root: E) -> E {
    let _ = app;
    root
}
