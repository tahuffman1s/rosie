//! The refresh planner: decides which areas to refresh, and with which waveform.
//!
//! One pure, deterministic policy layer. Time is passed in (`now_ms`), never read. The planner
//! keeps a 32 px tile grid with, per tile: accumulated ghost, a fast-dirty flag (Fast pixels
//! not yet cleaned up), the last two update times (burst detection).
//!
//! # Decision table (checked top to bottom)
//!
//! "fast ok" = `policy.fast && fast_available` (`fast_available` is false until `set_panel`
//! says otherwise, so callers of the old `plan`/`plan_rects` never see `Fast`).
//! "quiet" = Du if `policy.du` and the rect is bilevel, else Gl16.
//!
//! | #  | Case                                   | Result                                              | reason          |
//! |----|----------------------------------------|-----------------------------------------------------|-----------------|
//! | 1  | `force_full`                           | Gc16 full over the screen; resets ghost, fast flags | forced          |
//! | 1  | `LeaveBook`                            | same                                                | leave-book      |
//! | 2  | `Pressed`                              | fast ok: Fast per rect (gap 0); else A2             | pressed/fast-off|
//! | 3  | `Typing`,`Menu`,`Scroll`,`Drag`        | fast ok, changed area < 40 % of screen: Fast per    | typing/menu/    |
//! |    |                                        | rect (gap 16); area >= 40 %: Gl16 screen            | scroll/drag/large|
//! |    |                                        | (`Scroll`, a list's page: Fast whatever the area)   |                 |
//! |    |                                        | Quality: Menu/Scroll/Drag are plain `Content`;      |                 |
//! |    |                                        | fast not ok: plain `Content` path                   | fast-off        |
//! | 4  | `Content`, rect < 40 %, a tile of it   | Fast (stays Fast until the cleanup)                 | hysteresis      |
//! |    | is fast-dirty                          |                                                     |                 |
//! | 4  | `Content`, fast ok, rect < 15 %, bias  | Fast                                                | burst           |
//! |    | not Quality, panel not cold (>= 5 C),  |                                                     |                 |
//! |    | tiles updated >= 2 times (Speed: >= 1) |                                                     |                 |
//! |    | in the last 1500 ms                    |                                                     |                 |
//! | 5  | cleanup (tick when due, flush, or      | Gl16 partial per merged (gap 16) fast-dirty rect;   | cleanup         |
//! |    | piggybacked on a plan call when due)   | Gc16 partial if bias Quality or tile ghost > 40     |                 |
//! | 6  | `Status`                               | quiet, gap 0, never full, never promotes            | status          |
//! | 7  | `Image`                                | Gc16 partial on its rects (gap 16), ghost -> 0      | image           |
//! | 8  | `Screen`, fast ok, bias not Quality,   | Fast per changed rect (gap 16), cleaned like any    | navigate        |
//! |    | not the first screen, not promoted     | other; not counted as ghost twice                   |                 |
//! | 8  | `Book`/`Screen`                        | Gl16 over the screen, unless promoted to Gc16 full: | ghost-budget    |
//! |    |                                        | (a) `flash_promote` and mean ghost >= budget        |                 |
//! |    |                                        |     (Speed 14, Balanced 10, Quality 6), or         | user-count      |
//! |    |                                        | (b) user count (`full_every_*`) nonzero and reached |                 |
//! |    |                                        | `Book` whose sampled change is image-like (> 25 %   | image           |
//! |    |                                        | mid greys 32..=223) weighs ghost x2; with Quality   |                 |
//! |    |                                        | and no promotion it is Gc16 partial                 |                 |
//! | 9  | `Content` otherwise                    | merge gap 16; > 60 % of screen: Gl16 screen         | large           |
//! |    |                                        | else quiet per rect                                 | bilevel/grey    |
//!
//! Wherever `Fast` is named, `Direct` is emitted while the panel has it (`set_direct`) and
//! `policy.direct` is on.
//!
//! Ghost units (per covered tile): Gl16 +1, Du +1, A2 +1, Fast +2, cleanup Gl16 +1; image-like
//! content doubles it. Gc16 (full or partial) sets covered tiles to 0.
//!
//! Cleanup: every Fast output marks the tiles it touches fast-dirty and sets the cleanup
//! deadline to `now + idle delay` (Speed 900, Balanced 600, Quality 400 ms). The deadline is
//! never dropped: it only goes away when the cleanup is emitted or a full flash cleans everything.
//! A non-Fast, non-A2 update that completely covers a fast-dirty tile also clears its flag.
//!
//! Sampling cost per call: image/bilevel checks read every 4th pixel of every 4th row of the
//! changed (merged) rects only, i.e. about 1/16 of the changed area; a rect that looks bilevel
//! is then confirmed exactly (as before) before Du is used.

use crate::{Rect, Refresh, Waveform};

const TILE: u32 = 32;
const BURST_WINDOW_MS: u64 = 1500;
const COLD_C: i32 = 5;
/// Per-tile ghost above which a cleanup uses Gc16 instead of Gl16.
const IMAGE_GHOST: u16 = 40;

/// What kind of change the caller just made to the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// A new screen (navigation).
    Screen,
    /// Content changed inside the current screen.
    Content,
    /// Pressed feedback on a control.
    Pressed,
    /// A page turn in a book.
    Book,
    /// Leaving a book.
    LeaveBook,
    /// Keyboard text entry / cursor.
    Typing,
    /// Menu or sheet open/close.
    Menu,
    /// List scroll / paging.
    Scroll,
    /// Continuous finger drag: slider, selection.
    Drag,
    /// Content with pictures: comics, cover grid.
    Image,
    /// Clock / battery tick.
    Status,
}

/// The user's speed/quality choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Bias {
    Speed,
    #[default]
    Balanced,
    Quality,
}

/// Per-mode kill switches (all on by default) plus the bias.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    pub bias: Bias,
    pub fast: bool,
    pub du: bool,
    pub flash_promote: bool,
    /// Where the panel has a direct mode, what would go out as `Fast` goes out as `Direct`.
    pub direct: bool,
}

impl Default for Policy {
    fn default() -> Self {
        Policy { bias: Bias::Balanced, fast: true, du: true, flash_promote: true, direct: true }
    }
}

/// What was decided for one emitted refresh, and why.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decision {
    pub rect: Rect,
    pub waveform: Waveform,
    pub full: bool,
    pub reason: &'static str,
}

#[derive(Clone, Copy, Default)]
struct Tile {
    ghost: u16,
    fast: bool,
    /// Last two update times + 1 (0 = never).
    hist: [u64; 2],
}

pub struct Planner {
    width: u32,
    height: u32,
    full_every_screens: u32,
    full_every_pages: u32,
    screens: u32,
    /// No screen has been planned yet: the first one is drawn whole, in greys.
    first_screen: bool,
    pages: u32,
    forced: bool,
    policy: Policy,
    fast_available: bool,
    direct_available: bool,
    temperature: Option<i32>,
    tiles_x: u32,
    tiles_y: u32,
    tiles: Vec<Tile>,
    deadline: Option<u64>,
    /// Last time seen; the old `plan`/`plan_rects` wrappers run at this time.
    now: u64,
    decisions: Vec<Decision>,
}

struct Sample {
    bilevel: bool,
    image_like: bool,
}

impl Planner {
    pub fn new(width: u32, height: u32) -> Self {
        let (tiles_x, tiles_y) = (width.div_ceil(TILE), height.div_ceil(TILE));
        Planner {
            width,
            height,
            full_every_screens: 10,
            full_every_pages: 8,
            screens: 0,
            first_screen: true,
            pages: 0,
            forced: false,
            policy: Policy::default(),
            fast_available: false,
            direct_available: false,
            temperature: None,
            tiles_x,
            tiles_y,
            tiles: vec![Tile::default(); (tiles_x * tiles_y) as usize],
            deadline: None,
            now: 0,
            decisions: Vec::new(),
        }
    }

    pub fn set_full_every_pages(&mut self, n: u32) {
        self.full_every_pages = n;
    }

    pub fn set_policy(&mut self, p: Policy) {
        self.policy = p;
    }

    /// Tell the planner what the panel can do. `fast_available == false` (the initial state)
    /// means `Fast` is never emitted.
    pub fn set_panel(&mut self, fast_available: bool, temperature: Option<i32>) {
        self.fast_available = fast_available;
        self.temperature = temperature;
    }

    /// Whether the panel has its direct mode now (it can come and go: `DisplayCaps::direct`).
    /// While it does and the policy allows it, every `Fast` decision is emitted as `Direct`.
    pub fn set_direct(&mut self, available: bool) {
        self.direct_available = available;
    }

    /// The screen has another size (the UI was turned by a quarter turn): the tiles start
    /// clean and the next plan is a GC16 full screen.
    pub fn resize(&mut self, width: u32, height: u32) {
        let (tiles_x, tiles_y) = (width.div_ceil(TILE), height.div_ceil(TILE));
        self.width = width;
        self.height = height;
        self.tiles_x = tiles_x;
        self.tiles_y = tiles_y;
        self.tiles = vec![Tile::default(); (tiles_x * tiles_y) as usize];
        self.deadline = None;
        self.forced = true;
    }

    /// Next plan is a GC16 full screen.
    pub fn force_full(&mut self) {
        self.forced = true;
    }

    /// What the last plan/tick/flush decided and why.
    pub fn decisions(&self) -> &[Decision] {
        &self.decisions
    }

    /// True while any Fast area awaits cleanup.
    pub fn cleanup_pending(&self) -> bool {
        self.deadline.is_some() || self.tiles.iter().any(|t| t.fast)
    }

    /// Milliseconds until the next deferred refresh (cleanup) is due (0 = due now).
    pub fn next_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        self.deadline.map(|d| d.saturating_sub(now_ms))
    }

    /// Due cleanups. `shown` (the screen pixels) is reserved for future waveform choices.
    pub fn tick(&mut self, now_ms: u64, _shown: &[u8]) -> Vec<Refresh> {
        self.now = self.now.max(now_ms);
        self.decisions.clear();
        let mut out = Vec::new();
        if self.deadline.is_some_and(|d| self.now >= d) {
            self.cleanup(&mut out);
        }
        out
    }

    /// Clean up everything now (before suspend / leaving the app).
    pub fn flush(&mut self, _shown: &[u8]) -> Vec<Refresh> {
        self.decisions.clear();
        let mut out = Vec::new();
        self.cleanup(&mut out);
        out
    }

    /// Old entry point: runs at the last time the planner saw (no time passes), and with the
    /// panel unset (`set_panel` never called) never emits Fast, so nothing needs a cleanup.
    pub fn plan(&mut self, prev: &[u8], next: &[u8], change: Change) -> Vec<Refresh> {
        self.plan_at(prev, next, change, self.now)
    }

    /// Old entry point, see `plan`.
    pub fn plan_rects(&mut self, rects: &[Rect], next: &[u8], change: Change) -> Vec<Refresh> {
        self.plan_rects_at(rects, next, change, self.now)
    }

    pub fn plan_at(&mut self, prev: &[u8], next: &[u8], change: Change, now_ms: u64) -> Vec<Refresh> {
        let rects = diff_rects(prev, next, self.width, self.height);
        self.plan_rects_at(&rects, next, change, now_ms)
    }

    pub fn plan_rects_at(&mut self, rects: &[Rect], next: &[u8], change: Change, now_ms: u64) -> Vec<Refresh> {
        self.now = self.now.max(now_ms);
        self.decisions.clear();
        let mut out = Vec::new();
        let screen = self.screen_rect();
        let clipped: Vec<Rect> = rects.iter().map(|r| r.intersect(&screen)).filter(|r| !r.is_empty()).collect();
        if self.forced {
            self.full(&mut out, "forced");
            return out;
        }
        // A cleanup that came due while nobody ticked goes out first.
        if self.deadline.is_some_and(|d| self.now >= d) {
            self.cleanup(&mut out);
        }
        if clipped.is_empty() {
            return out;
        }
        match change {
            Change::LeaveBook => {
                out.clear();
                self.decisions.clear();
                self.full(&mut out, "leave-book");
            }
            Change::Screen => {
                self.screens += 1;
                let first = core::mem::take(&mut self.first_screen);
                if self.full_every_screens > 0 && self.screens >= self.full_every_screens {
                    self.full(&mut out, "user-count");
                } else if self.over_budget() {
                    self.full(&mut out, "ghost-budget");
                } else if !first && self.fast_ok() && self.policy.bias != Bias::Quality {
                    // (The first screen after a start is drawn whole, in greys.)
                    // The new screen is seen at once in two levels and drawn in greys when
                    // nothing more is asked for: a quality update of the whole screen takes
                    // well over a second, and the next tap would wait for it.
                    for rect in merge_rects(clipped, 16) {
                        self.emit(&mut out, rect, self.quick(), false, "navigate", 0);
                    }
                } else {
                    self.emit(&mut out, screen, Waveform::Gl16, false, "navigate", 1);
                }
            }
            Change::Book => {
                self.pages += 1;
                let sample = self.sample_all(next, &clipped);
                if self.full_every_pages > 0 && self.pages >= self.full_every_pages {
                    self.full(&mut out, "user-count");
                } else if self.over_budget() {
                    self.full(&mut out, "ghost-budget");
                } else if sample.image_like && self.policy.bias == Bias::Quality {
                    self.emit(&mut out, screen, Waveform::Gc16, false, "image", 1);
                } else {
                    let w = if sample.image_like { 2 } else { 1 };
                    self.emit(&mut out, screen, Waveform::Gl16, false, if w == 2 { "image" } else { "page" }, w);
                }
            }
            Change::Pressed => {
                for rect in merge_rects(clipped, 0) {
                    if self.fast_ok() {
                        self.emit(&mut out, rect, self.quick(), false, "pressed", 1);
                    } else {
                        self.emit(&mut out, rect, Waveform::A2, false, "fast-off", 1);
                    }
                }
            }
            Change::Typing | Change::Menu | Change::Scroll | Change::Drag => {
                let reason = match change {
                    Change::Typing => "typing",
                    Change::Menu => "menu",
                    Change::Scroll => "scroll",
                    _ => "drag",
                };
                let quality_plain = self.policy.bias == Bias::Quality && change != Change::Typing;
                if quality_plain {
                    self.content(&mut out, clipped, next, false);
                } else if self.fast_ok() {
                    let merged = merge_rects(clipped, 16);
                    // A page of a list is most of the screen, and the next one is often
                    // asked for before a quality update of this one would have finished (a
                    // pixel being driven makes the next update of it wait): it goes fast
                    // whatever its size, and is cleaned when the paging stops.
                    if self.area_pct(&merged) >= 40 && change != Change::Scroll {
                        self.emit(&mut out, screen, Waveform::Gl16, false, "large", 1);
                    } else {
                        // A whole page seen for a moment in two levels leaves no more
                        // behind than its clean-up does: it is not counted twice.
                        let weight = if self.area_pct(&merged) >= 40 { 0 } else { 1 };
                        for rect in merged {
                            self.emit(&mut out, rect, self.quick(), false, reason, weight);
                        }
                    }
                } else {
                    self.content(&mut out, clipped, next, true);
                }
            }
            Change::Status => {
                for rect in merge_rects(clipped, 0) {
                    let (wf, _) = self.quiet(next, &rect);
                    self.emit(&mut out, rect, wf, false, "status", 1);
                }
            }
            Change::Image => {
                for rect in merge_rects(clipped, 16) {
                    self.emit(&mut out, rect, Waveform::Gc16, false, "image", 1);
                }
            }
            Change::Content => self.content(&mut out, clipped, next, false),
        }
        out
    }

    fn screen_rect(&self) -> Rect {
        Rect::new(0, 0, self.width, self.height)
    }

    fn fast_ok(&self) -> bool {
        self.policy.fast && self.fast_available
    }

    /// The two-level mode for what must be seen at once: the direct one where the panel
    /// has it, else the fast one.
    fn quick(&self) -> Waveform {
        if self.policy.direct && self.direct_available {
            Waveform::Direct
        } else {
            Waveform::Fast
        }
    }

    fn idle_delay(&self) -> u64 {
        match self.policy.bias {
            Bias::Speed => 900,
            Bias::Balanced => 600,
            Bias::Quality => 400,
        }
    }

    /// Changed area as a whole percent of the screen (rounded down).
    fn area_pct(&self, rects: &[Rect]) -> u64 {
        let total: u64 = rects.iter().map(|r| r.w as u64 * r.h as u64).sum();
        total * 100 / (self.width as u64 * self.height as u64).max(1)
    }

    /// Du for bilevel content (when allowed), else Gl16; second value: image-like.
    fn quiet(&self, next: &[u8], r: &Rect) -> (Waveform, bool) {
        let s = self.sample(next, r);
        if self.policy.du && s.bilevel && self.is_bilevel(next, r) {
            (Waveform::Du, false)
        } else {
            (Waveform::Gl16, s.image_like)
        }
    }

    /// Rule 4 and 9: plain content.
    fn content(&mut self, out: &mut Vec<Refresh>, clipped: Vec<Rect>, next: &[u8], fastoff: bool) {
        let screen = self.screen_rect();
        let merged = merge_rects(clipped, 16);
        if self.area_pct(&merged) > 60 {
            self.emit(out, screen, Waveform::Gl16, false, "large", 1);
            return;
        }
        for rect in merged {
            let pct = self.area_pct(&[rect]);
            if self.fast_ok() && pct < 40 && self.any_tile(&rect, |t| t.fast) {
                self.emit(out, rect, self.quick(), false, "hysteresis", 1);
                continue;
            }
            if self.fast_ok() && pct < 15 && self.burst(&rect) {
                self.emit(out, rect, self.quick(), false, "burst", 1);
                continue;
            }
            let (wf, image) = self.quiet(next, &rect);
            let reason = if fastoff {
                "fast-off"
            } else if wf == Waveform::Du {
                "bilevel"
            } else {
                "grey"
            };
            self.emit(out, rect, wf, false, reason, if image { 2 } else { 1 });
        }
    }

    /// Have this rect's tiles been updated often enough, recently enough?
    fn burst(&self, r: &Rect) -> bool {
        let need = match self.policy.bias {
            Bias::Speed => 1,
            Bias::Balanced => 2,
            Bias::Quality => return false,
        };
        if self.temperature.is_some_and(|t| t < COLD_C) {
            return false;
        }
        let now = self.now;
        let mut best = 0;
        self.for_tiles(r, |t| {
            let n = t.hist.iter().filter(|&&h| h != 0 && now + 1 - h <= BURST_WINDOW_MS).count();
            best = best.max(n);
        });
        best >= need
    }

    /// Mean ghost over all tiles vs the bias budget (needs `flash_promote`).
    fn over_budget(&self) -> bool {
        if !self.policy.flash_promote {
            return false;
        }
        let budget = match self.policy.bias {
            Bias::Speed => 14,
            Bias::Balanced => 10,
            Bias::Quality => 6,
        };
        let sum: u64 = self.tiles.iter().map(|t| t.ghost as u64).sum();
        sum >= budget * self.tiles.len().max(1) as u64
    }

    /// Full-screen flash: cleans everything, so every pending cleanup is gone with it.
    fn full(&mut self, out: &mut Vec<Refresh>, reason: &'static str) {
        let screen = self.screen_rect();
        self.screens = 0;
        self.pages = 0;
        self.forced = false;
        self.deadline = None;
        for t in &mut self.tiles {
            t.ghost = 0;
            t.fast = false;
        }
        let r = Refresh { rect: screen, waveform: Waveform::Gc16, full: true };
        out.push(r);
        self.decisions.push(Decision { rect: screen, waveform: Waveform::Gc16, full: true, reason });
    }

    /// Emit the cleanup for every fast-dirty tile.
    fn cleanup(&mut self, out: &mut Vec<Refresh>) {
        let (tx, ty) = (self.tiles_x, self.tiles_y);
        let mut rects = Vec::new();
        for y in 0..ty {
            for x in 0..tx {
                if self.tiles[(y * tx + x) as usize].fast {
                    rects.push(self.tile_rect(x, y));
                }
            }
        }
        self.deadline = None;
        for rect in merge_rects(rects, 16) {
            let mut max = 0;
            self.for_tiles(&rect, |t| max = max.max(t.ghost));
            if self.policy.bias == Bias::Quality || max > IMAGE_GHOST {
                self.emit(out, rect, Waveform::Gc16, false, "cleanup", 1);
            } else {
                self.emit(out, rect, Waveform::Gl16, false, "cleanup", 1);
            }
        }
        // Whatever the merge covered is clean; anything left flagged (cannot happen) stays pending.
        if self.tiles.iter().any(|t| t.fast) {
            self.deadline = Some(self.now);
        }
    }

    fn tile_rect(&self, x: u32, y: u32) -> Rect {
        let (px, py) = (x * TILE, y * TILE);
        Rect::new(px as i32, py as i32, TILE.min(self.width - px), TILE.min(self.height - py))
    }

    fn tile_span(&self, r: &Rect) -> (u32, u32, u32, u32) {
        let x0 = (r.x.max(0) as u32 / TILE).min(self.tiles_x - 1);
        let y0 = (r.y.max(0) as u32 / TILE).min(self.tiles_y - 1);
        let x1 = ((r.right().max(1) as u32 - 1) / TILE).min(self.tiles_x - 1);
        let y1 = ((r.bottom().max(1) as u32 - 1) / TILE).min(self.tiles_y - 1);
        (x0, y0, x1, y1)
    }

    fn for_tiles(&self, r: &Rect, mut f: impl FnMut(&Tile)) {
        let (x0, y0, x1, y1) = self.tile_span(r);
        for y in y0..=y1 {
            for x in x0..=x1 {
                f(&self.tiles[(y * self.tiles_x + x) as usize]);
            }
        }
    }

    fn any_tile(&self, r: &Rect, f: impl Fn(&Tile) -> bool) -> bool {
        let mut any = false;
        self.for_tiles(r, |t| any |= f(t));
        any
    }

    /// Record one emitted refresh: output, decision, tile state.
    fn emit(&mut self, out: &mut Vec<Refresh>, rect: Rect, wf: Waveform, full: bool, reason: &'static str, weight: u16) {
        out.push(Refresh { rect, waveform: wf, full });
        self.decisions.push(Decision { rect, waveform: wf, full, reason });
        let (x0, y0, x1, y1) = self.tile_span(&rect);
        let now1 = self.now + 1;
        let two_level = matches!(wf, Waveform::Fast | Waveform::Direct);
        let cleans = !two_level && wf != Waveform::A2;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let covered = {
                    let tr = self.tile_rect(x, y);
                    rect.x <= tr.x && rect.y <= tr.y && rect.right() >= tr.right() && rect.bottom() >= tr.bottom()
                };
                let t = &mut self.tiles[(y * self.tiles_x + x) as usize];
                match wf {
                    Waveform::Gc16 | Waveform::Init => t.ghost = 0,
                    Waveform::Fast | Waveform::Direct => t.ghost = t.ghost.saturating_add(2 * weight),
                    _ => t.ghost = t.ghost.saturating_add(weight),
                }
                if two_level {
                    t.fast = true;
                } else if cleans && covered {
                    t.fast = false;
                }
                if reason != "cleanup" {
                    t.hist = [t.hist[1], now1];
                }
            }
        }
        if two_level {
            self.deadline = Some(self.now + self.idle_delay());
        } else if self.deadline.is_some() && !self.tiles.iter().any(|t| t.fast) {
            self.deadline = None;
        }
    }

    /// Sample every 4th pixel of every 4th row of `r`.
    fn sample(&self, px: &[u8], r: &Rect) -> Sample {
        self.sample_all(px, std::slice::from_ref(r))
    }

    fn sample_all(&self, px: &[u8], rects: &[Rect]) -> Sample {
        let w = self.width as usize;
        let (mut n, mut mid, mut grey) = (0u32, 0u32, 0u32);
        for r in rects {
            for y in (r.y..r.bottom()).step_by(4) {
                for x in (r.x..r.right()).step_by(4) {
                    if let Some(&v) = px.get(y as usize * w + x as usize) {
                        n += 1;
                        if v != 0 && v != 255 {
                            grey += 1;
                        }
                        if (32..=223).contains(&v) {
                            mid += 1;
                        }
                    }
                }
            }
        }
        Sample { bilevel: grey == 0, image_like: n > 0 && mid * 4 > n }
    }

    fn is_bilevel(&self, px: &[u8], r: &Rect) -> bool {
        let w = self.width as usize;
        (r.y as usize..r.bottom() as usize).all(|y| {
            px.get(y * w + r.x as usize..y * w + r.right() as usize)
                .is_some_and(|row| row.iter().all(|&v| v == 0 || v == 255))
        })
    }
}

/// Tile-based difference between two whole-screen frames, merged.
pub fn diff_rects(prev: &[u8], next: &[u8], w: u32, h: u32) -> Vec<Rect> {
    let (wu, hu) = (w as usize, h as usize);
    if prev.len() < wu * hu || next.len() < wu * hu {
        return vec![Rect::new(0, 0, w, h)];
    }
    let mut out = Vec::new();
    let mut ty = 0;
    while ty < h {
        let th = TILE.min(h - ty);
        let mut tx = 0;
        while tx < w {
            let tw = TILE.min(w - tx);
            // Tight bounding box of the differing pixels inside this tile.
            let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
            for y in ty..ty + th {
                let o = y as usize * wu;
                let a = &prev[o + tx as usize..o + (tx + tw) as usize];
                let b = &next[o + tx as usize..o + (tx + tw) as usize];
                if a != b {
                    let first = a.iter().zip(b).position(|(p, q)| p != q).unwrap() as u32;
                    let last = a.iter().zip(b).rposition(|(p, q)| p != q).unwrap() as u32;
                    x0 = x0.min(tx + first);
                    x1 = x1.max(tx + last + 1);
                    y0 = y0.min(y);
                    y1 = y1.max(y + 1);
                }
            }
            if x0 != u32::MAX {
                out.push(Rect::new(x0 as i32, y0 as i32, x1 - x0, y1 - y0));
            }
            tx += TILE;
        }
        ty += TILE;
    }
    merge_rects(out, 0)
}

/// Merge rectangles that overlap or lie within `gap` px of each other, until stable.
pub fn merge_rects(mut rects: Vec<Rect>, gap: i32) -> Vec<Rect> {
    rects.retain(|r| !r.is_empty());
    loop {
        let mut merged = false;
        let mut i = 0;
        while i < rects.len() {
            let mut j = i + 1;
            while j < rects.len() {
                let (a, b) = (rects[i], rects[j]);
                if a.x <= b.right() + gap && b.x <= a.right() + gap && a.y <= b.bottom() + gap && b.y <= a.bottom() + gap {
                    rects[i] = a.union(&b);
                    rects.swap_remove(j);
                    merged = true;
                } else {
                    j += 1;
                }
            }
            i += 1;
        }
        if !merged {
            break;
        }
    }
    rects.sort_by_key(|r| (r.y, r.x));
    rects
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = 200;
    const H: u32 = 300;

    fn blank() -> Vec<u8> {
        vec![255; (W * H) as usize]
    }
    fn fill(buf: &mut [u8], r: Rect, v: u8) {
        for y in r.y..r.bottom() {
            for x in r.x..r.right() {
                buf[(y as u32 * W + x as u32) as usize] = v;
            }
        }
    }

    #[test]
    fn no_change_is_empty() {
        let mut p = Planner::new(W, H);
        let a = blank();
        for c in [Change::Screen, Change::Content, Change::Pressed, Change::Book, Change::LeaveBook] {
            assert!(p.plan(&a, &a, c).is_empty());
        }
    }

    #[test]
    fn small_bw_change_is_du() {
        let mut p = Planner::new(W, H);
        let a = blank();
        let mut b = blank();
        fill(&mut b, Rect::new(40, 50, 20, 10), 0);
        let out = p.plan(&a, &b, Change::Content);
        assert_eq!(out, vec![Refresh { rect: Rect::new(40, 50, 20, 10), waveform: Waveform::Du, full: false }]);
    }

    #[test]
    fn grey_change_is_gl16() {
        let mut p = Planner::new(W, H);
        let a = blank();
        let mut b = blank();
        fill(&mut b, Rect::new(40, 50, 20, 10), 128);
        let out = p.plan(&a, &b, Change::Content);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].waveform, Waveform::Gl16);
    }

    #[test]
    fn two_far_changes_two_rects() {
        let mut p = Planner::new(W, H);
        let a = blank();
        let mut b = blank();
        fill(&mut b, Rect::new(5, 5, 10, 10), 0);
        fill(&mut b, Rect::new(150, 250, 10, 10), 0);
        let out = p.plan(&a, &b, Change::Content);
        assert_eq!(out.len(), 2);
        assert!(out.iter().all(|r| r.waveform == Waveform::Du));
    }

    #[test]
    fn big_change_is_full_gl16() {
        let mut p = Planner::new(W, H);
        let a = blank();
        let mut b = blank();
        fill(&mut b, Rect::new(0, 0, W, 200), 0);
        let out = p.plan(&a, &b, Change::Content);
        assert_eq!(out, vec![Refresh { rect: Rect::new(0, 0, W, H), waveform: Waveform::Gl16, full: false }]);
    }

    #[test]
    fn tenth_screen_is_full() {
        let mut p = Planner::new(W, H);
        // The ghost budget would promote earlier (after 8 screens); this tests the user count.
        p.set_policy(Policy { flash_promote: false, ..Policy::default() });
        let a = blank();
        let mut b = blank();
        fill(&mut b, Rect::new(0, 0, 10, 10), 0);
        for i in 1..=10 {
            let out = p.plan(&a, &b, Change::Screen);
            assert_eq!(out.len(), 1);
            assert_eq!(out[0].rect, Rect::new(0, 0, W, H));
            if i < 10 {
                assert_eq!((out[0].waveform, out[0].full), (Waveform::Gl16, false));
            } else {
                assert_eq!((out[0].waveform, out[0].full), (Waveform::Gc16, true));
            }
        }
        assert_eq!(p.plan(&a, &b, Change::Screen)[0].waveform, Waveform::Gl16);
    }

    #[test]
    fn pressed_is_a2() {
        let mut p = Planner::new(W, H);
        let a = blank();
        let mut b = blank();
        fill(&mut b, Rect::new(20, 20, 30, 30), 0);
        let out = p.plan(&a, &b, Change::Pressed);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].waveform, Waveform::A2);
    }

    #[test]
    fn page_counter_and_forced_full() {
        let mut p = Planner::new(W, H);
        p.set_full_every_pages(3);
        let a = blank();
        let mut b = blank();
        fill(&mut b, Rect::new(0, 0, 10, 10), 0);
        assert_eq!(p.plan(&a, &b, Change::Book)[0].waveform, Waveform::Gl16);
        assert_eq!(p.plan(&a, &b, Change::Book)[0].waveform, Waveform::Gl16);
        let third = p.plan(&a, &b, Change::Book);
        assert_eq!((third[0].waveform, third[0].full), (Waveform::Gc16, true));
        assert_eq!(p.plan(&a, &b, Change::Book)[0].waveform, Waveform::Gl16);
        assert!(p.plan(&a, &b, Change::LeaveBook)[0].full);
        p.force_full();
        assert!(p.plan_rects(&[Rect::new(0, 0, 5, 5)], &b, Change::Content)[0].full);
    }

    #[test]
    fn merge_works() {
        let m = merge_rects(vec![Rect::new(0, 0, 10, 10), Rect::new(20, 0, 10, 10), Rect::new(100, 100, 5, 5)], 16);
        assert_eq!(m, vec![Rect::new(0, 0, 30, 10), Rect::new(100, 100, 5, 5)]);
    }

    // ---- policy tests (scripted time) ----

    fn pl() -> Planner {
        let mut p = Planner::new(W, H);
        p.set_panel(true, Some(25));
        p
    }
    fn is_fast(r: &Refresh) -> bool {
        r.waveform == Waveform::Fast
    }

    #[test]
    fn a_new_screen_is_fast_then_cleaned_and_flashes_no_sooner() {
        let mut p = pl();
        let img = blank();
        let all = Rect::new(0, 0, W, H);
        // The first screen after a start is one grey update of the whole screen.
        let out = p.plan_rects_at(&[all], &img, Change::Screen, 0);
        assert_eq!((out.len(), out[0].waveform, out[0].rect), (1, Waveform::Gl16, all));
        // Ten screens in a row: each at once in the fast mode, cleaned when it stands.
        let mut promoted = 0;
        for i in 1..11u64 {
            let out = p.plan_rects_at(&[all], &img, Change::Screen, i * 5000);
            if is_promo(&out) {
                promoted += 1;
                continue;
            }
            assert!(!out.is_empty() && out.iter().all(is_fast), "{out:?}");
            let c = p.tick(i * 5000 + 600, &img);
            assert!(!c.is_empty() && c.iter().all(|r| !is_fast(r)) && !p.cleanup_pending());
        }
        // The ghost budget fills as it did when every screen was one grey update.
        let mut q = pl();
        q.set_policy(Policy { fast: false, ..Policy::default() });
        q.plan_rects_at(&[all], &img, Change::Screen, 0);
        let slow = (1..11u64).filter(|i| is_promo(&q.plan_rects_at(&[all], &img, Change::Screen, i * 5000))).count();
        assert_eq!(promoted, slow);
        // Quality: greys at once, as before.
        let mut q = pl();
        q.set_policy(Policy { bias: Bias::Quality, ..Policy::default() });
        assert_eq!(q.plan_rects_at(&[all], &img, Change::Screen, 0)[0].waveform, Waveform::Gl16);
    }

    #[test]
    fn what_is_fast_goes_direct_where_the_panel_has_it() {
        let mut p = pl();
        let img = blank();
        p.set_direct(true);
        let out = p.plan_rects_at(&[FIELD], &img, Change::Pressed, 0);
        assert_eq!(out[0].waveform, Waveform::Direct);
        assert!(p.cleanup_pending());
        let c = p.tick(1000, &img);
        assert!(c.iter().all(|r| r.waveform == Waveform::Gl16) && !p.cleanup_pending());
        // Not with the setting off, and not when the panel has lost the mode.
        p.set_policy(Policy { direct: false, ..Policy::default() });
        assert!(is_fast(&p.plan_rects_at(&[FIELD], &img, Change::Pressed, 2000)[0]));
        p.set_policy(Policy::default());
        p.set_direct(false);
        let out = p.plan_rects_at(&[FIELD], &img, Change::Pressed, 3000);
        assert!(out.iter().any(is_fast) && out.iter().all(|r| r.waveform != Waveform::Direct));
    }
    fn is_promo(o: &[Refresh]) -> bool {
        o.len() == 1 && o[0].waveform == Waveform::Gc16 && o[0].full
    }
    const FIELD: Rect = Rect::new(20, 20, 100, 20);

    #[test]
    fn typing_burst_then_cleanup() {
        let mut p = pl();
        let img = blank();
        let mut t = 1000;
        for i in 0..10 {
            let out = p.plan_rects_at(&[FIELD], &img, Change::Typing, t);
            assert!(!out.is_empty() && out.iter().all(is_fast), "update {i}");
            assert!(p.decisions().iter().all(|d| d.reason == "typing"));
            t += 150;
        }
        let last = t - 150;
        assert_eq!(p.next_deadline_ms(last), Some(600));
        assert_eq!(p.next_deadline_ms(last + 250), Some(350));
        assert!(p.cleanup_pending());
        assert!(p.tick(last + 599, &img).is_empty());
        assert!(p.cleanup_pending());
        let c = p.tick(last + 600, &img);
        assert_eq!(c.len(), 1);
        assert_eq!((c[0].waveform, c[0].full), (Waveform::Gl16, false));
        assert!(c[0].rect.intersect(&FIELD) == FIELD);
        assert!(!p.cleanup_pending());
        assert_eq!(p.next_deadline_ms(last + 600), None);
        assert!(p.tick(last + 5000, &img).is_empty());
    }

    #[test]
    fn content_burst_and_hysteresis() {
        let mut p = pl();
        let r = Rect::new(40, 100, 60, 30);
        let mut bw = blank();
        fill(&mut bw, r, 0);
        let mut grey = blank();
        fill(&mut grey, r, 128);
        let mut modes = Vec::new();
        for i in 0..8u64 {
            let img = if i % 2 == 0 { &bw } else { &grey };
            let out = p.plan_rects_at(&[r], img, Change::Content, 1000 + i * 200);
            assert_eq!(out.len(), 1);
            modes.push(out[0].waveform);
        }
        assert_ne!(modes[0], Waveform::Fast);
        let first_fast = modes.iter().position(|&m| m == Waveform::Fast).unwrap();
        assert!(first_fast <= 2);
        assert!(modes[first_fast..].iter().all(|&m| m == Waveform::Fast), "{modes:?}");
        let c = p.tick(1000 + 7 * 200 + 600, &bw);
        assert!(c.len() == 1 && c[0].waveform == Waveform::Gl16 && c[0].rect.intersect(&r) == r);
        assert!(!p.cleanup_pending());
        // After the cleanup, a lone update is quiet again (the burst window has passed).
        let out = p.plan_rects_at(&[r], &grey, Change::Content, 20_000);
        assert_eq!(out[0].waveform, Waveform::Gl16);
    }

    #[test]
    fn scroll_fast_then_cleanup() {
        let mut p = pl();
        let img = blank();
        let list = Rect::new(0, 60, 150, 100);
        for i in 0..6 {
            let out = p.plan_rects_at(&[list], &img, Change::Scroll, 500 + i * 100);
            assert!(out.iter().all(is_fast));
        }
        let c = p.tick(1100 + 600, &img);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].waveform, Waveform::Gl16);
        assert!(!p.cleanup_pending());
    }

    #[test]
    fn a_page_of_a_list_is_fast_whatever_its_size() {
        let mut p = pl();
        let img = blank();
        let page = Rect::new(0, 60, 825, 1000);
        for i in 0..4 {
            let out = p.plan_rects_at(&[page], &img, Change::Scroll, 500 + i * 300);
            assert!(!out.is_empty() && out.iter().all(is_fast), "{out:?}");
        }
        assert!(p.cleanup_pending());
        let c = p.tick(1400 + 600, &img);
        assert_eq!(c.len(), 1);
        assert!(!is_fast(&c[0]) && !p.cleanup_pending());
    }

    #[test]
    fn large_menu_is_gl16_screen_and_cleans() {
        let mut p = pl();
        let img = blank();
        p.plan_rects_at(&[FIELD], &img, Change::Typing, 0);
        let out = p.plan_rects_at(&[Rect::new(0, 0, W, 200)], &img, Change::Menu, 100);
        assert_eq!(out, vec![Refresh { rect: Rect::new(0, 0, W, H), waveform: Waveform::Gl16, full: false }]);
        assert!(!p.cleanup_pending());
        assert_eq!(p.decisions()[0].reason, "large");
    }

    fn page_run(p: &mut Planner, content: &[u8], n: usize) -> Vec<bool> {
        let screen = Rect::new(0, 0, W, H);
        (0..n)
            .map(|i| {
                let out = p.plan_rects_at(&[screen], content, Change::Book, 1000 * i as u64);
                if is_promo(&out) {
                    true
                } else {
                    assert_eq!((out[0].waveform, out[0].full), (Waveform::Gl16, false));
                    false
                }
            })
            .collect()
    }

    #[test]
    fn page_turns_ghost_budget_steady() {
        let mut p = pl();
        p.set_full_every_pages(0);
        let mut text = blank();
        fill(&mut text, Rect::new(10, 10, 100, 100), 0);
        let promos: Vec<usize> = page_run(&mut p, &text, 40).iter().enumerate().filter(|x| *x.1).map(|x| x.0).collect();
        assert!(promos.len() >= 3, "{promos:?}");
        let gaps: Vec<usize> = promos.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(gaps.iter().all(|&g| g == gaps[0]), "{gaps:?}");
        assert_eq!(p.decisions().len(), 1);
    }

    #[test]
    fn page_turns_user_count_is_upper_bound() {
        let mut p = pl();
        p.set_full_every_pages(4);
        let text = blank();
        let runs = page_run(&mut p, &text, 30);
        let mut since = 0;
        for f in runs {
            since = if f { 0 } else { since + 1 };
            assert!(since < 4);
        }
    }

    #[test]
    fn image_pages_promote_sooner() {
        let text = blank();
        let mut grey = blank();
        fill(&mut grey, Rect::new(0, 0, W, H), 128);
        let mut a = pl();
        a.set_full_every_pages(0);
        let mut b = pl();
        b.set_full_every_pages(0);
        let first = |v: Vec<bool>| v.iter().position(|&x| x).unwrap();
        let t = first(page_run(&mut a, &text, 30));
        let g = first(page_run(&mut b, &grey, 30));
        assert!(g < t, "{g} {t}");
    }

    #[test]
    fn image_page_quality_is_gc16_partial() {
        let mut p = pl();
        p.set_policy(Policy { bias: Bias::Quality, ..Policy::default() });
        let mut grey = blank();
        fill(&mut grey, Rect::new(0, 0, W, H), 128);
        let out = p.plan_rects_at(&[Rect::new(0, 0, W, H)], &grey, Change::Book, 0);
        assert_eq!((out[0].waveform, out[0].full), (Waveform::Gc16, false));
    }

    #[test]
    fn image_change_is_gc16_partial() {
        let mut p = pl();
        let mut b = blank();
        fill(&mut b, Rect::new(10, 10, 80, 80), 100);
        let out = p.plan_at(&blank(), &b, Change::Image, 0);
        assert_eq!(out, vec![Refresh { rect: Rect::new(10, 10, 80, 80), waveform: Waveform::Gc16, full: false }]);
        assert_eq!(p.decisions()[0].reason, "image");
    }

    #[test]
    fn status_is_quiet_and_never_full() {
        let mut p = pl();
        let mut b = blank();
        fill(&mut b, Rect::new(150, 5, 40, 12), 0);
        let out = p.plan_at(&blank(), &b, Change::Status, 0);
        assert_eq!(out, vec![Refresh { rect: Rect::new(150, 5, 40, 12), waveform: Waveform::Du, full: false }]);
        let mut g = blank();
        fill(&mut g, Rect::new(150, 5, 40, 12), 90);
        assert_eq!(p.plan_at(&blank(), &g, Change::Status, 1)[0].waveform, Waveform::Gl16);
    }

    #[test]
    fn long_idle() {
        let mut p = pl();
        let img = blank();
        assert_eq!(p.next_deadline_ms(0), None);
        assert!(!p.cleanup_pending());
        assert!(p.tick(1000, &img).is_empty());
        p.plan_rects_at(&[FIELD], &img, Change::Typing, 5000);
        assert_eq!(p.next_deadline_ms(5000 + 3_600_000), Some(0));
        let c = p.tick(5000 + 3_600_000, &img);
        assert_eq!(c.len(), 1);
        assert!(p.tick(5000 + 7_200_000, &img).is_empty());
        assert_eq!(p.next_deadline_ms(5000 + 7_200_000), None);
    }

    #[test]
    fn due_cleanup_rides_along_with_next_plan() {
        let mut p = pl();
        let img = blank();
        p.plan_rects_at(&[FIELD], &img, Change::Typing, 0);
        let out = p.plan_rects_at(&[Rect::new(0, 200, 30, 30)], &img, Change::Status, 5000);
        assert_eq!(out.len(), 2);
        assert_eq!(p.decisions()[0].reason, "cleanup");
        assert!(!p.cleanup_pending());
    }

    #[test]
    fn kill_switches() {
        let img = blank();
        let mut grey = blank();
        fill(&mut grey, FIELD, 100);
        let changes = [Change::Pressed, Change::Typing, Change::Menu, Change::Scroll, Change::Drag, Change::Content];
        // fast=false
        let mut p = pl();
        p.set_policy(Policy { fast: false, ..Policy::default() });
        for (i, c) in changes.iter().enumerate() {
            for k in 0..4 {
                let out = p.plan_rects_at(&[FIELD], &grey, *c, (i * 4 + k) as u64 * 100);
                assert!(out.iter().all(|r| !is_fast(r)), "{c:?}");
                if *c == Change::Pressed {
                    assert_eq!(out[0].waveform, Waveform::A2);
                }
            }
        }
        assert!(!p.cleanup_pending());
        // fast_available=false
        let mut p = Planner::new(W, H);
        p.set_panel(false, None);
        for (i, c) in changes.iter().enumerate() {
            let out = p.plan_rects_at(&[FIELD], &grey, *c, i as u64);
            assert!(out.iter().all(|r| !is_fast(r)));
        }
        assert_eq!(p.plan_rects_at(&[FIELD], &img, Change::Typing, 9)[0].waveform, Waveform::Du);
        assert_eq!(p.decisions()[0].reason, "fast-off");
        // du=false
        let mut p = pl();
        p.set_policy(Policy { du: false, fast: false, ..Policy::default() });
        let mut bw = blank();
        fill(&mut bw, FIELD, 0);
        assert_eq!(p.plan_rects_at(&[FIELD], &bw, Change::Content, 0)[0].waveform, Waveform::Gl16);
        assert_eq!(p.plan_rects_at(&[FIELD], &bw, Change::Status, 1)[0].waveform, Waveform::Gl16);
        // flash_promote=false: only the user count promotes
        let mut p = pl();
        p.set_policy(Policy { flash_promote: false, ..Policy::default() });
        p.set_full_every_pages(0);
        assert!(page_run(&mut p, &img, 50).iter().all(|&x| !x));
        p.set_full_every_pages(7);
        let runs = page_run(&mut p, &img, 21);
        assert_eq!(runs.iter().filter(|&&x| x).count(), 3);
    }

    #[test]
    fn bias_changes_choices() {
        let img = blank();
        let list = Rect::new(0, 60, 150, 100);
        let mut p = pl();
        p.set_policy(Policy { bias: Bias::Quality, ..Policy::default() });
        // Scroll is plain content for Quality (bilevel blank -> Du), typing and pressed stay Fast.
        assert_eq!(p.plan_rects_at(&[list], &img, Change::Scroll, 0)[0].waveform, Waveform::Du);
        assert!(is_fast(&p.plan_rects_at(&[FIELD], &img, Change::Typing, 10)[0]));
        assert_eq!(p.next_deadline_ms(10), Some(400));
        // No auto-burst for Quality.
        let r = Rect::new(150, 250, 30, 30);
        for i in 0..5 {
            assert!(!is_fast(&p.plan_rects_at(&[r], &img, Change::Content, 100 + i * 50)[0]));
        }
        // Speed: second update inside the window is already Fast.
        let mut s = pl();
        s.set_policy(Policy { bias: Bias::Speed, ..Policy::default() });
        assert!(!is_fast(&s.plan_rects_at(&[r], &img, Change::Content, 0)[0]));
        assert!(is_fast(&s.plan_rects_at(&[r], &img, Change::Content, 100)[0]));
        assert_eq!(s.next_deadline_ms(100), Some(900));
    }

    #[test]
    fn flush_and_force_full() {
        let mut p = pl();
        let img = blank();
        p.plan_rects_at(&[FIELD], &img, Change::Typing, 0);
        let f = p.flush(&img);
        assert_eq!(f.len(), 1);
        assert!(!p.cleanup_pending());
        assert!(p.flush(&img).is_empty());
        p.plan_rects_at(&[FIELD], &img, Change::Typing, 10);
        p.force_full();
        let out = p.plan_rects_at(&[FIELD], &img, Change::Typing, 20);
        assert!(is_promo(&out));
        assert!(!p.cleanup_pending());
        assert_eq!(p.decisions()[0].reason, "forced");
    }

    #[test]
    fn leave_book_cleans_pending() {
        let mut p = pl();
        let img = blank();
        p.plan_rects_at(&[FIELD], &img, Change::Pressed, 0);
        let out = p.plan_rects_at(&[FIELD], &img, Change::LeaveBook, 10);
        assert!(is_promo(&out));
        assert!(!p.cleanup_pending());
    }

    #[test]
    fn random_sequences_always_clean_up() {
        for seed in 1..=6u64 {
            let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
            let mut rnd = move |n: u64| {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                s % n
            };
            let mut p = pl();
            p.set_policy(Policy {
                bias: [Bias::Speed, Bias::Balanced, Bias::Quality][(seed % 3) as usize],
                ..Policy::default()
            });
            let changes = [
                Change::Screen, Change::Content, Change::Pressed, Change::Book, Change::LeaveBook, Change::Typing,
                Change::Menu, Change::Scroll, Change::Drag, Change::Image, Change::Status,
            ];
            let mut log: Vec<Refresh> = Vec::new();
            let mut now = 0u64;
            for _ in 0..250 {
                now += rnd(900);
                if rnd(5) == 0 {
                    log.extend(p.tick(now, &blank()));
                    continue;
                }
                let big = rnd(4) == 0;
                let (w, h) = if big { (1 + rnd(W as u64) as u32, 1 + rnd(H as u64) as u32) } else { (1 + rnd(90) as u32, 1 + rnd(50) as u32) };
                let r = Rect::new(rnd(W as u64) as i32 - 10, rnd(H as u64) as i32 - 10, w, h);
                let mut img = blank();
                fill(&mut img, r.intersect(&Rect::new(0, 0, W, H)), [0, 128, 255][rnd(3) as usize]);
                if rnd(40) == 0 {
                    p.force_full();
                }
                let c = changes[rnd(changes.len() as u64) as usize];
                log.extend(p.plan_rects_at(&[r], &img, c, now));
            }
            log.extend(p.tick(now + 10_000, &blank()));
            assert!(!p.cleanup_pending(), "seed {seed}");
            assert_eq!(p.next_deadline_ms(now + 10_000), None);
            // Walking backwards: every Fast rect must be inside the union of later cleaning refreshes.
            let mut covered = vec![false; (W * H) as usize];
            for r in log.iter().rev() {
                let rr = r.rect.intersect(&Rect::new(0, 0, W, H));
                if r.waveform == Waveform::Fast {
                    for y in rr.y..rr.bottom() {
                        for x in rr.x..rr.right() {
                            assert!(covered[(y as u32 * W + x as u32) as usize], "seed {seed}: Fast pixel {x},{y} never cleaned");
                        }
                    }
                } else if r.waveform != Waveform::A2 {
                    for y in rr.y..rr.bottom() {
                        for x in rr.x..rr.right() {
                            covered[(y as u32 * W + x as u32) as usize] = true;
                        }
                    }
                }
            }
            assert!(log.iter().any(is_fast), "seed {seed}: no Fast used");
        }
    }
}
