//! Containers: Flex (column/row), Grid, Padding, Align, Sized, Spacer, Divider, Overlay,
//! Tappable.
use super::*;
use crate::theme::LINE;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Insets {
    pub t: i32,
    pub r: i32,
    pub b: i32,
    pub l: i32,
}
impl Insets {
    pub const fn new(t: i32, r: i32, b: i32, l: i32) -> Self {
        Insets { t, r, b, l }
    }
    pub const fn all(n: i32) -> Self {
        Insets::new(n, n, n, n)
    }
    pub const fn xy(x: i32, y: i32) -> Self {
        Insets::new(y, x, y, x)
    }
    pub fn h(&self) -> i32 {
        self.l + self.r
    }
    pub fn v(&self) -> i32 {
        self.t + self.b
    }
    pub fn shrink(&self, r: Rect) -> Rect {
        Rect::new(r.x + self.l, r.y + self.t, sub(r.w, self.h()), sub(r.h, self.v()))
    }
}
impl From<i32> for Insets {
    fn from(n: i32) -> Self {
        Insets::all(n)
    }
}
impl From<(i32, i32)> for Insets {
    fn from((x, y): (i32, i32)) -> Self {
        Insets::xy(x, y)
    }
}
impl From<(i32, i32, i32, i32)> for Insets {
    fn from((t, r, b, l): (i32, i32, i32, i32)) -> Self {
        Insets::new(t, r, b, l)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Auto,
    Fixed(u32),
    Flex(u32),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cross {
    Start,
    Center,
    End,
    Stretch,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Justify {
    Start,
    Center,
    End,
    SpaceBetween,
}
/// Placement along one axis for [`Align`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pos {
    Start,
    Center,
    End,
}

/// Column or row of children with size rules.
pub struct Flex<M> {
    vertical: bool,
    items: Vec<(Size, El<M>)>,
    gap: i32,
    pad: Insets,
    cross: Cross,
    justify: Justify,
    r: Rect,
}
pub type Column<M> = Flex<M>;
pub type Row<M> = Flex<M>;

/// Vertical stack; children `Auto`. Add sized children with `.fixed` / `.flex`.
pub fn column<M>(children: Vec<El<M>>) -> Flex<M> {
    Flex::new(true, children)
}
/// Horizontal row; children `Auto`.
pub fn row<M>(children: Vec<El<M>>) -> Flex<M> {
    Flex::new(false, children)
}

impl<M> Flex<M> {
    fn new(vertical: bool, children: Vec<El<M>>) -> Self {
        Flex {
            vertical,
            items: children.into_iter().map(|c| (Size::Auto, c)).collect(),
            gap: 0,
            pad: Insets::default(),
            cross: if vertical { Cross::Stretch } else { Cross::Center },
            justify: Justify::Start,
            r: Rect::new(0, 0, 0, 0),
        }
    }
    pub fn push(mut self, el: El<M>) -> Self {
        self.items.push((Size::Auto, el));
        self
    }
    pub fn fixed(mut self, px: u32, el: El<M>) -> Self {
        self.items.push((Size::Fixed(px), el));
        self
    }
    pub fn flex(mut self, weight: u32, el: El<M>) -> Self {
        self.items.push((Size::Flex(weight.max(1)), el));
        self
    }
    pub fn item(mut self, size: Size, el: El<M>) -> Self {
        self.items.push((size, el));
        self
    }
    pub fn spacer(self) -> Self {
        self.flex(1, Spacer.el())
    }
    pub fn gap(mut self, g: i32) -> Self {
        self.gap = g;
        self
    }
    pub fn padding(mut self, p: impl Into<Insets>) -> Self {
        self.pad = p.into();
        self
    }
    pub fn cross(mut self, c: Cross) -> Self {
        self.cross = c;
        self
    }
    pub fn justify(mut self, j: Justify) -> Self {
        self.justify = j;
        self
    }

    /// (main, cross) <-> (w, h)
    fn mc(&self, w: u32, h: u32) -> (u32, u32) {
        if self.vertical { (h, w) } else { (w, h) }
    }
    fn gaps(&self) -> i32 {
        self.gap * self.items.len().saturating_sub(1) as i32
    }
}

impl<M> Widget<M> for Flex<M> {
    fn measure(&mut self, cx: &mut Ctx, max_w: u32, max_h: u32) -> (u32, u32) {
        let (mw, mh) = (sub(max_w, self.pad.h()), sub(max_h, self.pad.v()));
        let (max_main, max_cross) = self.mc(mw, mh);
        let mut main = self.gaps().max(0) as u32;
        let mut cross = 0;
        let vertical = self.vertical;
        for (size, el) in &mut self.items {
            let lim = max_main.saturating_sub(main);
            let (w, h) = match size {
                Size::Fixed(px) => {
                    if vertical { el.measure(cx, max_cross, *px) } else { el.measure(cx, *px, max_cross) }
                }
                _ => {
                    if vertical { el.measure(cx, max_cross, lim) } else { el.measure(cx, lim, max_cross) }
                }
            };
            let (m, c) = if vertical { (h, w) } else { (w, h) };
            main += if let Size::Fixed(px) = size { *px } else { m };
            cross = cross.max(c);
        }
        let (w, h) = if vertical { (cross, main) } else { (main, cross) };
        (sub(w, -self.pad.h()), sub(h, -self.pad.v()))
    }

    fn layout(&mut self, cx: &mut Ctx, r: Rect) {
        self.r = r;
        let inner = self.pad.shrink(r);
        let (avail, icross) = self.mc(inner.w, inner.h);
        let vertical = self.vertical;
        let n = self.items.len();
        // First pass: main sizes of Auto / Fixed children.
        let mut sizes = vec![0u32; n];
        let mut used = self.gaps().max(0) as u32;
        let mut weights = 0;
        for (i, (size, el)) in self.items.iter_mut().enumerate() {
            match *size {
                Size::Fixed(px) => sizes[i] = px,
                Size::Auto => {
                    let lim = avail.saturating_sub(used);
                    let (w, h) = if vertical { el.measure(cx, icross, lim) } else { el.measure(cx, lim, icross) };
                    sizes[i] = if vertical { h } else { w };
                }
                Size::Flex(wt) => weights += wt,
            }
            used += sizes[i];
        }
        let leftover = avail.saturating_sub(used);
        if weights > 0 {
            let mut given = 0;
            let mut seen = 0;
            for (i, (size, _)) in self.items.iter().enumerate() {
                if let Size::Flex(wt) = *size {
                    seen += wt;
                    let share = (leftover as u64 * seen as u64 / weights as u64) as u32 - given;
                    sizes[i] = share;
                    given += share;
                }
            }
        }
        let (mut off, extra) = if weights > 0 {
            (0, 0)
        } else {
            match self.justify {
                Justify::Start => (0, 0),
                Justify::Center => (leftover / 2, 0),
                Justify::End => (leftover, 0),
                Justify::SpaceBetween => (0, if n > 1 { leftover / (n as u32 - 1) } else { 0 }),
            }
        };
        let cross_mode = self.cross;
        let gap = self.gap;
        for (i, (_, el)) in self.items.iter_mut().enumerate() {
            let m = sizes[i];
            let c = if cross_mode == Cross::Stretch {
                icross
            } else {
                let (w, h) = if vertical { el.measure(cx, icross, m) } else { el.measure(cx, m, icross) };
                (if vertical { w } else { h }).min(icross)
            };
            let co = match cross_mode {
                Cross::Start | Cross::Stretch => 0,
                Cross::Center => (icross - c) / 2,
                Cross::End => icross - c,
            };
            let (x, y, w, h) = if vertical {
                (inner.x + co as i32, inner.y + off as i32, c, m)
            } else {
                (inner.x + off as i32, inner.y + co as i32, m, c)
            };
            el.layout(cx, Rect::new(x, y, w, h));
            off += m + gap.max(0) as u32 + extra;
        }
    }

    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        for (_, el) in &self.items {
            el.draw(cx, c);
        }
    }
    rect_fn!();
    fn tap(&self, x: i32, y: i32) -> Option<(M, Rect)> {
        self.items.iter().rev().find_map(|(_, e)| e.tap(x, y))
    }
    fn long_press(&self, x: i32, y: i32) -> Option<M> {
        self.items.iter().rev().find_map(|(_, e)| e.long_press(x, y))
    }
}

/// Equal-width cells; each row as tall as its tallest child.
pub struct Grid<M> {
    cols: usize,
    gap_x: i32,
    gap_y: i32,
    items: Vec<El<M>>,
    r: Rect,
}
pub fn grid<M>(cols: usize, gap_x: i32, gap_y: i32, items: Vec<El<M>>) -> Grid<M> {
    Grid { cols: cols.max(1), gap_x, gap_y, items, r: Rect::new(0, 0, 0, 0) }
}
impl<M> Grid<M> {
    fn cell_w(&self, w: u32) -> u32 {
        let gaps = self.gap_x * (self.cols as i32 - 1);
        sub(w, gaps) / self.cols as u32
    }
    fn row_heights(&mut self, cx: &mut Ctx, cw: u32, max_h: u32) -> Vec<u32> {
        let cols = self.cols;
        self.items
            .chunks_mut(cols)
            .map(|ch| ch.iter_mut().map(|e| e.measure(cx, cw, max_h).1).max().unwrap_or(0))
            .collect()
    }
}
impl<M> Widget<M> for Grid<M> {
    fn measure(&mut self, cx: &mut Ctx, max_w: u32, max_h: u32) -> (u32, u32) {
        let cw = self.cell_w(max_w);
        let hs = self.row_heights(cx, cw, max_h);
        let h = hs.iter().sum::<u32>() as i32 + self.gap_y * hs.len().saturating_sub(1) as i32;
        (max_w, h.max(0) as u32)
    }
    fn layout(&mut self, cx: &mut Ctx, r: Rect) {
        self.r = r;
        let cw = self.cell_w(r.w);
        let hs = self.row_heights(cx, cw, r.h);
        let (cols, gx, gy) = (self.cols, self.gap_x, self.gap_y);
        let mut y = r.y;
        for (row, ch) in self.items.chunks_mut(cols).enumerate() {
            for (i, e) in ch.iter_mut().enumerate() {
                e.layout(cx, Rect::new(r.x + i as i32 * (cw as i32 + gx), y, cw, hs[row]));
            }
            y += hs[row] as i32 + gy;
        }
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        for e in &self.items {
            e.draw(cx, c);
        }
    }
    rect_fn!();
    fn tap(&self, x: i32, y: i32) -> Option<(M, Rect)> {
        self.items.iter().rev().find_map(|e| e.tap(x, y))
    }
    fn long_press(&self, x: i32, y: i32) -> Option<M> {
        self.items.iter().rev().find_map(|e| e.long_press(x, y))
    }
}

macro_rules! single_child {
    () => {
        fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
            self.child.draw(cx, c);
        }
        rect_fn!();
        fn long_press(&self, x: i32, y: i32) -> Option<M> {
            self.child.long_press(x, y)
        }
    };
}

pub struct Padding<M> {
    pad: Insets,
    child: El<M>,
    r: Rect,
}
pub fn padding<M>(p: impl Into<Insets>, child: El<M>) -> Padding<M> {
    Padding { pad: p.into(), child, r: Rect::new(0, 0, 0, 0) }
}
impl<M> Widget<M> for Padding<M> {
    fn measure(&mut self, cx: &mut Ctx, max_w: u32, max_h: u32) -> (u32, u32) {
        let (w, h) = self.child.measure(cx, sub(max_w, self.pad.h()), sub(max_h, self.pad.v()));
        (sub(w, -self.pad.h()), sub(h, -self.pad.v()))
    }
    fn layout(&mut self, cx: &mut Ctx, r: Rect) {
        self.r = r;
        self.child.layout(cx, self.pad.shrink(r));
    }
    fn tap(&self, x: i32, y: i32) -> Option<(M, Rect)> {
        self.child.tap(x, y)
    }
    single_child!();
}

/// Places the child at its measured size inside the rect.
pub struct Align<M> {
    h: Pos,
    v: Pos,
    child: El<M>,
    r: Rect,
}
impl<M> Align<M> {
    pub fn new(h: Pos, v: Pos, child: El<M>) -> Self {
        Align { h, v, child, r: Rect::new(0, 0, 0, 0) }
    }
}
pub fn center<M>(child: El<M>) -> Align<M> {
    Align::new(Pos::Center, Pos::Center, child)
}
fn place(p: Pos, free: u32) -> i32 {
    match p {
        Pos::Start => 0,
        Pos::Center => (free / 2) as i32,
        Pos::End => free as i32,
    }
}
impl<M> Widget<M> for Align<M> {
    fn measure(&mut self, cx: &mut Ctx, max_w: u32, max_h: u32) -> (u32, u32) {
        self.child.measure(cx, max_w, max_h)
    }
    fn layout(&mut self, cx: &mut Ctx, r: Rect) {
        self.r = r;
        let (w, h) = self.child.measure(cx, r.w, r.h);
        let (w, h) = (w.min(r.w), h.min(r.h));
        self.child.layout(cx, Rect::new(r.x + place(self.h, r.w - w), r.y + place(self.v, r.h - h), w, h));
    }
    fn tap(&self, x: i32, y: i32) -> Option<(M, Rect)> {
        self.child.tap(x, y)
    }
    single_child!();
}

/// Forces width and/or height.
pub struct SizedBox<M> {
    w: Option<u32>,
    h: Option<u32>,
    child: El<M>,
    r: Rect,
}
pub fn sized<M>(w: Option<u32>, h: Option<u32>, child: El<M>) -> SizedBox<M> {
    SizedBox { w, h, child, r: Rect::new(0, 0, 0, 0) }
}
impl<M> Widget<M> for SizedBox<M> {
    fn measure(&mut self, cx: &mut Ctx, max_w: u32, max_h: u32) -> (u32, u32) {
        let (cw, ch) = self.child.measure(cx, self.w.unwrap_or(max_w), self.h.unwrap_or(max_h));
        (self.w.unwrap_or(cw), self.h.unwrap_or(ch))
    }
    fn layout(&mut self, cx: &mut Ctx, r: Rect) {
        self.r = r;
        self.child.layout(cx, r);
    }
    fn tap(&self, x: i32, y: i32) -> Option<(M, Rect)> {
        self.child.tap(x, y)
    }
    single_child!();
}

/// Empty; use via `Flex::spacer()` or `.flex(1, spacer_el())`.
pub struct Spacer;
pub fn spacer_el<M>() -> El<M> {
    Box::new(Spacer)
}
impl<M> Widget<M> for Spacer {
    fn measure(&mut self, _: &mut Ctx, _: u32, _: u32) -> (u32, u32) {
        (0, 0)
    }
    fn layout(&mut self, _: &mut Ctx, _: Rect) {}
    fn draw(&self, _: &mut Ctx, _: &mut Canvas) {}
    fn rect(&self) -> Rect {
        Rect::new(0, 0, 0, 0)
    }
}

/// 1 px LINE rule, optionally inset left and right.
pub struct Divider {
    inset: i32,
    r: Rect,
}
pub fn divider() -> Divider {
    Divider { inset: 0, r: Rect::new(0, 0, 0, 0) }
}
impl Divider {
    pub fn inset(mut self, px: i32) -> Self {
        self.inset = px;
        self
    }
}
impl<M> Widget<M> for Divider {
    fn measure(&mut self, _: &mut Ctx, max_w: u32, _: u32) -> (u32, u32) {
        (max_w, 1)
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = r;
    }
    fn draw(&self, _: &mut Ctx, c: &mut Canvas) {
        let r = self.r;
        c.fill_rect(Rect::new(r.x + self.inset, r.y, sub(r.w, 2 * self.inset), 1.min(r.h)), LINE);
    }
    rect_fn!();
}

/// Children drawn over each other in the same rect (last on top).
pub struct Overlay<M> {
    items: Vec<El<M>>,
    r: Rect,
}
pub fn overlay<M>(items: Vec<El<M>>) -> Overlay<M> {
    Overlay { items, r: Rect::new(0, 0, 0, 0) }
}
impl<M> Widget<M> for Overlay<M> {
    fn measure(&mut self, cx: &mut Ctx, max_w: u32, max_h: u32) -> (u32, u32) {
        self.items.iter_mut().fold((0, 0), |a, e| {
            let s = e.measure(cx, max_w, max_h);
            (a.0.max(s.0), a.1.max(s.1))
        })
    }
    fn layout(&mut self, cx: &mut Ctx, r: Rect) {
        self.r = r;
        for e in &mut self.items {
            e.layout(cx, r);
        }
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        for e in &self.items {
            e.draw(cx, c);
        }
    }
    rect_fn!();
    fn tap(&self, x: i32, y: i32) -> Option<(M, Rect)> {
        self.items.iter().rev().find_map(|e| e.tap(x, y))
    }
    fn long_press(&self, x: i32, y: i32) -> Option<M> {
        self.items.iter().rev().find_map(|e| e.long_press(x, y))
    }
}

/// Makes any subtree a tap (and long-press) target; press rect = its rect.
pub struct Tappable<M> {
    child: El<M>,
    on_tap: M,
    on_long: Option<M>,
    r: Rect,
}
pub fn tappable<M>(child: El<M>, on_tap: M) -> Tappable<M> {
    Tappable { child, on_tap, on_long: None, r: Rect::new(0, 0, 0, 0) }
}
impl<M> Tappable<M> {
    pub fn on_long(mut self, m: M) -> Self {
        self.on_long = Some(m);
        self
    }
}
impl<M: Clone> Widget<M> for Tappable<M> {
    fn measure(&mut self, cx: &mut Ctx, max_w: u32, max_h: u32) -> (u32, u32) {
        self.child.measure(cx, max_w, max_h)
    }
    fn layout(&mut self, cx: &mut Ctx, r: Rect) {
        self.r = r;
        self.child.layout(cx, r);
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        self.child.draw(cx, c);
    }
    rect_fn!();
    fn tap(&self, x: i32, y: i32) -> Option<(M, Rect)> {
        self.child.tap(x, y).or_else(|| self.r.contains(x, y).then(|| (self.on_tap.clone(), self.r)))
    }
    fn long_press(&self, x: i32, y: i32) -> Option<M> {
        self.child.long_press(x, y).or_else(|| {
            if self.r.contains(x, y) { self.on_long.clone() } else { None }
        })
    }
}
