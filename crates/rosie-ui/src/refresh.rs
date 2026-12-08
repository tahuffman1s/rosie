//! The refresh planner: decides which areas to refresh, and with which waveform.

use crate::{Rect, Refresh, Waveform};

const TILE: u32 = 32;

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
}

pub struct Planner {
    width: u32,
    height: u32,
    full_every_screens: u32,
    full_every_pages: u32,
    screens: u32,
    pages: u32,
    forced: bool,
}

impl Planner {
    pub fn new(width: u32, height: u32) -> Self {
        Planner { width, height, full_every_screens: 10, full_every_pages: 8, screens: 0, pages: 0, forced: false }
    }

    pub fn set_full_every_pages(&mut self, n: u32) {
        self.full_every_pages = n;
    }

    /// Next plan is a GC16 full screen.
    pub fn force_full(&mut self) {
        self.forced = true;
    }

    fn screen_rect(&self) -> Rect {
        Rect::new(0, 0, self.width, self.height)
    }

    fn full(&mut self) -> Vec<Refresh> {
        self.screens = 0;
        self.pages = 0;
        self.forced = false;
        vec![Refresh { rect: self.screen_rect(), waveform: Waveform::Gc16, full: true }]
    }

    pub fn plan(&mut self, prev: &[u8], next: &[u8], change: Change) -> Vec<Refresh> {
        let rects = diff_rects(prev, next, self.width, self.height);
        self.plan_rects(&rects, next, change)
    }

    pub fn plan_rects(&mut self, rects: &[Rect], next: &[u8], change: Change) -> Vec<Refresh> {
        let screen = self.screen_rect();
        let clipped: Vec<Rect> = rects.iter().map(|r| r.intersect(&screen)).filter(|r| !r.is_empty()).collect();
        if self.forced {
            return self.full();
        }
        if clipped.is_empty() {
            return Vec::new();
        }
        let gl16_screen = Refresh { rect: screen, waveform: Waveform::Gl16, full: false };
        match change {
            Change::LeaveBook => self.full(),
            Change::Screen => {
                self.screens += 1;
                if self.full_every_screens > 0 && self.screens >= self.full_every_screens {
                    self.full()
                } else {
                    vec![gl16_screen]
                }
            }
            Change::Book => {
                self.pages += 1;
                if self.full_every_pages > 0 && self.pages >= self.full_every_pages {
                    self.full()
                } else {
                    vec![gl16_screen]
                }
            }
            Change::Pressed => merge_rects(clipped, 0)
                .into_iter()
                .map(|rect| Refresh { rect, waveform: Waveform::A2, full: false })
                .collect(),
            Change::Content => {
                let merged = merge_rects(clipped, 16);
                let total: u64 = merged.iter().map(|r| r.w as u64 * r.h as u64).sum();
                if total * 100 > screen.w as u64 * screen.h as u64 * 60 {
                    return vec![gl16_screen];
                }
                merged
                    .into_iter()
                    .map(|rect| {
                        let bw = self.is_bilevel(next, &rect);
                        Refresh { rect, waveform: if bw { Waveform::Du } else { Waveform::Gl16 }, full: false }
                    })
                    .collect()
            }
        }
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
}
