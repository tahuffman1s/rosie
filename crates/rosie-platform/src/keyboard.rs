//! Keymaps for USB keyboards: evdev key codes to characters, with our own tables (no xkb,
//! no kernel keymaps). Layouts: US, UK, DE (QWERTZ), FR (AZERTY).
//!
//! [`KeyboardState`] tracks the held modifiers (per device and combined), the caps lock
//! toggle and a pending dead key, and turns each key event into the character it types.
//! [`LayoutConf`] finds out which layout the user chose (a settings file re-read when its
//! modification time changes).
//!
//! Coverage per layout: the 48 printable main-block keys (grave/digit row, the two letter
//! rows, the backslash key, the home row, the ISO key `KEY_102ND` and the bottom row) on
//! the base, Shift and AltGr levels, Space, and the keypad (digits, `+ - * /`, decimal point;
//! NumLock assumed on). Caps lock turns lower case letters upper case (and, with Shift
//! held, back); it leaves digits, punctuation and the French digit row alone. Not covered:
//! the Shift+AltGr level, dead keys other than `^ ´ ` ¨` (no `~` dead key; AltGr `~` is
//! literal), composing with other than a e i o u (and y for `´`/`¨`), AltGr on the
//! keypad, Compose and other input-method features.

use std::path::PathBuf;
use std::time::SystemTime;

use crate::Mods;

/// A keyboard layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layout {
    #[default]
    Us,
    Uk,
    De,
    Fr,
}

impl Layout {
    /// Every layout, in the order a settings page lists them.
    pub const ALL: [Layout; 4] = [Layout::Us, Layout::Uk, Layout::De, Layout::Fr];

    /// The short name used in the configuration file (`us`, `uk`, `de`, `fr`).
    pub fn name(self) -> &'static str {
        match self {
            Layout::Us => "us",
            Layout::Uk => "uk",
            Layout::De => "de",
            Layout::Fr => "fr",
        }
    }

    /// The name shown to the user.
    pub fn label(self) -> &'static str {
        match self {
            Layout::Us => "English (US)",
            Layout::Uk => "English (UK)",
            Layout::De => "German (QWERTZ)",
            Layout::Fr => "French (AZERTY)",
        }
    }

    /// The layout with this short name (case and surrounding space ignored).
    pub fn from_name(s: &str) -> Option<Layout> {
        let s = s.trim();
        Layout::ALL.into_iter().find(|l| l.name().eq_ignore_ascii_case(s))
    }
}

/// The layout a configuration file asks for: the last `layout=<name>` line; anything
/// missing or unknown is US.
pub fn parse_conf(text: &str) -> Layout {
    let mut out = Layout::Us;
    for line in text.lines() {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("layout") {
            if let Some(v) = v.trim_start().strip_prefix('=') {
                out = Layout::from_name(v).unwrap_or(Layout::Us);
            }
        }
    }
    out
}

/// The default configuration file.
pub const DEFAULT_CONF: &str = "/mnt/ext1/eros/keyboard.conf";

/// The chosen layout, read from a file and re-read when the file's modification time changes.
#[derive(Debug)]
pub struct LayoutConf {
    path: PathBuf,
    /// `None`: never looked. `Some(None)`: looked, no file. `Some(Some(t))`: read at mtime `t`.
    seen: Option<Option<SystemTime>>,
    layout: Layout,
}

impl LayoutConf {
    /// The file named by the environment variable `EROS_KEYBOARD_CONF`, else [`DEFAULT_CONF`].
    pub fn new() -> LayoutConf {
        let p = std::env::var_os("EROS_KEYBOARD_CONF").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(DEFAULT_CONF));
        LayoutConf::with_path(p)
    }

    pub fn with_path(path: PathBuf) -> LayoutConf {
        LayoutConf { path, seen: None, layout: Layout::Us }
    }

    /// The layout as of the last check, without touching the file system.
    pub fn cached(&self) -> Layout {
        self.layout
    }

    /// Check the file (one `stat`), re-read it if it changed, and return the layout.
    pub fn layout(&mut self) -> Layout {
        let mtime = std::fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        if self.seen != Some(mtime) {
            self.seen = Some(mtime);
            self.layout = match mtime {
                Some(_) => std::fs::read_to_string(&self.path).map(|t| parse_conf(&t)).unwrap_or(Layout::Us),
                None => Layout::Us,
            };
        }
        self.layout
    }
}

impl Default for LayoutConf {
    fn default() -> Self {
        LayoutConf::new()
    }
}

// evdev codes
const KEY_ESC: u16 = 1;
const KEY_BACKSPACE: u16 = 14;
const KEY_LEFTCTRL: u16 = 29;
const KEY_LEFTSHIFT: u16 = 42;
const KEY_RIGHTSHIFT: u16 = 54;
const KEY_LEFTALT: u16 = 56;
const KEY_SPACE: u16 = 57;
const KEY_CAPSLOCK: u16 = 58;
const KEY_RIGHTCTRL: u16 = 97;
const KEY_RIGHTALT: u16 = 100;
const KEY_LEFTMETA: u16 = 125;
const KEY_RIGHTMETA: u16 = 126;

const LSHIFT: u8 = 1;
const RSHIFT: u8 = 2;
const LCTRL: u8 = 4;
const RCTRL: u8 = 8;
const LALT: u8 = 16;
const RALT: u8 = 32;
const LMETA: u8 = 64;
const RMETA: u8 = 128;

fn mod_bit(code: u16) -> u8 {
    match code {
        KEY_LEFTSHIFT => LSHIFT,
        KEY_RIGHTSHIFT => RSHIFT,
        KEY_LEFTCTRL => LCTRL,
        KEY_RIGHTCTRL => RCTRL,
        KEY_LEFTALT => LALT,
        KEY_RIGHTALT => RALT,
        KEY_LEFTMETA => LMETA,
        KEY_RIGHTMETA => RMETA,
        _ => 0,
    }
}

const BIT_CODES: [(u8, u16); 8] = [
    (LSHIFT, KEY_LEFTSHIFT),
    (RSHIFT, KEY_RIGHTSHIFT),
    (LCTRL, KEY_LEFTCTRL),
    (RCTRL, KEY_RIGHTCTRL),
    (LALT, KEY_LEFTALT),
    (RALT, KEY_RIGHTALT),
    (LMETA, KEY_LEFTMETA),
    (RMETA, KEY_RIGHTMETA),
];

/// The evdev codes of the 48 keys the level strings below describe, in string order.
const ORDER: [u16; 48] = [
    41, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, // grave, digit row
    16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, // top letter row
    43, // backslash (ISO: the key left of Enter)
    30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, // home row
    86, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, // 102nd key, bottom row
];

// Level strings: one char per ORDER entry. '\0' types nothing; \x01..\x04 are dead keys.
const D_CIRC: char = '\x01';
const D_ACUTE: char = '\x02';
const D_GRAVE: char = '\x03';
const D_DIAER: char = '\x04';

struct Map {
    base: &'static str,
    shift: &'static str,
    /// AltGr level, sparse: (evdev code, char).
    altgr: &'static [(u16, char)],
}

const US: Map = Map {
    base: "`1234567890-=qwertyuiop[]\\asdfghjkl;'\0zxcvbnm,./",
    shift: "~!@#$%^&*()_+QWERTYUIOP{}|ASDFGHJKL:\"\0ZXCVBNM<>?",
    altgr: &[],
};

const UK: Map = Map {
    base: "`1234567890-=qwertyuiop[]#asdfghjkl;'\\zxcvbnm,./",
    shift: "\u{ac}!\"\u{a3}$%^&*()_+QWERTYUIOP{}~ASDFGHJKL:@|ZXCVBNM<>?",
    altgr: &[(41, '\u{a6}'), (5, '\u{20ac}'), (18, '\u{e9}'), (22, '\u{fa}'), (23, '\u{ed}'), (24, '\u{f3}'), (30, '\u{e1}')],
};

const DE: Map = Map {
    base: "\x011234567890\u{df}\x02qwertzuiop\u{fc}+#asdfghjkl\u{f6}\u{e4}<yxcvbnm,.-",
    shift: "\u{b0}!\"\u{a7}$%&/()=?\x03QWERTZUIOP\u{dc}*'ASDFGHJKL\u{d6}\u{c4}>YXCVBNM;:_",
    altgr: &[
        (3, '\u{b2}'),
        (4, '\u{b3}'),
        (8, '{'),
        (9, '['),
        (10, ']'),
        (11, '}'),
        (12, '\\'),
        (16, '@'),
        (18, '\u{20ac}'),
        (27, '~'),
        (86, '|'),
        (50, '\u{b5}'),
    ],
};

const FR: Map = Map {
    base: "\u{b2}&\u{e9}\"'(-\u{e8}_\u{e7}\u{e0})=azertyuiop\x01$*qsdfghjklm\u{f9}<wxcvbn,;:!",
    shift: "\u{b3}1234567890\u{b0}+AZERTYUIOP\x04\u{a3}\u{b5}QSDFGHJKLM%>WXCVBN?./\u{a7}",
    altgr: &[
        (3, '~'),
        (4, '#'),
        (5, '{'),
        (6, '['),
        (7, '|'),
        (8, '`'),
        (9, '\\'),
        (10, '^'),
        (11, '@'),
        (12, ']'),
        (13, '}'),
        (18, '\u{20ac}'),
        (27, '\u{a4}'),
    ],
};

fn map(l: Layout) -> &'static Map {
    match l {
        Layout::Us => &US,
        Layout::Uk => &UK,
        Layout::De => &DE,
        Layout::Fr => &FR,
    }
}

/// The key's character on each level, `'\0'` for none.
fn levels(l: Layout, code: u16) -> Option<(char, char, char)> {
    let i = ORDER.iter().position(|&c| c == code)?;
    let m = map(l);
    let base = m.base.chars().nth(i).unwrap_or('\0');
    let shift = m.shift.chars().nth(i).unwrap_or('\0');
    let altgr = m.altgr.iter().find(|(c, _)| *c == code).map(|(_, c)| *c).unwrap_or('\0');
    Some((base, shift, altgr))
}

fn keypad(l: Layout, code: u16) -> Option<char> {
    Some(match code {
        71 => '7',
        72 => '8',
        73 => '9',
        74 => '-',
        75 => '4',
        76 => '5',
        77 => '6',
        78 => '+',
        79 => '1',
        80 => '2',
        81 => '3',
        82 => '0',
        83 => {
            if l == Layout::De {
                ','
            } else {
                '.'
            }
        }
        55 => '*',
        98 => '/',
        _ => return None,
    })
}

fn accent(dead: char) -> char {
    match dead {
        D_CIRC => '^',
        D_ACUTE => '\u{b4}',
        D_GRAVE => '`',
        D_DIAER => '\u{a8}',
        _ => '\0',
    }
}

fn compose(dead: char, c: char) -> Option<char> {
    let t: &[(char, char)] = match dead {
        D_CIRC => &[
            ('a', '\u{e2}'),
            ('e', '\u{ea}'),
            ('i', '\u{ee}'),
            ('o', '\u{f4}'),
            ('u', '\u{fb}'),
            ('A', '\u{c2}'),
            ('E', '\u{ca}'),
            ('I', '\u{ce}'),
            ('O', '\u{d4}'),
            ('U', '\u{db}'),
        ],
        D_ACUTE => &[
            ('a', '\u{e1}'),
            ('e', '\u{e9}'),
            ('i', '\u{ed}'),
            ('o', '\u{f3}'),
            ('u', '\u{fa}'),
            ('y', '\u{fd}'),
            ('A', '\u{c1}'),
            ('E', '\u{c9}'),
            ('I', '\u{cd}'),
            ('O', '\u{d3}'),
            ('U', '\u{da}'),
            ('Y', '\u{dd}'),
        ],
        D_GRAVE => &[
            ('a', '\u{e0}'),
            ('e', '\u{e8}'),
            ('i', '\u{ec}'),
            ('o', '\u{f2}'),
            ('u', '\u{f9}'),
            ('A', '\u{c0}'),
            ('E', '\u{c8}'),
            ('I', '\u{cc}'),
            ('O', '\u{d2}'),
            ('U', '\u{d9}'),
        ],
        _ => &[
            ('a', '\u{e4}'),
            ('e', '\u{eb}'),
            ('i', '\u{ef}'),
            ('o', '\u{f6}'),
            ('u', '\u{fc}'),
            ('y', '\u{ff}'),
            ('A', '\u{c4}'),
            ('E', '\u{cb}'),
            ('I', '\u{cf}'),
            ('O', '\u{d6}'),
            ('U', '\u{dc}'),
        ],
    };
    t.iter().find(|(k, _)| *k == c).map(|(_, v)| *v)
}

/// Modifier, caps lock and dead-key state of the keyboards.
#[derive(Debug, Default)]
pub struct KeyboardState {
    /// Held modifier bits per device id.
    held: Vec<(u32, u8)>,
    caps: bool,
    pending: Option<char>,
    queued: Option<char>,
}

impl KeyboardState {
    pub fn new() -> KeyboardState {
        KeyboardState::default()
    }

    fn all_held(&self) -> u8 {
        self.held.iter().fold(0, |a, (_, b)| a | b)
    }

    /// The modifiers held on all devices together under `layout`, and the caps lock toggle.
    /// Right Alt is `altgr` on UK, DE and FR, plain `alt` on US.
    pub fn mods(&self, layout: Layout) -> Mods {
        let h = self.all_held();
        let ralt = h & RALT != 0;
        Mods {
            shift: h & (LSHIFT | RSHIFT) != 0,
            ctrl: h & (LCTRL | RCTRL) != 0,
            alt: h & LALT != 0 || (ralt && layout == Layout::Us),
            altgr: ralt && layout != Layout::Us,
            meta: h & (LMETA | RMETA) != 0,
            caps_lock: self.caps,
        }
    }

    /// A key event from the keyboard `dev` (any id the caller likes, one per device).
    /// `value`: 1 down, 0 up, 2 autorepeat. Returns the modifiers after the event and the
    /// character typed. After a dead key was followed by a key that does not compose, the
    /// result is the accent and the second character waits in [`take_queued`](Self::take_queued).
    pub fn feed_dev(&mut self, dev: u32, layout: Layout, code: u16, value: i32) -> (Mods, Option<char>) {
        let bit = mod_bit(code);
        if bit != 0 {
            if value != 2 {
                let i = match self.held.iter().position(|(d, _)| *d == dev) {
                    Some(i) => i,
                    None => {
                        self.held.push((dev, 0));
                        self.held.len() - 1
                    }
                };
                if value != 0 {
                    self.held[i].1 |= bit;
                } else {
                    self.held[i].1 &= !bit;
                }
            }
            return (self.mods(layout), None);
        }
        if code == KEY_CAPSLOCK {
            if value == 1 {
                self.caps = !self.caps;
            }
            return (self.mods(layout), None);
        }
        let mods = self.mods(layout);
        if value == 0 {
            return (mods, None);
        }
        let ch = self.translate(layout, code, value, mods);
        (mods, ch)
    }

    /// [`feed_dev`](Self::feed_dev) for a single keyboard.
    pub fn feed(&mut self, layout: Layout, code: u16, value: i32) -> (Mods, Option<char>) {
        self.feed_dev(0, layout, code, value)
    }

    /// The character a dead key left behind when the next key did not compose (take it
    /// right after the `feed` that returned the accent).
    pub fn take_queued(&mut self) -> Option<char> {
        self.queued.take()
    }

    /// A dead key waits for the next key.
    pub fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// The device is gone: its held modifiers are released. Returns their evdev codes.
    pub fn release_device(&mut self, dev: u32) -> Vec<u16> {
        let mut out = Vec::new();
        if let Some(i) = self.held.iter().position(|(d, _)| *d == dev) {
            let (_, bits) = self.held.remove(i);
            for (b, c) in BIT_CODES {
                if bits & b != 0 {
                    out.push(c);
                }
            }
        }
        out
    }

    fn translate(&mut self, layout: Layout, code: u16, value: i32, mods: Mods) -> Option<char> {
        let c = if code == KEY_SPACE {
            Some(' ')
        } else if let Some(k) = keypad(layout, code) {
            Some(k)
        } else if let Some((base, shift, altgr)) = levels(layout, code) {
            let letter = base.is_alphabetic() && shift.is_alphabetic();
            let sh = mods.shift ^ (self.caps && letter);
            let pick = if mods.altgr && altgr != '\0' {
                altgr
            } else if sh && shift != '\0' {
                shift
            } else if sh {
                '\0'
            } else {
                base
            };
            (pick != '\0').then_some(pick)
        } else {
            None
        };
        let Some(c) = c else {
            // A key that types nothing (Enter, arrows, F-keys...) abandons a waiting dead key
            // when it is Backspace or Esc; others leave it waiting.
            if matches!(code, KEY_BACKSPACE | KEY_ESC) {
                self.pending = None;
            }
            return None;
        };
        if mods.ctrl || mods.alt {
            return None;
        }
        let is_dead = ('\x01'..='\x04').contains(&c);
        if is_dead && value == 2 {
            return None;
        }
        match self.pending.take() {
            None => {
                if is_dead {
                    self.pending = Some(c);
                    None
                } else {
                    Some(c)
                }
            }
            Some(p) => {
                if is_dead {
                    if p == c {
                        Some(accent(p))
                    } else {
                        self.pending = Some(c);
                        Some(accent(p))
                    }
                } else if c == ' ' {
                    Some(accent(p))
                } else if let Some(r) = compose(p, c) {
                    Some(r)
                } else {
                    self.queued = Some(c);
                    Some(accent(p))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Layout::*;

    /// Type one key with the given held modifiers on a fresh state.
    fn t(l: Layout, mods: &[u16], code: u16) -> Option<char> {
        let mut s = KeyboardState::new();
        for &m in mods {
            s.feed(l, m, 1);
        }
        s.feed(l, code, 1).1
    }

    const SH: &[u16] = &[KEY_LEFTSHIFT];
    const AG: &[u16] = &[KEY_RIGHTALT];

    #[test]
    fn tables_are_complete() {
        for l in Layout::ALL {
            let m = map(l);
            assert_eq!(m.base.chars().count(), 48, "{l:?} base");
            assert_eq!(m.shift.chars().count(), 48, "{l:?} shift");
            for (c, _) in m.altgr {
                assert!(ORDER.contains(c));
            }
        }
        assert_eq!(Layout::from_name(" DE "), Some(De));
        assert_eq!(Layout::from_name("xx"), None);
        assert_eq!(Fr.label(), "French (AZERTY)");
        assert_eq!(Layout::ALL.map(|l| l.name()), ["us", "uk", "de", "fr"]);
    }

    /// Every key of a row, base and shift, from the strings written independently.
    fn rows(l: Layout, base: &[&str], shift: &[&str]) {
        let codes: [&[u16]; 5] = [
            &[41, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13],
            &[16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27],
            &[43],
            &[30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40],
            &[86, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53],
        ];
        for (r, cs) in codes.iter().enumerate() {
            let b: Vec<char> = base[r].chars().collect();
            let s: Vec<char> = shift[r].chars().collect();
            assert_eq!(b.len(), cs.len(), "{l:?} row {r} base");
            assert_eq!(s.len(), cs.len(), "{l:?} row {r} shift");
            for (i, &c) in cs.iter().enumerate() {
                let want = |ch: char| if ch == ' ' { None } else { Some(ch) };
                // ' ' stands for "nothing"; \x01 marks a dead key (checked in its own test)
                if b[i] != '\x01' {
                    assert_eq!(t(l, &[], c), want(b[i]), "{l:?} base code {c}");
                }
                if s[i] != '\x01' {
                    assert_eq!(t(l, SH, c), want(s[i]), "{l:?} shift code {c}");
                }
            }
        }
    }

    #[test]
    fn us_all_rows() {
        rows(Us, &["`1234567890-=", "qwertyuiop[]", "\\", "asdfghjkl;'", " zxcvbnm,./"], &["~!@#$%^&*()_+", "QWERTYUIOP{}", "|", "ASDFGHJKL:\"", " ZXCVBNM<>?"]);
        // no AltGr: Right Alt is Alt, types nothing
        assert_eq!(t(Us, AG, 30), None);
        assert_eq!(t(Us, &[], 57), Some(' '));
    }

    #[test]
    fn uk_all_rows() {
        rows(Uk, &["`1234567890-=", "qwertyuiop[]", "#", "asdfghjkl;'", "\\zxcvbnm,./"], &["\u{ac}!\"\u{a3}$%^&*()_+", "QWERTYUIOP{}", "~", "ASDFGHJKL:@", "|ZXCVBNM<>?"]);
        assert_eq!(t(Uk, AG, 5), Some('\u{20ac}'));
        assert_eq!(t(Uk, AG, 41), Some('\u{a6}'));
        assert_eq!(t(Uk, AG, 18), Some('\u{e9}'));
        assert_eq!(t(Uk, AG, 22), Some('\u{fa}'));
        assert_eq!(t(Uk, AG, 23), Some('\u{ed}'));
        assert_eq!(t(Uk, AG, 24), Some('\u{f3}'));
        assert_eq!(t(Uk, AG, 30), Some('\u{e1}'));
        // no AltGr mapping: the plain key
        assert_eq!(t(Uk, AG, 31), Some('s'));
    }

    #[test]
    fn de_all_rows() {
        rows(De, &["\x011234567890\u{df}\x01", "qwertzuiop\u{fc}+", "#", "asdfghjkl\u{f6}\u{e4}", "<yxcvbnm,.-"], &["\u{b0}!\"\u{a7}$%&/()=?\x01", "QWERTZUIOP\u{dc}*", "'", "ASDFGHJKL\u{d6}\u{c4}", ">YXCVBNM;:_"]);
        for (code, ch) in [(3, '\u{b2}'), (4, '\u{b3}'), (8, '{'), (9, '['), (10, ']'), (11, '}'), (12, '\\'), (16, '@'), (18, '\u{20ac}'), (27, '~'), (86, '|'), (50, '\u{b5}')] {
            assert_eq!(t(De, AG, code), Some(ch), "altgr {code}");
        }
        assert_eq!(t(De, &[], 83), Some(','));
    }

    #[test]
    fn fr_all_rows() {
        rows(Fr, &["\u{b2}&\u{e9}\"'(-\u{e8}_\u{e7}\u{e0})=", "azertyuiop\x01$", "*", "qsdfghjklm\u{f9}", "<wxcvbn,;:!"], &["\u{b3}1234567890\u{b0}+", "AZERTYUIOP\x01\u{a3}", "\u{b5}", "QSDFGHJKLM%", ">WXCVBN?./\u{a7}"]);
        for (code, ch) in [(3, '~'), (4, '#'), (5, '{'), (6, '['), (7, '|'), (8, '`'), (9, '\\'), (10, '^'), (11, '@'), (12, ']'), (13, '}'), (18, '\u{20ac}'), (27, '\u{a4}')] {
            assert_eq!(t(Fr, AG, code), Some(ch), "altgr {code}");
        }
        // the digit row gives digits with Shift only
        assert_eq!(t(Fr, SH, 2), Some('1'));
    }

    #[test]
    fn keypad_and_space() {
        for l in Layout::ALL {
            let want = "789-456+1230";
            for (i, code) in [71, 72, 73, 74, 75, 76, 77, 78, 79, 80, 81, 82].into_iter().enumerate() {
                assert_eq!(t(l, &[], code), want.chars().nth(i), "{l:?} kp {code}");
            }
            assert_eq!(t(l, &[], 55), Some('*'));
            assert_eq!(t(l, &[], 98), Some('/'));
            assert_eq!(t(l, &[], 83), Some(if l == De { ',' } else { '.' }));
            assert_eq!(t(l, &[], 57), Some(' '));
            // keys that type nothing
            for code in [1, 14, 15, 28, 96, 103, 104, 105, 59, 111] {
                assert_eq!(t(l, &[], code), None, "{l:?} {code}");
            }
        }
    }

    #[test]
    fn caps_lock_letters_only() {
        for l in Layout::ALL {
            let mut s = KeyboardState::new();
            assert!(s.feed(l, KEY_CAPSLOCK, 1).0.caps_lock);
            s.feed(l, KEY_CAPSLOCK, 0);
            assert!(s.mods(l).caps_lock);
            let (m, c) = s.feed(l, 30, 1);
            assert!(m.caps_lock);
            assert_eq!(c, Some(if l == Fr { 'Q' } else { 'A' }));
            // digits and punctuation unchanged
            let digit = s.feed(l, 3, 1).1;
            assert_eq!(digit, t(l, &[], 3), "{l:?}");
            assert_eq!(s.feed(l, 52, 1).1, t(l, &[], 52), "{l:?}");
            // Shift with caps gives lower case
            s.feed(l, KEY_LEFTSHIFT, 1);
            assert_eq!(s.feed(l, 30, 1).1, Some(if l == Fr { 'q' } else { 'a' }));
            s.feed(l, KEY_LEFTSHIFT, 0);
            // autorepeat of caps does not toggle; second press switches off
            s.feed(l, KEY_CAPSLOCK, 2);
            assert!(s.mods(l).caps_lock);
            s.feed(l, KEY_CAPSLOCK, 1);
            assert!(!s.mods(l).caps_lock);
        }
        // sharp s and the French accented digit row are not letters for caps lock
        let mut s = KeyboardState::new();
        s.feed(De, KEY_CAPSLOCK, 1);
        assert_eq!(s.feed(De, 12, 1).1, Some('\u{df}'));
        assert_eq!(s.feed(De, 39, 1).1, Some('\u{d6}'));
        s.feed(Fr, KEY_CAPSLOCK, 1);
        assert_eq!(s.feed(Fr, 3, 1).1, Some('\u{e9}'));
    }

    #[test]
    fn ctrl_alt_give_no_char() {
        for l in Layout::ALL {
            assert_eq!(t(l, &[KEY_LEFTCTRL], 30), None);
            assert_eq!(t(l, &[KEY_RIGHTCTRL], 30), None);
            assert_eq!(t(l, &[KEY_LEFTALT], 30), None);
            assert_eq!(t(l, &[KEY_LEFTMETA], 57), Some(' '));
        }
        let mut s = KeyboardState::new();
        let (m, c) = s.feed(Us, KEY_LEFTCTRL, 1);
        assert!(m.ctrl && c.is_none());
        let (m, c) = s.feed(Us, 46, 1);
        assert!(m.ctrl && c.is_none());
    }

    #[test]
    fn right_alt_is_altgr_except_us() {
        let mut s = KeyboardState::new();
        let m = s.feed(Us, KEY_RIGHTALT, 1).0;
        assert!(m.alt && !m.altgr);
        assert!(s.mods(De).altgr && !s.mods(De).alt);
        s.feed(Us, KEY_RIGHTALT, 0);
        s.feed(Us, KEY_LEFTALT, 1);
        let m = s.mods(De);
        assert!(m.alt && !m.altgr);
    }

    #[test]
    fn dead_keys_de() {
        let mut s = KeyboardState::new();
        // ^ then a: a-circumflex
        assert_eq!(s.feed(De, 41, 1).1, None);
        assert!(s.has_pending());
        s.feed(De, 41, 0);
        assert_eq!(s.feed(De, 30, 1).1, Some('\u{e2}'));
        assert!(!s.has_pending());
        s.feed(De, 30, 0);
        // acute then e, capital via shift
        s.feed(De, 13, 1);
        assert_eq!(s.feed(De, 18, 1).1, Some('\u{e9}'));
        s.feed(De, 13, 0);
        s.feed(De, 13, 1);
        s.feed(De, KEY_LEFTSHIFT, 1);
        assert_eq!(s.feed(De, 18, 1).1, Some('\u{c9}'));
        s.feed(De, KEY_LEFTSHIFT, 0);
        // grave (Shift + that key) then u
        s.feed(De, KEY_LEFTSHIFT, 1);
        assert_eq!(s.feed(De, 13, 1).1, None);
        s.feed(De, KEY_LEFTSHIFT, 0);
        assert_eq!(s.feed(De, 22, 1).1, Some('\u{f9}'));
        // dead then space: the accent itself
        s.feed(De, 41, 1);
        assert_eq!(s.feed(De, 57, 1).1, Some('^'));
        s.feed(De, 13, 1);
        assert_eq!(s.feed(De, 57, 1).1, Some('\u{b4}'));
        // dead then dead of the same kind
        s.feed(De, 13, 1);
        assert_eq!(s.feed(De, 13, 1).1, Some('\u{b4}'));
        assert!(!s.has_pending());
        // dead then a non-composing key: accent first, character queued
        s.feed(De, 41, 1);
        assert_eq!(s.feed(De, 20, 1).1, Some('^'));
        assert_eq!(s.take_queued(), Some('t'));
        assert_eq!(s.take_queued(), None);
        // repeat of a dead key does nothing; repeat of a letter after composing types it
        s.feed(De, 41, 1);
        assert_eq!(s.feed(De, 41, 2).1, None);
        assert!(s.has_pending());
        // Backspace abandons it
        s.feed(De, 14, 1);
        assert!(!s.has_pending());
        assert_eq!(s.feed(De, 30, 1).1, Some('a'));
        // modifiers do not disturb a pending dead key
        s.feed(De, 41, 1);
        s.feed(De, KEY_LEFTSHIFT, 1);
        s.feed(De, KEY_LEFTSHIFT, 0);
        assert!(s.has_pending());
    }

    #[test]
    fn dead_keys_fr() {
        let mut s = KeyboardState::new();
        assert_eq!(s.feed(Fr, 26, 1).1, None);
        assert_eq!(s.feed(Fr, 18, 1).1, Some('\u{ea}'));
        s.feed(Fr, KEY_LEFTSHIFT, 1);
        assert_eq!(s.feed(Fr, 26, 1).1, None);
        s.feed(Fr, KEY_LEFTSHIFT, 0);
        assert_eq!(s.feed(Fr, 24, 1).1, Some('\u{f6}')); // o
        s.feed(Fr, 26, 1);
        assert_eq!(s.feed(Fr, 57, 1).1, Some('^'));
        s.feed(Fr, KEY_LEFTSHIFT, 1);
        s.feed(Fr, 26, 1);
        s.feed(Fr, KEY_LEFTSHIFT, 0);
        assert_eq!(s.feed(Fr, 57, 1).1, Some('\u{a8}'));
        // ^ then 'q' (FR a-key is 16): composes nothing for 'z'
        s.feed(Fr, 26, 1);
        assert_eq!(s.feed(Fr, 17, 1).1, Some('^')); // code 17 = z on azerty
        assert_eq!(s.take_queued(), Some('z'));
        // code 16 is a on azerty
        s.feed(Fr, 26, 1);
        assert_eq!(s.feed(Fr, 16, 1).1, Some('\u{e2}'));
        // US has no dead keys
        assert_eq!(t(Us, &[], 26), Some('['));
    }

    #[test]
    fn modifiers_across_devices() {
        let mut s = KeyboardState::new();
        // device 1 holds shift; device 2 (a mouse's macro keys) types and sends other mods
        assert!(s.feed_dev(1, Us, KEY_LEFTSHIFT, 1).0.shift);
        let (m, c) = s.feed_dev(2, Us, 30, 1);
        assert!(m.shift);
        assert_eq!(c, Some('A'));
        // device 2 releasing a modifier it never held does not clear device 1's
        let m = s.feed_dev(2, Us, KEY_LEFTSHIFT, 0).0;
        assert!(m.shift);
        // both hold it, one lets go: still held
        s.feed_dev(2, Us, KEY_LEFTSHIFT, 1);
        assert!(s.feed_dev(1, Us, KEY_LEFTSHIFT, 0).0.shift);
        assert!(!s.feed_dev(2, Us, KEY_LEFTSHIFT, 0).0.shift);
        // a device that disappears with ctrl down releases it
        s.feed_dev(3, Us, KEY_LEFTCTRL, 1);
        s.feed_dev(3, Us, KEY_RIGHTMETA, 1);
        assert!(s.mods(Us).ctrl && s.mods(Us).meta);
        assert_eq!(s.release_device(3), vec![KEY_LEFTCTRL, KEY_RIGHTMETA]);
        assert!(!s.mods(Us).ctrl && !s.mods(Us).meta);
        assert!(s.release_device(3).is_empty());
    }

    #[test]
    fn conf_parse_and_reload() {
        assert_eq!(parse_conf("layout=de\n"), De);
        assert_eq!(parse_conf("# c\n layout = FR \n"), Fr);
        assert_eq!(parse_conf("layout=klingon"), Us);
        assert_eq!(parse_conf(""), Us);
        assert_eq!(parse_conf("layout=uk\nlayout=de"), De);
        let p = std::env::temp_dir().join(format!("rosie-kbconf-{}", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let mut c = LayoutConf::with_path(p.clone());
        assert_eq!(c.layout(), Us);
        std::fs::write(&p, "layout=de\n").unwrap();
        // make the mtime differ whatever the file system's resolution
        let f = std::fs::File::options().write(true).open(&p).unwrap();
        f.set_modified(SystemTime::now() + std::time::Duration::from_secs(10)).unwrap();
        assert_eq!(c.cached(), Us);
        assert_eq!(c.layout(), De);
        std::fs::write(&p, "layout=fr\n").unwrap();
        let f = std::fs::File::options().write(true).open(&p).unwrap();
        f.set_modified(SystemTime::now() + std::time::Duration::from_secs(20)).unwrap();
        assert_eq!(c.layout(), Fr);
        std::fs::remove_file(&p).unwrap();
        assert_eq!(c.layout(), Us);
    }
}
