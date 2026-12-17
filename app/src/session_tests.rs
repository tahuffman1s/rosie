//! The session record: written only when the device switches itself off after a long
//! sleep, and what the next start makes of it. On the sim.
use crate::app::{App, Msg, Screen, Tab};
use crate::mock;
use crate::overnight::PREF_OFF;
use crate::session::{self, Place};
use rosie_library::BookId;
use rosie_platform::sim::{self, SimHandle};
use rosie_platform::Platform;
use rosie_ui::refresh::Change;
use std::time::Duration;

const T0: i64 = 1_800_000_000;

struct Rig {
    root: mock::TempRoot,
    p: Platform,
    st: SimHandle,
    app: App,
}

/// A clock that moves on by an hour with every sleep (the sim's stands still).
struct SleepClock(SimHandle);
impl rosie_platform::Clock for SleepClock {
    fn unix(&self) -> i64 {
        T0 + 3600 * self.0.borrow().power_log.iter().filter(|l| *l == "suspend").count() as i64
    }
    fn utc_offset(&self) -> i32 {
        0
    }
    fn set_utc_offset(&mut self, _offset_s: i32) -> std::io::Result<()> {
        Ok(())
    }
}

/// A power control that refuses to switch off.
struct Refuses(sim::SimPower);
impl rosie_platform::Power for Refuses {
    fn power_off(&mut self) -> std::io::Result<()> {
        Err(std::io::Error::other("refused"))
    }
    fn reboot(&mut self) -> std::io::Result<()> {
        self.0.reboot()
    }
    fn suspend(&mut self) -> std::io::Result<()> {
        self.0.suspend()
    }
    fn set_wake_alarm(&mut self, at: Option<i64>) -> std::io::Result<()> {
        self.0.set_wake_alarm(at)
    }
    fn last_wake(&self) -> rosie_platform::WakeReason {
        self.0.last_wake()
    }
}

impl Rig {
    /// The demo library, off the charger, power-off after one hour asleep.
    fn new() -> Rig {
        let root = mock::TempRoot::new("session");
        let (mut p, st) = sim::headless_in(root.path());
        mock::write_demo_library(&p.system.paths().books).unwrap();
        let mut app = App::new(&p, true);
        mock::apply_demo_state(&mut app.lib, false).unwrap();
        app.changed();
        app.prefs.set(crate::settings::update::PREF_AUTO, false);
        app.prefs.set(PREF_OFF, 1u32);
        p.battery = Some(Box::new(sim::SimBattery { state: rosie_platform::BatteryState { percent: 50, charging: false } }));
        p.clock = Box::new(SleepClock(st.clone()));
        app.redraw(&mut p, Change::Screen).unwrap();
        Rig { root, p, st, app }
    }

    /// Sleep; the alarm ends it an hour later and the device switches itself off.
    fn sleep_until_off(&mut self) {
        self.st.borrow_mut().alarm_wakes = 1;
        crate::settings::sleep_now(&mut self.app, &mut self.p).unwrap();
    }

    /// The next start, `later` seconds after `T0`: a new platform and app on the same files.
    fn boot(&self, later: i64) -> (Platform, SimHandle, App) {
        let (mut p, st) = sim::headless_in(self.root.path());
        p.clock.set_unix(T0 + later).unwrap();
        let app = App::new(&p, true);
        (p, st, app)
    }

    fn record(&self) -> Option<String> {
        std::fs::read_to_string(session::file(&self.app)).ok()
    }

    fn log(&self) -> Vec<String> {
        self.st.borrow().power_log.clone()
    }

    /// Open the book being read and turn two pages.
    fn read(&mut self) -> BookId {
        let id = self.app.current().expect("a book is being read").id;
        self.app.dispatch(&mut self.p, Msg::Open(id)).unwrap();
        self.app.dispatch(&mut self.p, Msg::Read(id)).unwrap();
        for _ in 0..2 {
            self.app.dispatch(&mut self.p, Msg::PageNext).unwrap();
        }
        id
    }
}

fn place_of(app: &App) -> String {
    app.reader.as_ref().expect("a book is open").location_text()
}

#[test]
fn a_key_wake_writes_no_record_and_asks_for_nothing() {
    let mut r = Rig::new();
    r.read();
    crate::settings::sleep_now(&mut r.app, &mut r.p).unwrap();
    assert_eq!(r.record(), None);
    assert_eq!(r.log(), [format!("alarm {}", T0 + 3600), "suspend".into()]);
}

#[test]
fn never_power_off_writes_no_record() {
    let mut r = Rig::new();
    r.app.prefs.set(PREF_OFF, 0u32);
    r.sleep_until_off();
    assert_eq!(r.record(), None);
    assert!(!r.log().iter().any(|l| l == "quickstart arm" || l == "power_off"), "{:?}", r.log());
}

#[test]
fn the_power_off_after_sleep_records_the_book_and_asks_for_a_quick_start() {
    let mut r = Rig::new();
    let id = r.read();
    let path = r.app.book(id).unwrap().path;
    r.sleep_until_off();
    assert_eq!(r.record().unwrap(), format!("version = 1\nsaved = {}\nscreen = reader\nbook = {}\npath = {}\n", T0 + 3600, id.0, path.display()));
    // Asked after the record was written and before the power goes.
    assert_eq!(r.log(), [format!("alarm {}", T0 + 3600), "suspend".into(), "quickstart arm".into(), "power_off".into(), "lights".into()]);
    assert!(!session::file(&r.app).with_extension("tmp").exists());
}

#[test]
fn a_page_that_cannot_be_restored_is_recorded_as_its_tab() {
    let mut r = Rig::new();
    let id = r.app.current().unwrap().id;
    r.app.dispatch(&mut r.p, Msg::Tab(Tab::Library)).unwrap();
    r.app.dispatch(&mut r.p, Msg::Open(id)).unwrap();
    assert_eq!(r.app.screen, Screen::Details(id));
    assert_eq!(session::capture(&r.app), Place::Tab(Tab::Library));
    r.sleep_until_off();
    assert_eq!(r.record().unwrap(), format!("version = 1\nsaved = {}\nscreen = library\n", T0 + 3600));
    // The apps tab (an app runs over it) and a settings page: the tab.
    r.app.dispatch(&mut r.p, Msg::Tab(Tab::Apps)).unwrap();
    assert_eq!(session::capture(&r.app), Place::Tab(Tab::Apps));
    r.app.dispatch(&mut r.p, Msg::Tab(Tab::Settings)).unwrap();
    r.app.push(Screen::Setting(crate::settings::Page::Frontlight));
    assert_eq!(session::capture(&r.app), Place::Tab(Tab::Settings));

    let (mut p, _st, mut app) = r.boot(3700);
    app.start(&mut p).unwrap();
    assert_eq!(app.screen, Screen::Root(Tab::Library));
}

#[test]
fn a_refused_power_off_leaves_no_record() {
    let mut r = Rig::new();
    r.read();
    r.p.power = Some(Box::new(Refuses(sim::SimPower(r.st.clone()))));
    r.sleep_until_off();
    assert_eq!(r.record(), None);
    assert!(r.log().contains(&"quickstart arm".to_string()));
}

#[test]
fn the_next_start_opens_the_book_at_its_place_as_the_first_frame() {
    let mut r = Rig::new();
    let id = r.read();
    let at = place_of(&r.app);
    r.sleep_until_off();

    let (mut p, st, mut app) = r.boot(3700);
    assert_eq!(app.screen, Screen::Root(Tab::Home));
    app.start(&mut p).unwrap();
    assert_eq!(app.screen, Screen::Reader(id));
    assert_eq!(place_of(&app), at);
    // One draw of the whole page over the sleep image, as a normal start draws Home (the
    // device's display makes its first picture a full GC16), and nothing after it.
    let shown = st.borrow().refreshes.clone();
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!((shown[0].rect.w, shown[0].rect.h), (sim::WIDTH, sim::HEIGHT));
    assert!(st.borrow().screen.iter().any(|&v| v == 0), "page text is drawn");
    // Consumed: gone before the book was opened, and the start after this one is normal.
    assert!(!session::file(&app).exists());
    // Back leaves the book for Home.
    app.dispatch(&mut p, Msg::Back).unwrap();
    assert_eq!(app.screen, Screen::Root(Tab::Home));
    drop(app);
    let (mut p, _st, mut app) = r.boot(3800);
    app.start(&mut p).unwrap();
    assert_eq!(app.screen, Screen::Root(Tab::Home));
    assert!(app.reader.is_none());
}

#[test]
fn garbage_an_old_record_or_a_missing_book_start_normally() {
    let mut r = Rig::new();
    let id = r.read();
    r.sleep_until_off();
    let good = r.record().unwrap();
    let path = r.app.book(id).unwrap().path;
    let file = session::file(&r.app);

    let start = |later: i64| {
        let (mut p, st, mut app) = r.boot(later);
        app.start(&mut p).unwrap();
        assert!(!file.exists(), "consumed");
        assert_eq!(st.borrow().refreshes.len(), 1);
        (app.screen.clone(), app.reader.is_some())
    };
    let home = (Screen::Root(Tab::Home), false);
    for bad in ["", "\0\u{1}garbage", "version = 2\nsaved = 1800003600\nscreen = home\n", "version = 1\nsaved = soon\nscreen = home\n", "version = 1\nsaved = 1800003600\nscreen = reader\n", "version = 1\nsaved = 1800003600\nscreen = moon\n"] {
        std::fs::write(&file, bad).unwrap();
        assert_eq!(start(3700), home, "{bad:?}");
    }
    // Not text at all.
    std::fs::write(&file, [0xffu8, 0xfe, 0x00]).unwrap();
    assert_eq!(start(3700), home);
    // Thirty days and a bit.
    std::fs::write(&file, &good).unwrap();
    assert_eq!(start(3600 + session::MAX_AGE + 60), home);
    // Another book has the id now.
    std::fs::write(&file, good.replace(&path.display().to_string(), "/somewhere/else.epub")).unwrap();
    assert_eq!(start(3700), home);
    // Just inside thirty days it is restored.
    std::fs::write(&file, &good).unwrap();
    assert_eq!(start(3600 + session::MAX_AGE - 60), (Screen::Reader(id), true));
    // The file is gone.
    std::fs::write(&file, &good).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(start(3700), home);
}

/// A book of the card is being read when the device switches itself off.
fn card_rig() -> (Rig, BookId) {
    let root = mock::TempRoot::new("session-sd");
    let (p, st) = sim::headless_in(root.path());
    let written = mock::write_demo_library(&p.system.paths().books).unwrap();
    let sd = p.system.sd_mount_point().unwrap();
    std::fs::create_dir_all(sd.join("Novels")).unwrap();
    std::fs::copy(&written[0], sd.join("Novels/card.epub")).unwrap();
    st.borrow_mut().sd_insert();
    drop(p);
    let (mut p, st2) = sim::headless_in(root.path());
    st2.borrow_mut().sd_insert();
    let mut app = App::new(&p, true);
    app.prefs.set(crate::settings::update::PREF_AUTO, false);
    app.prefs.set(PREF_OFF, 1u32);
    p.battery = Some(Box::new(sim::SimBattery { state: rosie_platform::BatteryState { percent: 50, charging: false } }));
    p.clock = Box::new(SleepClock(st2.clone()));
    let id = app.all(rosie_library::Sort::Title).iter().find(|b| app.sd.on_sd(&b.path)).expect("the card's book").id;
    app.dispatch(&mut p, Msg::Read(id)).unwrap();
    app.dispatch(&mut p, Msg::PageNext).unwrap();
    let mut r = Rig { root, p, st: st2, app };
    r.sleep_until_off();
    assert!(r.record().unwrap().contains("Novels/card.epub"));
    (r, id)
}

#[test]
fn a_book_on_the_card_waits_for_the_card_to_be_mounted() {
    let (r, id) = card_rig();
    let at = place_of(&r.app);
    // The card is not mounted yet when Rosie starts; it is at the third look.
    let (mut p, st, mut app) = r.boot(3700);
    assert!(!app.sd.mounted());
    let mut waits = 0;
    let ok = session::restore_with(&mut app, &mut p, &mut |_| {
        waits += 1;
        if waits == 3 {
            st.borrow_mut().sd_insert();
        }
    });
    assert!(ok);
    assert_eq!(waits, 3);
    assert_eq!(app.screen, Screen::Reader(id));
    assert_eq!(place_of(&app), at);
}

#[test]
fn a_card_that_does_not_come_is_given_up_after_two_seconds() {
    let (r, _id) = card_rig();
    let (mut p, _st, mut app) = r.boot(3700);
    let mut waited = Duration::ZERO;
    assert!(!session::restore_with(&mut app, &mut p, &mut |d| waited += d));
    assert_eq!(waited, session::SD_WAIT);
    assert_eq!(app.screen, Screen::Root(Tab::Home));
    assert!(app.reader.is_none());
    assert!(!session::file(&app).exists());
}

#[test]
fn a_start_without_a_record_is_the_normal_one() {
    let r = Rig::new();
    let (mut p, st, mut app) = r.boot(0);
    app.start(&mut p).unwrap();
    assert_eq!(app.screen, Screen::Root(Tab::Home));
    assert_eq!(st.borrow().refreshes.len(), 1);
}
