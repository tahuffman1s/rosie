use super::*;
use rosie_platform::eros::input::ErosInput;
use rosie_platform::sim::{self, SimHandle};
use rosie_platform::{Input, Mods, PointerButton, PointerEv, TouchPhase};
use std::cell::RefCell;
use std::io::{BufRead, BufReader};
use std::rc::Rc;

#[derive(Default)]
struct Rec {
    touches: Vec<(TouchPhase, i32, i32)>,
    keys: Vec<u16>,
}

struct FakeInput(Rc<RefCell<Rec>>);

impl AppInput for FakeInput {
    fn touch(&mut self, phase: TouchPhase, x: i32, y: i32) -> io::Result<()> {
        self.0.borrow_mut().touches.push((phase, x, y));
        Ok(())
    }
    fn key(&mut self, code: u16) -> io::Result<()> {
        self.0.borrow_mut().keys.push(code);
        Ok(())
    }
}

fn rig(translate: bool) -> (Platform, SimHandle, Host, Rc<RefCell<Rec>>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let (mut p, st) = sim::headless_in(dir.path());
    let rec = Rc::new(RefCell::new(Rec::default()));
    let h = Host::with(Box::new(FakeInput(rec.clone())), &mut p, translate);
    (p, st, h, rec, dir)
}

fn ptr(ev: PointerEv) -> Event {
    Event::Pointer { ev, time_ms: 0 }
}

fn typed(code: u16) -> Event {
    Event::Typed { code, down: true, repeat: false, mods: Mods::default(), ch: None, time_ms: 0 }
}

/// Let the pointer's frame timer run out and show what is pending.
fn settle(h: &mut Host, p: &mut Platform) {
    std::thread::sleep(Duration::from_millis(ptr::FRAME_MS + 20));
    h.tick(p);
}

#[test]
fn click_is_a_tap_at_the_cursor_and_the_cursor_is_drawn_over_the_app() {
    let (mut p, st, mut h, rec, _d) = rig(false);
    // The app's picture: mid grey everywhere.
    st.borrow_mut().screen.fill(128);
    h.event(&mut p, ptr(PointerEv::Move { dx: 10, dy: 10 }));
    settle(&mut h, &mut p);
    let d = h.drawn.as_ref().expect("cursor drawn");
    let r = d.rect;
    let shown: Vec<u8> = (r.y..r.bottom()).flat_map(|y| (r.x..r.right()).map(move |x| (x, y))).map(|(x, y)| st.borrow().screen[(y as u32 * 825 + x as u32) as usize]).collect();
    assert!(shown.iter().any(|&v| v == 0), "the arrow's outline is on screen");
    assert!(d.under.iter().all(|&v| v == 128), "what was under it is kept");
    h.event(&mut p, ptr(PointerEv::Button { button: PointerButton::Left, down: true }));
    h.event(&mut p, ptr(PointerEv::Button { button: PointerButton::Left, down: false }));
    let t = rec.borrow().touches.clone();
    assert_eq!(t.len(), 2, "{t:?}");
    assert_eq!((t[0].0, t[1].0), (TouchPhase::Down, TouchPhase::Up));
    assert_eq!((t[0].1, t[0].2), (r.x, r.y), "at the cursor's hot spot");
    // Moving on puts the app's pixels back.
    h.event(&mut p, ptr(PointerEv::Move { dx: 400, dy: 400 }));
    settle(&mut h, &mut p);
    let old = st.borrow().screen[(r.y as u32 * 825 + r.x as u32) as usize];
    assert_eq!(old, 128);
}

#[test]
fn a_cursor_the_app_drew_over_is_left_alone() {
    let (mut p, st, mut h, _rec, _d) = rig(false);
    st.borrow_mut().screen.fill(200);
    h.event(&mut p, ptr(PointerEv::Move { dx: 10, dy: 10 }));
    settle(&mut h, &mut p);
    let r = h.drawn.as_ref().unwrap().rect;
    // The app redraws its page (white) under and around the cursor.
    st.borrow_mut().screen.fill(255);
    h.event(&mut p, ptr(PointerEv::Move { dx: 400, dy: 400 }));
    settle(&mut h, &mut p);
    let at = st.borrow().screen[(r.y as u32 * 825 + r.x as u32) as usize];
    assert_eq!(at, 255, "the stale grey under the old cursor is not put back");
}

#[test]
fn wheel_and_buttons_become_keys_every_app_knows() {
    let (mut p, _st, mut h, rec, _d) = rig(false);
    h.event(&mut p, ptr(PointerEv::Wheel { dx: 0, dy: -1 }));
    std::thread::sleep(Duration::from_millis(ptr::WHEEL_GAP_MS + 20));
    h.event(&mut p, ptr(PointerEv::Wheel { dx: 0, dy: 1 }));
    h.event(&mut p, ptr(PointerEv::Button { button: PointerButton::Middle, down: true }));
    h.event(&mut p, ptr(PointerEv::Button { button: PointerButton::Middle, down: false }));
    let keys = rec.borrow().keys.clone();
    assert!(keys.contains(&104) && keys.contains(&109), "page forward and back: {keys:?}");
    assert_eq!(keys.last(), Some(&158), "middle button = Back");
}

#[test]
fn old_apps_get_the_keyboard_translated_new_apps_read_it_themselves() {
    let (mut p, _st, mut h, rec, _d) = rig(true);
    for code in [106, 105, 104, 109, 57, 28, 1, 30] {
        h.event(&mut p, typed(code)); // Right, Left, PgUp, PgDn, Space, Enter, Esc, A
    }
    assert_eq!(rec.borrow().keys, vec![104, 109, 109, 104, 104, 28, 158], "letters have no old-protocol meaning");
    let (mut p, _st, mut h, rec, _d) = rig(false);
    h.event(&mut p, typed(106));
    assert!(rec.borrow().keys.is_empty());
}

#[test]
fn new_sdk_builds_are_told_apart_by_their_mark() {
    let d = tempfile::tempdir().unwrap();
    let new = d.path().join("new");
    let old = d.path().join("old");
    let mut bytes = vec![0u8; 5000];
    bytes.extend_from_slice(rosie_app::SDK_INPUT_MARK);
    bytes.extend_from_slice(&[0; 100]);
    std::fs::write(&new, &bytes).unwrap();
    std::fs::write(&old, vec![7u8; 5000]).unwrap();
    assert!(reads_keyboard(&new));
    assert!(!reads_keyboard(&old));
    assert!(!reads_keyboard(&d.path().join("missing")));
}

// ---------------------------------------------------------------- end to end, real process

const CHILD_ENV: &str = "ROSIE_TEST_APP_INPUT_DIR";

/// Not a test on its own: the "app" of `app_process_gets_mouse_and_keys`, run as a separate
/// process. Opens the input directory the way every app does (the SDK's eros input) and
/// prints what it receives.
#[test]
fn app_process_child() {
    let Ok(dir) = std::env::var(CHILD_ENV) else { return };
    let mut input = ErosInput::open_dir(Path::new(&dir), "").unwrap();
    println!("ready");
    let end = Instant::now() + Duration::from_secs(10);
    let mut seen = 0;
    while Instant::now() < end && seen < 4 {
        for ev in input.poll(Some(Duration::from_millis(100))).unwrap() {
            match ev {
                Event::Touch { phase, x, y, .. } => println!("touch {phase:?} {x} {y}"),
                Event::Key { key, down: true, .. } => println!("key {key:?}"),
                _ => continue,
            }
            seen += 1;
        }
    }
}

/// The bug the owner found: the mouse did nothing in apps. Rosie's translation, the bridge
/// node and a separate app process reading its input devices, as on the device.
#[test]
fn app_process_gets_mouse_and_keys() {
    let d = tempfile::tempdir().unwrap();
    // The touch panel stand-in (a FIFO we keep open so it never ends).
    let panel = d.path().join("event0");
    assert!(std::process::Command::new("mkfifo").arg(&panel).status().unwrap().success());
    let _panel_w = std::fs::OpenOptions::new().read(true).write(true).open(&panel).unwrap();
    // Rosie: its own input and the app's bridge; its own input must not take the bridge.
    let mut own = ErosInput::open_dir(d.path(), "").unwrap();
    let (mut p, st) = sim::headless_in(d.path());
    st.borrow_mut().screen.fill(128);
    let bridge = own.app_input().unwrap().expect("bridge");
    let mut h = Host::with(bridge, &mut p, true);
    // The app starts after the bridge exists, as `run_child` does it.
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "apps::host::tests::app_process_child", "--nocapture", "--test-threads=1"])
        .env(CHILD_ENV, d.path())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    // libtest prints "test <name> ... " on the same line first.
    while !line.contains("ready") {
        line.clear();
        assert!(out.read_line(&mut line).unwrap() > 0, "child ended early");
    }
    h.event(&mut p, ptr(PointerEv::Move { dx: 100, dy: 100 }));
    settle(&mut h, &mut p);
    let r = h.drawn.as_ref().expect("cursor drawn").rect;
    h.event(&mut p, ptr(PointerEv::Button { button: PointerButton::Left, down: true }));
    h.event(&mut p, ptr(PointerEv::Button { button: PointerButton::Left, down: false }));
    h.event(&mut p, ptr(PointerEv::Wheel { dx: 0, dy: -1 }));
    h.event(&mut p, typed(1)); // Esc, translated for an old app
    let mut got = Vec::new();
    while got.len() < 4 {
        line.clear();
        if out.read_line(&mut line).unwrap() == 0 {
            break;
        }
        if line.starts_with("touch") || line.starts_with("key") {
            got.push(line.trim().to_string());
        }
    }
    let _ = child.wait();
    assert_eq!(
        got,
        vec![format!("touch Down {} {}", r.x, r.y), format!("touch Up {} {}", r.x, r.y), "key PageForward".to_string(), "key Back".to_string()]
    );
    // Rosie's own input never read the bridge.
    assert!(own.poll(Some(Duration::ZERO)).unwrap().iter().all(|e| !matches!(e, Event::Touch { .. } | Event::Key { .. })));
    h.finish(&mut p);
}

fn finger(phase: TouchPhase, x: i32, y: i32, t: u64) -> Event {
    Event::Touch { id: 1, phase, x, y, time_ms: t }
}

#[test]
fn a_swipe_from_the_top_or_a_tap_on_the_status_bar_asks_for_the_quick_settings() {
    let (mut p, _st, mut h, rec, _d) = rig(false);
    let mut go = |h: &mut Host, evs: &[Event]| evs.iter().fold(false, |q, e| q | h.event(&mut p, *e));
    // Swipe down from the top edge.
    assert!(go(&mut h, &[finger(TouchPhase::Down, 400, 20, 1000), finger(TouchPhase::Move, 400, 200, 1030), finger(TouchPhase::Up, 400, 400, 1060)]));
    h.resume();
    // The same swipe from the middle of the screen is the app's.
    assert!(!go(&mut h, &[finger(TouchPhase::Down, 400, 500, 2000), finger(TouchPhase::Move, 400, 700, 2030), finger(TouchPhase::Up, 400, 900, 2060)]));
    // A tap on the status bar; a tap below it is the app's.
    assert!(go(&mut h, &[finger(TouchPhase::Down, 412, 20, 3000), finger(TouchPhase::Up, 412, 20, 3080)]));
    assert!(!go(&mut h, &[finger(TouchPhase::Down, 412, 300, 4000), finger(TouchPhase::Up, 412, 300, 4080)]));
    // Fingers are never passed on: the app reads the touch screen itself.
    assert!(rec.borrow().touches.is_empty());
}
