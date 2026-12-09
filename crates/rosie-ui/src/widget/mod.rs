//! Retained widget tree (elm-like): the app builds a tree from its state, it is laid out
//! to the screen, drawn into a [`Canvas`] and kept for hit testing until the next rebuild.
//!
//! Terse construction: `column(vec![label("Hi", BODY).el(), spacer_el()]).gap(16)`;
//! `.el()` boxes any widget into an [`El`]. Screen-wide widgets (`StatusBar`, `Header`,
//! `ListRow`, `TabBar`) include the screen `MARGIN` themselves; `Pager`, `Slider`,
//! `Segmented`, `Progress` and `Button` do not (put them in a padded column).

mod controls;
mod layout;
mod paged;
pub mod keyboard;

pub use controls::*;
pub use layout::*;
pub use paged::*;
pub use keyboard::*;

use crate::canvas::Canvas;
use crate::text::Text;
use crate::theme::PAPER;
use crate::Rect;

pub use crate::text::Align as TextAlign;

pub struct Ctx<'a> {
    pub text: &'a mut Text,
}

pub trait Widget<M> {
    /// Preferred size within the given maximum.
    fn measure(&mut self, cx: &mut Ctx, max_w: u32, max_h: u32) -> (u32, u32);
    /// Place the widget (and its children) in `r`; remember it.
    fn layout(&mut self, cx: &mut Ctx, r: Rect);
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas);
    fn rect(&self) -> Rect;
    /// Message for a tap at (x, y), deepest widget first, with the rect to show pressed.
    fn tap(&self, _x: i32, _y: i32) -> Option<(M, Rect)> {
        None
    }
    fn long_press(&self, _x: i32, _y: i32) -> Option<M> {
        None
    }
}

pub type El<M> = Box<dyn Widget<M>>;

/// `.el()` boxes any widget.
pub trait ElExt: Sized {
    fn el<M>(self) -> El<M>
    where
        Self: Widget<M> + 'static,
    {
        Box::new(self)
    }
}
impl<T> ElExt for T {}

/// Lay out `root` to the whole canvas, fill the canvas with PAPER, draw.
pub fn render<M>(root: &mut El<M>, text: &mut Text, c: &mut Canvas) {
    let mut cx = Ctx { text };
    root.layout(&mut cx, Rect::new(0, 0, c.width, c.height));
    c.fill(PAPER);
    root.draw(&mut cx, c);
}

/// Items on page `page` (clamped) of a list of `len`, and the page count (at least 1).
pub fn page_range(len: usize, per_page: usize, page: usize) -> (std::ops::Range<usize>, usize) {
    let per = per_page.max(1);
    let pages = len.div_ceil(per).max(1);
    let page = page.min(pages - 1);
    let start = (page * per).min(len);
    (start..(start + per).min(len), pages)
}

macro_rules! rect_fn {
    () => {
        fn rect(&self) -> Rect {
            self.r
        }
    };
}
pub(crate) use rect_fn;

pub(crate) fn sub(a: u32, b: i32) -> u32 {
    (a as i64 - b as i64).max(0) as u32
}

#[cfg(test)]
mod tests;
