//! The power menu on the simulated device: the key, the sheet, what the system is asked.
use super::*;
use crate::app::{Screen, Tab};
use crate::mock;
use rosie_platform::sim::{self, SimHandle};
use rosie_platform::{Event, Key, TouchPhase};

struct Rig {
    _root: mock::TempRoot,
    p: Platform,
    st: SimHandle,
    app: App,
    t: u64,
}

impl Rig {
    fn new() -> Rig {
        let root = mock::TempRoot::new("power");
        let (mut p, st) = sim::headless_in(root.path());
        let mut app = App::new(&p, true);
        // These look at the key alone: no power-off alarm in the log.
        app.prefs.set(crate::overnight::PREF_OFF, 0u32);
        app.redraw(&mut p, Change::Screen).unwrap();
        Rig { _root: root, p, st, app, t: 1000 }
    }
    fn run(&mut self) {
        while self.app.step(&mut self.p, None).unwrap() {}
    }
    fn key(&mut self, key: Key, down: bool, after: u64) {
        self.t += after;
        self.st.borrow_mut().script.push_back(vec![Event::Key { key, down, time_ms: self.t }]);
        self.app.step(&mut self.p, None).unwrap();
    }
    /// Press and let go.
    fn press(&mut self, key: Key) {
        self.key(key, true, 300);
        self.key(key, false, 80);
        self.run();
    }
    /// Press and keep down until whatever a long press does has happened, then let go.
    fn hold(&mut self, key: Key) {
        self.key(key, true, 300);
        self.run();
        self.key(key, false, 1500);
        self.run();
    }
    fn tap(&mut self, want: Msg) {
        let want = AppMsg::Power(want);
        let at = (0..1200).step_by(3).flat_map(|y| (0..825).step_by(3).map(move |x| (x, y))).find(|&(x, y)| self.app.hit(x, y).is_some_and(|(m, _)| m == want));
        let (x, y) = at.unwrap_or_else(|| panic!("no control sends {want:?}"));
        for (phase, dt) in [(TouchPhase::Down, 300), (TouchPhase::Up, 80)] {
            self.t += dt;
            self.st.borrow_mut().script.push_back(vec![Event::Touch { id: 1, phase, x, y, time_ms: self.t }]);
            self.app.step(&mut self.p, None).unwrap();
        }
    }
    fn log(&self) -> Vec<String> {
        self.st.borrow().power_log.clone()
    }
}

#[test]
fn a_short_press_still_sleeps() {
    let mut r = Rig::new();
    r.press(Key::Power);
    assert_eq!(r.log(), ["suspend"]);
    assert!(!r.app.power.open);
    assert_eq!(r.app.screen, Screen::Root(Tab::Home));
}

#[test]
fn holding_the_key_opens_the_menu_and_does_not_sleep() {
    let mut r = Rig::new();
    let before = r.st.borrow().screen.clone();
    r.key(Key::Power, true, 300);
    // Nothing yet: the key has only just gone down.
    assert!(!r.app.power.open);
    r.run();
    assert!(r.app.power.open);
    assert_ne!(r.st.borrow().screen, before, "the menu is on the panel");
    // Letting go does nothing more.
    r.key(Key::Power, false, 1500);
    r.run();
    assert!(r.app.power.open);
    assert!(r.log().is_empty(), "{:?}", r.log());
}

#[test]
fn the_menu_sleeps_restarts_and_powers_off() {
    let mut r = Rig::new();
    r.hold(Key::Power);
    r.tap(Msg::Sleep);
    assert_eq!(r.log(), ["suspend"]);
    assert!(!r.app.power.open);

    // The press that woke the device does not count as a hold.
    r.hold(Key::Power);
    assert!(!r.app.power.open);
    r.app.last_wake = None;

    r.hold(Key::Power);
    r.tap(Msg::Restart);
    assert_eq!(r.log(), ["suspend", "reboot"]);
    assert_eq!(r.app.power.ending, Some(End::Restart));

    // The simulator stays on: the next input brings the screen back.
    r.press(Key::Back);
    assert_eq!(r.app.power.ending, None);
    r.hold(Key::Power);
    r.tap(Msg::Off);
    assert_eq!(r.log(), ["suspend", "reboot", "power_off"]);
    assert_eq!(r.app.power.ending, Some(End::Off));
    assert!(!r.app.power.open);
}

#[test]
fn powering_off_closes_the_book_and_draws_the_last_picture_first() {
    let mut r = Rig::new();
    mock::write_demo_library(&r.p.system.paths().books).unwrap();
    crate::index::scan(&mut r.app.lib).unwrap();
    r.app.changed();
    let id = r.app.all(rosie_library::Sort::Title)[0].id;
    r.app.dispatch(&mut r.p, AppMsg::Read(id)).unwrap();
    assert!(r.app.reader.is_some());
    let reading = r.st.borrow().screen.clone();
    r.hold(Key::Power);
    r.tap(Msg::Off);
    assert_eq!(r.log(), ["power_off"]);
    assert!(r.app.reader.is_none(), "the book was closed");
    let off = r.st.borrow().screen.clone();
    assert_ne!(off, reading, "the panel shows the powered-off picture, not the page");
    // Nothing else is drawn over it by the clock or a background tick.
    r.app.tick(&mut r.p).unwrap();
    assert_eq!(r.st.borrow().screen, off);
}

#[test]
fn back_another_key_or_a_tap_outside_puts_the_menu_away() {
    let mut r = Rig::new();
    for key in [Key::Back, Key::Home, Key::PageForward, Key::Menu] {
        r.hold(Key::Power);
        assert!(r.app.power.open);
        r.press(key);
        assert!(!r.app.power.open, "{key:?}");
        assert!(!r.app.quick.open, "{key:?} only closed the menu");
        assert_eq!(r.app.screen, Screen::Root(Tab::Home), "{key:?}");
    }
    r.hold(Key::Power);
    r.tap(Msg::Close);
    assert!(!r.app.power.open);
    // A short press of power over the menu closes it too, and does not sleep.
    r.hold(Key::Power);
    r.press(Key::Power);
    assert!(!r.app.power.open);
    assert!(r.log().is_empty(), "{:?}", r.log());
}

#[test]
fn the_menu_takes_the_place_of_the_quick_settings() {
    let mut r = Rig::new();
    r.app.quick.open = true;
    r.hold(Key::Power);
    assert!(r.app.power.open && !r.app.quick.open);
    r.press(Key::Back);
    assert!(!r.app.power.open);
}

#[test]
fn a_device_that_cannot_switch_off_says_so() {
    let mut r = Rig::new();
    r.p.power = None;
    r.app.dispatch(&mut r.p, AppMsg::Power(Msg::Open)).unwrap();
    r.app.dispatch(&mut r.p, AppMsg::Power(Msg::Off)).unwrap();
    assert!(r.app.power.open);
    assert_eq!(r.app.power.ending, None);
    assert!(r.app.power.note.as_deref().is_some_and(|n| n.contains("cannot power off")), "{:?}", r.app.power.note);
}

#[test]
fn a_keymap_file_can_move_or_remove_the_menu() {
    use crate::keymap::{Action, Context, Keymap, Logical, Press};
    let d = Keymap::default();
    for ctx in [Context::Reader, Context::Ui] {
        assert_eq!(d.action(ctx, Logical::Power, Press::Long), Action::PowerMenu);
        assert_eq!(d.action(ctx, Logical::Power, Press::Short), Action::Sleep);
    }
    let (m, w) = Keymap::parse("version = 1\n[ui]\npower.long = \"none\"\n[reader]\nhome.long = \"power_menu\"\n").unwrap();
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(m.action(Context::Ui, Logical::Power, Press::Long), Action::None);
    assert_eq!(m.action(Context::Reader, Logical::Home, Press::Long), Action::PowerMenu);
    assert_eq!(m.action(Context::Reader, Logical::Power, Press::Long), Action::PowerMenu);
}
