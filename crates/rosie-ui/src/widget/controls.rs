//! Leaves and controls, per docs/streams/B-design.md.
use super::*;
use crate::canvas::GreyImage;
use crate::icons::{self, Icon};
use crate::theme::*;
use std::rc::Rc;

const ZERO: Rect = Rect::new(0, 0, 0, 0);

fn text_h(cx: &mut Ctx, s: &str, st: &TextStyle, w: u32, lines: Option<usize>) -> (u32, u32) {
    cx.text.measure(s, st, Some(w.max(1)), lines)
}

/// Draw `s` vertically centred in `r`.
fn draw_centered(cx: &mut Ctx, c: &mut Canvas, s: &str, st: &TextStyle, r: Rect, al: TextAlign) {
    let (_, h) = text_h(cx, s, st, r.w, Some(1));
    let y = r.y + (r.h as i32 - h as i32) / 2;
    // Extra room below the line box so descenders are not clipped.
    cx.text.draw(c, s, st, Rect::new(r.x, y, r.w, h + h / 4), al, Some(1));
}

/// A box of `size` centred in `r`.
fn centered(r: Rect, w: u32, h: u32) -> Rect {
    Rect::new(r.x + (r.w as i32 - w as i32) / 2, r.y + (r.h as i32 - h as i32) / 2, w, h)
}

// ---------------------------------------------------------------- Label

pub struct Label {
    text: String,
    style: TextStyle,
    max_lines: Option<usize>,
    align: TextAlign,
    r: Rect,
}
pub fn label(text: impl Into<String>, style: TextStyle) -> Label {
    Label { text: text.into(), style, max_lines: None, align: TextAlign::Left, r: ZERO }
}
impl Label {
    pub fn lines(mut self, n: usize) -> Self {
        self.max_lines = Some(n);
        self
    }
    pub fn align(mut self, a: TextAlign) -> Self {
        self.align = a;
        self
    }
    pub fn center(self) -> Self {
        self.align(TextAlign::Center)
    }
    pub fn right(self) -> Self {
        self.align(TextAlign::Right)
    }
    pub fn color(mut self, g: u8) -> Self {
        self.style.color = g;
        self
    }
}
impl<M> Widget<M> for Label {
    fn measure(&mut self, cx: &mut Ctx, max_w: u32, _: u32) -> (u32, u32) {
        if max_w == 0 {
            return (0, 0);
        }
        cx.text.measure(&self.text, &self.style, Some(max_w), self.max_lines)
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = r;
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        cx.text.draw(c, &self.text, &self.style, self.r, self.align, self.max_lines);
    }
    rect_fn!();
}

// ---------------------------------------------------------------- Icon

pub struct IconView {
    icon: Icon,
    size: u32,
    grey: u8,
    r: Rect,
}
pub fn icon(icon: Icon) -> IconView {
    IconView { icon, size: ICON, grey: INK, r: ZERO }
}
impl IconView {
    pub fn size(mut self, s: u32) -> Self {
        self.size = s;
        self
    }
    pub fn grey(mut self, g: u8) -> Self {
        self.grey = g;
        self
    }
}
impl<M> Widget<M> for IconView {
    fn measure(&mut self, _: &mut Ctx, _: u32, _: u32) -> (u32, u32) {
        (self.size, self.size)
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = r;
    }
    fn draw(&self, _: &mut Ctx, c: &mut Canvas) {
        icons::draw(c, self.icon, centered(self.r, self.size, self.size), self.grey);
    }
    rect_fn!();
}

// ---------------------------------------------------------------- Buttons

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Secondary,
    Quiet,
}

pub struct Button<M> {
    label: String,
    icon: Option<Icon>,
    kind: ButtonKind,
    on_tap: M,
    r: Rect,
}
pub fn primary<M>(label: impl Into<String>, on_tap: M) -> Button<M> {
    Button::new(label, ButtonKind::Primary, on_tap)
}
pub fn secondary<M>(label: impl Into<String>, on_tap: M) -> Button<M> {
    Button::new(label, ButtonKind::Secondary, on_tap)
}
pub fn quiet<M>(label: impl Into<String>, on_tap: M) -> Button<M> {
    Button::new(label, ButtonKind::Quiet, on_tap)
}
impl<M> Button<M> {
    pub fn new(label: impl Into<String>, kind: ButtonKind, on_tap: M) -> Self {
        Button { label: label.into(), icon: None, kind, on_tap, r: ZERO }
    }
    pub fn icon(mut self, i: Icon) -> Self {
        self.icon = Some(i);
        self
    }
    fn style(&self) -> TextStyle {
        LABEL.color(if self.kind == ButtonKind::Primary { PAPER } else { INK })
    }
}
const BTN_ICON: u32 = 32;
impl<M: Clone> Widget<M> for Button<M> {
    fn measure(&mut self, cx: &mut Ctx, max_w: u32, _: u32) -> (u32, u32) {
        let tw = cx.text.width(&self.label, &self.style());
        let iw = if self.icon.is_some() { BTN_ICON + S as u32 } else { 0 };
        ((tw + iw + 2 * XL as u32).max(2 * TARGET).min(max_w), BUTTON_H)
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = r;
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        let r = self.r;
        let st = self.style();
        match self.kind {
            ButtonKind::Primary => c.fill_rounded(r, RADIUS, INK),
            ButtonKind::Secondary => {
                c.stroke_rounded(Rect::new(r.x + 1, r.y + 1, sub(r.w, 2), sub(r.h, 2)), RADIUS - 1.0, 2.0, INK)
            }
            ButtonKind::Quiet => {}
        }
        let tw = cx.text.width(&self.label, &st).min(r.w);
        let iw = if self.icon.is_some() { BTN_ICON + S as u32 } else { 0 };
        let x = r.x + (r.w as i32 - (tw + iw) as i32) / 2;
        if let Some(i) = self.icon {
            icons::draw(c, i, centered(Rect::new(x, r.y, BTN_ICON, r.h), BTN_ICON, BTN_ICON), st.color);
        }
        draw_centered(cx, c, &self.label, &st, Rect::new(x + iw as i32, r.y, tw + 2, r.h), TextAlign::Left);
    }
    rect_fn!();
    fn tap(&self, x: i32, y: i32) -> Option<(M, Rect)> {
        self.r.contains(x, y).then(|| (self.on_tap.clone(), self.r))
    }
}

/// 56 x 56 icon target.
pub struct IconButton<M> {
    icon: Icon,
    on_tap: Option<M>,
    grey: u8,
    r: Rect,
}
pub fn icon_button<M>(icon: Icon, on_tap: M) -> IconButton<M> {
    IconButton { icon, on_tap: Some(on_tap), grey: INK, r: ZERO }
}
impl<M> IconButton<M> {
    /// Greyed (INK_3) and inert.
    pub fn disabled(mut self) -> Self {
        self.on_tap = None;
        self.grey = INK_3;
        self
    }
    pub fn enabled(self, on: bool) -> Self {
        if on { self } else { self.disabled() }
    }
    pub fn grey(mut self, g: u8) -> Self {
        self.grey = g;
        self
    }
}
impl<M: Clone> Widget<M> for IconButton<M> {
    fn measure(&mut self, _: &mut Ctx, _: u32, _: u32) -> (u32, u32) {
        (TARGET, TARGET)
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = r;
    }
    fn draw(&self, _: &mut Ctx, c: &mut Canvas) {
        icons::draw(c, self.icon, centered(self.r, ICON, ICON), self.grey);
    }
    rect_fn!();
    fn tap(&self, x: i32, y: i32) -> Option<(M, Rect)> {
        if self.r.contains(x, y) { self.on_tap.clone().map(|m| (m, self.r)) } else { None }
    }
}

// ---------------------------------------------------------------- Toggle

fn draw_toggle(c: &mut Canvas, r: Rect, on: bool) {
    let p = centered(r, 64, 36);
    let (cy, rad) = (p.y as f32 + 18.0, 14.0);
    if on {
        c.fill_rounded(p, 18.0, INK);
        c.fill_circle(p.right() as f32 - 18.0, cy, rad, PAPER);
    } else {
        c.fill_rounded(p, 18.0, FILL);
        let (kx, ky) = (p.x as f32 + 18.0, cy);
        c.fill_circle(kx, ky, rad, PAPER);
        c.stroke_circle(kx, ky, rad - 1.0, 2.0, INK);
    }
}

pub struct Toggle<M> {
    on: bool,
    on_tap: M,
    r: Rect,
}
pub fn toggle<M>(on: bool, on_tap: M) -> Toggle<M> {
    Toggle { on, on_tap, r: ZERO }
}
impl<M: Clone> Widget<M> for Toggle<M> {
    fn measure(&mut self, _: &mut Ctx, _: u32, _: u32) -> (u32, u32) {
        (64, TARGET)
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = r;
    }
    fn draw(&self, _: &mut Ctx, c: &mut Canvas) {
        draw_toggle(c, self.r, self.on);
    }
    rect_fn!();
    fn tap(&self, x: i32, y: i32) -> Option<(M, Rect)> {
        self.r.contains(x, y).then(|| (self.on_tap.clone(), self.r))
    }
}

// ---------------------------------------------------------------- Slider

pub struct Slider<M> {
    value: u8,
    step: u8,
    on_change: Rc<dyn Fn(u8) -> M>,
    icon_low: Option<Icon>,
    icon_high: Option<Icon>,
    r: Rect,
    low: Rect,
    high: Rect,
    track: Rect,
}
/// `value` 0..=100; `step` for the − and + buttons.
pub fn slider<M>(value: u8, step: u8, on_change: impl Fn(u8) -> M + 'static) -> Slider<M> {
    Slider {
        value: value.min(100),
        step,
        on_change: Rc::new(on_change),
        icon_low: None,
        icon_high: None,
        r: ZERO,
        low: ZERO,
        high: ZERO,
        track: ZERO,
    }
}
const KNOB: i32 = 32;
impl<M> Slider<M> {
    pub fn icons(mut self, low: Icon, high: Icon) -> Self {
        self.icon_low = Some(low);
        self.icon_high = Some(high);
        self
    }
    fn span(&self) -> (i32, i32) {
        (self.track.x + KNOB / 2, self.track.right() - KNOB / 2)
    }
}
impl<M> Widget<M> for Slider<M> {
    fn measure(&mut self, _: &mut Ctx, max_w: u32, _: u32) -> (u32, u32) {
        (max_w, TARGET)
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = r;
        let y = r.y + (r.h as i32 - TARGET as i32) / 2;
        self.low = Rect::new(r.x, y, TARGET, TARGET);
        self.high = Rect::new(r.right() - TARGET as i32, y, TARGET, TARGET);
        let tx = self.low.right() + S;
        self.track = Rect::new(tx, y, sub(r.w, 2 * (TARGET as i32 + S)), TARGET);
    }
    fn draw(&self, _: &mut Ctx, c: &mut Canvas) {
        icons::draw(c, self.icon_low.unwrap_or(Icon::Minus), centered(self.low, ICON, ICON), INK);
        icons::draw(c, self.icon_high.unwrap_or(Icon::Plus), centered(self.high, ICON, ICON), INK);
        let t = self.track;
        let cy = t.y + t.h as i32 / 2;
        c.fill_rounded(Rect::new(t.x, cy - 4, t.w, 8), 4.0, FILL);
        let (x0, x1) = self.span();
        let kx = x0 + ((x1 - x0) * self.value as i32 + 50) / 100;
        c.fill_rounded(Rect::new(t.x, cy - 4, sub(kx as u32, t.x - 0), 8), 4.0, INK);
        c.fill_circle(kx as f32, cy as f32, KNOB as f32 / 2.0, INK);
    }
    rect_fn!();
    fn tap(&self, x: i32, y: i32) -> Option<(M, Rect)> {
        let f = &self.on_change;
        if self.low.contains(x, y) {
            return Some((f(self.value.saturating_sub(self.step)), self.low));
        }
        if self.high.contains(x, y) {
            return Some((f(self.value.saturating_add(self.step).min(100)), self.high));
        }
        if self.track.contains(x, y) {
            let (x0, x1) = self.span();
            let v = ((x - x0) as i64 * 100 + (x1 - x0) as i64 / 2) / (x1 - x0).max(1) as i64;
            return Some((f(v.clamp(0, 100) as u8), self.track));
        }
        None
    }
}

// ---------------------------------------------------------------- Segmented

pub struct Segmented<M> {
    labels: Vec<String>,
    selected: usize,
    on_select: Rc<dyn Fn(usize) -> M>,
    r: Rect,
}
pub fn segmented<M>(labels: Vec<String>, selected: usize, on_select: impl Fn(usize) -> M + 'static) -> Segmented<M> {
    Segmented { labels, selected, on_select: Rc::new(on_select), r: ZERO }
}
impl<M> Segmented<M> {
    fn seg(&self, i: usize) -> Rect {
        let n = self.labels.len().max(1) as i32;
        let (x0, x1) = (self.r.x + self.r.w as i32 * i as i32 / n, self.r.x + self.r.w as i32 * (i as i32 + 1) / n);
        Rect::new(x0, self.r.y, (x1 - x0) as u32, self.r.h)
    }
}
impl<M> Widget<M> for Segmented<M> {
    fn measure(&mut self, cx: &mut Ctx, max_w: u32, _: u32) -> (u32, u32) {
        let widest = self.labels.iter().map(|s| cx.text.width(s, &LABEL)).max().unwrap_or(0);
        let w = (widest + 2 * L as u32) * self.labels.len() as u32;
        (w.min(max_w), TARGET)
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = Rect::new(r.x, r.y + (r.h as i32 - TARGET as i32) / 2, r.w, TARGET);
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        c.fill_rounded(self.r, TARGET as f32 / 2.0, FILL);
        for (i, s) in self.labels.iter().enumerate() {
            let seg = self.seg(i);
            let sel = i == self.selected;
            if sel {
                c.fill_rounded(Rect::new(seg.x + 4, seg.y + 4, sub(seg.w, 8), sub(seg.h, 8)), (TARGET as f32 - 8.0) / 2.0, INK);
            }
            let st = LABEL.color(if sel { PAPER } else { INK });
            draw_centered(cx, c, s, &st, seg, TextAlign::Center);
        }
    }
    rect_fn!();
    fn tap(&self, x: i32, y: i32) -> Option<(M, Rect)> {
        (0..self.labels.len()).find(|&i| self.seg(i).contains(x, y)).map(|i| ((self.on_select)(i), self.seg(i)))
    }
}

// ---------------------------------------------------------------- TabBar

pub struct TabBar<M> {
    items: Vec<(Icon, String)>,
    selected: usize,
    on_select: Rc<dyn Fn(usize) -> M>,
    r: Rect,
}
pub fn tab_bar<M>(items: Vec<(Icon, String)>, selected: usize, on_select: impl Fn(usize) -> M + 'static) -> TabBar<M> {
    TabBar { items, selected, on_select: Rc::new(on_select), r: ZERO }
}
impl<M> TabBar<M> {
    fn cell(&self, i: usize) -> Rect {
        let n = self.items.len().max(1) as i32;
        let (x0, x1) = (self.r.x + self.r.w as i32 * i as i32 / n, self.r.x + self.r.w as i32 * (i as i32 + 1) / n);
        Rect::new(x0, self.r.y, (x1 - x0) as u32, self.r.h)
    }
}
impl<M> Widget<M> for TabBar<M> {
    fn measure(&mut self, _: &mut Ctx, max_w: u32, _: u32) -> (u32, u32) {
        (max_w, TABBAR_H)
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = r;
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        c.fill_rect(Rect::new(self.r.x, self.r.y, self.r.w, 2), LINE);
        let label_h = (LABEL.px() * LABEL.line_height).ceil() as i32;
        let top = self.r.y + 4 + (self.r.h as i32 - 4 - ICON as i32 - label_h) / 2;
        for (i, (ic, s)) in self.items.iter().enumerate() {
            let cell = self.cell(i);
            let on = i == self.selected;
            let g = if on { INK } else { INK_2 };
            if on {
                c.fill_rect(Rect::new(cell.x, cell.y, cell.w, 4), INK);
            }
            let style = if on { icons::Style::Solid } else { icons::Style::Outline };
            icons::draw_style(c, *ic, style, Rect::new(cell.x + (cell.w as i32 - ICON as i32) / 2, top, ICON, ICON), g);
            cx.text.draw(c, s, &LABEL.color(g), Rect::new(cell.x, top + ICON as i32, cell.w, label_h as u32), TextAlign::Center, Some(1));
        }
    }
    rect_fn!();
    fn tap(&self, x: i32, y: i32) -> Option<(M, Rect)> {
        (0..self.items.len()).find(|&i| self.cell(i).contains(x, y)).map(|i| ((self.on_select)(i), self.cell(i)))
    }
}

// ---------------------------------------------------------------- StatusBar

pub struct StatusBar {
    time: String,
    wifi: Option<bool>,
    airplane: bool,
    /// A USB accessory is powered: "USB" next to the Wi-Fi icon.
    usb: bool,
    /// A VPN tunnel is up: "VPN" next to the Wi-Fi icon.
    vpn: bool,
    /// A hardware (USB) keyboard / mouse is attached: "KB" / "Mouse" next to the Wi-Fi icon.
    keyboard: bool,
    mouse: bool,
    battery: Option<(u8, bool)>,
    r: Rect,
}
pub fn status_bar(time: impl Into<String>) -> StatusBar {
    StatusBar { time: time.into(), wifi: None, airplane: false, usb: false, vpn: false, keyboard: false, mouse: false, battery: None, r: ZERO }
}
impl StatusBar {
    pub fn wifi(mut self, connected: bool) -> Self {
        self.wifi = Some(connected);
        self
    }
    /// Airplane mode: an airplane instead of the Wi-Fi icon.
    pub fn airplane(mut self, on: bool) -> Self {
        self.airplane = on;
        self
    }
    /// A USB accessory is powered (host mode): shows "USB".
    pub fn usb(mut self, on: bool) -> Self {
        self.usb = on;
        self
    }
    /// A VPN tunnel is up: shows "VPN".
    pub fn vpn(mut self, on: bool) -> Self {
        self.vpn = on;
        self
    }
    /// A USB keyboard is attached: shows "KB".
    pub fn keyboard(mut self, on: bool) -> Self {
        self.keyboard = on;
        self
    }
    /// A USB mouse is attached: shows "Mouse".
    pub fn mouse(mut self, on: bool) -> Self {
        self.mouse = on;
        self
    }
    pub fn battery(mut self, percent: u8, charging: bool) -> Self {
        self.battery = Some((percent, charging));
        self
    }
}
impl<M> Widget<M> for StatusBar {
    fn measure(&mut self, _: &mut Ctx, max_w: u32, _: u32) -> (u32, u32) {
        (max_w, STATUS_H)
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = r;
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        let r = self.r;
        let st = CAPTION.color(INK);
        draw_centered(cx, c, &self.time, &st, r, TextAlign::Center);
        let mut x = r.right() - MARGIN;
        let ic = |c: &mut Canvas, i: Icon, x: i32| {
            icons::draw(c, i, Rect::new(x, r.y + (r.h as i32 - 24) / 2, 24, 24), INK);
        };
        if let Some((p, charging)) = self.battery {
            let s = format!("{p}%");
            let w = cx.text.width(&s, &st) as i32 + 2;
            x -= w;
            draw_centered(cx, c, &s, &st, Rect::new(x, r.y, w as u32, r.h), TextAlign::Right);
            x -= 24 + 4;
            ic(c, Icon::Battery(p), x);
            if charging {
                x -= 24;
                ic(c, Icon::Charging, x);
            }
        }
        if self.airplane {
            x -= 24 + if self.battery.is_some() { M } else { 0 };
            ic(c, Icon::Airplane, x);
        } else if let Some(on) = self.wifi {
            x -= 24 + if self.battery.is_some() { M } else { 0 };
            ic(c, if on { Icon::Wifi } else { Icon::WifiOff }, x);
        }
        for (on, name) in [(self.vpn, "VPN"), (self.usb, "USB"), (self.keyboard, "KB"), (self.mouse, "Mouse")] {
            if on {
                let w = cx.text.width(name, &st) as i32 + 2;
                x -= w + M;
                draw_centered(cx, c, name, &st, Rect::new(x, r.y, w as u32, r.h), TextAlign::Right);
            }
        }
    }
    rect_fn!();
}

// ---------------------------------------------------------------- Progress

pub struct Progress {
    fraction: f32,
    label: Option<String>,
    r: Rect,
}
pub fn progress(fraction: f32) -> Progress {
    Progress { fraction: fraction.clamp(0.0, 1.0), label: None, r: ZERO }
}
impl Progress {
    pub fn label(mut self, s: impl Into<String>) -> Self {
        self.label = Some(s.into());
        self
    }
}
impl<M> Widget<M> for Progress {
    fn measure(&mut self, _: &mut Ctx, max_w: u32, _: u32) -> (u32, u32) {
        (max_w, 28)
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = r;
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        let r = self.r;
        let mut track_w = r.w;
        if let Some(s) = &self.label {
            let w = cx.text.width(s, &CAPTION) + 2;
            track_w = sub(r.w, (w + M as u32) as i32);
            draw_centered(cx, c, s, &CAPTION, Rect::new(r.right() - w as i32, r.y, w, r.h), TextAlign::Right);
        }
        let y = r.y + (r.h as i32 - 6) / 2;
        c.fill_rounded(Rect::new(r.x, y, track_w, 6), 3.0, FILL);
        let fw = (track_w as f32 * self.fraction).round() as u32;
        if fw > 0 {
            c.fill_rounded(Rect::new(r.x, y, fw.max(6), 6), 3.0, INK);
        }
    }
    rect_fn!();
}

// ---------------------------------------------------------------- Image

pub struct Image {
    img: Rc<GreyImage>,
    radius: f32,
    outline: bool,
    r: Rect,
}
pub fn image(img: Rc<GreyImage>) -> Image {
    Image { img, radius: COVER_RADIUS, outline: true, r: ZERO }
}
impl Image {
    pub fn radius(mut self, r: f32) -> Self {
        self.radius = r;
        self
    }
    pub fn outline(mut self, on: bool) -> Self {
        self.outline = on;
        self
    }
}
impl<M> Widget<M> for Image {
    fn measure(&mut self, _: &mut Ctx, max_w: u32, max_h: u32) -> (u32, u32) {
        let (iw, ih) = (self.img.width.max(1) as u64, self.img.height as u64);
        let h = (max_w as u64 * ih / iw) as u32;
        if h > max_h {
            ((max_h as u64 * iw / ih.max(1)) as u32, max_h)
        } else {
            (max_w, h)
        }
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = r;
    }
    fn draw(&self, _: &mut Ctx, c: &mut Canvas) {
        let r = self.r;
        let img = &*self.img;
        if r.is_empty() || img.width == 0 || img.height == 0 {
            return;
        }
        // Cover-fit: crop the source to the destination aspect, centred.
        let (iw, ih) = (img.width as u64, img.height as u64);
        let (cw, ch) = if iw * r.h as u64 > ih * r.w as u64 {
            ((ih * r.w as u64 / r.h as u64).max(1), ih)
        } else {
            (iw, (iw * r.h as u64 / r.w as u64).max(1))
        };
        if (cw, ch) == (iw, ih) {
            c.draw_image_rounded(img, r, self.radius);
        } else {
            let (ox, oy) = ((iw - cw) / 2, (ih - ch) / 2);
            let mut px = Vec::with_capacity((cw * ch) as usize);
            for y in 0..ch {
                let s = ((oy + y) * iw + ox) as usize;
                px.extend_from_slice(&img.pixels[s..s + cw as usize]);
            }
            let crop = GreyImage { width: cw as u32, height: ch as u32, pixels: px };
            c.draw_image_rounded(&crop, r, self.radius);
        }
        if self.outline {
            c.stroke_rounded(r, self.radius, 1.0, INK_2);
        }
    }
    rect_fn!();
}

// ---------------------------------------------------------------- ListRow

pub enum Trailing<M> {
    None,
    Chevron,
    Text(String),
    Toggle(bool),
    El(El<M>),
}

pub struct ListRow<M> {
    title: String,
    title_style: TextStyle,
    subtitle: Option<String>,
    leading: Option<El<M>>,
    trailing: Trailing<M>,
    on_tap: Option<M>,
    on_long: Option<M>,
    divider: bool,
    r: Rect,
    // layout
    title_r: Rect,
    sub_r: Rect,
    trail_r: Rect,
}
pub fn list_row<M>(title: impl Into<String>) -> ListRow<M> {
    ListRow {
        title: title.into(),
        title_style: BODY,
        subtitle: None,
        leading: None,
        trailing: Trailing::None,
        on_tap: None,
        on_long: None,
        divider: true,
        r: ZERO,
        title_r: ZERO,
        sub_r: ZERO,
        trail_r: ZERO,
    }
}
struct Plan {
    lead: (u32, u32),
    trail: (u32, u32),
    text_w: u32,
    title_h: u32,
    sub_h: u32,
    h: u32,
}
impl<M> ListRow<M> {
    pub fn subtitle(mut self, s: impl Into<String>) -> Self {
        self.subtitle = Some(s.into());
        self
    }
    pub fn title_style(mut self, s: TextStyle) -> Self {
        self.title_style = s;
        self
    }
    pub fn leading(mut self, el: El<M>) -> Self {
        self.leading = Some(el);
        self
    }
    pub fn trailing(mut self, t: Trailing<M>) -> Self {
        self.trailing = t;
        self
    }
    pub fn on_tap(mut self, m: M) -> Self {
        self.on_tap = Some(m);
        self
    }
    /// Message for a long press on the row.
    pub fn on_long(mut self, m: M) -> Self {
        self.on_long = Some(m);
        self
    }
    pub fn no_divider(mut self) -> Self {
        self.divider = false;
        self
    }
    fn plan(&mut self, cx: &mut Ctx, w: u32, max_h: u32) -> Plan {
        let inner = sub(w, 2 * MARGIN);
        let lead = self.leading.as_mut().map_or((0, 0), |e| e.measure(cx, inner, max_h));
        let trail = match &mut self.trailing {
            Trailing::None => (0, 0),
            Trailing::Chevron => (32, 32),
            Trailing::Text(s) => (cx.text.width(s, &BODY.color(INK_2)).min(inner / 3) + 2, 34),
            Trailing::Toggle(_) => (64, TARGET),
            Trailing::El(e) => e.measure(cx, inner / 2, max_h),
        };
        let g = M as u32;
        let text_w = sub(inner, ((if lead.0 > 0 { lead.0 + g } else { 0 }) + (if trail.0 > 0 { trail.0 + g } else { 0 })) as i32);
        let title_h = text_h(cx, &self.title, &self.title_style, text_w, Some(2)).1;
        let sub_h = self.subtitle.as_ref().map_or(0, |s| text_h(cx, s, &CAPTION, text_w, Some(1)).1 + XS as u32);
        let h = (title_h + sub_h + 2 * M as u32).max(ROW_H).max(lead.1 + 2 * S as u32).max(trail.1);
        Plan { lead, trail, text_w, title_h, sub_h, h }
    }
}
impl<M: Clone> Widget<M> for ListRow<M> {
    fn measure(&mut self, cx: &mut Ctx, max_w: u32, max_h: u32) -> (u32, u32) {
        (max_w, self.plan(cx, max_w, max_h).h)
    }
    fn layout(&mut self, cx: &mut Ctx, r: Rect) {
        self.r = r;
        let p = self.plan(cx, r.w, r.h);
        let mid = |h: u32| r.y + (r.h as i32 - h as i32) / 2;
        let mut x = r.x + MARGIN;
        if let Some(e) = &mut self.leading {
            e.layout(cx, Rect::new(x, mid(p.lead.1), p.lead.0, p.lead.1));
            x += p.lead.0 as i32 + M;
        }
        let ch = p.title_h + p.sub_h;
        let y = mid(ch);
        self.title_r = Rect::new(x, y, p.text_w, p.title_h);
        self.sub_r = Rect::new(x, y + p.title_h as i32 + XS, p.text_w, p.sub_h.saturating_sub(XS as u32));
        self.trail_r = Rect::new(r.right() - MARGIN - p.trail.0 as i32, mid(p.trail.1), p.trail.0, p.trail.1);
        if let Trailing::El(e) = &mut self.trailing {
            e.layout(cx, self.trail_r);
        }
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        let r = self.r;
        if let Some(e) = &self.leading {
            e.draw(cx, c);
        }
        let tr = Rect::new(self.title_r.x, self.title_r.y, self.title_r.w, self.title_r.h + 6);
        cx.text.draw(c, &self.title, &self.title_style, tr, TextAlign::Left, Some(2));
        if let Some(s) = &self.subtitle {
            let sr = Rect::new(self.sub_r.x, self.sub_r.y, self.sub_r.w, self.sub_r.h + 6);
            cx.text.draw(c, s, &CAPTION, sr, TextAlign::Left, Some(1));
        }
        match &self.trailing {
            Trailing::None => {}
            Trailing::Chevron => icons::draw(c, Icon::ChevronRight, self.trail_r, INK_2),
            Trailing::Text(s) => draw_centered(cx, c, s, &BODY.color(INK_2), self.trail_r, TextAlign::Right),
            Trailing::Toggle(on) => draw_toggle(c, self.trail_r, *on),
            Trailing::El(e) => e.draw(cx, c),
        }
        if self.divider {
            c.fill_rect(Rect::new(r.x + MARGIN, r.bottom() - 1, sub(r.w, 2 * MARGIN), 1), LINE);
        }
    }
    rect_fn!();
    fn tap(&self, x: i32, y: i32) -> Option<(M, Rect)> {
        if let Trailing::El(e) = &self.trailing {
            if let Some(t) = e.tap(x, y) {
                return Some(t);
            }
        }
        if let Some(e) = &self.leading {
            if let Some(t) = e.tap(x, y) {
                return Some(t);
            }
        }
        if self.r.contains(x, y) { self.on_tap.clone().map(|m| (m, self.r)) } else { None }
    }
    fn long_press(&self, x: i32, y: i32) -> Option<M> {
        if self.r.contains(x, y) { self.on_long.clone() } else { None }
    }
}

// ---------------------------------------------------------------- Pager

pub struct Pager<M> {
    page: usize,
    pages: usize,
    prev: IconButton<M>,
    next: IconButton<M>,
    r: Rect,
}
pub fn pager<M: Clone>(page: usize, pages: usize, on_prev: M, on_next: M) -> Pager<M> {
    let pages = pages.max(1);
    let page = page.min(pages - 1);
    Pager {
        page,
        pages,
        prev: icon_button(Icon::Back, on_prev).enabled(page > 0).grey(if page > 0 { INK } else { INK_3 }),
        next: icon_button(Icon::Forward, on_next).enabled(page + 1 < pages).grey(if page + 1 < pages { INK } else { INK_3 }),
        r: ZERO,
    }
}
impl<M: Clone> Widget<M> for Pager<M> {
    fn measure(&mut self, _: &mut Ctx, max_w: u32, _: u32) -> (u32, u32) {
        (max_w, TARGET)
    }
    fn layout(&mut self, cx: &mut Ctx, r: Rect) {
        self.r = r;
        let y = r.y + (r.h as i32 - TARGET as i32) / 2;
        self.prev.layout(cx, Rect::new(r.x, y, TARGET, TARGET));
        self.next.layout(cx, Rect::new(r.right() - TARGET as i32, y, TARGET, TARGET));
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        self.prev.draw(cx, c);
        self.next.draw(cx, c);
        let r = self.r;
        let s = format!("Page {} of {}", self.page + 1, self.pages);
        draw_centered(cx, c, &s, &LABEL.color(INK_2), r, TextAlign::Center);
    }
    rect_fn!();
    fn tap(&self, x: i32, y: i32) -> Option<(M, Rect)> {
        self.prev.tap(x, y).or_else(|| self.next.tap(x, y))
    }
}

// ---------------------------------------------------------------- Header

pub struct Header<M> {
    title: String,
    back: Option<IconButton<M>>,
    actions: Vec<IconButton<M>>,
    r: Rect,
    title_r: Rect,
}
pub fn header<M>(title: impl Into<String>) -> Header<M> {
    Header { title: title.into(), back: None, actions: vec![], r: ZERO, title_r: ZERO }
}
impl<M> Header<M> {
    pub fn back(mut self, m: M) -> Self {
        self.back = Some(icon_button(Icon::Back, m));
        self
    }
    pub fn action(mut self, icon: Icon, m: M) -> Self {
        self.actions.push(icon_button(icon, m));
        self
    }
    fn height(&self) -> u32 {
        if self.back.is_some() { 72 } else { 88 }
    }
}
impl<M: Clone> Widget<M> for Header<M> {
    fn measure(&mut self, _: &mut Ctx, max_w: u32, _: u32) -> (u32, u32) {
        (max_w, self.height())
    }
    fn layout(&mut self, cx: &mut Ctx, r: Rect) {
        self.r = r;
        let y = r.y + (r.h as i32 - TARGET as i32) / 2;
        // Glyphs sit 8 px inside their 56 px target: pull targets out so glyphs meet the margin.
        let mut left = r.x + MARGIN;
        if let Some(b) = &mut self.back {
            b.layout(cx, Rect::new(left - S, y, TARGET, TARGET));
            left += TARGET as i32 - S + S;
        }
        let mut right = r.right() - MARGIN + S;
        for a in self.actions.iter_mut() {
            right -= TARGET as i32;
            a.layout(cx, Rect::new(right, y, TARGET, TARGET));
            right -= S;
        }
        let right = if self.actions.is_empty() { r.right() - MARGIN } else { right - M + S };
        self.title_r = Rect::new(left, r.y, sub(right.max(left) as u32, left), r.h);
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        let st = if self.back.is_some() { TITLE } else { DISPLAY };
        draw_centered(cx, c, &self.title, &st, self.title_r, TextAlign::Left);
        if let Some(b) = &self.back {
            b.draw(cx, c);
        }
        for a in &self.actions {
            a.draw(cx, c);
        }
    }
    rect_fn!();
    fn tap(&self, x: i32, y: i32) -> Option<(M, Rect)> {
        self.back.iter().chain(self.actions.iter()).find_map(|b| b.tap(x, y))
    }
}
