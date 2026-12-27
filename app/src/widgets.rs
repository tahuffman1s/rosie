//! Widgets of the library that rosie-ui does not have: the cover fan, a cover with its
//! reading state, the cover of a book without one. (The filter chip, the bottom sheet and
//! the rule are the SDK's, `rosie_ui::widget::parts`.)
use rosie_ui::canvas::{Canvas, GreyImage};
use rosie_ui::text::{Align, Text};
use rosie_ui::theme::*;
use rosie_ui::icons::{self, Icon};
use rosie_ui::widget::{Ctx, Image, Widget};
use rosie_ui::Rect;

pub use rosie_ui::widget::parts::{chip, rule, sheet as panel};

const ZERO: Rect = Rect::new(0, 0, 0, 0);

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

/// The cover of a book without one: `FILL` with the title in Literata, centred.
pub fn placeholder(text: &mut Text, title: &str, w: u32, h: u32) -> GreyImage {
    let mut c = Canvas::new(w, h);
    c.fill(FILL);
    let inner = Rect::new((w as f32 * 0.1) as i32, (h as f32 * 0.1) as i32, (w as f32 * 0.8) as u32, (h as f32 * 0.8) as u32);
    // Largest size (down to a floor) at which the title fits in the box.
    let mut px = w as f32 * 0.13;
    let mut st = TextStyle::new(Family::Serif, px * 72.0 / 150.0, 600, 1.15).color(INK);
    loop {
        st = TextStyle { size_pt: px * 72.0 / 150.0, ..st };
        let (_, th) = text.measure(title, &st, Some(inner.w), None);
        if th <= inner.h || px <= 9.0 {
            break;
        }
        px *= 0.9;
    }
    let (_, th) = text.measure(title, &st, Some(inner.w), None);
    let y = inner.y + (inner.h as i32 - th as i32).max(0) / 2;
    text.draw(&mut c, title, &st, Rect::new(inner.x, y, inner.w, th + th / 4), Align::Center, None);
    c.stroke_rounded(Rect::new(0, 0, w, h), 0.0, 1.0, LINE);
    GreyImage { width: w, height: h, pixels: c.pixels }
}
