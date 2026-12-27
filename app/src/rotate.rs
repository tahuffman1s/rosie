//! Whole-UI rotation in quarter turns. The app always draws, plans and hit-tests in its own
//! upright coordinates (a `w` x `h` canvas, landscape when turned by 90 or 270 degrees); the
//! frame and refresh rects are turned to the panel just before `present`, and touch positions
//! are turned to the UI just after the input is read.
//!
//! Conventions (the panel is the display as `Display::size` reports it: 825 x 1200 portrait):
//! - [`Rotation::R90`]: the UI is turned 90 degrees clockwise on the panel, its top along the
//!   panel's right edge. The reader holds the device turned 90 degrees counterclockwise (the
//!   bottom bezel with the page keys on the right). In the accelerometer's screen frame
//!   (x right, y up, z out of the screen, see `crate::orient`) the at-rest reading points +x.
//! - [`Rotation::R180`]: upside down (the at-rest reading points -y).
//! - [`Rotation::R270`]: the UI's top along the panel's left edge (page keys on the left;
//!   reading points -x).
//!
//! The mode (`display.orientation`) is Auto or one fixed rotation; [`mode`] reads it, with the
//! 0.2.x prefs (`display.auto_rotate`, `display.rotation` 0/180) as the fallback so a saved
//! choice is kept.
use crate::app::App;
use crate::prefs::Prefs;
use rosie_platform::{Platform, Refresh};
use rosie_ui::canvas::Canvas;
use rosie_ui::refresh::Change;
use std::io;

pub use rosie_app::prefs::{ORIENTATION as MODE_PREF, OLD_AUTO_ROTATE as OLD_AUTO_PREF, OLD_ROTATION as OLD_ROTATION_PREF};
pub use rosie_app::prefs::{orientation as mode_of, rotation as start_rotation};
/// The turning itself (points, rects, events, page keys, pixels) is the SDK's.
pub use rosie_ui::rotate::{event, page_key, to_panel, to_ui, Mode, Rotation};

pub fn mode(app: &App) -> Mode {
    mode_of(&app.prefs)
}

/// Auto-rotate is the chosen mode.
pub fn auto(app: &App) -> bool {
    mode(app) == Mode::Auto
}

/// Turn the UI to `rot` now: resize everything that depends on the UI size (canvas, the
/// panel's picture, the refresh planner, the pointer, the open book laid out again at the
/// same place), and ask for ONE full-quality redraw of the whole panel. Returns the change to
/// draw (`None` when `rot` is the current rotation, or an app owns the panel). Does not change
/// the mode. The caller redraws (`App::redraw`), which then presents exactly one GC16
/// refresh of the whole panel.
///
/// Called by auto-rotate (`crate::orient::tick`) and by the settings and quick tiles.
pub fn apply(app: &mut App, p: &mut Platform, rot: Rotation) -> Option<Change> {
    // A hosted app draws on the panel in portrait itself (see `enter_app`).
    if rot == current(app) || app.quick.in_app {
        return None;
    }
    set(app, p, rot);
    app.prefs.set(OLD_ROTATION_PREF, rot.degrees());
    Some(Change::Screen)
}

/// The state change of [`apply`], without saving.
fn set(app: &mut App, p: &Platform, rot: Rotation) {
    let (pw, ph) = p.display.size();
    let (w, h) = rot.ui_size(pw, ph);
    // The mouse cursor stays on the same spot of the panel (clamped), shown if it was.
    let old = app.quick.rotation;
    let (ow, oh) = old.ui_size(pw, ph);
    let (cx, cy) = app.pointer.ptr.pos();
    let shown = app.pointer.drawn().is_some();
    app.quick.rotation = rot;
    app.resize(w, h);
    let (px, py) = to_panel(old, ow, oh, cx, cy);
    let (ux, uy) = to_ui(rot, w, h, px, py);
    let now = app.now_ms();
    app.pointer.ptr.place(w, h, ux, uy, shown, now);
    // Selections and the like are page coordinates of the old layout.
    crate::readx::resized(app);
    // The open book is laid out again for the new size, at the same place.
    crate::screens::reader::relayout(app);
    app.force_full();
}

/// Auto-rotate may turn the UI now (screen-level policy). Not while a hosted app is open:
/// it draws on the panel in portrait itself. Input timing (touch, page turns) is
/// `crate::orient`'s gate.
pub fn auto_allowed(app: &App) -> bool {
    !app.quick.in_app
}

/// The rotation the UI is drawn in now.
pub fn current(app: &App) -> Rotation {
    app.quick.rotation
}

/// A store app is about to run. Hosted apps are separate processes that draw on the panel
/// and read touches in the panel's own (portrait) frame and cannot follow a rotation, so the
/// UI goes back to portrait (state only: the app overwrites the panel, and the caller redraws
/// in full when it ends) and auto-rotation is paused. Hand the result to [`leave_app`].
pub fn enter_app(app: &mut App, p: &mut Platform) -> Rotation {
    let was = current(app);
    if was != Rotation::R0 {
        set(app, p, Rotation::R0);
    }
    app.quick.in_app = true;
    was
}

/// The app has ended: the UI turns back to `was` (the caller then redraws with a forced full
/// refresh, as `apps::Msg::Launch` does). Nothing is saved: the saved rotation never changed.
pub fn leave_app(app: &mut App, p: &mut Platform, was: Rotation) {
    app.quick.in_app = false;
    if was != Rotation::R0 {
        set(app, p, was);
    }
}

/// `display.present`, turned to the panel.
pub fn present(p: &mut Platform, rot: Rotation, c: &Canvas, plan: &[Refresh]) -> io::Result<()> {
    rosie_ui::rotate::present(p.display.as_mut(), rot, c, plan)
}

#[cfg(test)]
#[path = "rotate_tests.rs"]
mod tests;
