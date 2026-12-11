//! A mouse on an e-ink panel: pure state machine, no panel, no clock of its own.
//!
//! Input: `PointerEv` (relative counts, buttons, wheel) with a time in ms. Output: [`Out`]s
//! the app carries out: move or hide the cursor sprite, synthesized touches (so every screen
//! works unchanged through the gesture recognizer), page turns and Back.
//!
//! Design numbers, and why:
//! - **Frame period 100 ms.** The panel's Fast waveform takes about that long to settle, so a
//!   faster cursor could not be seen anyway; many reports (a gaming mouse sends 1000/s) fold
//!   into one cursor move. The first move after hidden draws at once (no lag to appear), and a
//!   button press draws any pending move first, so a click lands where the cursor shows.
//! - **Idle hide 3 s** without motion or buttons (never while a button is held): the sprite
//!   then costs nothing and cannot sit on text. It is erased with the content under it.
//! - **Acceleration**: gain in px per count, per frame, from the speed over the frame:
//!   `gain = 0.08 + 0.42 * min(v / 3000, 1)` with `v` in counts/s. A slow 1 cm/s hand move at
//!   1600 dpi (630 counts/s) gives 0.17 px/count (precise); a flick saturates at 0.5 px/count so
//!   a 30 cm/s sweep crosses the 825 px panel in ~0.1 s whatever the sensor's dpi (800..16000).
//! - **Sprite** 18 x 29 px: a classic arrow (white fill, black outline) so it shows on both
//!   black and white; hot spot is its top-left corner.
//! - **Rotation**: none applied to the motion. A mouse's counts are relative and in the user's
//!   frame (right is the user's right), and the UI is turned so that it is upright for the
//!   user, so a move right is +x in UI coordinates at every rotation. The position is always
//!   in UI coordinates; a rotation moves the cursor with [`Pointer::place`].
//!
//! Mapping: Left down/up = touch down/up at the cursor (a click is a tap, holding is a long
//! press, dragging is a swipe: Move touches follow the cursor once per frame); Right click =
//! long press (Down, then Up after the recognizer's long-press time); Middle and the side
//! button (BTN_SIDE) = Back; wheel = page turn.
use rosie_platform::{PointerButton, PointerEv, Rect, TouchPhase};

/// Cursor moves (and drag touches) at most this often.
pub const FRAME_MS: u64 = 100;
/// The cursor hides after this long without motion or buttons.
pub const IDLE_MS: u64 = 3000;
/// The touch id of the mouse (fingers have small ids).
pub const TOUCH_ID: u32 = 99;
/// A right click holds its synthetic touch this long: a little over the recognizer's 500 ms.
pub const LONG_MS: u64 = 520;
/// A wheel turn within this of the last accepted one is dropped (one page turn takes longer
/// than a detent, and a free-spinning wheel must not flip dozens of pages).
pub const WHEEL_GAP_MS: u64 = 200;
const BTN_SIDE: u16 = 0x113;
const GAIN_MIN: f32 = 0.08;
const GAIN_MAX: f32 = 0.5;
const GAIN_FULL_AT: f32 = 3000.0;

/// What the app does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Out {
    /// The sprite moves: erased at `from` (if drawn), drawn at `to` (None: hidden).
    Cursor { from: Option<(i32, i32)>, to: Option<(i32, i32)> },
    /// A touch for the gesture recognizer, in upright screen coordinates.
    Touch { phase: TouchPhase, x: i32, y: i32, time_ms: u64 },
    /// Turn pages: +1 forward, -1 back.
    Page(i32),
    Back,
}

pub struct Pointer {
    w: i32,
    h: i32,
    /// True position (fractions kept).
    x: f32,
    y: f32,
    /// Where the sprite is drawn now.
    drawn: Option<(i32, i32)>,
    moved_once: bool,
    pend_dx: f32,
    pend_dy: f32,
    pend_since: u64,
    pend_last: u64,
    last_flush: u64,
    last_activity: u64,
    left_down: bool,
    last_wheel: Option<u64>,
}

/// Gain (px per count) at `v` counts per second.
pub fn gain(v: f32) -> f32 {
    GAIN_MIN + (GAIN_MAX - GAIN_MIN) * (v / GAIN_FULL_AT).clamp(0.0, 1.0)
}

impl Pointer {
    pub fn new(w: u32, h: u32) -> Pointer {
        Pointer {
            w: w as i32,
            h: h as i32,
            x: w as f32 / 2.0,
            y: h as f32 / 2.0,
            drawn: None,
            moved_once: false,
            pend_dx: 0.0,
            pend_dy: 0.0,
            pend_since: 0,
            pend_last: 0,
            last_flush: 0,
            last_activity: 0,
            left_down: false,
            last_wheel: None,
        }
    }

    /// Where the sprite is on the panel (None: hidden).
    pub fn drawn(&self) -> Option<(i32, i32)> {
        self.drawn
    }

    /// The UI now has another size (a rotation): the cursor goes to (`x`, `y`) of the new
    /// `w` x `h` UI, clamped, and is shown there if `shown` (the caller's next full redraw
    /// draws it once). Pending motion and a held button are dropped; idle hiding restarts at `t`.
    pub fn place(&mut self, w: u32, h: u32, x: i32, y: i32, shown: bool, t: u64) {
        *self = Pointer::new(w, h);
        self.x = x.clamp(0, self.w - 1) as f32;
        self.y = y.clamp(0, self.h - 1) as f32;
        if shown {
            self.drawn = Some(self.pos());
            self.moved_once = true;
            self.last_activity = t;
            self.last_flush = t;
        }
    }

    /// The true position, whole pixels.
    pub fn pos(&self) -> (i32, i32) {
        (self.x as i32, self.y as i32)
    }

    fn has_pending(&self) -> bool {
        self.pend_dx != 0.0 || self.pend_dy != 0.0
    }

    /// Applies the accumulated counts; emits the cursor move (and drag touch).
    fn flush(&mut self, t: u64, out: &mut Vec<Out>) {
        if self.has_pending() {
            let dt = self.pend_last.saturating_sub(self.pend_since).max(8) as f32;
            let v = self.pend_dx.hypot(self.pend_dy) / dt * 1000.0;
            let g = gain(v);
            self.x = (self.x + self.pend_dx * g).clamp(0.0, (self.w - 1) as f32);
            self.y = (self.y + self.pend_dy * g).clamp(0.0, (self.h - 1) as f32);
            self.pend_dx = 0.0;
            self.pend_dy = 0.0;
            self.last_flush = t;
        }
        let to = Some(self.pos());
        if self.drawn != to {
            out.push(Out::Cursor { from: self.drawn, to });
            self.drawn = to;
            self.last_flush = t;
            if self.left_down {
                let (x, y) = self.pos();
                out.push(Out::Touch { phase: TouchPhase::Move, x, y, time_ms: t });
            }
        }
    }

    pub fn feed(&mut self, ev: PointerEv, t: u64, rotated: bool) -> Vec<Out> {
        self.feed_turned(ev, t, if rotated { 2 } else { 0 })
    }

    /// `feed` for a UI turned by `quarter_turns` (0..=3) clockwise. The turn does not change
    /// the motion (see the module docs: the mouse moves in the user's frame, the UI is upright
    /// for the user); it is taken so callers need not care.
    pub fn feed_turned(&mut self, ev: PointerEv, t: u64, _quarter_turns: u8) -> Vec<Out> {
        let mut out = Vec::new();
        match ev {
            PointerEv::Move { dx, dy } => {
                let (dx, dy) = (dx as f32, dy as f32);
                if !self.has_pending() {
                    self.pend_since = t;
                }
                self.pend_dx += dx;
                self.pend_dy += dy;
                self.pend_last = t;
                self.last_activity = t;
                self.moved_once = true;
                if self.drawn.is_none() || t >= self.last_flush + FRAME_MS {
                    self.flush(t, &mut out);
                }
            }
            PointerEv::Button { button, down } => {
                self.last_activity = t;
                match button {
                    PointerButton::Left => {
                        if down == self.left_down {
                            return out;
                        }
                        if down && !self.moved_once {
                            // Never moved: the cursor was never seen; this click only shows it.
                            self.moved_once = true;
                            self.flush(t, &mut out);
                            return out;
                        }
                        self.flush(t, &mut out);
                        self.left_down = down;
                        let (x, y) = self.pos();
                        let phase = if down { TouchPhase::Down } else { TouchPhase::Up };
                        out.push(Out::Touch { phase, x, y, time_ms: t });
                    }
                    PointerButton::Right if down && !self.left_down => {
                        self.flush(t, &mut out);
                        let (x, y) = self.pos();
                        out.push(Out::Touch { phase: TouchPhase::Down, x, y, time_ms: t });
                        out.push(Out::Touch { phase: TouchPhase::Up, x, y, time_ms: t + LONG_MS });
                    }
                    PointerButton::Middle if down => out.push(Out::Back),
                    PointerButton::Other(c) if down && c == BTN_SIDE => out.push(Out::Back),
                    _ => {}
                }
            }
            PointerEv::Wheel { dx, dy } => {
                // Away from the user (dy > 0) turns back; right (dx > 0) turns forward.
                let pages = if dy != 0 { -dy.signum() } else { dx.signum() };
                if pages != 0 && self.last_wheel.is_none_or(|w| t >= w + WHEEL_GAP_MS) {
                    self.last_wheel = Some(t);
                    out.push(Out::Page(pages));
                }
            }
        }
        out
    }

    /// Time passes: the pending move is drawn when its frame is due; an idle cursor hides.
    pub fn tick(&mut self, t: u64) -> Vec<Out> {
        let mut out = Vec::new();
        if self.has_pending() && t >= self.last_flush + FRAME_MS {
            self.flush(t, &mut out);
        }
        if let Some(d) = self.drawn {
            if !self.left_down && !self.has_pending() && t >= self.last_activity + IDLE_MS {
                out.push(Out::Cursor { from: Some(d), to: None });
                self.drawn = None;
            }
        }
        out
    }

    /// Milliseconds until `tick` has something to do.
    pub fn next_deadline_ms(&self, now: u64) -> Option<u64> {
        let mut d: Option<u64> = None;
        if self.has_pending() {
            d = Some((self.last_flush + FRAME_MS).saturating_sub(now));
        }
        if self.drawn.is_some() && !self.left_down {
            let i = (self.last_activity + IDLE_MS).saturating_sub(now);
            d = Some(d.map_or(i, |x| x.min(i)));
        }
        d
    }
}

// ------------------------------------------------------------------ the sprite

/// `X` black outline, `.` white fill, space transparent (12 x 19, scaled 3/2 when drawn).
const ARROW: [&str; 19] = [
    "X           ",
    "XX          ",
    "X.X         ",
    "X..X        ",
    "X...X       ",
    "X....X      ",
    "X.....X     ",
    "X......X    ",
    "X.......X   ",
    "X........X  ",
    "X.....XXXXX ",
    "X..X..X     ",
    "X.X X..X    ",
    "XX  X..X    ",
    "X    X..X   ",
    "     X..X   ",
    "      X..X  ",
    "      X..X  ",
    "       XX   ",
];
pub const SPRITE_W: u32 = 18;
pub const SPRITE_H: u32 = 29;

/// The grey (or None: transparent) of sprite pixel (`sx`, `sy`).
fn sprite_px(sx: u32, sy: u32) -> Option<u8> {
    let (cx, cy) = ((sx * 2 / 3) as usize, (sy * 2 / 3) as usize);
    match ARROW.get(cy)?.as_bytes().get(cx)? {
        b'X' => Some(0),
        b'.' => Some(255),
        _ => None,
    }
}

/// The screen area the sprite at (`x`, `y`) covers, clipped to a `w` x `h` screen.
pub fn sprite_rect(x: i32, y: i32, w: u32, h: u32) -> Rect {
    Rect::new(x, y, SPRITE_W, SPRITE_H).intersect(&Rect::new(0, 0, w, h))
}

/// Draws the sprite into a `w` x `h` grey buffer.
pub fn draw(pixels: &mut [u8], w: u32, h: u32, x: i32, y: i32) {
    for sy in 0..SPRITE_H {
        for sx in 0..SPRITE_W {
            let (px, py) = (x + sx as i32, y + sy as i32);
            if px < 0 || py < 0 || px >= w as i32 || py >= h as i32 {
                continue;
            }
            if let Some(g) = sprite_px(sx, sy) {
                pixels[py as usize * w as usize + px as usize] = g;
            }
        }
    }
}

/// Copies `r` from `from` to `to` (the content under an erased sprite).
pub fn restore(to: &mut [u8], from: &[u8], w: u32, r: Rect) {
    for y in r.y..r.bottom() {
        let o = y as usize * w as usize;
        to[o + r.x as usize..o + r.right() as usize].copy_from_slice(&from[o + r.x as usize..o + r.right() as usize]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = 825;
    const H: u32 = 1200;

    fn mv(dx: i32, dy: i32) -> PointerEv {
        PointerEv::Move { dx, dy }
    }
    fn btn(b: PointerButton, down: bool) -> PointerEv {
        PointerEv::Button { button: b, down }
    }
    fn cursors(o: &[Out]) -> usize {
        o.iter().filter(|o| matches!(o, Out::Cursor { .. })).count()
    }

    #[test]
    fn gain_curve() {
        assert!((gain(0.0) - 0.08).abs() < 1e-6);
        assert!((gain(1500.0) - 0.29).abs() < 1e-6);
        assert!((gain(3000.0) - 0.5).abs() < 1e-6);
        assert!((gain(1e6) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn hidden_until_first_motion_then_clamped() {
        let mut p = Pointer::new(W, H);
        assert_eq!(p.drawn(), None);
        assert_eq!(p.next_deadline_ms(0), None);
        let o = p.feed(mv(-100_000, -100_000), 10, false);
        assert_eq!(o, vec![Out::Cursor { from: None, to: Some((0, 0)) }]);
        let o = p.feed(mv(100_000, 100_000), 10_000, false);
        assert_eq!(o, vec![Out::Cursor { from: Some((0, 0)), to: Some((W as i32 - 1, H as i32 - 1)) }]);
    }

    #[test]
    fn many_moves_one_draw_per_frame() {
        let mut p = Pointer::new(W, H);
        p.feed(mv(1, 0), 1000, false); // appears
        let mut draws = 0;
        for i in 1..=99 {
            draws += cursors(&p.feed(mv(5, 0), 1000 + i, false)); // 1 kHz for 99 ms
        }
        assert_eq!(draws, 0, "moves inside a frame must not draw");
        assert_eq!(p.next_deadline_ms(1099), Some(1));
        let o = p.tick(1100);
        assert_eq!(cursors(&o), 1);
        assert!(p.drawn().unwrap().0 > 412);
        assert_eq!(p.tick(1100), vec![]);
        // 1000 reports over one second: about ten draws, not a thousand.
        let mut p = Pointer::new(W, H);
        let mut n = 0;
        for t in 0..1000 {
            n += cursors(&p.feed(mv(1, 0), 5000 + t, false));
            n += cursors(&p.tick(5000 + t));
        }
        assert!((9..=11).contains(&n), "{n}");
    }

    #[test]
    fn acceleration_fast_goes_farther_per_count() {
        let slow = {
            let mut p = Pointer::new(W, H);
            p.feed(mv(0, 0), 0, false);
            p.feed(mv(10, 0), 1, false);
            let x0 = p.pos().0;
            for t in 0..100 {
                p.feed(mv(1, 0), 200 + t * 10, false); // 100 counts/s
            }
            p.tick(1300);
            p.pos().0 - x0
        };
        let fast = {
            let mut p = Pointer::new(W, H);
            p.feed(mv(1, 0), 0, false);
            let x0 = p.pos().0;
            for t in 0..100 {
                p.feed(mv(1, 0), 200 + t, false); // 1 count per ms
            }
            p.tick(1300);
            p.pos().0 - x0
        };
        assert!(fast > slow, "fast {fast} slow {slow}");
        // 100 counts over 100 ms = 1000 counts/s: gain 0.08 + 0.42/3 = 0.22.
        assert!((20..=24).contains(&fast), "{fast}");
    }

    #[test]
    fn idle_hides_after_three_seconds() {
        let mut p = Pointer::new(W, H);
        p.feed(mv(50, 50), 1000, false);
        let at = p.drawn().unwrap();
        assert_eq!(p.next_deadline_ms(1000), Some(IDLE_MS));
        assert_eq!(p.tick(3999), vec![]);
        assert_eq!(p.tick(4000), vec![Out::Cursor { from: Some(at), to: None }]);
        assert_eq!(p.drawn(), None);
        assert_eq!(p.next_deadline_ms(4000), None);
        // Motion shows it again, at the same place plus the move.
        let o = p.feed(mv(10, 0), 9000, false);
        assert!(matches!(o[0], Out::Cursor { from: None, to: Some(_) }));
    }

    #[test]
    fn held_button_keeps_it_visible() {
        let mut p = Pointer::new(W, H);
        p.feed(mv(5, 5), 0, false);
        p.feed(btn(PointerButton::Left, true), 10, false);
        assert_eq!(p.tick(20_000), vec![]);
        assert!(p.drawn().is_some());
        p.feed(btn(PointerButton::Left, false), 20_001, false);
        assert_eq!(p.tick(23_001).len(), 1);
    }

    #[test]
    fn click_is_a_tap_at_the_cursor() {
        let mut p = Pointer::new(W, H);
        p.feed(mv(100, 100), 0, false);
        p.feed(mv(40, 40), 50, false); // pending, not drawn yet
        let (x, y) = {
            let o = p.feed(btn(PointerButton::Left, true), 60, false);
            // The pending move is drawn first, then the touch lands where the cursor shows.
            let Out::Cursor { to: Some(c), .. } = o[0] else { panic!("{o:?}") };
            assert_eq!(o[1], Out::Touch { phase: TouchPhase::Down, x: c.0, y: c.1, time_ms: 60 });
            c
        };
        let o = p.feed(btn(PointerButton::Left, false), 120, false);
        assert_eq!(o, vec![Out::Touch { phase: TouchPhase::Up, x, y, time_ms: 120 }]);
    }

    #[test]
    fn drag_sends_moves_per_frame() {
        let mut p = Pointer::new(W, H);
        p.feed(mv(100, 100), 0, false);
        p.feed(btn(PointerButton::Left, true), 10, false);
        let mut moves = 0;
        for t in 11..=300 {
            let o = p.feed(mv(2, 0), t, false);
            moves += o.iter().filter(|o| matches!(o, Out::Touch { phase: TouchPhase::Move, .. })).count();
        }
        assert!((2..=3).contains(&moves), "{moves}");
    }

    #[test]
    fn first_click_without_motion_only_shows() {
        let mut p = Pointer::new(W, H);
        let o = p.feed(btn(PointerButton::Left, true), 5, false);
        assert_eq!(o.len(), 1);
        assert!(matches!(o[0], Out::Cursor { from: None, to: Some((412, 600)) }));
        assert_eq!(p.feed(btn(PointerButton::Left, false), 6, false), vec![]);
    }

    #[test]
    fn right_click_is_a_long_press() {
        let mut p = Pointer::new(W, H);
        p.feed(mv(10, 10), 0, false);
        let o = p.feed(btn(PointerButton::Right, true), 1000, false);
        let (x, y) = p.pos();
        assert_eq!(
            o,
            vec![
                Out::Touch { phase: TouchPhase::Down, x, y, time_ms: 1000 },
                Out::Touch { phase: TouchPhase::Up, x, y, time_ms: 1000 + LONG_MS },
            ]
        );
        assert_eq!(p.feed(btn(PointerButton::Right, false), 1010, false), vec![]);
    }

    #[test]
    fn middle_and_side_are_back() {
        let mut p = Pointer::new(W, H);
        assert_eq!(p.feed(btn(PointerButton::Middle, true), 0, false), vec![Out::Back]);
        assert_eq!(p.feed(btn(PointerButton::Middle, false), 1, false), vec![]);
        assert_eq!(p.feed(btn(PointerButton::Other(0x113), true), 2, false), vec![Out::Back]);
        assert_eq!(p.feed(btn(PointerButton::Other(0x114), true), 3, false), vec![]);
    }

    #[test]
    fn wheel_turns_pages_and_is_debounced() {
        let mut p = Pointer::new(W, H);
        assert_eq!(p.feed(PointerEv::Wheel { dx: 0, dy: 1 }, 0, false), vec![Out::Page(-1)]);
        assert_eq!(p.feed(PointerEv::Wheel { dx: 0, dy: -1 }, 50, false), vec![]);
        assert_eq!(p.feed(PointerEv::Wheel { dx: 0, dy: -3 }, 300, false), vec![Out::Page(1)]);
        assert_eq!(p.feed(PointerEv::Wheel { dx: 1, dy: 0 }, 600, false), vec![Out::Page(1)]);
    }

    #[test]
    fn rotation_does_not_change_the_motion() {
        // Mouse right/down moves the cursor right/down on the screen as the user sees it, in
        // every rotation (the UI is upright for the user; portrait 825 x 1200, landscape 1200 x 825).
        for n in 0u8..4 {
            let (w, h) = if n % 2 == 0 { (W, H) } else { (H, W) };
            let mut p = Pointer::new(w, h);
            let (x0, y0) = p.pos();
            p.feed_turned(mv(300, 100), 0, n); // the first move shows the cursor at once
            let (x, y) = p.pos();
            assert!(x > x0 && y > y0, "{n} quarter turns: right and down: {x0},{y0} -> {x},{y}");
            assert!(x - x0 > y - y0, "{n}: the long count stays on x");
            p.feed_turned(mv(-600, -200), 200, n);
            let (x2, y2) = p.pos();
            assert!(x2 < x && y2 < y, "{n}: left and up");
        }
    }

    #[test]
    fn place_moves_and_clamps_and_keeps_it_shown() {
        let mut p = Pointer::new(W, H);
        p.feed(mv(10, 10), 0, false);
        assert!(p.drawn().is_some());
        // Turned to landscape: a portrait point beyond the new height is clamped.
        p.place(H, W, 1000, 1000, true, 50);
        assert_eq!(p.pos(), (1000, W as i32 - 1));
        assert_eq!(p.drawn(), Some(p.pos()), "shown at once: the next full redraw draws it");
        // It still hides when idle.
        assert!(p.tick(50 + IDLE_MS + 1).contains(&Out::Cursor { from: Some(p.pos()), to: None }));
        let mut q = Pointer::new(W, H);
        q.place(H, W, 5, 5, false, 0);
        assert_eq!(q.drawn(), None, "a hidden cursor stays hidden");
    }

    #[test]
    fn sprite_draws_clips_and_restores() {
        let mut px = vec![128u8; (W * H) as usize];
        let orig = px.clone();
        draw(&mut px, W, H, 10, 10);
        assert_eq!(px[10 * W as usize + 10], 0); // the tip is black
        assert!(px.iter().any(|&v| v == 255));
        // Off the corner: no panic, clipped rect.
        draw(&mut px, W, H, W as i32 - 3, H as i32 - 3);
        let r = sprite_rect(W as i32 - 3, H as i32 - 3, W, H);
        assert_eq!((r.w, r.h), (3, 3));
        let r = sprite_rect(10, 10, W, H);
        restore(&mut px, &orig, W, r);
        assert_eq!(px[10 * W as usize + 10], 128);
    }

}
