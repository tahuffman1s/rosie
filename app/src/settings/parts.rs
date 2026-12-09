//! Small widgets and helpers shared by the settings pages.
use super::{Msg, E};
use crate::app::Msg as AppMsg;
use rosie_ui::canvas::Canvas;
use rosie_ui::icons::Icon;
use rosie_ui::theme::*;
use rosie_ui::widget::*;
use rosie_ui::Rect;
use std::rc::Rc;

const ZERO: Rect = Rect::new(0, 0, 0, 0);

/// Wrap a settings message for the app.
pub fn set(m: Msg) -> AppMsg {
    AppMsg::Set(m)
}

/// Empty vertical space.
pub fn gap(px: u32) -> E {
    sized(None, Some(px), spacer_el()).el()
}

/// A section heading.
pub fn section(title: &str) -> E {
    padding((XL + 12, MARGIN, S, MARGIN), label(title, TITLE).el()).el()
}

/// The header that leads a page continuing a section: "Reading (continued)".
pub fn section_cont(title: &str) -> E {
    padding((M, MARGIN, S, MARGIN), label(format!("{title} (continued)"), TITLE.color(INK_2)).el()).el()
}

/// A drill-down row: title, optional value text and a chevron.
pub fn nav_row(title: &str, value: Option<String>, on_tap: AppMsg, last: bool) -> E {
    let mut items: Vec<E> = vec![];
    if let Some(v) = value {
        items.push(label(v, BODY.color(INK_2)).lines(1).el());
    }
    items.push(icon(Icon::ChevronRight).size(32).grey(INK_2).el());
    let mut r = list_row(title)
        .trailing(Trailing::El(row(items).gap(S).el()))
        .on_tap(on_tap);
    if last {
        r = r.no_divider();
    }
    r.el()
}

/// A paragraph in body type inside the screen margins.
pub fn note(text: impl Into<String>, style: TextStyle) -> E {
    padding((S, MARGIN, S, MARGIN), label(text, style).el()).el()
}

/// "label ... value" row for the info pages; the value wraps to two lines.
pub fn kv(name: &str, value: &str) -> E {
    let r = row(vec![])
        .gap(M)
        .push(sized(Some(210), None, label(name, BODY.color(INK_2)).el()).el())
        .flex(1, label(value, BODY).lines(2).el());
    column(vec![
        padding((M, MARGIN, M, MARGIN), r.el()).el(),
        divider().inset(MARGIN).el(),
    ])
    .el()
}

/// Bytes as "29.5 GB".
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else if v >= 100.0 {
        format!("{v:.0} {}", UNITS[u])
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

/// "3 h 25 min".
pub fn duration(secs: u64) -> String {
    let (d, h, m) = (secs / 86_400, secs / 3600 % 24, secs / 60 % 60);
    if d > 0 {
        format!("{d} d {h} h {m:02} min")
    } else if h > 0 {
        format!("{h} h {m:02} min")
    } else {
        format!("{m} min")
    }
}

// ---------------------------------------------------------------- signal bars and lock

/// Four bars of growing height; filled up to the signal level.
pub struct Bars {
    level: u8,
    r: Rect,
}
pub fn bars(signal: u8) -> Bars {
    Bars {
        level: (signal as u32).div_ceil(25).min(4) as u8,
        r: ZERO,
    }
}
impl<M> Widget<M> for Bars {
    fn measure(&mut self, _: &mut Ctx, _: u32, _: u32) -> (u32, u32) {
        (34, 28)
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = r;
    }
    fn draw(&self, _: &mut Ctx, c: &mut Canvas) {
        let r = self.r;
        for i in 0..4u32 {
            let h = 8 + 6 * i;
            let on = i < self.level as u32;
            c.fill_rounded(
                Rect::new(r.x + 2 + 8 * i as i32, r.bottom() - h as i32, 6, h),
                2.0,
                if on { INK } else { LINE },
            );
        }
    }
    fn rect(&self) -> Rect {
        self.r
    }
}

/// A small padlock.
pub struct Lock {
    r: Rect,
}
pub fn lock() -> Lock {
    Lock { r: ZERO }
}
impl<M> Widget<M> for Lock {
    fn measure(&mut self, _: &mut Ctx, _: u32, _: u32) -> (u32, u32) {
        (26, 28)
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = r;
    }
    fn draw(&self, _: &mut Ctx, c: &mut Canvas) {
        let r = self.r;
        c.stroke_rounded(Rect::new(r.x + 6, r.y + 1, 14, 18), 7.0, 3.0, INK_2);
        c.fill_rounded(Rect::new(r.x + 1, r.y + 11, 24, 16), 3.0, INK_2);
    }
    fn rect(&self) -> Rect {
        self.r
    }
}

// ---------------------------------------------------------------- raw pixels

/// Pixels shown as they are (already at the panel's levels), top-left aligned in the
/// widget's rect. Used for the logo preview and the sleep image.
pub struct Raw {
    pix: Rc<Vec<u8>>,
    w: u32,
    h: u32,
    r: Rect,
}
pub fn raw(pix: Rc<Vec<u8>>, w: u32, h: u32) -> Raw {
    Raw { pix, w, h, r: ZERO }
}
impl<M> Widget<M> for Raw {
    fn measure(&mut self, _: &mut Ctx, max_w: u32, max_h: u32) -> (u32, u32) {
        (self.w.min(max_w), self.h.min(max_h))
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = r;
    }
    fn draw(&self, _: &mut Ctx, c: &mut Canvas) {
        let w = self.w.min(c.width) as usize;
        for y in 0..self.h.min(self.r.h) as i32 {
            let cy = self.r.y + y;
            if cy < 0 || cy >= c.height as i32 || self.r.x < 0 {
                continue;
            }
            let n = w.min(c.width as usize - (self.r.x as usize).min(c.width as usize));
            let d = cy as usize * c.width as usize + self.r.x as usize;
            let s = y as usize * self.w as usize;
            if s + n <= self.pix.len() {
                c.pixels[d..d + n].copy_from_slice(&self.pix[s..s + n]);
            }
        }
    }
    fn rect(&self) -> Rect {
        self.r
    }
}
