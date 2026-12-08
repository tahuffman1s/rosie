//! App-local widgets that rosie-ui does not have: filter chip, cover fan, bottom sheet
//! panel, 2 px rule.
use rosie_ui::canvas::Canvas;
use rosie_ui::text::Align;
use rosie_ui::theme::*;
use rosie_ui::icons::{self, Icon};
use rosie_ui::widget::{Ctx, El, Image, Widget};
use rosie_ui::Rect;

const ZERO: Rect = Rect::new(0, 0, 0, 0);

fn draw_line(cx: &mut Ctx, c: &mut Canvas, s: &str, st: &TextStyle, r: Rect, al: Align) {
    let (_, h) = cx.text.measure(s, st, Some(r.w.max(1)), Some(1));
    let y = r.y + (r.h as i32 - h as i32) / 2;
    cx.text.draw(c, s, st, Rect::new(r.x, y, r.w, h + h / 4), al, Some(1));
}

/// A filter chip: selected = black pill with white text, else text only. The target is
/// `TARGET` tall; the pill is a little shorter.
pub struct Chip<M> {
    label: String,
    selected: bool,
    on_tap: M,
    r: Rect,
}
pub fn chip<M>(label: impl Into<String>, selected: bool, on_tap: M) -> Chip<M> {
    Chip { label: label.into(), selected, on_tap, r: ZERO }
}
impl<M: Clone> Widget<M> for Chip<M> {
    fn measure(&mut self, cx: &mut Ctx, max_w: u32, _: u32) -> (u32, u32) {
        let w = cx.text.width(&self.label, &LABEL) + 2 * L as u32;
        (w.min(max_w), TARGET)
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = r;
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        let r = self.r;
        let pill = Rect::new(r.x, r.y + 6, r.w, r.h.saturating_sub(12));
        if self.selected {
            c.fill_rounded(pill, pill.h as f32 / 2.0, INK);
        }
        let st = LABEL.color(if self.selected { PAPER } else { INK });
        draw_line(cx, c, &self.label, &st, r, Align::Center);
    }
    fn rect(&self) -> Rect {
        self.r
    }
    fn tap(&self, x: i32, y: i32) -> Option<(M, Rect)> {
        self.r.contains(x, y).then(|| (self.on_tap.clone(), self.r))
    }
}

/// Up to three overlapping cover thumbnails; the first is in front.
pub struct Fan {
    covers: Vec<Image>,
    cw: u32,
    ch: u32,
    step: i32,
    r: Rect,
}
pub fn fan(covers: Vec<Image>, cw: u32, ch: u32, step: i32) -> Fan {
    Fan { covers, cw, ch, step, r: ZERO }
}
impl Fan {
    fn rect_of(&self, i: usize) -> Rect {
        // Back covers are 85 % size, centred vertically.
        let (cw, ch) = if i == 0 { (self.cw, self.ch) } else { (self.cw * 85 / 100, self.ch * 85 / 100) };
        Rect::new(self.r.x + self.step * i as i32, self.r.y + (self.r.h as i32 - ch as i32) / 2, cw, ch)
    }
}
impl<M> Widget<M> for Fan {
    fn measure(&mut self, _: &mut Ctx, _: u32, _: u32) -> (u32, u32) {
        (self.cw + self.step as u32 * self.covers.len().saturating_sub(1) as u32, self.ch)
    }
    fn layout(&mut self, cx: &mut Ctx, r: Rect) {
        self.r = r;
        for i in 0..self.covers.len() {
            let ri = self.rect_of(i);
            Widget::<M>::layout(&mut self.covers[i], cx, ri);
        }
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        for i in (0..self.covers.len()).rev() {
            // A paper edge separates overlapping covers.
            let ri = self.rect_of(i);
            c.fill_rect(Rect::new(ri.x - 3, ri.y - 3, ri.w + 6, ri.h + 6), PAPER);
            Widget::<M>::draw(&self.covers[i], cx, c);
        }
    }
    fn rect(&self) -> Rect {
        self.r
    }
}

/// A white panel with a 2 px INK top edge that swallows taps inside it.
pub struct Panel<M> {
    child: El<M>,
    swallow: M,
    r: Rect,
}
pub fn panel<M>(child: El<M>, swallow: M) -> Panel<M> {
    Panel { child, swallow, r: ZERO }
}
impl<M: Clone> Widget<M> for Panel<M> {
    fn measure(&mut self, cx: &mut Ctx, max_w: u32, max_h: u32) -> (u32, u32) {
        let (w, h) = self.child.measure(cx, max_w, max_h);
        (w, h + 3)
    }
    fn layout(&mut self, cx: &mut Ctx, r: Rect) {
        self.r = r;
        self.child.layout(cx, Rect::new(r.x, r.y + 3, r.w, r.h.saturating_sub(3)));
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        // A paper strip above the border keeps cut-off content out of the edge.
        c.fill_rect(Rect::new(self.r.x, self.r.y - 16, self.r.w, 16), PAPER);
        c.fill_rect(self.r, PAPER);
        c.fill_rect(Rect::new(self.r.x, self.r.y, self.r.w, 3), INK);
        self.child.draw(cx, c);
    }
    fn rect(&self) -> Rect {
        self.r
    }
    fn tap(&self, x: i32, y: i32) -> Option<(M, Rect)> {
        self.child.tap(x, y).or_else(|| self.r.contains(x, y).then(|| (self.swallow.clone(), self.r)))
    }
}

/// A full-width 2 px LINE rule.
pub struct Rule(Rect);
pub fn rule() -> Rule {
    Rule(ZERO)
}
impl<M> Widget<M> for Rule {
    fn measure(&mut self, _: &mut Ctx, max_w: u32, _: u32) -> (u32, u32) {
        (max_w, 2)
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.0 = r;
    }
    fn draw(&self, _: &mut Ctx, c: &mut Canvas) {
        c.fill_rect(self.0, LINE);
    }
    fn rect(&self) -> Rect {
        self.0
    }
}

/// Reading state of a cover.
#[derive(Clone, Copy)]
pub enum CoverState {
    New,
    Reading(f32),
    Finished,
}

/// A cover with its state drawn on it: a progress band along the bottom edge, or a
/// check badge at the top-right corner.
pub struct StatusCover {
    img: Image,
    state: CoverState,
    r: Rect,
}
pub fn status_cover(img: Image, state: CoverState) -> StatusCover {
    StatusCover { img, state, r: ZERO }
}
impl<M> Widget<M> for StatusCover {
    fn measure(&mut self, cx: &mut Ctx, max_w: u32, max_h: u32) -> (u32, u32) {
        Widget::<M>::measure(&mut self.img, cx, max_w, max_h)
    }
    fn layout(&mut self, cx: &mut Ctx, r: Rect) {
        self.r = r;
        Widget::<M>::layout(&mut self.img, cx, r);
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        Widget::<M>::draw(&self.img, cx, c);
        let r = self.r;
        match self.state {
            CoverState::New => {}
            CoverState::Reading(f) => {
                let band = Rect::new(r.x + 3, r.bottom() - 3 - 14, r.w.saturating_sub(6), 14);
                c.fill_rect(band, PAPER);
                let tr = Rect::new(band.x + 8, band.y + 4, band.w.saturating_sub(16), 6);
                c.fill_rounded(tr, 3.0, FILL);
                let fw = ((tr.w as f32 * f).round() as u32).max(6);
                c.fill_rounded(Rect::new(tr.x, tr.y, fw, 6), 3.0, INK);
            }
            CoverState::Finished => {
                let (cx0, cy0) = (r.right() as f32 - 24.0, r.y as f32 + 24.0);
                c.fill_circle(cx0, cy0, 17.0, PAPER);
                c.fill_circle(cx0, cy0, 15.0, INK);
                icons::draw(c, Icon::Check, Rect::new(cx0 as i32 - 11, cy0 as i32 - 11, 22, 22), PAPER);
            }
        }
    }
    fn rect(&self) -> Rect {
        self.r
    }
}
