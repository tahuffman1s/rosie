use super::*;
use crate::app::{Msg as AppMsg, Screen, Tab};
use crate::mock;
use rosie_platform::sim::{self, SimHandle};
use rosie_platform::{Event, Key, TouchPhase, Waveform};

struct Rig {
    _root: mock::TempRoot,
    p: Platform,
    st: SimHandle,
    app: App,
    t: u64,
}

impl Rig {
    fn new() -> Rig {
        let root = mock::TempRoot::new("quick");
        let (mut p, st) = sim::headless_in(root.path());
        mock::write_demo_library(&p.system.paths().books).unwrap();
        let mut app = App::new(&p, true);
        mock::apply_demo_state(&mut app.lib, false).unwrap();
        app.changed();
        crate::settings::refresh(&mut app, &mut p);
        app.redraw(&mut p, Change::Screen).unwrap();
        Rig { _root: root, p, st, app, t: 1000 }
    }
    fn run(&mut self) {
        while self.app.step(&mut self.p, None).unwrap() {}
    }
    fn touch(&mut self, phase: TouchPhase, x: i32, y: i32, dt: u64) {
        self.t += dt;
        let ev = Event::Touch { id: 1, phase, x, y, time_ms: self.t };
        self.st.borrow_mut().script.push_back(vec![ev]);
    }
    fn tap(&mut self, x: i32, y: i32) {
        self.touch(TouchPhase::Down, x, y, 300);
        self.touch(TouchPhase::Up, x, y, 80);
        self.run();
    }
    fn swipe(&mut self, from: (i32, i32), to: (i32, i32)) {
        self.touch(TouchPhase::Down, from.0, from.1, 300);
        self.touch(TouchPhase::Move, (from.0 + to.0) / 2, (from.1 + to.1) / 2, 30);
        self.touch(TouchPhase::Up, to.0, to.1, 30);
        self.run();
    }
    fn key(&mut self, key: Key) {
        self.t += 300;
        self.st.borrow_mut().script.push_back(vec![Event::Key { key, down: true, time_ms: self.t }]);
        self.t += 60;
        self.st.borrow_mut().script.push_back(vec![Event::Key { key, down: false, time_ms: self.t }]);
        self.run();
    }
    /// Press rect of the first control (scanning the upright screen) that sends `want`.
    fn find(&self, want: &AppMsg) -> Rect {
        let (w, h) = self.app.size();
        for y in (0..h as i32).step_by(3) {
            for x in (0..w as i32).step_by(3) {
                if let Some((m, r)) = self.app.hit(x, y) {
                    if &m == want {
                        return r;
                    }
                }
            }
        }
        panic!("no control sends {want:?}");
    }
    fn tap_msg(&mut self, want: &AppMsg) {
        let r = self.find(want);
        let (w, h) = self.app.size();
        // The rect is the UI's; the finger is on the panel.
        let (x, y) = crate::rotate::to_panel(crate::rotate::current(&self.app), w, h, r.x + r.w as i32 / 2, r.y + r.h as i32 / 2);
        self.tap(x, y);
    }
    /// A spot of the upright screen that sends `want`.
    fn spot(&self, want: &AppMsg) -> (i32, i32) {
        for y in (0..700).step_by(3) {
            for x in (0..825).step_by(3) {
                if self.app.hit(x, y).is_some_and(|(m, _)| &m == want) {
                    return (x, y);
                }
            }
        }
        panic!("no control sends {want:?}");
    }
    fn q(&self, m: Msg) -> AppMsg {
        AppMsg::Quick(m)
    }
}

const FULL: Rect = Rect::new(0, 0, 825, 1200);

#[test]
fn opens_and_closes_by_key_swipe_and_status_bar() {
    let mut r = Rig::new();
    assert!(!r.app.quick.open);
    r.key(Key::Menu);
    assert!(r.app.quick.open);
    r.key(Key::Menu);
    assert!(!r.app.quick.open);
    r.swipe((400, 20), (400, 400));
    assert!(r.app.quick.open);
    r.swipe((400, 500), (400, 100));
    assert!(!r.app.quick.open);
    // A tap on the status bar's time.
    r.tap(412, 20);
    assert!(r.app.quick.open);
    // A tap on the card but on no control does nothing; outside closes.
    r.tap(412, 40);
    assert!(r.app.quick.open);
    r.tap(412, 1000);
    assert!(!r.app.quick.open);
    assert_eq!(r.app.screen, Screen::Root(Tab::Home));
}

#[test]
fn brightness_through_the_panel_reaches_the_light() {
    let mut r = Rig::new();
    r.key(Key::Menu);
    r.tap_msg(&AppMsg::ToggleLight);
    assert_eq!(r.p.light.as_ref().unwrap().get().0, 0);
    r.tap_msg(&AppMsg::ToggleLight);
    assert_eq!(r.p.light.as_ref().unwrap().get().0, 60);
    let (x, y) = r.spot(&AppMsg::Brightness(100));
    r.tap(x, y);
    assert_eq!(r.p.light.as_ref().unwrap().get().0, 100);
    let (x, y) = r.spot(&AppMsg::Warmth(0));
    r.tap(x, y);
    assert_eq!(r.p.light.as_ref().unwrap().get().1, 0);
}

#[test]
fn airplane_mode_keeps_wifi_off_and_persists() {
    let mut r = Rig::new();
    assert!(r.p.wifi.as_ref().unwrap().enabled());
    r.key(Key::Menu);
    r.tap_msg(&r.q(Msg::Airplane));
    assert!(r.app.quick.airplane);
    assert!(!r.p.wifi.as_ref().unwrap().enabled());
    // Wi-Fi refuses to come on, in the panel and in Settings.
    r.tap_msg(&r.q(Msg::Wifi));
    assert!(!r.p.wifi.as_ref().unwrap().enabled());
    assert!(r.app.quick.note.is_some());
    crate::settings::wifi_set_enabled(&mut r.app, &mut r.p, true);
    assert!(!r.p.wifi.as_ref().unwrap().enabled());
    assert!(r.app.settings.wifi.err.is_some());
    // A new App (reboot) with the radio on again switches it off at start.
    r.p.wifi.as_mut().unwrap().set_enabled(true).unwrap();
    let mut app2 = App::new(&r.p, true);
    assert!(app2.quick.airplane);
    start(&mut app2, &mut r.p);
    assert!(!r.p.wifi.as_ref().unwrap().enabled());
    // Off again: Wi-Fi may be switched on.
    r.app.quick.open = false;
    update(&mut r.app, &mut r.p, Msg::Airplane).unwrap();
    assert!(!r.app.quick.airplane);
    crate::settings::wifi_set_enabled(&mut r.app, &mut r.p, true);
    assert!(r.p.wifi.as_ref().unwrap().enabled());
    assert!(!App::new(&r.p, true).quick.airplane);
}

#[test]
fn rotation_maps_taps_and_the_frame() {
    use crate::rotate::{self, Rotation};
    let mut r = Rig::new();
    r.key(Key::Menu);
    r.tap_msg(&r.q(Msg::Rotate));
    // The Rotate tile turns a quarter clockwise and fixes the mode there.
    assert_eq!(rotate::current(&r.app), Rotation::R90);
    assert_eq!(rotate::mode(&r.app), rotate::Mode::Fixed(Rotation::R90));
    assert_eq!(r.app.size(), (1200, 825));
    assert_eq!(r.app.prefs.get_or("display.rotation", 0u32), 90);
    // Two more: upside down (the old 180 degree turn), saved.
    r.tap_msg(&r.q(Msg::Rotate));
    r.tap_msg(&r.q(Msg::Rotate));
    assert_eq!(rotate::current(&r.app), Rotation::R270);
    r.tap_msg(&r.q(Msg::Rotate));
    assert_eq!(rotate::current(&r.app), Rotation::R0);
    r.tap_msg(&r.q(Msg::Rotate));
    r.tap_msg(&r.q(Msg::Rotate));
    assert_eq!(rotate::current(&r.app), Rotation::R180);
    assert_eq!(r.app.prefs.get_or("display.rotation", 0u32), 180);
    // Close the panel, then the Library tab: upright (309, 1150) is touched at the far corner.
    r.key(Key::Menu);
    assert!(!r.app.quick.open);
    // The panel shows the upright screen turned around.
    let shown: Vec<u8> = r.st.borrow().screen.clone();
    rotate::apply(&mut r.app, &mut r.p, Rotation::R0);
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    let upright: Vec<u8> = r.st.borrow().screen.iter().rev().copied().collect();
    let bad: Vec<usize> = (0..shown.len()).filter(|&i| shown[i] != upright[i]).collect();
    assert!(bad.is_empty(), "{} pixels differ, first at y={} x={}", bad.len(), bad[0] / 825, bad[0] % 825);
    rotate::apply(&mut r.app, &mut r.p, Rotation::R180);
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    r.tap(825 - 1 - 309, 1200 - 1 - 1150);
    assert_eq!(r.app.screen, Screen::Root(Tab::Library));
    // The saved value survives a new App (the mode is fixed upside down).
    assert_eq!(rotate::current(&App::new(&r.p, true)), Rotation::R180);
}

#[test]
fn refresh_now_is_a_full_gc16() {
    let mut r = Rig::new();
    r.key(Key::Menu);
    r.tap_msg(&r.q(Msg::Refresh));
    let last = *r.st.borrow().refreshes.last().unwrap();
    assert_eq!((last.rect, last.waveform, last.full), (FULL, Waveform::Gc16, true));
}

#[test]
fn status_bar_shows_the_airplane() {
    let mut r = Rig::new();
    let wifi_px = |r: &Rig| r.st.borrow().screen[20 * 825..30 * 825].to_vec();
    let before = wifi_px(&r);
    r.app.quick.airplane = true;
    r.app.redraw(&mut r.p, Change::Content).unwrap();
    assert_ne!(before, wifi_px(&r));
}

#[test]
fn over_a_running_app_the_panel_works_and_the_apps_picture_comes_back() {
    let mut r = Rig::new();
    r.app.show(Screen::Root(Tab::Apps));
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    // Where the controls are in the panel an app gets (no rotation, text size or date tiles).
    r.app.quick.in_app = true;
    r.app.quick.open = true;
    r.app.redraw(&mut r.p, Change::Content).unwrap();
    let air = r.find(&r.q(Msg::Airplane));
    let light = r.find(&AppMsg::ToggleLight);
    for gone in [Msg::Rotate, Msg::Font(1), Msg::DateTime, Msg::AutoRotate] {
        let m = r.q(gone);
        assert!((0..1200).step_by(7).all(|y| (0..825).step_by(7).all(|x| r.app.hit(x, y).map(|(h, _)| h) != Some(m.clone()))), "{m:?} is not offered in an app");
    }
    r.app.quick.open = false;
    // The app's picture: stripes Rosie never draws.
    let pic: Vec<u8> = (0..825 * 1200).map(|i| if (i / 825 / 40) % 2 == 0 { 255 } else { 102 }).collect();
    r.st.borrow_mut().screen.copy_from_slice(&pic);
    let (was_air, was_light, screen) = (r.app.quick.airplane, r.app.light_on, r.app.screen.clone());
    r.touch(TouchPhase::Down, air.x + 20, air.y + 20, 300);
    r.touch(TouchPhase::Up, air.x + 20, air.y + 20, 80);
    r.touch(TouchPhase::Down, light.x + light.w as i32 - 40, light.y + 20, 300);
    r.touch(TouchPhase::Up, light.x + light.w as i32 - 40, light.y + 20, 80);
    // Outside the card: close.
    r.touch(TouchPhase::Down, 412, 1100, 300);
    r.touch(TouchPhase::Up, 412, 1100, 80);
    let mut paused = vec![];
    crate::apps::quick_over(&mut r.app, &mut r.p, &mut |on| paused.push(on)).unwrap();
    assert_eq!(paused, [true, false], "the app is stopped while the panel is up, then goes on");
    assert_eq!(r.app.quick.airplane, !was_air);
    assert_eq!(r.app.light_on, !was_light);
    assert!(!r.app.quick.open);
    assert!(r.st.borrow().script.is_empty(), "the closing tap was taken");
    assert_eq!(r.app.screen, screen, "Rosie is where it was");
    assert!(r.app.apps.under.is_none());
    assert!(r.st.borrow().screen == pic, "the app's picture is back, pixel for pixel");
}

#[test]
fn over_a_running_app_a_key_closes_the_panel() {
    let mut r = Rig::new();
    r.app.quick.in_app = true;
    let pic = vec![204u8; 825 * 1200];
    r.st.borrow_mut().screen.copy_from_slice(&pic);
    r.st.borrow_mut().script.push_back(vec![Event::Key { key: Key::PageForward, down: true, time_ms: 2000 }]);
    // Would toggle airplane mode if the panel were still up.
    r.touch(TouchPhase::Down, 300, 300, 300);
    let mut n = 0;
    crate::apps::quick_over(&mut r.app, &mut r.p, &mut |_| n += 1).unwrap();
    assert_eq!(n, 2);
    assert_eq!(r.st.borrow().script.len(), 1, "input after the panel closed is left alone");
    assert!(r.st.borrow().screen == pic);
}
