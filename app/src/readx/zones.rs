//! Tap zones of the reader page: which band does what, how big the bands are, and the
//! page-key swap. Saved in `app.prefs` under `readx.zone.*`.
use crate::prefs::Prefs;
use rosie_ui::canvas::Canvas;
use rosie_ui::theme::*;
use rosie_ui::widget::{Ctx, Widget};
use rosie_ui::Rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Next,
    Prev,
    Menu,
    Bookmark,
    None,
}

impl Action {
    pub const ALL: [Action; 5] = [Action::Next, Action::Prev, Action::Menu, Action::Bookmark, Action::None];
    pub fn name(self) -> &'static str {
        match self {
            Action::Next => "Next page",
            Action::Prev => "Previous page",
            Action::Menu => "Menu",
            Action::Bookmark => "Bookmark",
            Action::None => "Nothing",
        }
    }
    /// Short word for the diagram.
    pub fn short(self) -> &'static str {
        match self {
            Action::Next => "Next",
            Action::Prev => "Back",
            Action::Menu => "Menu",
            Action::Bookmark => "Mark",
            Action::None => "-",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Action::Next => "next",
            Action::Prev => "prev",
            Action::Menu => "menu",
            Action::Bookmark => "bookmark",
            Action::None => "none",
        }
    }
    fn parse(s: &str) -> Option<Action> {
        Action::ALL.into_iter().find(|a| a.key() == s)
    }
    pub fn cycle(self) -> Action {
        let i = Action::ALL.iter().position(|a| *a == self).unwrap_or(0);
        Action::ALL[(i + 1) % Action::ALL.len()]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    Top,
    Bottom,
    Left,
    Right,
    Centre,
}

impl Zone {
    pub const ALL: [Zone; 5] = [Zone::Top, Zone::Bottom, Zone::Left, Zone::Right, Zone::Centre];
    pub fn name(self) -> &'static str {
        match self {
            Zone::Top => "Top band",
            Zone::Bottom => "Bottom band",
            Zone::Left => "Left side",
            Zone::Right => "Right side",
            Zone::Centre => "Centre",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Zone::Top => "top",
            Zone::Bottom => "bottom",
            Zone::Left => "left",
            Zone::Right => "right",
            Zone::Centre => "centre",
        }
    }
    /// What the size of the zone measures.
    pub fn size_name(self) -> &'static str {
        match self {
            Zone::Top | Zone::Bottom => "height",
            Zone::Left | Zone::Right => "width",
            Zone::Centre => "size",
        }
    }
}

/// Sizes in percent: bands of the page height, sides of the page width, the centre box
/// as a share of the width (its height is 1.3 times its width in pixels).
#[derive(Clone, Debug, PartialEq)]
pub struct Zones {
    pub top: Action,
    pub bottom: Action,
    pub left: Action,
    pub right: Action,
    pub centre: Action,
    pub top_h: u32,
    pub bottom_h: u32,
    pub left_w: u32,
    pub right_w: u32,
    pub centre_s: u32,
    /// The forward page key goes back and the back key forward.
    pub swap_keys: bool,
}

impl Default for Zones {
    fn default() -> Self {
        Zones {
            top: Action::Menu,
            bottom: Action::None,
            left: Action::Prev,
            right: Action::Next,
            centre: Action::Menu,
            top_h: 11,
            bottom_h: 0,
            left_w: 33,
            right_w: 67,
            centre_s: 34,
            swap_keys: false,
        }
    }
}

impl Zones {
    pub fn load(p: &Prefs) -> Zones {
        let d = Zones::default();
        let act = |z: Zone, def: Action| p.str(&format!("readx.zone.{}", z.key())).and_then(Action::parse).unwrap_or(def);
        let sz = |k: &str, def: u32, max: u32| p.get_or(&format!("readx.zone.{k}"), def).min(max);
        Zones {
            top: act(Zone::Top, d.top),
            bottom: act(Zone::Bottom, d.bottom),
            left: act(Zone::Left, d.left),
            right: act(Zone::Right, d.right),
            centre: act(Zone::Centre, d.centre),
            top_h: sz("top_h", d.top_h, 40),
            bottom_h: sz("bottom_h", d.bottom_h, 40),
            left_w: sz("left_w", d.left_w, 70),
            right_w: sz("right_w", d.right_w, 100),
            centre_s: sz("centre_s", d.centre_s, 80),
            swap_keys: p.bool("readx.keys_swap", false),
        }
    }

    pub fn save(&self, p: &mut Prefs) {
        for z in Zone::ALL {
            p.set(&format!("readx.zone.{}", z.key()), self.action(z).key());
        }
        p.set("readx.zone.top_h", self.top_h);
        p.set("readx.zone.bottom_h", self.bottom_h);
        p.set("readx.zone.left_w", self.left_w);
        p.set("readx.zone.right_w", self.right_w);
        p.set("readx.zone.centre_s", self.centre_s);
        p.set("readx.keys_swap", self.swap_keys);
    }

    pub fn action(&self, z: Zone) -> Action {
        match z {
            Zone::Top => self.top,
            Zone::Bottom => self.bottom,
            Zone::Left => self.left,
            Zone::Right => self.right,
            Zone::Centre => self.centre,
        }
    }

    pub fn set_action(&mut self, z: Zone, a: Action) {
        match z {
            Zone::Top => self.top = a,
            Zone::Bottom => self.bottom = a,
            Zone::Left => self.left = a,
            Zone::Right => self.right = a,
            Zone::Centre => self.centre = a,
        }
    }

    pub fn size(&self, z: Zone) -> u32 {
        match z {
            Zone::Top => self.top_h,
            Zone::Bottom => self.bottom_h,
            Zone::Left => self.left_w,
            Zone::Right => self.right_w,
            Zone::Centre => self.centre_s,
        }
    }

    /// One step (5 %) bigger or smaller, on a multiple of five.
    pub fn step(&mut self, z: Zone, dir: i32) {
        let (lo, hi) = match z {
            Zone::Top | Zone::Bottom => (0, 30),
            Zone::Left | Zone::Right => (10, 60),
            Zone::Centre => (10, 60),
        };
        let cur = self.size(z) as i32;
        let next = if dir > 0 { (cur / 5 + 1) * 5 } else { ((cur + 4) / 5 - 1) * 5 };
        let v = next.clamp(lo, hi) as u32;
        match z {
            Zone::Top => self.top_h = v,
            Zone::Bottom => self.bottom_h = v,
            Zone::Left => self.left_w = v,
            Zone::Right => self.right_w = v,
            Zone::Centre => self.centre_s = v,
        }
    }

    /// The zone rectangles on a page of `w` x `h`, lowest priority first (later ones
    /// win where they overlap).
    pub fn rects(&self, w: u32, h: u32) -> Vec<(Zone, Rect)> {
        let (wi, hi) = (w as i32, h as i32);
        let mut out = Vec::new();
        let rw = (wi * self.right_w as i32 / 100).clamp(0, wi);
        out.push((Zone::Right, Rect::new(wi - rw, 0, rw as u32, h)));
        let lw = (wi * self.left_w as i32 / 100).clamp(0, wi);
        out.push((Zone::Left, Rect::new(0, 0, lw as u32, h)));
        let cw = (wi * self.centre_s as i32 / 100).clamp(0, wi);
        let ch = (cw * 13 / 10).clamp(0, hi);
        out.push((Zone::Centre, Rect::new((wi - cw) / 2, (hi - ch) / 2, cw as u32, ch as u32)));
        let bh = hi * self.bottom_h as i32 / 100;
        out.push((Zone::Bottom, Rect::new(0, hi - bh, w, bh as u32)));
        let th = hi * self.top_h as i32 / 100;
        out.push((Zone::Top, Rect::new(0, 0, w, th as u32)));
        out
    }

    /// The zone at (x, y) of a page of `w` x `h`; `None` between zones.
    pub fn zone_at(&self, w: u32, h: u32, x: i32, y: i32) -> Option<Zone> {
        self.rects(w, h).into_iter().rev().find(|(_, r)| r.w > 0 && r.h > 0 && r.contains(x, y)).map(|(z, _)| z)
    }

    pub fn action_at(&self, w: u32, h: u32, x: i32, y: i32) -> Action {
        self.zone_at(w, h, x, y).map_or(Action::None, |z| self.action(z))
    }
}

/// The page with its zones, drawn small (Settings, Tap zones).
pub struct Diagram {
    pub zones: Zones,
    r: Rect,
}

impl Diagram {
    pub fn new(zones: Zones) -> Diagram {
        Diagram { zones, r: Rect::new(0, 0, 0, 0) }
    }
}

const DIAGRAM_W: u32 = 300;
const DIAGRAM_H: u32 = 436;

impl<M> Widget<M> for Diagram {
    fn measure(&mut self, _: &mut Ctx, max_w: u32, _: u32) -> (u32, u32) {
        (DIAGRAM_W.min(max_w), DIAGRAM_H)
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = Rect::new(r.x + (r.w as i32 - DIAGRAM_W as i32) / 2, r.y, DIAGRAM_W, DIAGRAM_H);
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        let r = self.r;
        c.fill_rect(r, PAPER);
        for (z, zr) in self.zones.rects(r.w, r.h) {
            if zr.w == 0 || zr.h == 0 {
                continue;
            }
            let rr = Rect::new(r.x + zr.x, r.y + zr.y, zr.w, zr.h);
            let a = self.zones.action(z);
            // Zones that do something are shaded, "nothing" stays white.
            c.fill_rect(rr, if a == Action::None { PAPER } else { FILL });
            c.fill_rect(Rect::new(rr.x, rr.y, rr.w, 2), LINE);
            c.fill_rect(Rect::new(rr.x, rr.y, 2, rr.h), LINE);
            c.fill_rect(Rect::new(rr.right() - 2, rr.y, 2, rr.h), LINE);
            c.fill_rect(Rect::new(rr.x, rr.bottom() - 2, rr.w, 2), LINE);
        }
        // Labels last, each in the visible part of its zone.
        let zs = self.zones.rects(r.w, r.h);
        for (i, (z, zr)) in zs.iter().enumerate() {
            if zr.w < 40 || zr.h < 24 {
                continue;
            }
            // The visible part: where no higher-priority zone is.
            let mut best = *zr;
            if matches!(z, Zone::Left | Zone::Right) {
                let mid = Rect::new(zr.x, zr.y + zr.h as i32 * 3 / 4, zr.w, zr.h / 8);
                best = mid;
            }
            let _ = i;
            let a = self.zones.action(*z);
            let label = format!("{}", a.short());
            let st = LABEL.color(INK);
            let tw = cx.text.width(&label, &st).min(best.w);
            let (_, th) = cx.text.measure(&label, &st, Some(best.w.max(1)), Some(1));
            let (px, py) = (r.x + best.x + (best.w as i32 - tw as i32) / 2, r.y + best.y + (best.h as i32 - th as i32) / 2);
            cx.text.draw(c, &label, &st, Rect::new(px, py, tw + 2, th + 4), rosie_ui::text::Align::Left, Some(1));
        }
        c.stroke_rounded(r, 4.0, 2.0, INK);
    }
    fn rect(&self) -> Rect {
        self.r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_classic_layout() {
        let z = Zones::default();
        let (w, h) = (825, 1200);
        assert_eq!(z.action_at(w, h, 100, 700), Action::Prev);
        assert_eq!(z.action_at(w, h, 700, 700), Action::Next);
        assert_eq!(z.action_at(w, h, 600, 60), Action::Menu);
        assert_eq!(z.action_at(w, h, 412, 600), Action::Menu);
        assert_eq!(z.action_at(w, h, 100, 20), Action::Menu, "the band wins over the side");
    }

    #[test]
    fn bottom_band_and_sizes() {
        let mut z = Zones::default();
        z.bottom = Action::Bookmark;
        z.step(Zone::Bottom, 1);
        assert_eq!(z.bottom_h, 5);
        assert_eq!(z.action_at(825, 1200, 700, 1180), Action::Bookmark);
        assert_eq!(z.action_at(825, 1200, 700, 1100), Action::Next);
        z.step(Zone::Left, -1);
        assert_eq!(z.left_w, 30);
        z.step(Zone::Left, 1);
        assert_eq!(z.left_w, 35);
        for _ in 0..20 {
            z.step(Zone::Left, 1);
        }
        assert_eq!(z.left_w, 60);
    }

    #[test]
    fn saved_and_loaded() {
        let mut p = Prefs::memory();
        let mut z = Zones::default();
        z.left = Action::Next;
        z.swap_keys = true;
        z.centre_s = 20;
        z.save(&mut p);
        assert_eq!(Zones::load(&p), z);
        assert_eq!(Zones::load(&Prefs::memory()), Zones::default());
    }
}
