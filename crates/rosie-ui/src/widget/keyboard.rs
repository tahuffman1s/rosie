//! On-screen keyboard and one-line text field (docs/streams/B-design.md, Components).
use super::*;
use crate::icons::{self, Icon};
use crate::theme::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyPress {
    Char(char),
    /// A character typed on a hardware keyboard: inserted as given (the keyboard layout
    /// already applied shift), whatever the on-screen shift state is. Never sent by the widget.
    Literal(char),
    Backspace,
    Enter,
    Space,
    Shift,
    Symbols,
    Letters,
    Hide,
    /// Cursor left / right (shown only with `Keyboard::cursor_keys(true)`).
    Left,
    Right,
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
    /// Apply a key to `text`, editing at the end. Shift cycles off, one-shot, caps lock,
    /// off. Returns `Some(Enter)` or `Some(Hide)` for the caller, else `None`.
    pub fn apply(&mut self, key: KeyPress, text: &mut String) -> Option<KeyPress> {
        let mut cursor = text.chars().count();
        self.apply_at(key, text, &mut cursor)
    }

    /// `apply` with a cursor: `cursor` is a char index into `text` (clamped). Characters
    /// are inserted there, Backspace deletes the char before it, Left and Right move it.
    pub fn apply_at(&mut self, key: KeyPress, text: &mut String, cursor: &mut usize) -> Option<KeyPress> {
        let n = text.chars().count();
        *cursor = (*cursor).min(n);
        let byte = |text: &str, i: usize| text.char_indices().nth(i).map_or(text.len(), |c| c.0);
        let insert = |text: &mut String, cursor: &mut usize, s: &str| {
            let at = byte(text, *cursor);
            text.insert_str(at, s);
            *cursor += s.chars().count();
        };
        match key {
            KeyPress::Char(c) => {
                if self.shift || self.caps {
                    insert(text, cursor, &c.to_uppercase().collect::<String>());
                } else {
                    insert(text, cursor, c.encode_utf8(&mut [0; 4]));
                }
                self.shift = false;
            }
            KeyPress::Literal(c) => insert(text, cursor, c.encode_utf8(&mut [0; 4])),
            KeyPress::Space => insert(text, cursor, " "),
            KeyPress::Backspace => {
                if *cursor > 0 {
                    let (a, b) = (byte(text, *cursor - 1), byte(text, *cursor));
                    text.replace_range(a..b, "");
                    *cursor -= 1;
                }
            }
            KeyPress::Left => *cursor = cursor.saturating_sub(1),
            KeyPress::Right => *cursor = (*cursor + 1).min(n),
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
/// Height of the keyboard: the same everywhere.
pub const KEYBOARD_H: u32 = KB_H;

// ---- A keyboard drawn by someone else
//
// An app that Rosie runs does not draw the keyboard: Rosie does, over the app, so that every
// app (also ones not made of these widgets) has the same one. In such a process the
// `Keyboard` widget only keeps the room: it measures as always, draws nothing and takes no
// touch. The app loop reads where it was laid out ([`take_placed`]) to tell Rosie, and hands
// it the keys Rosie sends back ([`deliver`]).

/// Where a keyboard was laid out in a process that does not draw it, and what it asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placed {
    pub rect: Rect,
    pub enter_label: Option<String>,
    pub cursor_keys: bool,
}

thread_local! {
    static EXTERNAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PLACED: std::cell::RefCell<Option<Placed>> = const { std::cell::RefCell::new(None) };
    static DELIVER: std::cell::Cell<Option<KeyPress>> = const { std::cell::Cell::new(None) };
}

/// From now on keyboards in this thread are drawn by someone else (`true`), or by the
/// widget itself (the default).
pub fn set_external(on: bool) {
    EXTERNAL.with(|e| e.set(on));
}

pub fn is_external() -> bool {
    EXTERNAL.with(|e| e.get())
}

/// The keyboard laid out since the last call, if any (only with [`set_external`]).
pub fn take_placed() -> Option<Placed> {
    PLACED.with(|p| p.borrow_mut().take())
}

/// The message of `tree`'s keyboard for `key`, pressed on the keyboard drawn elsewhere.
/// `at` is where the keyboard was laid out. `None` when no keyboard is there any more.
pub fn deliver<M>(tree: &El<M>, at: Rect, key: KeyPress) -> Option<M> {
    DELIVER.with(|d| d.set(Some(key)));
    let m = tree.tap(at.x + at.w as i32 / 2, at.y + at.h as i32 / 2).map(|(m, _)| m);
    DELIVER.with(|d| d.set(None));
    m
}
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
    cursor_keys: bool,
    keys: Vec<Key>,
    r: Rect,
}

pub fn keyboard<M>(state: KeyboardState, on_key: impl Fn(KeyPress) -> M + 'static) -> Keyboard<M> {
    Keyboard {
        state,
        on_key: Box::new(on_key),
        enter_label: None,
        cursor_keys: false,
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

    /// Show cursor keys (left, right) on both sides of the space bar; they send
    /// `KeyPress::Left` / `Right`. Off by default.
    pub fn cursor_keys(mut self, on: bool) -> Self {
        self.cursor_keys = on;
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
            // Every ASCII punctuation mark is on this page: passwords use
            // all of them.
            row(1, chars(SYMBOL_ROWS[0]));
            row(2, chars(SYMBOL_ROWS[1]));
            row(3, chars(SYMBOL_ROWS[2]));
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
        let arrows = self.cursor_keys;
        let mut bottom = vec![
            (mode_press, Face::Text, true, false, 1.5),
            (KeyPress::Hide, Face::Icon(Icon::ChevronDown), true, false, 1.0),
        ];
        if arrows {
            bottom.push((KeyPress::Left, Face::Icon(Icon::Back), true, false, 1.0));
        }
        bottom.push((KeyPress::Space, Face::Text, false, false, if arrows { 3.0 } else { 4.5 }));
        if arrows {
            bottom.push((KeyPress::Right, Face::Icon(Icon::Forward), true, false, 1.0));
        }
        bottom.push((KeyPress::Backspace, Face::Icon(Icon::Backspace), true, false, 1.5));
        bottom.push((KeyPress::Enter, enter_face, true, false, if self.enter_label.is_some() { 2.5 } else { 1.5 }));
        row(4, bottom);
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

/// The three symbol rows under the digits.
const SYMBOL_ROWS: [&str; 3] = ["@#$%^&*()~", "-_+=/:;!?'\"", "`,.<>[]{}\\|"];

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
        if is_external() {
            self.keys.clear();
            PLACED.with(|p| *p.borrow_mut() = Some(Placed { rect: r, enter_label: self.enter_label.clone(), cursor_keys: self.cursor_keys }));
            return;
        }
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
        if is_external() {
            // Touches here are for the keyboard drawn over this place; its keys come back
            // through `deliver`.
            let key = DELIVER.with(|d| d.get())?;
            return self.r.contains(x, y).then(|| ((self.on_key)(key), ZERO));
        }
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
    cursor: Option<usize>,
    on_tap: Option<M>,
    on_tap_at: Option<Box<dyn Fn(usize) -> M>>,
    trailing: Option<(Icon, M)>,
    r: Rect,
    /// Char index of the first visible char, and x offset (from the text's left edge) of
    /// each char boundary from there on. Set in layout; used by draw and tap.
    first: usize,
    offs: Vec<i32>,
}

pub fn text_field<M>(value: &str, placeholder: &str) -> TextField<M> {
    TextField {
        value: value.into(),
        placeholder: placeholder.into(),
        masked: false,
        focused: false,
        cursor: None,
        on_tap: None,
        on_tap_at: None,
        trailing: None,
        r: ZERO,
        first: 0,
        offs: vec![0],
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
    /// Where the caret is, as a char index into the value (default: the end). The field
    /// scrolls to keep it visible. Pair with `KeyboardState::apply_at`.
    pub fn cursor(mut self, pos: usize) -> Self {
        self.cursor = Some(pos);
        self
    }
    pub fn on_tap(mut self, m: M) -> Self {
        self.on_tap = Some(m);
        self
    }
    /// Tap inside the text: the message gets the char index nearest to the finger (the
    /// new cursor position). Wins over `on_tap` (not over the trailing icon).
    pub fn on_tap_at(mut self, f: impl Fn(usize) -> M + 'static) -> Self {
        self.on_tap_at = Some(Box::new(f));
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
    fn left(&self) -> i32 {
        self.r.x + 16
    }
    fn avail(&self) -> u32 {
        let right = self.trailing_rect().map_or(self.r.right() - 16, |t| t.x);
        (right - self.left() - 4).max(1) as u32
    }
    fn shown(&self) -> String {
        if self.masked {
            "\u{2022}".repeat(self.value.chars().count())
        } else {
            self.value.clone()
        }
    }
    fn cursor_pos(&self) -> usize {
        self.cursor.unwrap_or(usize::MAX).min(self.value.chars().count())
    }

    /// Which chars are visible (scrolled so the caret fits) and where each boundary is.
    fn arrange(&mut self, cx: &mut Ctx) {
        let shown = self.shown();
        let avail = self.avail();
        let mut b: Vec<usize> = shown.char_indices().map(|(i, _)| i).collect();
        let n = b.len();
        b.push(shown.len());
        let cur = self.cursor_pos();
        // Smallest start such that the text from there to the caret fits.
        let (mut lo, mut hi) = (0usize, cur);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if cx.text.width(&shown[b[mid]..b[cur]], &BODY) <= avail {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        self.first = lo;
        self.offs = vec![0];
        for i in lo + 1..=n {
            let w = cx.text.width(&shown[b[lo]..b[i]], &BODY) as i32;
            self.offs.push(w);
            if w > avail as i32 + 8 {
                break;
            }
        }
    }
}

impl<M: Clone> Widget<M> for TextField<M> {
    fn measure(&mut self, _: &mut Ctx, max_w: u32, _: u32) -> (u32, u32) {
        (max_w, FIELD_H)
    }
    fn layout(&mut self, cx: &mut Ctx, r: Rect) {
        self.r = r;
        self.arrange(cx);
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
        let left = self.left();
        let avail = self.avail();
        let shown = self.shown();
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
            let start = shown.char_indices().nth(self.first).map_or(shown.len(), |c| c.0);
            draw_text_centered_left(cx, c, &shown[start..], &BODY, Rect::new(left, r.y, avail + 4, r.h));
        }
        if self.focused {
            // The caret: a 3 px bar, slightly taller than the text, at the cursor.
            let h = (BODY.px() * 1.4) as u32;
            let rel = self.cursor_pos().saturating_sub(self.first);
            let x = left + self.offs.get(rel).or(self.offs.last()).copied().unwrap_or(0).min(avail as i32) + 1;
            c.fill_rect(Rect::new(x, r.y + (r.h as i32 - h as i32) / 2, 3, h), INK);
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
        if let Some(f) = &self.on_tap_at {
            let dx = x - self.left();
            let nearest = self
                .offs
                .iter()
                .enumerate()
                .min_by_key(|(_, o)| (dx - **o).abs())
                .map_or(0, |(i, _)| i);
            return Some((f(self.first + nearest), self.r));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn press(st: &mut KeyboardState, keys: &[KeyPress], s: &mut String, cur: &mut usize) {
        for k in keys {
            st.apply_at(*k, s, cur);
        }
    }

    #[test]
    fn edits_happen_at_the_cursor() {
        let mut st = KeyboardState::default();
        let (mut s, mut cur) = (String::from("héllo"), 5usize);
        press(&mut st, &[KeyPress::Left, KeyPress::Left, KeyPress::Char('X')], &mut s, &mut cur);
        assert_eq!((s.as_str(), cur), ("hélXlo", 4));
        press(&mut st, &[KeyPress::Backspace, KeyPress::Backspace, KeyPress::Backspace], &mut s, &mut cur);
        assert_eq!((s.as_str(), cur), ("hlo", 1));
        press(&mut st, &[KeyPress::Backspace, KeyPress::Backspace, KeyPress::Right, KeyPress::Right, KeyPress::Space], &mut s, &mut cur);
        assert_eq!((s.as_str(), cur), ("lo ", 3));
        press(&mut st, &[KeyPress::Right, KeyPress::Right], &mut s, &mut cur);
        assert_eq!(cur, 3, "clamped at the end");
        let mut cur = 99;
        st.apply_at(KeyPress::Left, &mut s, &mut cur);
        assert_eq!(cur, 2, "an out-of-range cursor is clamped first");
        // `apply` still edits at the end.
        let mut t = String::from("ab");
        st.apply(KeyPress::Char('c'), &mut t);
        assert_eq!(t, "abc");
    }

    #[test]
    fn literal_chars_ignore_the_shift_state() {
        let mut st = KeyboardState { shift: true, caps: true, symbols: false };
        let mut t = String::new();
        st.apply(KeyPress::Literal('a'), &mut t);
        st.apply(KeyPress::Literal('B'), &mut t);
        assert_eq!(t, "aB");
        assert!(st.shift && st.caps, "the on-screen shift state is left alone");
    }

    fn field(value: &str, cursor: Option<usize>, focused: bool) -> (TextField<usize>, Text) {
        let mut t = Text::new();
        let mut f = text_field::<usize>(value, "hint").focused(focused).on_tap_at(|i| i);
        if let Some(c) = cursor {
            f = f.cursor(c);
        }
        let mut cx = Ctx { text: &mut t };
        f.layout(&mut cx, Rect::new(20, 100, 600, FIELD_H));
        (f, t)
    }

    /// Columns that are dark in the focused field but not in the same field unfocused
    /// (the frame is drawn in a lighter grey when unfocused, so compare inside the text row).
    fn caret_columns(value: &str, cursor: Option<usize>) -> Vec<i32> {
        let dark = |focused: bool| {
            let (f, mut t) = field(value, cursor, focused);
            let mut c = Canvas::new(700, 300);
            c.fill(PAPER);
            let mut cx = Ctx { text: &mut t };
            f.draw(&mut cx, &mut c);
            // Full-height dark bar: the caret is taller than the x-height; rows well
            // inside the field only.
            (30..600).filter(|&x| (110..150).filter(|&y| c.pixels[(y * 700 + x) as usize] < 80).count() >= 33).collect::<Vec<i32>>()
        };
        let off = dark(false);
        dark(true).into_iter().filter(|x| !off.contains(x)).collect()
    }

    #[test]
    fn caret_follows_the_cursor_and_tap_sets_it() {
        let (f_end, mut t) = field("hello world", None, true);
        let (f_mid, _) = field("hello world", Some(5), true);
        let _ = &mut t;
        let end = caret_columns("hello world", None);
        let mid = caret_columns("hello world", Some(5));
        assert!(!end.is_empty() && !mid.is_empty(), "{end:?} {mid:?}");
        assert!(mid[0] < end[0] - 40, "caret at 5 is left of the end: {mid:?} {end:?}");
        // Taps: a finger on the caret of "hello" (index 5) gives 5; far right is the end.
        let x5 = mid[0] + 1;
        assert_eq!(Widget::<usize>::tap(&f_mid, x5, 130).map(|m| m.0), Some(5));
        assert_eq!(Widget::<usize>::tap(&f_mid, 40, 130).map(|m| m.0), Some(0));
        assert_eq!(Widget::<usize>::tap(&f_mid, 560, 130).map(|m| m.0), Some(11));
        assert!(Widget::<usize>::tap(&f_mid, 5, 130).is_none());
    }

    #[test]
    fn long_text_scrolls_to_keep_the_caret_visible() {
        let long = "the quick brown fox jumps over the lazy dog and keeps on running far away";
        for cur in [0usize, 10, 40, long.len()] {
            let cols = caret_columns(long, Some(cur));
            assert!(cols.iter().any(|&x| (36..=600).contains(&x)), "cursor {cur}: {cols:?}");
        }
        // Caret at the start: first char is visible, a tap at the left gives index 0.
        let (f, _) = field(long, Some(0), true);
        assert_eq!(Widget::<usize>::tap(&f, 36, 130).map(|m| m.0), Some(0));
        // Caret at the end: the tap at the right end gives the last index.
        let (f, _) = field(long, None, true);
        assert_eq!(Widget::<usize>::tap(&f, 600, 130).map(|m| m.0), Some(long.len()));
    }

    #[test]
    fn cursor_keys_are_opt_in() {
        let tapped = |on: bool| {
            let mut t = Text::new();
            let mut cx = Ctx { text: &mut t };
            let mut kb = keyboard::<KeyPress>(KeyboardState::default(), |k| k).cursor_keys(on);
            kb.layout(&mut cx, Rect::new(0, 700, 825, KB_H));
            let mut seen = vec![];
            for y in (700..700 + KB_H as i32).step_by(6) {
                for x in (0..825).step_by(6) {
                    if let Some((k, _)) = Widget::<KeyPress>::tap(&kb, x, y) {
                        if !seen.contains(&k) {
                            seen.push(k);
                        }
                    }
                }
            }
            seen
        };
        assert!(!tapped(false).contains(&KeyPress::Left));
        let on = tapped(true);
        assert!(on.contains(&KeyPress::Left) && on.contains(&KeyPress::Right) && on.contains(&KeyPress::Space), "{on:?}");
    }

    #[test]
    fn a_keyboard_drawn_elsewhere_keeps_its_room_and_takes_delivered_keys() {
        set_external(true);
        let mut t = Text::new();
        let mut el: El<KeyPress> = column(vec![]).spacer().push(keyboard(KeyboardState::default(), |k| k).enter_label("Go").cursor_keys(true).el()).el();
        let mut c = Canvas::new(825, 1200);
        render(&mut el, &mut t, &mut c);
        let at = Rect::new(0, 1200 - KB_H as i32, 825, KB_H);
        assert_eq!(take_placed(), Some(Placed { rect: at, enter_label: Some("Go".into()), cursor_keys: true }));
        assert_eq!(take_placed(), None, "told once per layout");
        assert!(c.pixels.iter().all(|&v| v == PAPER), "nothing is drawn");
        assert!(el.tap(40, 1000).is_none(), "touches there are not this widget's");
        assert_eq!(deliver(&el, at, KeyPress::Char('x')), Some(KeyPress::Char('x')));
        assert!(el.tap(40, 1000).is_none(), "a delivered key does not linger");
        set_external(false);
        render(&mut el, &mut t, &mut c);
        assert_eq!(take_placed(), None);
        assert!(el.tap(40, 1000).is_some() && c.pixels.iter().any(|&v| v != PAPER), "drawn and tapped here again");
    }

    #[test]
    fn symbols_page_has_every_ascii_punctuation_mark() {
        let all: String = SYMBOL_ROWS.concat();
        for c in (0x21u8..0x7f).map(char::from).filter(|c| c.is_ascii_punctuation()) {
            assert_eq!(all.matches(c).count(), 1, "{c:?} is on the symbols page once");
        }
        assert_eq!(all.chars().count(), 32);
    }

}
