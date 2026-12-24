//! Moving pictures on the panel: the screen mode for games.
//!
//! E-ink takes about an eighth of a second to turn a pixel from white to black, and the
//! quick mode that does it leaves shadows. A game that waits for the whole panel before
//! it shows its next picture answers a button late; one that never cleans up plays in
//! fog. [`GameScreen`] does neither:
//!
//! - **Nothing waits for the panel.** The picture is cut into tiles. A tile that changes
//!   is sent at once, in the quick mode, whatever the rest of the panel is doing: the
//!   driver starts every idle pixel on the next panel frame (12 ms). The display is in
//!   its game mode ([`rosie_platform::Display::game_mode`]), so a pixel that is still on
//!   its way from an earlier picture is turned around instead of being waited for.
//! - **A tile that keeps changing is paced by itself.** It is sent again only after
//!   [`Options::tile_gap_ms`], the time the quick mode takes, so that every picture of it
//!   that is shown is shown whole; other tiles do not wait for it. The first change of a
//!   tile that stood still (a button was pressed) therefore always goes out at once.
//! - **While anything moves, nothing is cleaned and nothing flashes.** Greys stay a
//!   pattern of black and white dots: a clean-up in the middle of play is a shimmer, and
//!   a pixel that is on its way to a grey cannot follow the game.
//! - **When the whole picture has stood still** for [`Options::still_ms`], what was drawn
//!   quick is drawn once in clean greys, changed pixels only, without a flash.
//! - **Leaving the greys.** The quickest mode drives a pixel only from black or white. A
//!   tile that was cleaned is therefore sent in the two-level mode that also drives from
//!   greys the first time it changes again ([`Step::leave`]), and in the quickest from
//!   then on.
//!
//! The game keeps its own canvas of the whole screen and paints into it when asked, in
//! one of two ways ([`Quality`]): quick (black and white, greys as a fixed pattern of
//! dots) or clean (the panel's greys).
//!
//! ```ignore
//! let mut screen = GameScreen::open(cx, PICTURE, 40, Options::default());
//! loop {
//!     // ... run the game; for every part of the picture that changed:
//!     screen.changed(rect, now_ms);
//!     screen.show(cx, &mut canvas, now_ms, |c, rect, quality| paint(c, rect, quality));
//! }
//! screen.close(cx);
//! ```
//!
//! [`Tiles`] is the policy alone (pure: time is passed in), for a program that presents
//! by itself.
use std::collections::VecDeque;

use rosie_platform::{Rect, Refresh, Waveform};
use rosie_ui::canvas::Canvas;

use crate::Ctx;

/// How a part of the picture is to be painted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    /// For the quick mode: what moves. Black and white (or the four greys of
    /// [`Waveform::Du4`]), greys as a pattern that does not move with the picture.
    Quick,
    /// For the clean-up: the panel's sixteen greys.
    Clean,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// The mode for what moves. `None`: the panel's quickest two-level mode.
    pub quick: Option<Waveform>,
    /// The least time between two quick updates of the same tile (ms).
    pub tile_gap_ms: u64,
    /// When no tile has changed for this long, what was drawn quick is cleaned (ms).
    pub still_ms: u64,
    /// Quick updates after which a tile's clean-up is a flash of that tile, which takes
    /// the quick mode's shadows away. 0: never flash.
    pub flash_wear: u16,
}

impl Default for Options {
    fn default() -> Options {
        Options { quick: None, tile_gap_ms: 120, still_ms: 1000, flash_wear: 0 }
    }
}

/// Tiles `col .. col + cols`, `row .. row + rows`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cells {
    pub col: usize,
    pub row: usize,
    pub cols: usize,
    pub rows: usize,
}

impl Cells {
    fn area(&self) -> usize {
        self.cols * self.rows
    }
    fn join(&self, o: &Cells) -> Cells {
        let (c0, r0) = (self.col.min(o.col), self.row.min(o.row));
        let (c1, r1) = ((self.col + self.cols).max(o.col + o.cols), (self.row + self.rows).max(o.row + o.rows));
        Cells { col: c0, row: r0, cols: c1 - c0, rows: r1 - r0 }
    }
}

/// What to send now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Step {
    /// Paint these quick: exactly the tiles that go out now.
    pub paint: Vec<Cells>,
    /// Then send these in the quick mode: the same tiles in few rectangles, which may
    /// take in tiles that were not painted (nothing changes there, so nothing is driven).
    pub quick: Vec<Cells>,
    /// Sent before `quick`, in the two-level mode that drives from greys: tiles that
    /// were clean and change again. Painted quick too (they are in `paint`).
    pub leave: Vec<Cells>,
    /// Paint clean, send in a grey mode, changed pixels only.
    pub clean: Vec<Cells>,
    /// Paint clean, send in the flashing grey mode, every pixel.
    pub flash: Vec<Cells>,
}

impl Step {
    pub fn is_empty(&self) -> bool {
        self.paint.is_empty() && self.quick.is_empty() && self.leave.is_empty() && self.clean.is_empty() && self.flash.is_empty()
    }
}

#[derive(Clone, Copy)]
struct Tile {
    /// Changed, not sent yet.
    pending: bool,
    /// Shown in the quick mode: to be cleaned.
    rough: bool,
    /// Quick updates since its last flash.
    wear: u16,
    sent: Option<u64>,
    /// Shown in the panel's greys (drawn clean): the quickest mode does not drive it.
    grey: bool,
}

impl Default for Tile {
    fn default() -> Tile {
        Tile { pending: false, rough: false, wear: 0, sent: None, grey: true }
    }
}

/// The most rectangles one step sends in the quick mode.
const MAX_QUICK: usize = 6;
/// The most for a clean-up (each kind).
const MAX_CLEAN: usize = 4;
/// The driver takes 64 updates in flight; stay well below.
const MAX_IN_FLIGHT: usize = 48;
/// How long an update is counted as in flight (ms): generous.
const QUICK_FLIGHT_MS: u64 = 250;
const CLEAN_FLIGHT_MS: u64 = 900;

/// The policy: which tiles go to the panel now, and how. See the module text.
pub struct Tiles {
    cols: usize,
    rows: usize,
    t: Vec<Tile>,
    opts: Options,
    /// When the picture last changed anywhere.
    changed_ms: u64,
    /// When the updates sent stop counting as in flight.
    flight: VecDeque<u64>,
}

impl Tiles {
    pub fn new(cols: usize, rows: usize, opts: Options) -> Tiles {
        Tiles { cols, rows, t: vec![Tile::default(); cols * rows], opts, changed_ms: 0, flight: VecDeque::new() }
    }

    pub fn size(&self) -> (usize, usize) {
        (self.cols, self.rows)
    }

    /// The picture changed in this tile.
    pub fn mark(&mut self, col: usize, row: usize, now_ms: u64) {
        if col < self.cols && row < self.rows {
            self.t[row * self.cols + col].pending = true;
            self.changed_ms = now_ms;
        }
    }

    pub fn mark_cells(&mut self, c: Cells, now_ms: u64) {
        for row in c.row..c.row + c.rows {
            for col in c.col..c.col + c.cols {
                self.mark(col, row, now_ms);
            }
        }
    }

    /// The whole picture was drawn clean by other means (a full redraw): nothing is
    /// pending, rough or worn.
    pub fn reset(&mut self) {
        self.t.fill(Tile::default());
    }

    /// Nothing to send, now or later, until the picture changes.
    pub fn at_rest(&self) -> bool {
        self.t.iter().all(|t| !t.pending && !t.rough)
    }

    /// A quick update of these tiles did not reach the panel: they are sent again.
    pub fn not_sent(&mut self, c: Cells) {
        for row in c.row..(c.row + c.rows).min(self.rows) {
            for col in c.col..(c.col + c.cols).min(self.cols) {
                let t = &mut self.t[row * self.cols + col];
                t.pending = true;
                t.sent = None;
            }
        }
    }

    fn in_flight(&mut self, now_ms: u64) -> usize {
        while self.flight.front().is_some_and(|t| *t <= now_ms) {
            self.flight.pop_front();
        }
        self.flight.len()
    }

    /// What goes to the panel at `now_ms`. The caller sends all of it (or reports with
    /// [`not_sent`](Self::not_sent)).
    pub fn step(&mut self, now_ms: u64) -> Step {
        let o = self.opts;
        let mut step = Step::default();
        let flying = self.in_flight(now_ms);

        // What moves.
        let due: Vec<bool> = self.t.iter().map(|t| t.pending && t.sent.is_none_or(|s| now_ms.saturating_sub(s) >= o.tile_gap_ms)).collect();
        if due.contains(&true) && flying + 2 <= MAX_IN_FLIGHT {
            let room = ((MAX_IN_FLIGHT - flying) / 2).min(MAX_QUICK);
            let part = |grey: bool| -> Vec<bool> { self.t.iter().zip(&due).map(|(t, d)| *d && t.grey == grey).collect() };
            let (leave, quick) = (part(true), part(false));
            step.paint = exact(&due, self.cols, self.rows);
            if leave.contains(&true) {
                step.leave = merge(&leave, self.cols, self.rows, room);
            }
            if quick.contains(&true) {
                step.quick = merge(&quick, self.cols, self.rows, room);
            }
            for (t, d) in self.t.iter_mut().zip(&due) {
                if *d {
                    t.pending = false;
                    t.rough = true;
                    t.grey = false;
                    t.wear = t.wear.saturating_add(1);
                    t.sent = Some(now_ms);
                }
            }
            self.flight.extend(std::iter::repeat_n(now_ms + QUICK_FLIGHT_MS, step.quick.len() + step.leave.len()));
        }

        // The whole picture has come to rest.
        let still = now_ms.saturating_sub(self.changed_ms) >= o.still_ms && !self.t.iter().any(|t| t.pending);
        if still && self.t.iter().any(|t| t.rough) && self.flight.len() + MAX_CLEAN <= MAX_IN_FLIGHT {
            let rough: Vec<bool> = self.t.iter().map(|t| t.rough).collect();
            let worn = o.flash_wear > 0 && self.t.iter().any(|t| t.rough && t.wear >= o.flash_wear);
            // Nothing moves: the rectangles may take in tiles that are clean already.
            let cells = merge(&rough, self.cols, self.rows, MAX_CLEAN);
            for t in self.t.iter_mut().filter(|t| t.rough) {
                t.rough = false;
                t.grey = true;
                if worn {
                    t.wear = 0;
                }
            }
            self.flight.extend(std::iter::repeat_n(now_ms + CLEAN_FLIGHT_MS, cells.len()));
            // Kept in order of expiry.
            self.flight.make_contiguous().sort_unstable();
            if worn {
                step.flash = cells;
            } else {
                step.clean = cells;
            }
        }
        step
    }
}

/// The marked tiles as rectangles that hold nothing else: runs of a row, joined with the
/// same run in the rows below.
fn exact(mask: &[bool], cols: usize, rows: usize) -> Vec<Cells> {
    let mut out: Vec<Cells> = Vec::new();
    for row in 0..rows {
        let mut col = 0;
        while col < cols {
            if !mask[row * cols + col] {
                col += 1;
                continue;
            }
            let start = col;
            while col < cols && mask[row * cols + col] {
                col += 1;
            }
            match out.iter_mut().find(|c| c.col == start && c.cols == col - start && c.row + c.rows == row) {
                Some(c) => c.rows += 1,
                None => out.push(Cells { col: start, row, cols: col - start, rows: 1 }),
            }
        }
    }
    out
}

/// The marked tiles in at most `max` rectangles, which may take in unmarked tiles: the
/// two whose joining adds the least are joined until they are few enough.
fn merge(mask: &[bool], cols: usize, rows: usize, max: usize) -> Vec<Cells> {
    let mut v = exact(mask, cols, rows);
    while v.len() > max.max(1) {
        let mut best = (usize::MAX, 0, 1);
        for i in 0..v.len() {
            for j in i + 1..v.len() {
                // Tiles the joined rectangle takes in that neither held (they may overlap).
                let extra = v[i].join(&v[j]).area().saturating_sub(v[i].area() + v[j].area());
                if extra < best.0 {
                    best = (extra, i, j);
                }
            }
        }
        let (_, i, j) = best;
        let joined = v[i].join(&v[j]);
        v.swap_remove(j);
        v[i] = joined;
    }
    v
}

/// The game's picture on the panel. See the module text.
pub struct GameScreen {
    tiles: Tiles,
    area: Rect,
    tile: u32,
    quick: Waveform,
    /// The two-level mode that also drives a pixel from a grey.
    leave: Waveform,
}

impl GameScreen {
    /// `area`: where the picture is on the screen. `tile`: the size of a tile in screen
    /// pixels (40 is a good size; a multiple of the game's own dot or tile size avoids
    /// seams). Switches the display to its game mode: call [`close`](Self::close) when
    /// the game is left, also for its menus.
    pub fn open(cx: &mut Ctx, area: Rect, tile: u32, opts: Options) -> GameScreen {
        let tile = tile.max(8);
        let d = &mut cx.platform_mut().display;
        d.game_mode(true);
        // Direct where the panel has it now; the display shows it as Fast when it has not.
        let caps = d.caps();
        let quick = opts.quick.unwrap_or(if caps.direct {
            Waveform::Direct
        } else if caps.fast {
            Waveform::Fast
        } else {
            Waveform::A2
        });
        let (cols, rows) = (area.w.div_ceil(tile) as usize, area.h.div_ceil(tile) as usize);
        let leave = if matches!(quick, Waveform::A2 | Waveform::Fast | Waveform::Direct) { Waveform::Du } else { quick };
        GameScreen { tiles: Tiles::new(cols, rows, opts), area, tile, quick, leave }
    }

    /// Back to the ordinary screen mode.
    pub fn close(self, cx: &mut Ctx) {
        cx.platform_mut().display.game_mode(false);
    }

    /// The display left and came back (the reader slept): game mode again.
    pub fn resume(&mut self, cx: &mut Ctx) {
        cx.platform_mut().display.game_mode(true);
    }

    pub fn tiles(&mut self) -> &mut Tiles {
        &mut self.tiles
    }

    fn rect(&self, c: Cells) -> Rect {
        let r = Rect::new(self.area.x + (c.col as u32 * self.tile) as i32, self.area.y + (c.row as u32 * self.tile) as i32, c.cols as u32 * self.tile, c.rows as u32 * self.tile);
        r.intersect(&self.area)
    }

    /// The picture changed in `r` (screen pixels).
    pub fn changed(&mut self, r: Rect, now_ms: u64) {
        let r = r.intersect(&self.area);
        if r.is_empty() {
            return;
        }
        let t = self.tile as i32;
        let (c0, r0) = ((r.x - self.area.x) / t, (r.y - self.area.y) / t);
        let (c1, r1) = ((r.right() - 1 - self.area.x) / t, (r.bottom() - 1 - self.area.y) / t);
        self.tiles.mark_cells(Cells { col: c0 as usize, row: r0 as usize, cols: (c1 - c0 + 1) as usize, rows: (r1 - r0 + 1) as usize }, now_ms);
    }

    /// The game drew the whole screen itself, clean (after a menu, after sleep).
    pub fn redrawn(&mut self) {
        self.tiles.reset();
    }

    /// Send what is due: `paint` is asked to paint parts of `canvas` (the game's picture
    /// of the whole screen), which then go to the panel. Call it after every picture of
    /// the game, and at least every 50 ms while [`at_rest`](Self::at_rest) is false.
    /// Returns whether anything was sent.
    pub fn show(&mut self, cx: &mut Ctx, canvas: &mut Canvas, now_ms: u64, mut paint: impl FnMut(&mut Canvas, Rect, Quality)) -> bool {
        let step = self.tiles.step(now_ms);
        if step.is_empty() {
            return false;
        }
        let mut list: Vec<Refresh> = Vec::new();
        for c in &step.paint {
            paint(canvas, self.rect(*c), Quality::Quick);
        }
        // Those that leave the greys first: the quickest mode would count their pixels
        // as shown without driving them.
        for c in &step.leave {
            list.push(Refresh { rect: self.rect(*c), waveform: self.leave, full: false });
        }
        for c in &step.quick {
            list.push(Refresh { rect: self.rect(*c), waveform: self.quick, full: false });
        }
        if !list.is_empty() && cx.platform_mut().display.present(&canvas.frame(), &list).is_err() {
            // The panel took no more (or only some of it): the same again a moment later.
            // What it did take has nothing left to change then.
            for c in &step.paint {
                self.tiles.not_sent(*c);
            }
        }
        list.clear();
        for (cells, flash) in step.clean.iter().map(|c| (c, false)).chain(step.flash.iter().map(|c| (c, true))) {
            let rect = self.rect(*cells);
            paint(canvas, rect, Quality::Clean);
            list.push(Refresh { rect, waveform: if flash { Waveform::Gc16 } else { Waveform::Gl16 }, full: flash });
        }
        if !list.is_empty() && cx.platform_mut().display.present(&canvas.frame(), &list).is_err() {
            // Not cleaned after all: they count as changed, and come to rest again.
            for c in step.clean.iter().chain(&step.flash) {
                self.tiles.mark_cells(*c, now_ms);
            }
        }
        true
    }

    /// Nothing is waiting to be sent or cleaned.
    pub fn at_rest(&self) -> bool {
        self.tiles.at_rest()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tiles that were shown quick once already, so that they are black and white.
    fn tiles() -> Tiles {
        let mut t = Tiles::new(20, 18, Options::default());
        t.t.iter_mut().for_each(|t| t.grey = false);
        t
    }
    fn one(col: usize, row: usize) -> Cells {
        Cells { col, row, cols: 1, rows: 1 }
    }
    fn covered(v: &[Cells], col: usize, row: usize) -> bool {
        v.iter().any(|c| col >= c.col && col < c.col + c.cols && row >= c.row && row < c.row + c.rows)
    }

    #[test]
    fn a_change_goes_out_at_once_and_a_tile_that_keeps_changing_is_paced() {
        let mut t = tiles();
        t.mark(3, 4, 1000);
        assert_eq!(t.step(1000).quick, vec![one(3, 4)], "nothing waits for the panel");
        // The same tile changes on the game's next picture: too soon for its pixels.
        t.mark(3, 4, 1017);
        // Another tile changes for the first time (a button was pressed): at once.
        t.mark(10, 10, 1017);
        assert_eq!(t.step(1017).quick, vec![one(10, 10)]);
        t.mark(3, 4, 1034);
        assert!(t.step(1034).quick.is_empty());
        assert!(t.step(1119).quick.is_empty());
        assert_eq!(t.step(1120).quick, vec![one(3, 4)], "after its gap, with the newest picture");
        assert!(t.step(1121).is_empty());
    }

    #[test]
    fn nothing_is_cleaned_and_nothing_flashes_while_anything_moves() {
        let mut t = tiles();
        t.mark(1, 1, 0);
        t.step(0);
        for now in (20..5000).step_by(20) {
            t.mark(8, 8, now);
            let s = t.step(now);
            assert!(s.clean.is_empty() && s.flash.is_empty() && s.leave.is_empty(), "{now}");
        }
        // The picture stands still: once, everything that was drawn quick, no flash.
        let mut cleans = Vec::new();
        for now in (5000..8000).step_by(20) {
            let s = t.step(now);
            // (The last change may still go out first.)
            assert!(s.flash.is_empty());
            if !s.clean.is_empty() {
                cleans.push((now, s.clean));
            }
        }
        assert_eq!(cleans.len(), 1);
        assert_eq!(cleans[0].0, 4980 + 1000);
        assert!(covered(&cleans[0].1, 1, 1) && covered(&cleans[0].1, 8, 8));
        assert!(t.at_rest());
    }

    #[test]
    fn a_clean_tile_leaves_the_greys_in_the_mode_that_drives_from_them() {
        let mut t = tiles();
        t.mark(2, 2, 0);
        assert_eq!(t.step(0).quick, vec![one(2, 2)]);
        assert_eq!(t.step(1000).clean, vec![one(2, 2)]);
        // It changes again, with a tile that was never clean.
        t.mark(2, 2, 3000);
        t.mark(9, 9, 3000);
        let s = t.step(3000);
        assert_eq!((s.leave, s.quick), (vec![one(2, 2)], vec![one(9, 9)]));
        assert!(covered(&s.paint, 2, 2) && covered(&s.paint, 9, 9));
        // From then on it is black and white: the quickest mode.
        t.mark(2, 2, 3200);
        let s = t.step(3200);
        assert_eq!((s.leave.len(), s.quick), (0, vec![one(2, 2)]));
        // A screen drawn clean by the game itself is in greys everywhere.
        t.reset();
        t.mark(9, 9, 9000);
        assert_eq!(t.step(9000).leave, vec![one(9, 9)]);
    }

    #[test]
    fn a_flash_only_when_asked_for_and_only_at_rest() {
        let mut t = Tiles::new(20, 18, Options { flash_wear: 20, ..Options::default() });
        let mut now = 0;
        for _ in 0..20 {
            t.mark(2, 2, now);
            let s = t.step(now);
            assert!(s.flash.is_empty());
            now += 150;
        }
        let s = t.step(now + 1000);
        assert_eq!((s.flash, s.clean.len()), (vec![one(2, 2)], 0));
        // Flashed: fresh again.
        t.mark(2, 2, now + 3000);
        t.step(now + 3000);
        let s = t.step(now + 4000);
        assert_eq!((s.flash.len(), s.clean), (0, vec![one(2, 2)]));
    }

    #[test]
    fn what_did_not_reach_the_panel_is_sent_again() {
        let mut t = tiles();
        t.mark(3, 3, 0);
        let s = t.step(0);
        assert_eq!(s.paint, s.quick);
        t.not_sent(s.paint[0]);
        assert_eq!(t.step(5).quick, vec![one(3, 3)], "at once, not after the tile's gap");
    }

    #[test]
    fn many_changes_fit_in_a_few_rectangles_that_miss_nothing() {
        let mut t = tiles();
        let mut seed = 7u32;
        let mut marked = Vec::new();
        for _ in 0..60 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let (c, r) = ((seed >> 8) as usize % 20, (seed >> 16) as usize % 18);
            t.mark(c, r, 0);
            marked.push((c, r));
        }
        let s = t.step(0);
        assert!(s.quick.len() <= MAX_QUICK, "{}", s.quick.len());
        for &(c, r) in &marked {
            assert!(covered(&s.quick, c, r));
        }
        for c in &s.quick {
            assert!(c.col + c.cols <= 20 && c.row + c.rows <= 18);
        }
        // Painted: the marked tiles and no other.
        for row in 0..18 {
            for col in 0..20 {
                assert_eq!(covered(&s.paint, col, row), marked.contains(&(col, row)));
            }
        }
        // Every one of them is cleaned when the picture rests.
        let st = t.step(1000);
        assert!(st.clean.len() <= MAX_CLEAN && !st.clean.is_empty());
        for &(c, r) in &marked {
            assert!(covered(&st.clean, c, r));
        }
        assert!(t.at_rest());
    }

    #[test]
    fn the_panel_is_never_given_more_than_it_takes() {
        let mut t = Tiles::new(20, 18, Options { tile_gap_ms: 0, still_ms: 0, ..Options::default() });
        // A checkerboard changing every 5 ms, cleaned whenever it can be: the worst there is.
        let mut most = 0;
        let mut sent: VecDeque<(u64, usize)> = VecDeque::new();
        for now in (0..3000).step_by(5) {
            if now % 10 == 0 {
                for row in 0..18 {
                    for col in 0..20 {
                        if (row + col) % 2 == 0 {
                            t.mark(col, row, now);
                        }
                    }
                }
            }
            let s = t.step(now);
            sent.push_back((now + QUICK_FLIGHT_MS, s.quick.len() + s.leave.len()));
            sent.push_back((now + CLEAN_FLIGHT_MS, s.clean.len() + s.flash.len()));
            sent.retain(|(until, _)| *until > now);
            most = most.max(sent.iter().map(|(_, n)| n).sum::<usize>());
        }
        assert!(most <= 64 - 8, "{most} updates in flight");
        assert!(most > 0);
    }

    #[test]
    fn exact_rectangles_hold_only_marked_tiles() {
        let mut mask = vec![false; 6 * 4];
        for (c, r) in [(1, 0), (2, 0), (1, 1), (2, 1), (4, 1), (0, 3)] {
            mask[r * 6 + c] = true;
        }
        let v = exact(&mask, 6, 4);
        assert_eq!(v, vec![Cells { col: 1, row: 0, cols: 2, rows: 2 }, one(4, 1), one(0, 3)]);
        assert_eq!(merge(&mask, 6, 4, 1), vec![Cells { col: 0, row: 0, cols: 5, rows: 4 }]);
    }
}
