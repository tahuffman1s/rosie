//! Mouse: an e-ink cursor mapped onto Rosie's touch gestures.
//!
//! The logic is `rosie_ui::pointer` (pure, tested without a panel); this is the glue. The
//! cursor is an overlay: drawn over `App::shown` only (`App::overlay_cursor`), put back after
//! every redraw, never part of `canvas`. Touches are synthesized and go through the same
//! recognizer as fingers, so every screen works unchanged; Back and wheel use the existing
//! messages. Mouse motion is never turned (it is in the user's frame and the UI is upright
//! for the user, at every rotation); the synthesized touches are in UI coordinates already,
//! so they skip `crate::rotate`. A rotation keeps the cursor on its panel spot
//! (`crate::rotate::set`, `Pointer::place`) and the full redraw that follows draws it once.
use std::io;

use rosie_platform::{Event, Platform};
use rosie_ui::pointer::{Out, Pointer};

use crate::app::{App, Msg};

pub struct State {
    pub(crate) ptr: Pointer,
}

impl State {
    pub fn new(w: u32, h: u32) -> State {
        State { ptr: Pointer::new(w, h) }
    }
    /// Where the cursor is on the panel (None: hidden).
    pub fn drawn(&self) -> Option<(i32, i32)> {
        self.ptr.drawn()
    }
    pub fn next_deadline_ms(&self, now: u64) -> Option<u64> {
        self.ptr.next_deadline_ms(now)
    }
}

/// A mouse step (`Event::Pointer`).
pub fn event(app: &mut App, p: &mut Platform, ev: Event) -> io::Result<()> {
    let Event::Pointer { ev, time_ms } = ev else { return Ok(()) };
    if app.overnight.headless {
        return Ok(());
    }
    let outs = app.pointer.ptr.feed_turned(ev, time_ms, app.quick.rotation.quarter_turns());
    run(app, p, outs)
}

/// Time passes (the sim advances its clock by the deadline): pending move, idle hide.
pub fn tick(app: &mut App, p: &mut Platform) -> io::Result<bool> {
    let outs = app.pointer.ptr.tick(app.now_ms());
    let any = !outs.is_empty();
    run(app, p, outs)?;
    Ok(any)
}

fn run(app: &mut App, p: &mut Platform, outs: Vec<Out>) -> io::Result<()> {
    for o in outs {
        match o {
            Out::Cursor { from, to } => app.overlay_cursor(p, from, to)?,
            Out::Touch { phase, x, y, time_ms } => {
                app.feed_touch(p, Event::Touch { id: rosie_ui::pointer::TOUCH_ID, phase, x, y, time_ms })?
            }
            Out::Back => app.dispatch(p, Msg::Back)?,
            Out::Page(d) => page(app, p, d)?,
        }
    }
    Ok(())
}

/// The wheel: pages in a book and in paged lists; panning when a zoomed fixed-layout page
/// is open (there a swipe up moves the view down, as a wheel turned toward the user does).
fn page(app: &mut App, p: &mut Platform, d: i32) -> io::Result<()> {
    if !app.usb.locked() && crate::readx::pannable(app) {
        if let Some(c) = crate::readx::pan(app, 0, -d) {
            return app.redraw(p, c);
        }
        return Ok(());
    }
    app.dispatch(p, if d > 0 { Msg::PageNext } else { Msg::PagePrev })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Screen, Tab};
    use crate::mock;
    use rosie_platform::sim::{self, SimHandle};
    use rosie_platform::{PointerButton, PointerEv, Rect, Refresh, Waveform};
    use rosie_ui::refresh::Change;

    struct Rig {
        _root: mock::TempRoot,
        p: Platform,
        st: SimHandle,
        app: App,
        t: u64,
    }

    impl Rig {
        fn new(name: &str) -> Rig {
            let root = mock::TempRoot::new(name);
            let (mut p, st) = sim::headless_in(root.path());
            mock::write_demo_library(&p.system.paths().books).unwrap();
            let mut app = App::new(&p, true);
            mock::apply_demo_state(&mut app.lib, false).unwrap();
            app.changed();
            app.redraw(&mut p, Change::Screen).unwrap();
            Rig { _root: root, p, st, app, t: 1000 }
        }
        fn send(&mut self, evs: Vec<PointerEv>, gap: u64) {
            let batch = evs
                .into_iter()
                .map(|ev| {
                    self.t += gap;
                    Event::Pointer { ev, time_ms: self.t }
                })
                .collect();
            self.st.borrow_mut().script.push_back(batch);
            self.app.step(&mut self.p, None).unwrap();
        }
        fn settle(&mut self) {
            while self.app.step(&mut self.p, None).unwrap() {}
        }
        fn pos(&self) -> (i32, i32) {
            self.app.pointer.ptr.pos()
        }
        /// Moves the cursor onto (x, y) the way a hand does: big strokes (saturated gain, so
        /// 2 counts per pixel), each in its own frame.
        fn goto(&mut self, x: i32, y: i32) {
            for _ in 0..8 {
                let (cx, cy) = self.pos();
                let (dx, dy) = (x - cx, y - cy);
                if dx.abs() < 12 && dy.abs() < 12 {
                    break;
                }
                self.t += 200;
                self.send(vec![PointerEv::Move { dx: dx * 2, dy: dy * 2 }], 0);
            }
            let (cx, cy) = self.pos();
            assert!((cx - x).abs() < 12 && (cy - y).abs() < 12, "cursor at {cx},{cy}, wanted {x},{y}");
        }
        fn button(&mut self, b: PointerButton, down: bool, gap: u64) {
            self.send(vec![PointerEv::Button { button: b, down }], gap);
        }
        fn click(&mut self) {
            self.t += 300;
            self.button(PointerButton::Left, true, 0);
            self.button(PointerButton::Left, false, 60);
            self.settle();
        }
        fn refreshes(&self) -> Vec<Refresh> {
            self.st.borrow().refreshes.clone()
        }
    }

    fn center(r: Rect) -> (i32, i32) {
        (r.x + r.w as i32 / 2, r.y + r.h as i32 / 2)
    }

    #[test]
    fn hidden_at_start_and_shown_by_motion() {
        let mut r = Rig::new("ptr-start");
        assert_eq!(r.app.pointer.drawn(), None);
        let before = r.st.borrow().screen.clone();
        r.send(vec![PointerEv::Move { dx: 5, dy: 5 }], 0);
        assert!(r.app.pointer.drawn().is_some());
        assert_ne!(r.st.borrow().screen, before, "the cursor is on the panel");
    }

    #[test]
    fn click_on_a_library_item_opens_it() {
        let mut r = Rig::new("ptr-click");
        let id = r.app.current().unwrap().id;
        // Home: the Continue button of the book being read.
        let (_, btn) = (0..1200)
            .step_by(3)
            .flat_map(|y| (0..825).step_by(3).map(move |x| (x, y)))
            .find_map(|(x, y)| r.app.hit(x, y).filter(|(m, _)| *m == crate::app::Msg::Read(id)))
            .unwrap();
        let (x, y) = center(btn);
        r.goto(x, y);
        r.click();
        assert_eq!(r.app.screen, Screen::Reader(id));
    }

    #[test]
    fn click_on_a_cover_opens_details_and_middle_goes_back() {
        let mut r = Rig::new("ptr-back");
        r.app.dispatch(&mut r.p, Msg::Tab(Tab::Library)).unwrap();
        r.goto(100, 400);
        r.click();
        assert!(matches!(r.app.screen, Screen::Details(_)), "{:?}", r.app.screen);
        r.t += 300;
        r.button(PointerButton::Middle, true, 0);
        r.button(PointerButton::Middle, false, 10);
        assert_eq!(r.app.screen, Screen::Root(Tab::Library));
    }

    #[test]
    fn right_click_is_a_long_press() {
        let mut r = Rig::new("ptr-right");
        r.app.dispatch(&mut r.p, Msg::Tab(Tab::Library)).unwrap();
        r.goto(100, 400);
        r.t += 300;
        r.button(PointerButton::Right, true, 0);
        r.button(PointerButton::Right, false, 30);
        assert_eq!(r.app.screen, Screen::Root(Tab::Library));
        assert!(r.app.shelf.menu.is_some(), "the book's action sheet opened");
    }

    #[test]
    fn held_left_button_long_presses() {
        let mut r = Rig::new("ptr-hold");
        r.app.dispatch(&mut r.p, Msg::Tab(Tab::Library)).unwrap();
        r.goto(100, 400);
        r.t += 300;
        r.button(PointerButton::Left, true, 0);
        r.settle(); // the recognizer's timer fires
        assert!(r.app.shelf.menu.is_some());
    }

    #[test]
    fn drag_left_is_a_swipe() {
        let mut r = Rig::new("ptr-drag");
        r.app.dispatch(&mut r.p, Msg::Tab(Tab::Library)).unwrap();
        r.goto(600, 700);
        r.t += 300;
        r.button(PointerButton::Left, true, 0);
        for _ in 0..4 {
            r.t += 120;
            r.send(vec![PointerEv::Move { dx: -150, dy: 0 }], 0);
        }
        r.button(PointerButton::Left, false, 120);
        r.settle();
        assert_eq!(r.app.page, 1, "swipe left turned the page");
    }

    #[test]
    fn wheel_turns_pages() {
        let mut r = Rig::new("ptr-wheel");
        r.app.dispatch(&mut r.p, Msg::Tab(Tab::Library)).unwrap();
        r.send(vec![PointerEv::Wheel { dx: 0, dy: -1 }], 0);
        assert_eq!(r.app.page, 1, "wheel toward the user: next");
        r.send(vec![PointerEv::Wheel { dx: 0, dy: 1 }], 300);
        assert_eq!(r.app.page, 0, "wheel away: previous");
    }

    /// The panel point where the sprite's tip is drawn, for a cursor at UI point `ui`.
    fn panel_of(r: &Rig, ui: (i32, i32)) -> (i32, i32) {
        let rot = crate::rotate::current(&r.app);
        let (w, h) = rot.ui_size(825, 1200);
        crate::rotate::to_panel(rot, w, h, ui.0, ui.1)
    }

    /// Mouse right/down is right/down on the screen as the user sees it, in every rotation, the
    /// sprite is drawn where the cursor is, and a click lands under it.
    #[test]
    fn motion_follows_the_hand_in_every_rotation() {
        use crate::rotate::Rotation;
        for rot in [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270] {
            let mut r = Rig::new(&format!("ptr-rot{}", rot.degrees()));
            crate::rotate::apply(&mut r.app, &mut r.p, rot);
            r.app.redraw(&mut r.p, Change::Screen).unwrap();
            r.app.dispatch(&mut r.p, Msg::Tab(Tab::Library)).unwrap();
            let (x0, y0) = r.pos();
            r.send(vec![PointerEv::Move { dx: 200, dy: 100 }], 0);
            let (x1, y1) = r.pos();
            assert!(x1 > x0 && y1 > y0, "{rot:?}: right and down in the UI: {x0},{y0} -> {x1},{y1}");
            // The tip is black on the panel at the cursor's panel point.
            let (px, py) = panel_of(&r, (x1, y1));
            assert_eq!(r.st.borrow().screen[(py * 825 + px) as usize], 0, "{rot:?}: sprite tip at {px},{py}");
            r.goto(100, 400);
            r.click();
            assert!(matches!(r.app.screen, Screen::Details(_)), "{rot:?}: {:?}", r.app.screen);
        }
    }

    /// Turning the UI while the cursor shows: it stays on its panel spot (clamped into the new
    /// size) and is drawn exactly once by the full redraw.
    #[test]
    fn rotation_keeps_the_cursor_and_draws_it_once() {
        use crate::rotate::Rotation;
        let mut r = Rig::new("ptr-turn");
        r.goto(700, 1100);
        let before = panel_of(&r, r.pos());
        crate::rotate::apply(&mut r.app, &mut r.p, Rotation::R90);
        let n = r.refreshes().len();
        r.app.redraw(&mut r.p, Change::Screen).unwrap();
        let shown = r.app.pointer.drawn().expect("still shown");
        assert_eq!(shown, r.pos());
        let (w, h) = Rotation::R90.ui_size(825, 1200);
        assert!(shown.0 < w as i32 && shown.1 < h as i32, "inside the landscape UI: {shown:?}");
        let after = panel_of(&r, shown);
        assert!((after.0 - before.0).abs() <= 1 && (after.1 - before.1).abs() <= 1, "same panel spot: {before:?} {after:?}");
        let (px, py) = after;
        assert_eq!(r.st.borrow().screen[(py * 825 + px) as usize], 0, "drawn");
        // One full redraw, then the cursor once: no further cursor updates on their own.
        let added = r.refreshes().len() - n;
        assert!(added >= 1, "{added}");
        let m = r.refreshes().len();
        r.app.step(&mut r.p, None).unwrap();
        let again: Vec<_> = r.refreshes()[m..].iter().filter(|f| f.rect.w <= 40 && f.rect.h <= 40).cloned().collect();
        assert!(again.is_empty(), "the cursor is not drawn again: {again:?}");
    }

    #[test]
    fn burst_is_coalesced_then_cleaned_and_idle_hides() {
        let mut r = Rig::new("ptr-burst");
        let screen0 = r.st.borrow().screen.clone();
        let n = r.refreshes().len();
        // Half a second of a 1 kHz mouse in one go.
        r.send((0..500).map(|i| PointerEv::Move { dx: 2 + i % 3, dy: 1 }).collect(), 1);
        let burst = r.refreshes()[n..].to_vec();
        for (i, f) in burst.iter().enumerate() {
            eprintln!("burst {i}: {:?} {:?}", f.waveform, f.rect);
        }
        assert!(!burst.is_empty() && burst.len() <= 12, "500 reports became {} updates", burst.len());
        assert!(burst.iter().all(|f| f.waveform == Waveform::Fast), "{burst:?}");
        assert!(burst.iter().all(|f| f.rect.w <= 200 && f.rect.h <= 200), "only small rects: {burst:?}");
        let m = r.refreshes().len();
        r.settle();
        let rest = r.refreshes()[m..].to_vec();
        for (i, f) in rest.iter().enumerate() {
            eprintln!("after {i}: {:?} {:?}", f.waveform, f.rect);
        }
        // The clean-up (quality) and the idle hide (quality) both happened; nothing fast left.
        assert!(rest.iter().any(|f| f.waveform != Waveform::Fast), "{rest:?}");
        assert_eq!(r.st.borrow().fast_pixels(), 0);
        assert_eq!(r.app.pointer.drawn(), None, "hidden after idle");
        assert_eq!(r.st.borrow().screen, screen0, "no cursor left on the panel");
        assert_eq!(r.st.borrow().screen, r.app.shown_pixels());
    }

    #[test]
    fn cursor_survives_a_redraw_but_not_in_the_canvas() {
        let mut r = Rig::new("ptr-redraw");
        r.send(vec![PointerEv::Move { dx: 50, dy: 50 }], 0);
        let at = r.app.pointer.drawn().unwrap();
        r.app.dispatch(&mut r.p, Msg::Tab(Tab::Library)).unwrap();
        assert_eq!(r.app.pointer.drawn(), Some(at));
        // The new screen is on the panel with the cursor over it (tip pixel is the outline).
        assert_eq!(r.st.borrow().screen[at.1 as usize * 825 + at.0 as usize], 0);
        // After the idle hide the panel shows exactly the redrawn screen again.
        r.settle();
        assert_eq!(r.st.borrow().screen, r.app.shown_pixels());
        assert_eq!(r.app.pointer.drawn(), None);
        let after = r.st.borrow().screen.clone();
        r.app.redraw(&mut r.p, Change::Content).unwrap();
        assert_eq!(r.st.borrow().screen, after, "nothing of the cursor was baked in");
    }

    /// `ROSIE_POINTER_SHOTS=<dir> cargo test -p rosie pointer_shots`: PNGs of the panel.
    #[test]
    fn pointer_shots() {
        let Some(dir) = std::env::var_os("ROSIE_POINTER_SHOTS") else { return };
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut r = Rig::new("ptr-shots");
        r.app.dispatch(&mut r.p, Msg::Tab(Tab::Library)).unwrap();
        r.settle();
        r.st.borrow().save_png(&dir.join("1-no-cursor.png")).unwrap();
        r.goto(200, 330);
        r.st.borrow().save_png(&dir.join("2-cursor-fast.png")).unwrap();
        r.settle(); // clean-up
        r.st.borrow().save_png(&dir.join("3-after-idle-hidden.png")).unwrap();
        r.goto(560, 330);
        r.settle();
        r.send(vec![PointerEv::Move { dx: 1, dy: 1 }], 0);
        r.st.borrow().save_png(&dir.join("4-shown-again.png")).unwrap();
    }
}
