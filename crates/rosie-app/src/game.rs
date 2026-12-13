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
//!   [`Options::tile_gap_ms`], so that its pixels get far enough to be seen before they
//!   are asked for something else; other tiles do not wait for it. The first change of a
//!   tile that stood still (a button was pressed) therefore always goes out at once.
//! - **Clean-up rolls.** A tile that has stood still for [`Options::still_ms`] is drawn
//!   again in clean greys, while the tiles around it go on moving. Each quick update
//!   wears a tile; a worn tile is cleaned with a flash of that tile alone, which is what
//!   takes the shadows away. The whole screen never flashes.
//! - **A new scene** (most tiles changing at once) wears every tile out: the shadows of
//!   the old scene go as soon as the new one stands still.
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
    /// A tile that has not changed for this long is cleaned (ms).
    pub still_ms: u64,
    /// The least time between two clean-ups (ms): tiles that come to rest together are
    /// cleaned together.
    pub clean_every_ms: u64,
    /// Quick updates after which a tile's clean-up is a flash of that tile.
    pub flash_wear: u16,
}

impl Default for Options {
    fn default() -> Options {
        Options { quick: None, tile_gap_ms: 70, still_ms: 400, clean_every_ms: 200, flash_wear: 20 }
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
    /// Paint clean, send in a grey mode, changed pixels only.
    pub clean: Vec<Cells>,
    /// Paint clean, send in the flashing grey mode, every pixel.
    pub flash: Vec<Cells>,
}

impl Step {
    pub fn is_empty(&self) -> bool {
        self.paint.is_empty() && self.quick.is_empty() && self.clean.is_empty() && self.flash.is_empty()
    }
}

#[derive(Clone, Copy, Default)]
struct Tile {
    /// Changed, not sent yet.
    pending: bool,
    /// Shown in the quick mode: to be cleaned.
    rough: bool,
    /// Quick updates since its last flash.
    wear: u16,
    sent: Option<u64>,
    changed_ms: u64,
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
/// This share of the tiles changing in one step is a new scene (percent).
const SCENE_PERCENT: usize = 70;

/// The policy: which tiles go to the panel now, and how. See the module text.
pub struct Tiles {
    cols: usize,
    rows: usize,
    t: Vec<Tile>,
    opts: Options,
    last_clean: Option<u64>,
    /// When the updates sent stop counting as in flight.
    flight: VecDeque<u64>,
}

impl Tiles {
    pub fn new(cols: usize, rows: usize, opts: Options) -> Tiles {
        Tiles { cols, rows, t: vec![Tile::default(); cols * rows], opts, last_clean: None, flight: VecDeque::new() }
    }

    pub fn size(&self) -> (usize, usize) {
        (self.cols, self.rows)
    }

    /// The picture changed in this tile.
    pub fn mark(&mut self, col: usize, row: usize, now_ms: u64) {
        if col < self.cols && row < self.rows {
            let t = &mut self.t[row * self.cols + col];
            t.pending = true;
            t.changed_ms = now_ms;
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
        self.last_clean = None;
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
        let n = self.t.len();
        let mut step = Step::default();
        let flying = self.in_flight(now_ms);

        // What moves.
        let due: Vec<bool> = self.t.iter().map(|t| t.pending && t.sent.is_none_or(|s| now_ms.saturating_sub(s) >= o.tile_gap_ms)).collect();
        let count = due.iter().filter(|d| **d).count();
        if count > 0 && flying < MAX_IN_FLIGHT {
            let room = (MAX_IN_FLIGHT - flying).min(MAX_QUICK);
            step.paint = exact(&due, self.cols, self.rows);
            step.quick = merge(&due, self.cols, self.rows, room);
            let scene = count * 100 >= n * SCENE_PERCENT;
            for (t, d) in self.t.iter_mut().zip(&due) {
                if *d {
                    t.pending = false;
                    t.rough = true;
                    t.wear = t.wear.saturating_add(1);
                    t.sent = Some(now_ms);
                }
                if scene {
                    // The old scene's shadows: every tile flashes when it comes to rest.
                    t.wear = t.wear.max(o.flash_wear);
                }
            }
            self.flight.extend(std::iter::repeat_n(now_ms + QUICK_FLIGHT_MS, step.quick.len()));
        }

        // What has come to rest.
        let flying = self.flight.len();
        if self.last_clean.is_none_or(|t| now_ms.saturating_sub(t) >= o.clean_every_ms) && flying + 2 * MAX_CLEAN <= MAX_IN_FLIGHT {
            let still = |t: &Tile| t.rough && !t.pending && now_ms.saturating_sub(t.changed_ms) >= o.still_ms;
            let flash: Vec<bool> = self.t.iter().map(|t| still(t) && t.wear >= o.flash_wear).collect();
            let clean: Vec<bool> = self.t.iter().map(|t| still(t) && t.wear < o.flash_wear).collect();
            // A rectangle of one kind must not take in tiles of the other kind or tiles
            // that move: only exact cover here.
            step.flash = cover(&flash, self.cols, self.rows, MAX_CLEAN);
            step.clean = cover(&clean, self.cols, self.rows, MAX_CLEAN);
            for c in step.flash.iter().chain(&step.clean) {
                for row in c.row..c.row + c.rows {
                    for col in c.col..c.col + c.cols {
                        let t = &mut self.t[row * self.cols + col];
                        t.rough = false;
                        if t.wear >= o.flash_wear {
                            t.wear = 0;
                        }
                    }
                }
            }
            let sent = step.flash.len() + step.clean.len();
            if sent > 0 {
                self.last_clean = Some(now_ms);
                self.flight.extend(std::iter::repeat_n(now_ms + CLEAN_FLIGHT_MS, sent));
                // Kept in order of expiry.
                self.flight.make_contiguous().sort_unstable();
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

/// The marked tiles as at most `max` rectangles that hold nothing else; the largest
/// first, the rest wait for the next time.
fn cover(mask: &[bool], cols: usize, rows: usize, max: usize) -> Vec<Cells> {
    let mut v = exact(mask, cols, rows);
    v.sort_by_key(|c| std::cmp::Reverse(c.area()));
    v.truncate(max);
    v
}

/// The game's picture on the panel. See the module text.
pub struct GameScreen {
    tiles: Tiles,
    area: Rect,
    tile: u32,
    quick: Waveform,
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
        let quick = opts.quick.unwrap_or(if d.caps().fast { Waveform::Fast } else { Waveform::A2 });
        let (cols, rows) = (area.w.div_ceil(tile) as usize, area.h.div_ceil(tile) as usize);
        GameScreen { tiles: Tiles::new(cols, rows, opts), area, tile, quick }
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

    fn tiles() -> Tiles {
        Tiles::new(20, 18, Options::default())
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
        assert!(t.step(1069).quick.is_empty());
        assert_eq!(t.step(1070).quick, vec![one(3, 4)], "after its gap, with the newest picture");
        assert!(t.step(1071).is_empty());
    }

    #[test]
    fn a_still_tile_is_cleaned_while_another_goes_on_moving() {
        let mut t = tiles();
        t.mark(1, 1, 0);
        t.mark(8, 8, 0);
        t.step(0);
        let mut cleaned_at = None;
        for now in (20..2000).step_by(20) {
            t.mark(8, 8, now); // never rests
            let s = t.step(now);
            assert!(!covered(&s.clean, 8, 8) && !covered(&s.flash, 8, 8), "a moving tile is not cleaned");
            if covered(&s.clean, 1, 1) {
                assert!(cleaned_at.is_none(), "cleaned once");
                cleaned_at = Some(now);
            }
        }
        assert_eq!(cleaned_at, Some(400));
        assert!(!t.at_rest());
        // It comes to rest: cleaned too, and then there is nothing left to do.
        let mut last = Step::default();
        for now in (2000..4000).step_by(20) {
            let s = t.step(now);
            if !s.is_empty() {
                last = s;
            }
        }
        assert!(covered(&last.flash, 8, 8), "worn by a hundred quick updates: its own flash");
        assert!(t.at_rest());
    }

    #[test]
    fn wear_brings_a_flash_of_that_tile_only() {
        let mut t = tiles();
        let mut now = 0;
        // Tile A is updated 20 times, tile B once.
        for _ in 0..20 {
            t.mark(2, 2, now);
            t.step(now);
            now += 100;
        }
        t.mark(5, 5, now);
        t.step(now);
        let s = t.step(now + 400);
        assert_eq!(s.flash, vec![one(2, 2)]);
        assert_eq!(s.clean, vec![one(5, 5)]);
        // Flashed: fresh again.
        t.mark(2, 2, now + 1000);
        t.step(now + 1000);
        let s = t.step(now + 1400);
        assert_eq!((s.flash.len(), s.clean), (0, vec![one(2, 2)]));
    }

    #[test]
    fn a_new_scene_is_flashed_clean_when_it_stands_still() {
        let mut t = tiles();
        t.mark_cells(Cells { col: 0, row: 0, cols: 20, rows: 18 }, 0);
        let s = t.step(0);
        assert_eq!(s.quick, vec![Cells { col: 0, row: 0, cols: 20, rows: 18 }]);
        let s = t.step(400);
        assert_eq!(s.flash, vec![Cells { col: 0, row: 0, cols: 20, rows: 18 }], "the old scene's shadows go");
        assert!(s.clean.is_empty());
        assert!(t.at_rest());
    }

    #[test]
    fn clean_ups_are_gathered() {
        let mut t = tiles();
        t.mark(1, 1, 0);
        t.step(0);
        t.mark(2, 1, 100);
        t.step(100);
        assert_eq!(t.step(400).clean, vec![one(1, 1)]);
        // The second comes to rest at 500, but a clean-up has just been done.
        assert!(t.step(500).is_empty());
        assert_eq!(t.step(600).clean, vec![one(2, 1)]);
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
        // Every one of them is cleaned later, and no tile that was left alone.
        let mut cleaned = vec![false; 20 * 18];
        for now in (400..6000).step_by(50) {
            let st = t.step(now);
            for c in st.clean.iter().chain(&st.flash) {
                for row in c.row..c.row + c.rows {
                    for col in c.col..c.col + c.cols {
                        cleaned[row * 20 + col] = true;
                    }
                }
            }
        }
        assert!(t.at_rest());
        for row in 0..18 {
            for col in 0..20 {
                assert_eq!(cleaned[row * 20 + col], marked.contains(&(col, row)));
            }
        }
    }

    #[test]
    fn the_panel_is_never_given_more_than_it_takes() {
        let mut t = Tiles::new(20, 18, Options { tile_gap_ms: 0, ..Options::default() });
        // A checkerboard changing every 5 ms: the worst there is.
        let mut most = 0;
        let mut sent: VecDeque<(u64, usize)> = VecDeque::new();
        for now in (0..3000).step_by(5) {
            for row in 0..18 {
                for col in 0..20 {
                    if (row + col) % 2 == 0 {
                        t.mark(col, row, now);
                    }
                }
            }
            let s = t.step(now);
            sent.push_back((now + QUICK_FLIGHT_MS, s.quick.len()));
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
        assert_eq!(cover(&mask, 6, 4, 1), vec![Cells { col: 1, row: 0, cols: 2, rows: 2 }]);
        assert_eq!(merge(&mask, 6, 4, 1), vec![Cells { col: 0, row: 0, cols: 5, rows: 4 }]);
    }
}
