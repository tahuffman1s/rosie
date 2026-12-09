//! USB drive mode on the sim: plug, ask, connect, the computer adds a book, disconnect,
//! eject, unplug, busy. The sim hides `<root>/books` while exported, so anything that reads
//! the storage meanwhile fails these tests.
use super::*;
use crate::app::{App, Msg as AppMsg, Screen, Tab};
use crate::settings::Msg as SMsg;
use rosie_ui::refresh::Change;
use crate::mock;
use rosie_library::Sort;
use rosie_platform::sim::{self, SimHandle};
use std::path::PathBuf;

struct Rig {
    root: PathBuf,
    _tmp: mock::TempRoot,
    p: Platform,
    st: SimHandle,
    app: App,
}

impl Rig {
    fn new() -> Rig {
        let tmp = mock::TempRoot::new("usb");
        let (p, st) = sim::headless_in(tmp.path());
        let files = mock::write_demo_library(&p.system.paths().books).unwrap();
        // What the computer will copy, kept outside the folder that gets hidden.
        std::fs::copy(&files[0], tmp.path().join("seed.epub")).unwrap();
        let mut app = App::new(&p, true);
        app.screen = Screen::Root(Tab::Library);
        Rig { root: tmp.path().to_path_buf(), _tmp: tmp, p, st, app }
    }
    fn count(&self) -> usize {
        self.app.all(Sort::Title).len()
    }
    /// The next tick looks at the state file (the real one waits a second).
    fn tick(&mut self) {
        self.app.usb.last = None;
        self.app.tick(&mut self.p).unwrap();
    }
    fn plug(&mut self) {
        self.st.borrow_mut().usb_plug();
        self.tick();
    }
    fn send(&mut self, m: Msg) {
        self.app.dispatch(&mut self.p, AppMsg::Set(SMsg::Usb(m))).unwrap();
    }
    fn phase(&self) -> Phase {
        self.app.usb.m.phase.clone()
    }
    fn books_hidden(&self) -> bool {
        !self.root.join("books").exists() && self.root.join("books.exported").exists()
    }
    /// What the computer does: a new book on the drive.
    fn computer_adds_a_book(&self) {
        let dir = self.root.join("books.exported").join("From the computer");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(self.root.join("seed.epub"), dir.join("Brand new.epub")).unwrap();
    }
    fn open_a_book(&mut self) {
        let id = self.app.all(Sort::Title)[0].id;
        self.app.dispatch(&mut self.p, AppMsg::Read(id)).unwrap();
        assert!(self.app.reader.is_some());
    }
    fn exported(&self) -> bool {
        self.st.borrow().usb.state.is_exported()
    }
}

#[test]
fn ask_connect_add_a_book_disconnect() {
    let mut r = Rig::new();
    let before = r.count();
    assert!(before > 0);
    r.open_a_book();
    let book_id = r.app.all(Sort::Title)[0].id;
    // Nothing happens without a computer; a charger is idle too.
    r.tick();
    assert_eq!(r.phase(), Phase::Off);
    r.plug();
    assert_eq!(r.phase(), Phase::Asking);
    // The dialog is drawn over the book.
    assert!(r.app.reader.is_some());
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    r.send(Msg::Connect);
    assert!(r.exported());
    assert_eq!(r.phase(), Phase::Connected(None));
    assert!(r.app.reader.is_none(), "the book is closed");
    assert!(r.books_hidden());
    assert_eq!(r.st.borrow().usb.connects, 1);
    // Taps, keys and sleep do nothing but Disconnect.
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    let id = book_id;
    for m in [AppMsg::Read(id), AppMsg::Open(id), AppMsg::Tab(Tab::Home), AppMsg::OpenSearch, AppMsg::Quick(crate::quick::Msg::Toggle)] {
        r.app.dispatch(&mut r.p, m).unwrap();
    }
    assert!(r.app.reader.is_none());
    assert!(!r.app.quick.open);
    assert_eq!(r.phase(), Phase::Connected(None));
    crate::settings::power_key(&mut r.app, &mut r.p).unwrap();
    assert!(!r.st.borrow().power_log.iter().any(|l| l.contains("suspend")));
    // Polls while exported change nothing and read nothing.
    for _ in 0..3 {
        r.tick();
    }
    assert!(r.books_hidden());
    // The computer writes a book; the user taps Disconnect.
    r.computer_adds_a_book();
    r.send(Msg::Disconnect);
    assert!(!r.exported());
    assert_eq!(r.phase(), Phase::Off);
    assert_eq!(r.st.borrow().usb.disconnects, 1);
    assert_eq!(r.app.screen, Screen::Root(Tab::Library));
    assert_eq!(r.count(), before + 1, "the new book appears");
    // The same plug-in is not asked again.
    r.tick();
    assert_eq!(r.phase(), Phase::Off);
    // Everything works again.
    r.app.dispatch(&mut r.p, AppMsg::Tab(Tab::Home)).unwrap();
    assert_eq!(r.app.screen, Screen::Root(Tab::Home));
}

#[test]
fn eject_on_the_computer_returns_to_the_library_and_rescans() {
    let mut r = Rig::new();
    let before = r.count();
    r.plug();
    r.send(Msg::Connect);
    r.computer_adds_a_book();
    r.st.borrow_mut().usb_eject();
    r.tick();
    assert_eq!(r.phase(), Phase::Off);
    assert_eq!(r.app.screen, Screen::Root(Tab::Library));
    assert_eq!(r.count(), before + 1);
    // Still plugged in, declined by the eject: no new dialog.
    r.tick();
    assert_eq!(r.phase(), Phase::Off);
}

#[test]
fn unplug_while_connected() {
    let mut r = Rig::new();
    let before = r.count();
    r.plug();
    r.send(Msg::Connect);
    r.st.borrow_mut().usb_unplug();
    r.tick();
    assert_eq!(r.phase(), Phase::Off);
    assert_eq!(r.app.screen, Screen::Root(Tab::Library));
    assert_eq!(r.count(), before);
    assert!(r.root.join("books").exists());
}

#[test]
fn charge_only_and_unplug_during_the_dialog() {
    let mut r = Rig::new();
    r.plug();
    assert_eq!(r.phase(), Phase::Asking);
    r.send(Msg::Charge);
    assert_eq!(r.phase(), Phase::Off);
    r.tick();
    r.tick();
    assert_eq!(r.phase(), Phase::Off);
    assert_eq!(r.st.borrow().usb.connects, 0);
    // Replug, then unplug with the dialog open.
    r.st.borrow_mut().usb_unplug();
    r.tick();
    r.plug();
    assert_eq!(r.phase(), Phase::Asking);
    r.st.borrow_mut().usb_unplug();
    r.tick();
    assert_eq!(r.phase(), Phase::Off);
}

#[test]
fn always_connects_and_charge_only_mode_does_not() {
    let mut r = Rig::new();
    r.app.prefs.set(PREF, "always");
    r.plug();
    assert!(r.exported());
    assert_eq!(r.phase(), Phase::Connected(None));
    r.send(Msg::Disconnect);
    assert_eq!(r.phase(), Phase::Off);

    let mut r = Rig::new();
    r.app.prefs.set(PREF, "charge");
    r.plug();
    assert_eq!(r.phase(), Phase::Off);
    assert!(!r.exported());
}

#[test]
fn busy_shows_a_message_and_the_library_stays() {
    let mut r = Rig::new();
    let before = r.count();
    r.open_a_book();
    r.st.borrow_mut().usb.busy = Some("/mnt/ext1 is busy".into());
    r.plug();
    r.send(Msg::Connect);
    assert_eq!(r.phase(), Phase::Notice("/mnt/ext1 is busy".into()));
    assert!(!r.exported());
    assert!(r.root.join("books").exists());
    assert_eq!(r.count(), before);
    assert_eq!(r.app.screen, Screen::Root(Tab::Library));
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    r.send(Msg::Ok);
    assert_eq!(r.phase(), Phase::Off);
    // The UI works.
    r.app.dispatch(&mut r.p, AppMsg::Tab(Tab::Home)).unwrap();
    assert_eq!(r.app.screen, Screen::Root(Tab::Home));
}

#[test]
fn the_setting_cycles_and_is_saved() {
    let mut r = Rig::new();
    assert_eq!(mode(&r.app), Mode::Ask);
    r.send(Msg::CycleMode);
    assert_eq!(mode(&r.app), Mode::Always);
    r.send(Msg::CycleMode);
    assert_eq!(mode(&r.app), Mode::Charge);
    r.send(Msg::CycleMode);
    assert_eq!(mode(&r.app), Mode::Ask);
    assert_eq!(r.app.prefs.str(PREF), Some("ask"));
}

#[test]
fn the_dialog_and_the_page_have_their_buttons() {
    let mut r = Rig::new();
    let find = |r: &Rig, want: &AppMsg| (0..1200).step_by(3).any(|y| (0..825).step_by(3).any(|x| r.app.hit(x, y).is_some_and(|(m, _)| &m == want)));
    r.plug();
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    assert!(find(&r, &m(Msg::Connect)) && find(&r, &m(Msg::Charge)));
    r.send(Msg::Connect);
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    assert!(find(&r, &m(Msg::Disconnect)));
    assert!(!find(&r, &AppMsg::Tab(Tab::Home)), "no tab bar while exported");
}

#[test]
fn wireless_calibre_is_refused_while_exported() {
    let mut r = Rig::new();
    r.plug();
    r.send(Msg::Connect);
    assert!(r.app.usb.locked());
    assert!(!crate::idle::next_wake(&r.app, &r.p).is_some_and(|d| d.is_zero()));
    r.send(Msg::Disconnect);
    assert!(!r.app.usb.locked());
}
