use super::*;
use crate::app::Msg;
use crate::mock;
use rosie_platform::sim::{self, SimHandle};
use rosie_ui::refresh::Change;

struct Rig {
    _root: mock::TempRoot,
    p: Platform,
    st: SimHandle,
    app: App,
    t: u64,
}

fn rig() -> Rig {
    let root = mock::TempRoot::new("hwkeys");
    let (mut p, st) = sim::headless_in(root.path());
    mock::write_demo_library(&p.system.paths().books).unwrap();
    let mut app = App::new(&p, true);
    mock::apply_demo_state(&mut app.lib, false).unwrap();
    app.changed();
    app.redraw(&mut p, Change::Screen).unwrap();
    Rig { _root: root, p, st, app, t: 1000 }
}

const SHIFT: Mods = Mods { shift: true, ctrl: false, alt: false, altgr: false, meta: false, caps_lock: false };
const CTRL: Mods = Mods { shift: false, ctrl: true, alt: false, altgr: false, meta: false, caps_lock: false };

impl Rig {
    fn send(&mut self, evs: Vec<Event>) {
        self.st.borrow_mut().script.push_back(evs);
        self.app.step(&mut self.p, None).unwrap();
    }
    fn key(&mut self, code: u16, mods: Mods, ch: Option<char>) {
        self.t += 50;
        let t = self.t;
        self.send(vec![Event::Typed { code, down: true, repeat: false, mods, ch, time_ms: t }, Event::Typed { code, down: false, repeat: false, mods, ch, time_ms: t + 5 }]);
    }
    fn text(&mut self, s: &str) {
        for c in s.chars() {
            self.key(30, if c.is_uppercase() { SHIFT } else { Mods::default() }, Some(c));
        }
    }
    fn attach(&mut self, keyboards: u8, pointers: u8) {
        self.t += 50;
        let t = self.t;
        self.send(vec![Event::Devices { keyboards, pointers, time_ms: t }]);
    }
    fn refreshes(&self) -> usize {
        self.st.borrow().refreshes.len()
    }
    fn has_osk(&self) -> bool {
        (0..1200).step_by(6).any(|y| (0..825).step_by(6).any(|x| matches!(self.app.hit(x, y), Some((Msg::Key(KeyPress::Char('q')), _)))))
    }
}

#[test]
fn typed_chars_land_in_the_focused_search_field() {
    let mut r = rig();
    r.app.dispatch(&mut r.p, Msg::OpenSearch).unwrap();
    assert!(r.app.screen == Screen::Search && has_field(&r.app));
    r.text("Ea");
    assert_eq!(r.app.search.query, "Ea", "a char arrives as given, not upper-cased again");
    r.key(KEY_BACKSPACE, Mods::default(), None);
    assert_eq!(r.app.search.query, "E");
    r.text("r");
    assert_eq!(r.app.search.query, "Er");
    // Keys that are no text and no command do nothing in a field.
    r.key(105, Mods::default(), None);
    r.key(57, Mods::default(), Some(' '));
    assert_eq!(r.app.search.query, "Er ");
    // Enter submits: the keyboard closes, the results stay.
    r.key(KEY_ENTER, Mods::default(), None);
    assert!(!r.app.search.kb_open && !has_field(&r.app));
    assert_eq!(r.app.search.query, "Er ");
}

#[test]
fn the_on_screen_shift_state_does_not_change_typed_chars() {
    let mut r = rig();
    r.app.dispatch(&mut r.p, Msg::OpenSearch).unwrap();
    r.app.dispatch(&mut r.p, Msg::Key(KeyPress::Shift)).unwrap();
    r.app.dispatch(&mut r.p, Msg::Key(KeyPress::Shift)).unwrap(); // caps lock
    r.text("ab");
    assert_eq!(r.app.search.query, "ab");
}

#[test]
fn esc_leaves_a_field_and_ctrl_letters_are_not_typed() {
    let mut r = rig();
    r.app.dispatch(&mut r.p, Msg::OpenSearch).unwrap();
    r.key(KEY_Q + 14, CTRL, None); // Ctrl+A: nothing typed, nothing happens
    assert_eq!(r.app.search.query, "");
    r.key(KEY_ESC, Mods::default(), None);
    assert!(matches!(r.app.screen, Screen::Root(_)), "Esc went back");
}

#[test]
fn navigation_without_a_field_uses_the_bezel_path() {
    let mut r = rig();
    r.app.show(Screen::Root(Tab::Library));
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    assert!(r.app.pages > 1, "the demo library fills more than one page");
    assert_eq!(r.app.page, 0);
    r.key(106, Mods::default(), None); // RIGHT turns forward
    assert_eq!(r.app.page, 1);
    r.key(104, Mods::default(), None); // PAGEUP turns back
    assert_eq!(r.app.page, 0);
    r.key(57, Mods::default(), Some(' ')); // SPACE forward
    assert_eq!(r.app.page, 1);
    r.app.dispatch(&mut r.p, Msg::OpenSearch).unwrap();
    r.key(KEY_ESC, Mods::default(), None);
    assert!(matches!(r.app.screen, Screen::Root(Tab::Library)));
}

#[test]
fn ctrl_f_opens_the_search_of_the_screen() {
    let mut r = rig();
    r.app.show(Screen::Root(Tab::Library));
    r.key(KEY_F, CTRL, None);
    assert!(r.app.screen == Screen::Search);
    r.text("x");
    assert_eq!(r.app.search.query, "x");
    // Settings: the settings search, with the field focused.
    r.app.show(Screen::Root(Tab::Settings));
    r.key(KEY_F, CTRL, None);
    assert!(matches!(r.app.screen, Screen::Setting(Page::Search)));
    r.text("wifi");
    assert_eq!(r.app.settings.search.query, "wifi");
    r.key(KEY_ENTER, Mods::default(), None);
    assert!(!r.app.settings.search.typing);
    // Ctrl+Q / Ctrl+W go back.
    r.key(KEY_Q, CTRL, None);
    assert!(matches!(r.app.screen, Screen::Root(Tab::Settings)));
}

#[test]
fn the_reader_has_no_search_but_ctrl_plus_resizes() {
    let mut r = rig();
    let id = r.app.lib.all(rosie_library::Sort::Title).unwrap().first().map(|b| b.id).unwrap();
    r.app.show(Screen::Reader(id));
    r.key(KEY_F, CTRL, None);
    assert!(matches!(r.app.screen, Screen::Reader(_)), "no reader search: nothing happens");
    let pt = r.app.font_pt;
    r.key(KEY_EQUAL, CTRL, Some('=')); 
    assert!(r.app.font_pt > pt, "{} -> {}", pt, r.app.font_pt);
}

#[test]
fn the_on_screen_keyboard_is_hidden_while_a_keyboard_is_attached() {
    let mut r = rig();
    r.app.dispatch(&mut r.p, Msg::OpenSearch).unwrap();
    assert!(r.has_osk(), "no keyboard attached: the keys are on screen");
    r.attach(1, 0);
    assert!(!osk(&r.app) && !r.has_osk(), "hidden while one is attached");
    assert!(has_field(&r.app), "the field stays focused");
    r.attach(2, 0);
    assert!(!r.has_osk());
    r.attach(0, 0);
    assert!(r.has_osk(), "back when it is unplugged");
}

#[test]
fn the_status_bar_redraws_only_when_the_devices_change() {
    let mut r = rig();
    let n = r.refreshes();
    r.attach(1, 1);
    assert!(r.refreshes() > n, "the marks appear");
    assert_eq!(r.app.hwkeys, State { keyboards: 1, pointers: 1 });
    let n = r.refreshes();
    r.attach(1, 1);
    assert_eq!(r.refreshes(), n, "same devices: no redraw");
}

#[test]
fn settings_and_wifi_password_fields_take_typed_keys() {
    let mut r = rig();
    r.app.dispatch(&mut r.p, Msg::Set(crate::settings::Msg::Open(Page::WifiPassword("Home".into())))).unwrap();
    assert!(has_field(&r.app));
    r.text("pw1");
    assert_eq!(r.app.settings.wifi.pw, "pw1");
    r.key(KEY_BACKSPACE, Mods::default(), None);
    assert_eq!(r.app.settings.wifi.pw, "pw");
}

#[test]
fn the_layout_file_round_trips_and_is_replaced_whole() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("eros/keyboard.conf");
    assert_eq!(read_layout(&path), Layout::Us, "missing file: US");
    for l in Layout::ALL {
        write_layout(&path, l).unwrap();
        assert_eq!(read_layout(&path), l);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), format!("layout={}\n", l.conf()));
    }
    assert!(!path.with_extension("conf.tmp").exists(), "no temporary file is left");
    std::fs::write(&path, "# x\nlayout = fr\n").unwrap();
    assert_eq!(read_layout(&path), Layout::Us, "only `layout=<name>` lines count");
    std::fs::write(&path, "layout=DE\n").unwrap();
    assert_eq!(read_layout(&path), Layout::De);
}

#[test]
fn the_key_test_page_names_codes_and_shows_typed_events() {
    use crate::orient::{code_name, typed_text};
    assert_eq!(
        [code_name(30), code_name(48), code_name(44), code_name(2), code_name(11), code_name(59), code_name(88), code_name(42), code_name(29), code_name(105), code_name(111)],
        ["A", "B", "Z", "1", "0", "F1", "F12", "LEFTSHIFT", "LEFTCTRL", "LEFT", "DELETE"]
    );
    assert_eq!(typed_text(30, true, false, SHIFT, Some('A')), "USB 30 (A) down [Shift] char 'A'");
    assert_eq!(typed_text(14, true, true, Mods::default(), None), "USB 14 (BACKSPACE) repeat");
    let mut r = rig();
    r.app.dispatch(&mut r.p, Msg::Set(crate::settings::Msg::Open(Page::KeyTest))).unwrap();
    r.key(30, SHIFT, Some('A'));
    assert_eq!(r.app.orient.typed.len(), 2, "down and up are shown");
    assert!(r.app.orient.typed[1].contains("char 'A'"));
    assert!(matches!(r.app.screen, Screen::Setting(Page::KeyTest)), "keys are shown, not acted on");
}

/// `ROSIE_HWKEYS_SHOTS=<dir> cargo test -p rosie hwkeys_shots`: the sim picture of a search
/// field filled by typed keys with the on-screen keyboard hidden, and the settings page.
#[test]
fn hwkeys_shots() {
    let Some(dir) = std::env::var_os("ROSIE_HWKEYS_SHOTS").map(PathBuf::from) else { return };
    std::fs::create_dir_all(&dir).unwrap();
    let mut r = rig();
    r.app.dispatch(&mut r.p, Msg::OpenSearch).unwrap();
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    r.st.borrow().save_png(&dir.join("hwkeys-search-osk.png")).unwrap();
    r.attach(1, 1);
    r.text("Earth");
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    r.st.borrow().save_png(&dir.join("hwkeys-search-typed.png")).unwrap();
    r.app.show(Screen::Setting(Page::Keyboard));
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    r.st.borrow().save_png(&dir.join("hwkeys-settings-keyboard.png")).unwrap();
    r.app.show(Screen::Setting(Page::KeyTest));
    r.key(30, SHIFT, Some('A'));
    r.key(KEY_F, CTRL, None);
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    r.st.borrow().save_png(&dir.join("hwkeys-keytest.png")).unwrap();
}
