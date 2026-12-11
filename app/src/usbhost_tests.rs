use super::*;
use crate::app::Screen;
use rosie_platform::sim::{self, SimHandle, SimUsbHost};

#[test]
fn guard_needs_two_reads_in_a_row_above_the_limit() {
    assert_eq!(guard(0, Some(1200)), (0, false), "exactly the limit is fine");
    assert_eq!(guard(0, Some(1201)), (1, false));
    assert_eq!(guard(1, Some(1500)), (2, true));
    assert_eq!(guard(1, Some(900)), (0, false), "a low read resets the count");
    assert_eq!(guard(1, None), (0, false), "external power or unreadable resets it too");
    assert_eq!(guard(0, Some(0)), (0, false));
}

struct Rig {
    p: Platform,
    st: SimHandle,
    app: App,
    _dir: tempfile::TempDir,
}

fn rig(available: bool) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let (mut p, st) = sim::headless_in(dir.path());
    p.usbhost = available.then(|| Box::new(SimUsbHost(st.clone())) as Box<dyn rosie_platform::UsbHost>);
    let mut app = App::new(&p, true);
    app.screen = Screen::Root(crate::app::Tab::Settings);
    // The tests below start from "off" (the default is on: see `default_is_on`).
    app.prefs.set(PREF, false);
    Rig { p, st, app, _dir: dir }
}

#[test]
fn default_is_on() {
    let dir = tempfile::tempdir().unwrap();
    let (mut p, st) = sim::headless_in(dir.path());
    p.usbhost = Some(Box::new(SimUsbHost(st.clone())) as Box<dyn rosie_platform::UsbHost>);
    let mut app = App::new(&p, true);
    assert!(enabled(&app), "nothing stored: on");
    start(&mut app, &mut p);
    assert!(st.borrow().usbhost.allowed, "the gate is opened at start");
}

impl Rig {
    fn toggle(&mut self) {
        update(&mut self.app, &mut self.p, Msg::Toggle).unwrap();
    }
    /// Run the tick at `ms` on the app's clock (rewinds `next_poll`, the sim clock stands still).
    fn tick(&mut self) -> Option<Change> {
        self.app.usbhost.next_poll = 0;
        tick(&mut self.app, &mut self.p).unwrap()
    }
}

#[test]
fn unavailable_is_inert() {
    let mut r = rig(false);
    assert!(!r.app.usbhost.available);
    r.toggle();
    assert!(!enabled(&r.app), "the tap does nothing");
    assert_eq!(poll_timeout(&r.app), None);
    assert_eq!(r.tick(), None);
    start(&mut r.app, &mut r.p);
}

#[test]
fn setting_drives_the_gate_and_polling() {
    let mut r = rig(true);
    assert_eq!(poll_timeout(&r.app), None, "off: no wake-ups");
    assert_eq!(r.tick(), None);
    r.toggle();
    assert!(enabled(&r.app) && r.st.borrow().usbhost.allowed);
    assert!(poll_timeout(&r.app).is_some());
    r.toggle();
    assert!(!enabled(&r.app) && !r.st.borrow().usbhost.allowed);
    assert_eq!(poll_timeout(&r.app), None);
    // The stored value is applied at start.
    r.app.prefs.set(PREF, true);
    start(&mut r.app, &mut r.p);
    assert!(r.st.borrow().usbhost.allowed);
}

#[test]
fn status_changes_redraw_once() {
    let mut r = rig(true);
    r.toggle();
    assert_eq!(r.tick(), None, "nothing plugged in");
    r.st.borrow_mut().usbhost.accessory = true;
    assert_eq!(r.tick(), Some(Change::Status));
    assert!(r.app.usbhost.powered);
    assert_eq!(r.tick(), None, "same state: no redraw");
    r.st.borrow_mut().usbhost.accessory = false;
    assert_eq!(r.tick(), Some(Change::Status));
    assert!(!r.app.usbhost.powered);
}

#[test]
fn overload_cuts_the_accessory_off_for_the_session() {
    let mut r = rig(true);
    r.toggle();
    r.st.borrow_mut().usbhost.accessory = true;
    r.st.borrow_mut().usbhost.discharge_ma = Some(1500);
    assert_eq!(r.tick(), Some(Change::Status));
    assert!(r.st.borrow().usbhost.allowed, "one read over the limit is not enough");
    assert_eq!(r.tick(), Some(Change::Menu));
    assert!(!r.st.borrow().usbhost.allowed, "gate closed");
    assert!(r.app.usbhost.tripped && r.app.usbhost.notice);
    assert!(enabled(&r.app), "the stored setting stays");
    assert_eq!(poll_timeout(&r.app), None, "no more polling once tripped");
    assert_eq!(r.tick(), None);
    // The notice shows and goes away.
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    update(&mut r.app, &mut r.p, Msg::Ok).unwrap();
    assert!(!r.app.usbhost.notice);
    // Off and on again re-arms.
    r.toggle();
    r.toggle();
    assert!(!r.app.usbhost.tripped && r.st.borrow().usbhost.allowed);
}

#[test]
fn external_power_or_a_dip_does_not_trip() {
    let mut r = rig(true);
    r.toggle();
    r.st.borrow_mut().usbhost.accessory = true;
    r.st.borrow_mut().usbhost.discharge_ma = Some(1500);
    r.tick();
    r.st.borrow_mut().usbhost.discharge_ma = Some(800);
    r.tick();
    r.st.borrow_mut().usbhost.discharge_ma = Some(1500);
    r.tick();
    r.st.borrow_mut().usbhost.discharge_ma = None; // charger plugged in
    r.tick();
    assert!(!r.app.usbhost.tripped && r.st.borrow().usbhost.allowed);
}
