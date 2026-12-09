//! On-screen keyboard and one-line text field (docs/streams/B-design.md, Components).
use super::*;
use crate::icons::{self, Icon};
use crate::theme::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyPress {
    Char(char),
    Backspace,
    Enter,
    Space,
    Shift,
    Symbols,
    Letters,
    Hide,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyboardState {
    /// One-shot shift: the next character is shifted.
    pub shift: bool,
    /// Caps lock (shift tapped twice).
    pub caps: bool,
    /// The symbols page is showing.
    pub symbols: bool,
}

impl KeyboardState {
    /// Apply a key to `text`. Shift cycles off, one-shot, caps lock, off. Returns
    /// `Some(Enter)` or `Some(Hide)` for the caller, else `None`.
    pub fn apply(&mut self, key: KeyPress, text: &mut String) -> Option<KeyPress> {
        match key {
            KeyPress::Char(c) => {
                if self.shift || self.caps {
                    text.extend(c.to_uppercase());
                } else {
                    text.push(c);
                }
                self.shift = false;
            }
            KeyPress::Space => text.push(' '),
            KeyPress::Backspace => {
                text.pop();
            }
            KeyPress::Shift => {
                if self.caps {
                    self.caps = false;
                } else if self.shift {
                    self.shift = false;
                    self.caps = true;
                } else {
                    self.shift = true;
                }
            }
            KeyPress::Symbols => self.symbols = true,
            KeyPress::Letters => self.symbols = false,
            KeyPress::Enter | KeyPress::Hide => return Some(key),
        }
        None
    }
}

// ---------------------------------------------------------------- Keyboard

const ZERO: Rect = Rect::new(0, 0, 0, 0);
const PAD: i32 = 8;
const GAP: i32 = 6;
const KEY_H: u32 = 72;
const ROWS: u32 = 5;
const KB_H: u32 = ROWS * KEY_H + (ROWS - 1) * GAP as u32 + 2 * PAD as u32;
const KEY_TEXT: TextStyle = TextStyle::new(Family::Sans, 14.0, 500, 1.2);
const WIDE_TEXT: TextStyle = TextStyle::new(Family::Sans, 12.0, 500, 1.2);

#[derive(Clone, Copy, PartialEq)]
enum Face {
    Char(char),
    Icon(Icon),
    Text,
}

struct Key {
    press: KeyPress,
    face: Face,
    special: bool,
    active: bool,
    r: Rect,
}

pub struct Keyboard<M> {
    state: KeyboardState,
    on_key: Box<dyn Fn(KeyPress) -> M>,
    enter_label: Option<String>,
    keys: Vec<Key>,
    r: Rect,
}

pub fn keyboard<M>(state: KeyboardState, on_key: impl Fn(KeyPress) -> M + 'static) -> Keyboard<M> {
    Keyboard {
        state,
        on_key: Box::new(on_key),
        enter_label: None,
        keys: vec![],
        r: ZERO,
    }
}

impl<M> Keyboard<M> {
    /// Text on the enter key instead of the return icon.
    pub fn enter_label(mut self, s: impl Into<String>) -> Self {
        self.enter_label = Some(s.into());
        self
    }

    fn build(&mut self, r: Rect) {
        let st = self.state;
        let mut keys = vec![];
        let inner_w = r.w as i32 - 2 * PAD;
        let top = r.y + PAD;
        let row_y = |i: i32| top + i * (KEY_H as i32 + GAP);
        // A row of (press, face, special, active, width in key units), centred.
        let mut row = |i: i32, items: Vec<(KeyPress, Face, bool, bool, f32)>| {
            let total: f32 = items.iter().map(|k| k.4).sum();
            let unit = (inner_w - GAP * (items.len() as i32 - 1)) as f32 / total.max(1.0);
            let used = unit * total + (GAP * (items.len() as i32 - 1)) as f32;
            let mut x = r.x as f32 + PAD as f32 + (inner_w as f32 - used) / 2.0;
            for (press, face, special, active, wu) in items {
                let w = unit * wu;
                let (x0, x1) = (x.round() as i32, (x + w).round() as i32);
                keys.push(Key {
                    press,
                    face,
                    special,
                    active,
                    r: Rect::new(x0, row_y(i), (x1 - x0) as u32, KEY_H),
                });
                x += w + GAP as f32;
            }
        };
        let up = st.shift || st.caps;
        let ch = |c: char| {
            let c = if up && !st.symbols {
                c.to_ascii_uppercase()
            } else {
                c
            };
            (KeyPress::Char(c), Face::Char(c), false, false, 1.0)
        };
        let chars = |s: &str| s.chars().map(ch).collect::<Vec<_>>();
        row(0, chars("1234567890"));
        if st.symbols {
            row(1, chars("@#$%&*()+="));
            row(2, chars("-_/:;!?'\""));
            row(3, chars(",.<>[]{}\\|"));
        } else {
            row(1, chars("qwertyuiop"));
            row(2, chars("asdfghjkl"));
            let mut r4 = vec![(
                KeyPress::Shift,
                Face::Icon(if st.caps {
                    Icon::ShiftLock
                } else {
                    Icon::Shift
                }),
                true,
                st.shift || st.caps,
                1.0,
            )];
            r4.extend(chars("zxcvbnm,."));
            row(3, r4);
        }
        let mode_press = if st.symbols {
            KeyPress::Letters
        } else {
            KeyPress::Symbols
        };
        let enter_face = if self.enter_label.is_some() {
            Face::Text
        } else {
            Face::Icon(Icon::Enter)
        };
        row(
            4,
            vec![
                (mode_press, Face::Text, true, false, 1.5),
                (
                    KeyPress::Hide,
                    Face::Icon(Icon::ChevronDown),
                    true,
                    false,
                    1.0,
                ),
                (KeyPress::Space, Face::Text, false, false, 4.5),
                (
                    KeyPress::Backspace,
                    Face::Icon(Icon::Backspace),
                    true,
                    false,
                    1.5,
                ),
                (
                    KeyPress::Enter,
                    enter_face,
                    true,
                    false,
                    if self.enter_label.is_some() { 2.5 } else { 1.5 },
                ),
            ],
        );
        self.keys = keys;
    }

    fn text_of(&self, k: &Key) -> String {
        match (k.face, k.press) {
            (Face::Char(c), _) => c.to_string(),
            (_, KeyPress::Symbols) => "?123".into(),
            (_, KeyPress::Letters) => "ABC".into(),
            (_, KeyPress::Enter) => self.enter_label.clone().unwrap_or_default(),
            _ => String::new(),
        }
    }
}

fn draw_text_centered(cx: &mut Ctx, c: &mut Canvas, s: &str, st: &TextStyle, r: Rect) {
    let (_, h) = cx.text.measure(s, st, Some(r.w.max(1)), Some(1));
    let y = r.y + (r.h as i32 - h as i32) / 2;
    cx.text.draw(
        c,
        s,
        st,
        Rect::new(r.x, y, r.w, h + h / 4),
        TextAlign::Center,
        Some(1),
    );
}

impl<M> Widget<M> for Keyboard<M> {
    fn measure(&mut self, _: &mut Ctx, max_w: u32, _: u32) -> (u32, u32) {
        (max_w, KB_H)
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = r;
        self.build(r);
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        for k in &self.keys {
            let fg = if k.special && !k.active { PAPER } else { INK };
            if k.special && !k.active {
                c.fill_rounded(k.r, RADIUS, INK);
            } else if k.active {
                c.fill_rounded(k.r, RADIUS, FILL);
                c.stroke_rounded(
                    Rect::new(k.r.x + 1, k.r.y + 1, sub(k.r.w, 2), sub(k.r.h, 2)),
                    RADIUS - 1.0,
                    3.0,
                    INK,
                );
            } else {
                c.fill_rounded(k.r, RADIUS, FILL);
            }
            match k.face {
                Face::Icon(i) => {
                    let side = 36;
                    let ir = Rect::new(
                        k.r.x + (k.r.w as i32 - side) / 2,
                        k.r.y + (k.r.h as i32 - side) / 2,
                        side as u32,
                        side as u32,
                    );
                    icons::draw(c, i, ir, fg);
                }
                _ => {
                    let s = self.text_of(k);
                    let st = if matches!(k.face, Face::Char(_)) {
                        KEY_TEXT
                    } else {
                        WIDE_TEXT
                    };
                    draw_text_centered(cx, c, &s, &st.color(fg), k.r);
                }
            }
            if k.press == KeyPress::Space {
                // Space bar: a thin rule so the key reads as a bar, not an empty box.
                let w = 80.min(k.r.w);
                c.fill_rect(
                    Rect::new(
                        k.r.x + (k.r.w - w) as i32 / 2,
                        k.r.y + k.r.h as i32 / 2 - 1,
                        w,
                        3,
                    ),
                    INK_2,
                );
            }
        }
    }
    rect_fn!();
    fn tap(&self, x: i32, y: i32) -> Option<(M, Rect)> {
        // Gaps belong to the nearest key: grow each key by half the gap.
        let h = GAP / 2;
        let hit = |k: &&Key| {
            x >= k.r.x - h && x < k.r.right() + h && y >= k.r.y - h && y < k.r.bottom() + h
        };
        let k = self.keys.iter().find(hit)?;
        self.r.contains(x, y).then(|| ((self.on_key)(k.press), k.r))
    }
}

// ---------------------------------------------------------------- TextField

pub const FIELD_H: u32 = 64;

pub struct TextField<M> {
    value: String,
    placeholder: String,
    masked: bool,
    focused: bool,
    on_tap: Option<M>,
    trailing: Option<(Icon, M)>,
    r: Rect,
}

pub fn text_field<M>(value: &str, placeholder: &str) -> TextField<M> {
    TextField {
        value: value.into(),
        placeholder: placeholder.into(),
        masked: false,
        focused: false,
        on_tap: None,
        trailing: None,
        r: ZERO,
    }
}

impl<M> TextField<M> {
    pub fn masked(mut self, m: bool) -> Self {
        self.masked = m;
        self
    }
    pub fn focused(mut self, f: bool) -> Self {
        self.focused = f;
        self
    }
    pub fn on_tap(mut self, m: M) -> Self {
        self.on_tap = Some(m);
        self
    }
    /// An icon button inside the right end of the field (eye toggle, clear).
    pub fn trailing_icon(mut self, i: Icon, m: M) -> Self {
        self.trailing = Some((i, m));
        self
    }
    fn trailing_rect(&self) -> Option<Rect> {
        self.trailing
            .as_ref()
            .map(|_| Rect::new(self.r.right() - 56 - 4, self.r.y, 56, self.r.h))
    }
}

impl<M: Clone> Widget<M> for TextField<M> {
    fn measure(&mut self, _: &mut Ctx, max_w: u32, _: u32) -> (u32, u32) {
        (max_w, FIELD_H)
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = r;
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        let r = self.r;
        let (line, w) = if self.focused {
            (INK, 2.0)
        } else {
            (LINE, 2.0)
        };
        c.stroke_rounded(
            Rect::new(r.x + 1, r.y + 1, sub(r.w, 2), sub(r.h, 2)),
            RADIUS - 1.0,
            w,
            line,
        );
        let right = self.trailing_rect().map_or(r.right() - 16, |t| t.x);
        let left = r.x + 16;
        let avail = (right - left - 4).max(1) as u32;
        let shown: String = if self.masked {
            "\u{2022}".repeat(self.value.chars().count())
        } else {
            self.value.clone()
        };
        let mut tw = 0;
        if shown.is_empty() {
            let st = BODY.color(INK_3);
            draw_text_centered_left(
                cx,
                c,
                &self.placeholder,
                &st,
                Rect::new(left, r.y, avail, r.h),
            );
        } else {
            // Scroll: drop leading characters until the end fits.
            let idx: Vec<usize> = shown.char_indices().map(|(i, _)| i).collect();
            let (mut lo, mut hi) = (0usize, idx.len());
            while lo < hi {
                let mid = (lo + hi) / 2;
                if cx.text.width(&shown[idx[mid]..], &BODY) <= avail {
                    hi = mid;
                } else {
                    lo = mid + 1;
                }
            }
            let part = &shown[idx.get(lo).copied().unwrap_or(shown.len())..];
            tw = cx.text.width(part, &BODY).min(avail);
            draw_text_centered_left(cx, c, part, &BODY, Rect::new(left, r.y, avail + 4, r.h));
        }
        if self.focused {
            let h = (BODY.px() * 1.3) as u32;
            let x = left + tw as i32 + 1;
            c.fill_rect(Rect::new(x, r.y + (r.h as i32 - h as i32) / 2, 2, h), INK);
        }
        if let (Some((i, _)), Some(t)) = (&self.trailing, self.trailing_rect()) {
            icons::draw(c, *i, Rect::new(t.x + 8, t.y + 12, 40, 40), INK);
        }
    }
    rect_fn!();
    fn tap(&self, x: i32, y: i32) -> Option<(M, Rect)> {
        if !self.r.contains(x, y) {
            return None;
        }
        if let (Some((_, m)), Some(t)) = (&self.trailing, self.trailing_rect()) {
            if t.contains(x, y) {
                return Some((m.clone(), t));
            }
        }
        self.on_tap.as_ref().map(|m| (m.clone(), self.r))
    }
}

fn draw_text_centered_left(cx: &mut Ctx, c: &mut Canvas, s: &str, st: &TextStyle, r: Rect) {
    let (_, h) = cx.text.measure(s, st, Some(r.w.max(1)), Some(1));
    let y = r.y + (r.h as i32 - h as i32) / 2;
    cx.text.draw(
        c,
        s,
        st,
        Rect::new(r.x, y, r.w, h + h / 4),
        TextAlign::Left,
        Some(1),
    );
}
