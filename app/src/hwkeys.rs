//! Full (USB) keyboards: text entry, navigation, shortcuts, attached-device status.
//!
//! One hook, [`typed`], takes every `Event::Typed`:
//! 1. The Key test page only records it (`orient::note_typed`).
//! 2. Ctrl shortcuts (table below).
//! 3. A focused text field ([`field_msg`] knows which screens have one) gets the key as the
//!    same `Msg::Key(KeyPress)` its on-screen keyboard sends, so every screen keeps its own
//!    Enter / Back handling. Printable chars arrive as `KeyPress::Literal` (the layout has
//!    already applied shift), Backspace as `Backspace`, Enter as `Enter`, Esc goes back.
//!    Other keys are swallowed while a field has focus (the fields keep no cursor, so the
//!    arrows, Home, End and Delete do nothing there).
//! 4. Otherwise `rosie_platform::nav_key` gives the navigation meaning, run with the
//!    default key map (not the user's remapped bezel map).
//!
//! While a keyboard is attached ([`State::keyboards`] > 0) the on-screen keyboard is not
//! drawn ([`osk`]); the field stays focused and the body gets the room.
//!
//! | Key        | Action                                                          |
//! |------------|-----------------------------------------------------------------|
//! | Ctrl+F     | search: library (Library, Home, lists), settings (Settings)      |
//! | Ctrl+Q / W | back / close                                                    |
//! | Ctrl+H     | home                                                            |
//! | Ctrl+Plus  | reader text size up (Ctrl+= and Ctrl+keypad plus)               |
//! | Ctrl+Minus | reader text size down                                           |
//! | Esc        | back (also from a text field)                                   |
//! | arrows, Page keys, Space | turn pages; Enter, Home, Menu as the bezel keys   |
use std::io;
use std::path::PathBuf;

use crate::app::{App, Msg, Screen, Tab};
use crate::keymap::{Action, Keymap, Logical, Press};
use crate::settings::Page;
use rosie_platform::{Event, Mods, Platform};
use rosie_ui::refresh::Change;
use rosie_ui::widget::KeyPress;

/// What is attached (last `Event::Devices`).
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct State {
    pub keyboards: u8,
    pub pointers: u8,
}

impl State {
    pub fn keyboard(&self) -> bool {
        self.keyboards > 0
    }
}

/// The on-screen keyboard is shown (no hardware keyboard attached).
pub fn osk(app: &App) -> bool {
    app.hwkeys.keyboards == 0
}

// ---------------------------------------------------------------- layout setting

/// Keyboard layouts the platform knows; `conf` is the word in `keyboard.conf`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Us,
    Uk,
    De,
    Fr,
}

impl Layout {
    pub const ALL: [Layout; 4] = [Layout::Us, Layout::Uk, Layout::De, Layout::Fr];

    pub fn conf(self) -> &'static str {
        match self {
            Layout::Us => "us",
            Layout::Uk => "uk",
            Layout::De => "de",
            Layout::Fr => "fr",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Layout::Us => "US",
            Layout::Uk => "UK",
            Layout::De => "German (DE)",
            Layout::Fr => "French (FR)",
        }
    }
}

/// Where the layout is kept: `EROS_KEYBOARD_CONF`, else the device storage.
pub fn conf_path() -> PathBuf {
    std::env::var_os("EROS_KEYBOARD_CONF").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/mnt/ext1/eros/keyboard.conf"))
}

/// The layout in the file at `path` (US when missing or unreadable).
pub fn read_layout(path: &std::path::Path) -> Layout {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    for line in text.lines() {
        if let Some(v) = line.trim().strip_prefix("layout=") {
            let v = v.trim().to_ascii_lowercase();
            if let Some(l) = Layout::ALL.into_iter().find(|l| l.conf() == v) {
                return l;
            }
        }
    }
    Layout::Us
}

/// Write `layout=<l>` atomically (temporary file, then rename).
pub fn write_layout(path: &std::path::Path, l: Layout) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, format!("layout={}\n", l.conf()))?;
    std::fs::rename(&tmp, path)
}

pub fn layout() -> Layout {
    read_layout(&conf_path())
}

// ---------------------------------------------------------------- focused field

/// The message that sends `k` to the text field that has focus on the current screen
/// (the one its on-screen keyboard would send); `None` when no field has focus.
pub fn field_msg(app: &App, k: KeyPress) -> Option<Msg> {
    match &app.screen {
        Screen::Search if app.search.kb_open => Some(Msg::Key(k)),
        Screen::Setting(Page::Search) if app.settings.search.typing => Some(crate::settings::search_key(k)),
        Screen::Setting(Page::WifiPassword(_)) => Some(crate::settings::wifi_key(k)),
        Screen::Setting(Page::FirewallAdd) => Some(crate::firewall::key(k)),
        Screen::Setting(Page::PrinterAdd | Page::PrinterModels) => Some(crate::printers::key(app, k)),
        Screen::Cal(crate::cal::Page::Edit(_)) => Some(Msg::Cal(crate::cal::Msg::Key(k))),
        Screen::Timeset(crate::timeset::Page::Zones) if app.timeset.typing => Some(Msg::Timeset(crate::timeset::Msg::Key(k))),
        Screen::Readx(crate::readx::Page::Note) => Some(crate::readx::msg(crate::readx::Msg::Key(k))),
        _ => None,
    }
}

/// A text field has focus.
pub fn has_field(app: &App) -> bool {
    field_msg(app, KeyPress::Enter).is_some()
}

// ---------------------------------------------------------------- events

const KEY_ESC: u16 = 1;
const KEY_MINUS: u16 = 12;
const KEY_EQUAL: u16 = 13;
const KEY_BACKSPACE: u16 = 14;
const KEY_Q: u16 = 16;
const KEY_W: u16 = 17;
const KEY_ENTER: u16 = 28;
const KEY_F: u16 = 33;
const KEY_H: u16 = 35;
const KEY_KPMINUS: u16 = 74;
const KEY_KPPLUS: u16 = 78;
const KEY_KPENTER: u16 = 96;

/// A key of a full keyboard (`Event::Typed`).
pub fn typed(app: &mut App, p: &mut Platform, ev: Event) -> io::Result<()> {
    let Event::Typed { code, down, repeat, mods, ch, .. } = ev else { return Ok(()) };
    if matches!(app.screen, Screen::Setting(Page::KeyTest)) {
        crate::orient::note_typed(app, code, down, repeat, mods, ch);
        return app.redraw(p, Change::Content);
    }
    if !down {
        return Ok(());
    }
    // Volume and mute keys, on a device with sound.
    if let Some(msg) = crate::audio::media_key(app, code) {
        return app.dispatch(p, msg);
    }
    if let Some(msg) = shortcut(app, code, mods) {
        return match msg {
            Some(m) => app.dispatch(p, m),
            None => Ok(()),
        };
    }
    // Text entry: a focused field swallows every key.
    if has_field(app) {
        let k = match (code, ch) {
            (KEY_ESC, _) => return app.dispatch(p, Msg::Back),
            (KEY_BACKSPACE, _) => KeyPress::Backspace,
            (KEY_ENTER | KEY_KPENTER, _) => KeyPress::Enter,
            (_, Some(c)) if !c.is_control() && !mods.ctrl && !mods.alt && !mods.meta => KeyPress::Literal(c),
            _ => return Ok(()),
        };
        if let Some(m) = field_msg(app, k) {
            return app.dispatch(p, m);
        }
        return Ok(());
    }
    // Navigation, as the bezel keys do with the default map.
    let Some(key) = rosie_platform::nav_key(code, mods) else { return Ok(()) };
    let Some(logical) = Logical::from_key(key) else { return Ok(()) };
    let action = Keymap::default().action(crate::keymap::context(&app.screen), logical, Press::Short);
    if action == Action::None || action == Action::Sleep {
        return Ok(());
    }
    crate::keymap::run(app, p, action)
}

/// Ctrl shortcuts. `None`: not a shortcut; `Some(None)`: a shortcut that does nothing here.
fn shortcut(app: &App, code: u16, mods: Mods) -> Option<Option<Msg>> {
    if !mods.ctrl || mods.alt || mods.altgr || mods.meta {
        return None;
    }
    let reading = matches!(app.screen, Screen::Reader(_));
    Some(match code {
        KEY_F => match &app.screen {
            Screen::Reader(_) | Screen::Search | Screen::Setting(Page::Search) => None,
            Screen::Root(Tab::Settings) => Some(Msg::Set(crate::settings::Msg::Open(Page::Search))),
            Screen::Root(_) | Screen::Author(_) | Screen::SeriesBooks(_) | Screen::CollectionBooks(_) | Screen::Folder(_) => Some(Msg::OpenSearch),
            _ => None,
        },
        KEY_Q | KEY_W => Some(Msg::Back),
        KEY_H => Some(Msg::Tab(Tab::Home)),
        KEY_EQUAL | KEY_KPPLUS => reading.then_some(Msg::TextSize(1)),
        KEY_MINUS | KEY_KPMINUS => reading.then_some(Msg::TextSize(-1)),
        _ => return None,
    })
}

/// Keyboards or pointers were attached or removed (`Event::Devices`).
pub fn devices(app: &mut App, p: &mut Platform, ev: Event) -> io::Result<()> {
    let Event::Devices { keyboards, pointers, .. } = ev else { return Ok(()) };
    let new = State { keyboards, pointers };
    if new == app.hwkeys {
        return Ok(());
    }
    let osk_changed = new.keyboard() != app.hwkeys.keyboard();
    app.hwkeys = new;
    // The keyboard comes or goes: a screen with a field changes shape; else only the bar.
    app.redraw(p, if osk_changed && has_field(app) { Change::Screen } else { Change::Status })
}

#[cfg(test)]
#[path = "hwkeys_tests.rs"]
mod tests;
