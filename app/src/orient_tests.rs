use super::*;
use crate::mock;
use rosie_platform::sim::{self, SimHandle};
use rosie_platform::{Accel, Event};
use std::cell::Cell;
use std::rc::Rc;

const C: Calib = Calib { axis: 1, sign: 1.0 };

/// Upright: +1 g on the calibrated y axis.
const UP: [f32; 3] = [0.3, G, 0.4];
const DOWN: [f32; 3] = [0.3, -G, 0.4];

#[test]
fn classify_rules() {
    assert_eq!(classify(UP, C), Pose::Upright);
    assert_eq!(classify(DOWN, C), Pose::UpsideDown);
    // Lying flat (gravity out of the screen) says nothing.
    assert_eq!(classify([0.2, 0.3, G], C), Pose::Flat);
    assert_eq!(classify([0.2, 3.0, -9.0], C), Pose::Flat);
    // Tilted below the threshold: 0.7 g along the screen (z small) is not enough.
    let a = 0.7 * G;
    let rest = (G * G - a * a).sqrt();
    assert_eq!(classify([rest, a, 0.0], C), Pose::Unsure);
    let a = 0.8 * G;
    let rest = (G * G - a * a).sqrt();
    assert_eq!(classify([rest, a, 0.0], C), Pose::Upright);
    // Shaking: magnitude far from 1 g.
    assert_eq!(classify([0.0, 2.0 * G, 0.0], C), Pose::Unsure);
    assert_eq!(classify([0.0, 0.5 * G, 0.0], C), Pose::Unsure);
    // Sign flips the meaning.
    assert_eq!(classify(UP, Calib { axis: 1, sign: -1.0 }), Pose::UpsideDown);
}

#[test]
fn decide_changes_only_when_different() {
    assert_eq!(decide(Pose::UpsideDown, false), Some(true));
    assert_eq!(decide(Pose::UpsideDown, true), None);
    assert_eq!(decide(Pose::Upright, true), Some(false));
    assert_eq!(decide(Pose::Upright, false), None);
    assert_eq!(decide(Pose::Flat, false), None);
    assert_eq!(decide(Pose::Unsure, true), None);
}

#[test]
fn streak_needs_three_samples_over_two_seconds() {
    let mut s = Streak::default();
    assert_eq!(s.feed(0, Some(true), 0), None);
    assert_eq!(s.feed(1500, Some(true), 0), None);
    assert_eq!(s.feed(3000, Some(true), 0), Some(true));
    // Fast samples: enough of them but not 2 s.
    let mut s = Streak::default();
    for t in [0, 300, 600] {
        assert_eq!(s.feed(t, Some(true), 0), None);
    }
    assert_eq!(s.feed(2100, Some(true), 0), Some(true));
}

#[test]
fn streak_resets_on_a_gap_or_a_change_of_mind() {
    let mut s = Streak::default();
    s.feed(0, Some(true), 0);
    s.feed(1500, Some(true), 0);
    assert_eq!(s.feed(3000, None, 0), None);
    assert_eq!(s.feed(4500, Some(true), 0), None);
    assert_eq!(s.feed(6000, Some(false), 0), None);
    assert_eq!(s.feed(7500, Some(false), 0), None);
    assert_eq!(s.feed(9000, Some(false), 0), Some(false));
}

#[test]
fn recent_input_delays_the_flip() {
    let mut s = Streak::default();
    s.feed(0, Some(true), 0);
    s.feed(1500, Some(true), 0);
    // Key pressed 500 ms ago: held back, not forgotten.
    assert_eq!(s.feed(3000, Some(true), 2500), None);
    assert_eq!(s.feed(4500, Some(true), 2500), Some(true));
}

#[test]
fn calibration_capture() {
    assert_eq!(calibrate([0.5, -9.7, 1.0]), Ok(Calib { axis: 1, sign: -1.0 }));
    assert_eq!(calibrate([9.5, 0.1, 0.0]), Ok(Calib { axis: 0, sign: 1.0 }));
    assert!(calibrate([1.0, 2.0, 3.0]).is_err(), "no axis beyond 0.8 g");
    assert!(calibrate([0.0, 0.0, 9.8]).is_err(), "flat");
    assert!(calibrate([0.0, 0.0, 0.0]).is_err());
}

struct Fake(Rc<Cell<[f32; 3]>>);
impl Accel for Fake {
    fn read(&mut self) -> io::Result<[f32; 3]> {
        Ok(self.0.get())
    }
}

fn rig() -> (mock::TempRoot, Platform, SimHandle, App, Rc<Cell<[f32; 3]>>) {
    let root = mock::TempRoot::new("orient");
    let (mut p, st) = sim::headless_in(root.path());
    mock::write_demo_library(&p.system.paths().books).unwrap();
    let v = Rc::new(Cell::new(UP));
    p.accel = Some(Box::new(Fake(v.clone())));
    let mut app = App::new(&p, true);
    app.redraw(&mut p, Change::Screen).unwrap();
    (root, p, st, app, v)
}

fn advance(app: &mut App, secs_ms: u64) {
    app.skew_ms += secs_ms;
}

fn set_calib(app: &mut App) {
    app.prefs.set(AXIS_PREF, 1);
    app.prefs.set(SIGN_PREF, 1);
}

#[test]
fn off_by_default_and_without_calibration_nothing_polls() {
    let (_r, mut p, _st, mut app, v) = rig();
    assert!(!auto_on(&app));
    assert_eq!(poll_timeout(&app), None);
    app.prefs.set(AUTO_PREF, true);
    assert_eq!(poll_timeout(&app), None, "no calibration");
    v.set(DOWN);
    advance(&mut app, 10_000);
    assert_eq!(tick(&mut app, &mut p).unwrap(), None);
    assert!(!app.quick.rotated);
}

#[test]
fn upside_down_held_flips_after_two_seconds_and_back() {
    let (_r, mut p, _st, mut app, v) = rig();
    set_calib(&mut app);
    app.prefs.set(AUTO_PREF, true);
    v.set(DOWN);
    advance(&mut app, 60_000);
    app.idle_from = 0;
    let mut flipped = None;
    for _ in 0..4 {
        assert!(poll_timeout(&app).is_some());
        if let Some(c) = tick(&mut app, &mut p).unwrap() {
            flipped = Some(c);
            break;
        }
        advance(&mut app, 1500);
    }
    assert_eq!(flipped, Some(Change::Screen));
    assert!(app.quick.rotated);
    assert_eq!(app.prefs.get_or("display.rotation", 0u32), 180);
    // Held upright again: flips back.
    v.set(UP);
    let mut back = false;
    for _ in 0..4 {
        advance(&mut app, 1500);
        back |= tick(&mut app, &mut p).unwrap().is_some();
    }
    assert!(back && !app.quick.rotated);
}

#[test]
fn recent_input_and_flat_and_shaking_do_not_flip() {
    let (_r, mut p, _st, mut app, v) = rig();
    set_calib(&mut app);
    app.prefs.set(AUTO_PREF, true);
    advance(&mut app, 60_000);
    // Flat and shaken for a long time.
    for s in [[0.0, 0.5, G], [0.0, 3.0 * G, 0.0]] {
        v.set(s);
        for _ in 0..6 {
            advance(&mut app, 1500);
            assert_eq!(tick(&mut app, &mut p).unwrap(), None);
        }
    }
    // Upside down, but a key was pressed right at each sample.
    v.set(DOWN);
    for _ in 0..6 {
        advance(&mut app, 1500);
        app.idle_from = app.now_ms();
        assert_eq!(tick(&mut app, &mut p).unwrap(), None);
    }
    assert!(!app.quick.rotated);
}

#[test]
fn the_rotate_tile_locks_auto_rotate_off() {
    let (_r, mut p, _st, mut app, _v) = rig();
    app.prefs.set(AUTO_PREF, true);
    crate::quick::update(&mut app, &mut p, crate::quick::Msg::Rotate).unwrap();
    assert!(app.quick.rotated);
    assert!(!auto_on(&app));
    crate::quick::update(&mut app, &mut p, crate::quick::Msg::AutoRotate).unwrap();
    assert!(auto_on(&app));
    assert!(app.quick.note.is_some(), "uncalibrated: told where to calibrate");
}

#[test]
fn calibrate_button_stores_prefs_and_refuses_bad_readings() {
    let (_r, mut p, _st, mut app, v) = rig();
    v.set([1.0, 2.0, 3.0]);
    calibrate_now(&mut app, &mut p);
    assert!(calib(&app).is_none());
    assert!(app.orient.note.is_some());
    v.set([0.3, -9.7, 0.5]);
    calibrate_now(&mut app, &mut p);
    assert_eq!(calib(&app), Some(Calib { axis: 1, sign: -1.0 }));
    assert_eq!(app.prefs.get_or(AXIS_PREF, 9usize), 1);
    reset_calibration(&mut app);
    assert!(calib(&app).is_none());
    p.accel = None;
    refresh(&mut app, &mut p);
    assert_eq!(app.orient.last, None);
}

#[test]
fn key_test_page_shows_keys_and_does_not_act() {
    let (_r, mut p, st, mut app, _v) = rig();
    app.screen = Screen::Setting(crate::settings::Page::KeyTest);
    crate::orient::key_test_open(&mut app);
    app.redraw(&mut p, Change::Screen).unwrap();
    let ev = |key, down, t| Event::Key { key, down, time_ms: t };
    st.borrow_mut().script.push_back(vec![ev(Key::Home, true, 5000), ev(Key::Home, false, 5050), ev(Key::Other(30), true, 5100)]);
    app.step(&mut p, None).unwrap();
    assert_eq!(app.screen, Screen::Setting(crate::settings::Page::KeyTest), "home was not acted on");
    let lines: Vec<String> = app.orient.keys.iter().map(|k| k.text()).collect();
    assert_eq!(lines[0], "code 30 (?) down, Rosie: Other(30)");
    assert_eq!(lines[2], "code 114 (VOLUMEDOWN) down, Rosie: Home");
    for i in 0..20 {
        app.orient.keys.push_front(KeyLine { code: i, key: Key::Menu, down: true });
        app.orient.keys.truncate(KEY_LINES);
    }
    assert_eq!(app.orient.keys.len(), KEY_LINES);
    crate::orient::raw_codes(&mut app).for_each(drop);
    app.screen = Screen::Root(crate::app::Tab::Home);
    crate::orient::raw_codes(&mut app).for_each(drop);
}
