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
use rosie_platform::{Event, Frame, Key, Platform, Rect, Refresh};
use rosie_ui::canvas::Canvas;
use rosie_ui::refresh::Change;
use std::io;

/// The orientation mode pref: `auto`, `portrait`, `landscape`, `portrait-inverted`,
/// `landscape-inverted`.
pub const MODE_PREF: &str = "display.orientation";
/// 0.2.x prefs, read only as a fallback for [`MODE_PREF`].
pub const OLD_AUTO_PREF: &str = "display.auto_rotate";
pub const OLD_ROTATION_PREF: &str = "display.rotation";

/// A quarter-turn rotation of the UI on the panel (see the module doc for the conventions).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Rotation {
    #[default]
    R0,
    R90,
    R180,
    R270,
}

impl Rotation {
    pub const ALL: [Rotation; 4] = [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270];

    pub fn quarter_turns(self) -> u8 {
        match self {
            Rotation::R0 => 0,
            Rotation::R90 => 1,
            Rotation::R180 => 2,
            Rotation::R270 => 3,
        }
    }

    pub fn from_quarter_turns(n: u8) -> Rotation {
        Rotation::ALL[(n % 4) as usize]
    }

    pub fn degrees(self) -> u32 {
        self.quarter_turns() as u32 * 90
    }

    pub fn is_landscape(self) -> bool {
        matches!(self, Rotation::R90 | Rotation::R270)
    }

    /// The next rotation clockwise (the Rotate tile).
    pub fn next(self) -> Rotation {
        Rotation::from_quarter_turns(self.quarter_turns() + 1)
    }

    /// The UI's size for a panel of `pw` x `ph`.
    pub fn ui_size(self, pw: u32, ph: u32) -> (u32, u32) {
        if self.is_landscape() { (ph, pw) } else { (pw, ph) }
    }
}

/// Auto-rotate or one fixed rotation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Auto,
    Fixed(Rotation),
}

impl Mode {
    pub fn pref_value(self) -> &'static str {
        match self {
            Mode::Auto => "auto",
            Mode::Fixed(Rotation::R0) => "portrait",
            Mode::Fixed(Rotation::R90) => "landscape",
            Mode::Fixed(Rotation::R180) => "portrait-inverted",
            Mode::Fixed(Rotation::R270) => "landscape-inverted",
        }
    }

    pub fn parse(s: &str) -> Option<Mode> {
        Some(match s.trim() {
            "auto" => Mode::Auto,
            "portrait" => Mode::Fixed(Rotation::R0),
            "landscape" => Mode::Fixed(Rotation::R90),
            "portrait-inverted" => Mode::Fixed(Rotation::R180),
            "landscape-inverted" => Mode::Fixed(Rotation::R270),
            _ => return None,
        })
    }
}

/// The saved mode; without [`MODE_PREF`], the 0.2.x prefs; default fixed portrait (auto-rotate
/// is off by default until it has passed on the device).
pub fn mode_of(prefs: &Prefs) -> Mode {
    if let Some(m) = prefs.str(MODE_PREF).and_then(Mode::parse) {
        return m;
    }
    if prefs.bool(OLD_AUTO_PREF, false) {
        return Mode::Auto;
    }
    match prefs.get_or(OLD_ROTATION_PREF, 0u32) {
        180 => Mode::Fixed(Rotation::R180),
        _ => Mode::Fixed(Rotation::R0),
    }
}

pub fn mode(app: &App) -> Mode {
    mode_of(&app.prefs)
}

/// The rotation the UI starts in: the fixed mode's, or for Auto the last one applied
/// (`display.rotation`, 0 / 90 / 180 / 270; 0.2.x wrote 0 or 180). Reads only.
pub fn start_rotation(prefs: &Prefs) -> Rotation {
    match mode_of(prefs) {
        Mode::Fixed(r) => r,
        Mode::Auto => Rotation::from_quarter_turns((prefs.get_or(OLD_ROTATION_PREF, 0u32) / 90 % 4) as u8),
    }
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

/// UI point of a `w` x `h` UI turned by `rot` -> the panel point.
pub fn to_panel(rot: Rotation, w: u32, h: u32, x: i32, y: i32) -> (i32, i32) {
    let (w, h) = (w as i32, h as i32);
    match rot {
        Rotation::R0 => (x, y),
        Rotation::R90 => (h - 1 - y, x),
        Rotation::R180 => (w - 1 - x, h - 1 - y),
        Rotation::R270 => (y, w - 1 - x),
    }
}

/// Panel point -> the point of the `w` x `h` UI (inverse of [`to_panel`]).
pub fn to_ui(rot: Rotation, w: u32, h: u32, x: i32, y: i32) -> (i32, i32) {
    let (w, h) = (w as i32, h as i32);
    match rot {
        Rotation::R0 => (x, y),
        Rotation::R90 => (y, h - 1 - x),
        Rotation::R180 => (w - 1 - x, h - 1 - y),
        Rotation::R270 => (w - 1 - y, x),
    }
}

/// A rect of the `w` x `h` UI as the panel rect that covers the same pixels.
pub fn rect(rot: Rotation, r: Rect, w: u32, h: u32) -> Rect {
    let (w, h) = (w as i32, h as i32);
    let (rw, rh) = (r.w as i32, r.h as i32);
    match rot {
        Rotation::R0 => r,
        Rotation::R90 => Rect::new(h - r.y - rh, r.x, r.h, r.w),
        Rotation::R180 => Rect::new(w - r.x - rw, h - r.y - rh, r.w, r.h),
        Rotation::R270 => Rect::new(r.y, w - r.x - rw, r.h, r.w),
    }
}

/// A touch event as the UI sees it (`w` x `h` is the UI's size).
pub fn event(rot: Rotation, w: u32, h: u32, ev: Event) -> Event {
    match ev {
        Event::Touch { id, phase, x, y, time_ms } if rot != Rotation::R0 => {
            let (x, y) = to_ui(rot, w, h, x, y);
            Event::Touch { id, phase, x, y, time_ms }
        }
        e => e,
    }
}

/// The page key the reader means. The built-in page keys sit on the bottom bezel, Back on
/// the left in portrait (to be confirmed on the device). A key keeps its meaning by where
/// it is as the reader sees it: left or upper is Back, right or lower is Forward. Turned
/// to R180 or R90 (the key that was on the left is then on the right / lower) the two
/// swap; R270 keeps them. Only `Event::Key` goes through here: USB keyboards are
/// `Event::Typed` and mean the same in any rotation. Page-turn pedals and presenters also
/// arrive as `Event::Key`, indistinguishable from the bezel keys, so they swap with them.
pub fn page_key(rot: Rotation, key: Key) -> Key {
    let swap = matches!(rot, Rotation::R90 | Rotation::R180);
    match key {
        Key::PageBack if swap => Key::PageForward,
        Key::PageForward if swap => Key::PageBack,
        k => k,
    }
}

/// The UI frame as the panel's portrait frame, `pw` x `ph` (a new buffer).
pub fn turn_pixels(rot: Rotation, c: &Canvas) -> Vec<u8> {
    let (w, h) = (c.width as usize, c.height as usize);
    let src = &c.pixels;
    let mut dst = vec![255u8; w * h];
    match rot {
        Rotation::R0 => dst.copy_from_slice(src),
        Rotation::R180 => {
            for (d, s) in dst.iter_mut().zip(src.iter().rev()) {
                *d = *s;
            }
        }
        // Panel is h wide, w tall. UI (x, y) -> (h-1-y, x).
        Rotation::R90 => {
            for y in 0..h {
                let col = h - 1 - y;
                for x in 0..w {
                    dst[x * h + col] = src[y * w + x];
                }
            }
        }
        // UI (x, y) -> (y, w-1-x).
        Rotation::R270 => {
            for y in 0..h {
                for x in 0..w {
                    dst[(w - 1 - x) * h + y] = src[y * w + x];
                }
            }
        }
    }
    dst
}

/// `display.present`, turned to the panel.
pub fn present(p: &mut Platform, rot: Rotation, c: &Canvas, plan: &[Refresh]) -> io::Result<()> {
    if rot == Rotation::R0 {
        return p.display.present(&c.frame(), plan);
    }
    let px = turn_pixels(rot, c);
    let (pw, ph) = if rot.is_landscape() { (c.height, c.width) } else { (c.width, c.height) };
    let frame = Frame { width: pw, height: ph, pixels: &px };
    let plan: Vec<Refresh> = plan.iter().map(|r| Refresh { rect: rect(rot, r.rect, c.width, c.height), ..*r }).collect();
    p.display.present(&frame, &plan)
}

#[cfg(test)]
#[path = "rotate_tests.rs"]
mod tests;
