//! Drives the app through scripted touch and key events on the simulated panel.
use crate::app::{App, Msg, Screen, Tab, View};
use rosie_platform::sim::{self, SimHandle};
use rosie_platform::{Event, Key, Platform, Rect, TouchPhase, Waveform};
use rosie_ui::refresh::Change;

struct Rig {
    p: Platform,
    st: SimHandle,
    app: App,
    t: u64,
}

fn touch(phase: TouchPhase, x: i32, y: i32, t: u64) -> Event {
    Event::Touch { id: 1, phase, x, y, time_ms: t }
}

impl Rig {
    fn new() -> Rig {
        let (mut p, st) = sim::headless();
        let mut app = App::new(&p, true);
        app.redraw(&mut p, Change::Screen).unwrap();
        Rig { p, st, app, t: 1000 }
    }
    fn run(&mut self) {
        while self.app.step(&mut self.p, None).unwrap() {}
    }
    fn down(&mut self, x: i32, y: i32) {
        self.t += 300;
        self.st.borrow_mut().script.push_back(vec![touch(TouchPhase::Down, x, y, self.t)]);
        self.app.step(&mut self.p, None).unwrap();
    }
    fn up(&mut self, x: i32, y: i32) {
        self.t += 80;
        self.st.borrow_mut().script.push_back(vec![touch(TouchPhase::Up, x, y, self.t)]);
        self.app.step(&mut self.p, None).unwrap();
    }
    fn tap(&mut self, x: i32, y: i32) {
        self.down(x, y);
        self.up(x, y);
    }
    fn swipe_left(&mut self) {
        self.t += 300;
        let t = self.t;
        let mut s = self.st.borrow_mut();
        s.script.push_back(vec![touch(TouchPhase::Down, 650, 600, t)]);
        s.script.push_back(vec![touch(TouchPhase::Move, 500, 600, t + 30)]);
        s.script.push_back(vec![touch(TouchPhase::Up, 300, 600, t + 60)]);
        drop(s);
        self.run();
    }
    fn key(&mut self, key: Key) {
        self.t += 300;
        self.st.borrow_mut().script.push_back(vec![Event::Key { key, down: true, time_ms: self.t }]);
        self.run();
    }
    fn refreshes(&self) -> usize {
        self.st.borrow().refreshes.len()
    }
    fn last(&self) -> rosie_platform::Refresh {
        *self.st.borrow().refreshes.last().unwrap()
    }
    /// Press rect of the first control (scanning the screen) that sends `want`.
    fn find(&self, want: &Msg) -> Rect {
        for y in (0..1200).step_by(3) {
            for x in (0..825).step_by(3) {
                if let Some((m, r)) = self.app.hit(x, y) {
                    // Skip wide targets (a slider track also sends in-between values).
                    if &m == want && r.w <= 120 || &m == want && !matches!(m, Msg::Brightness(_)) {
                        return r;
                    }
                }
            }
        }
        panic!("no control sends {want:?}");
    }
    fn tap_msg(&mut self, want: &Msg) {
        let r = self.find(want);
        self.tap(r.x + r.w as i32 / 2, r.y + r.h as i32 / 2);
    }
}

const FULL: Rect = Rect::new(0, 0, 825, 1200);

fn is_full_grey(r: &rosie_platform::Refresh) -> bool {
    r.rect == FULL && matches!(r.waveform, Waveform::Gl16 | Waveform::Gc16)
}

#[test]
fn flow() {
    let mut r = Rig::new();
    // Start: Home, whole screen GL16.
    let first = r.st.borrow().refreshes[0];
    assert_eq!((first.rect, first.waveform, first.full), (FULL, Waveform::Gl16, false));
    assert_eq!(r.app.screen, Screen::Root(Tab::Home));
    assert!(r.st.borrow().screen.iter().any(|&v| v == 0), "something was drawn");

    // Library tab.
    r.tap(412, 1150);
    assert_eq!(r.app.screen, Screen::Root(Tab::Library));
    assert_eq!(r.app.view, View::Grid);
    assert!(is_full_grey(&r.last()));

    // Swipe left: page 2.
    assert_eq!(r.app.page, 0);
    let n = r.refreshes();
    r.swipe_left();
    assert_eq!(r.app.page, 1);
    assert!(r.refreshes() > n);

    // Page keys.
    r.key(Key::PageBack);
    assert_eq!(r.app.page, 0);
    r.key(Key::PageForward);
    assert_eq!(r.app.page, 1);
    r.key(Key::PageBack);

    // A cover opens Details; Back returns to the Library.
    r.tap(100, 400);
    assert!(matches!(r.app.screen, Screen::Details(_)), "{:?}", r.app.screen);
    r.key(Key::Back);
    assert_eq!(r.app.screen, Screen::Root(Tab::Library));

    // Home and Menu keys.
    r.key(Key::Menu);
    assert_eq!(r.app.screen, Screen::Root(Tab::Settings));
    r.key(Key::Home);
    assert_eq!(r.app.screen, Screen::Root(Tab::Home));
}

#[test]
fn pressed_feedback_comes_first() {
    let mut r = Rig::new();
    let id = r.app.lib.current().unwrap().id;
    let btn = r.find(&Msg::Read(id));
    let n = r.refreshes();
    r.down(btn.x + 20, btn.y + 20);
    assert_eq!(r.refreshes(), n + 1);
    let a2 = r.last();
    assert_eq!((a2.rect, a2.waveform), (btn, Waveform::A2));
    // The button is inverted on the panel.
    let px = r.st.borrow().screen[((btn.y + 20) as u32 * 825 + btn.x as u32 + 4) as usize];
    assert_eq!(px, 255, "primary button (black) shows inverted");
    assert_eq!(r.app.screen, Screen::Root(Tab::Home));
    r.up(btn.x + 20, btn.y + 20);
    assert_eq!(r.app.screen, Screen::Reader(id));
    assert!(r.refreshes() > n + 1);
    // Leaving the book is a full GC16.
    r.key(Key::Back);
    assert_eq!(r.last().waveform, Waveform::Gc16);
    assert_eq!(r.app.screen, Screen::Root(Tab::Home));
}

#[test]
fn cancelled_press_is_restored() {
    let mut r = Rig::new();
    let id = r.app.lib.current().unwrap().id;
    let btn = r.find(&Msg::Read(id));
    let before = r.st.borrow().screen.clone();
    r.down(btn.x + 20, btn.y + 20);
    assert_ne!(r.st.borrow().screen, before);
    // Slide away, then lift: swipe-like move cancels the tap.
    r.t += 50;
    let t = r.t;
    r.st.borrow_mut().script.push_back(vec![touch(TouchPhase::Move, btn.x + 20, btn.y + 120, t)]);
    r.st.borrow_mut().script.push_back(vec![touch(TouchPhase::Up, btn.x + 20, btn.y + 120, t + 20)]);
    r.run();
    assert_eq!(r.st.borrow().screen, before);
    assert_eq!(r.app.screen, Screen::Root(Tab::Home));
}

#[test]
fn settings_slider_and_toggle() {
    let mut r = Rig::new();
    r.tap(700, 1150);
    assert_eq!(r.app.screen, Screen::Root(Tab::Settings));
    assert_eq!(r.app.brightness, 60);
    let n = r.refreshes();
    r.tap_msg(&Msg::Brightness(65));
    assert_eq!(r.app.brightness, 65);
    assert!(r.refreshes() > n);
    let last = r.last();
    assert_ne!(last.rect, FULL, "a slider step is a partial refresh");
    assert!(r.st.borrow().refreshes[n..].iter().all(|x| x.rect != FULL));

    assert!(r.app.light_on);
    r.tap_msg(&Msg::ToggleLight);
    assert!(!r.app.light_on);
    assert_eq!(r.app.brightness, 65, "slider value is kept while the light is off");
    r.tap_msg(&Msg::ToggleLight);
    assert!(r.app.light_on);

    // Refresh interval cycles 8 -> 16 -> never -> 4 -> 8.
    assert_eq!(r.app.full_every(), 8);
    r.tap_msg(&Msg::CycleFull);
    assert_eq!(r.app.full_every(), 16);
}

#[test]
fn library_sort_sheet_and_mark_finished() {
    let mut r = Rig::new();
    r.tap(412, 1150);
    r.tap_msg(&Msg::OpenSort);
    assert!(r.app.sort_open);
    r.tap_msg(&Msg::SetSort(crate::mock::Sort::Title));
    assert!(!r.app.sort_open);
    assert_eq!(r.app.sort, crate::mock::Sort::Title);
    // Tapping outside closes without a selection.
    r.tap_msg(&Msg::OpenSort);
    r.tap(400, 150);
    assert!(!r.app.sort_open);
    assert_eq!(r.app.sort, crate::mock::Sort::Title);

    // Details: mark as finished toggles.
    r.tap(100, 400);
    let Screen::Details(id) = r.app.screen.clone() else { panic!("{:?}", r.app.screen) };
    r.tap_msg(&Msg::ToggleFinished(id));
    assert_eq!(r.app.status.get(&id), Some(&crate::mock::Status::Finished));
}

#[test]
fn every_tenth_screen_change_is_gc16() {
    let mut r = Rig::new();
    // The first screen was number 1.
    let mut screens = 1;
    for i in 0..22 {
        let tab = if i % 2 == 0 { Tab::Library } else { Tab::Home };
        let n = r.refreshes();
        r.app.update(Msg::Tab(tab));
        r.app.redraw(&mut r.p, Change::Screen).unwrap();
        screens += 1;
        assert_eq!(r.refreshes(), n + 1);
        let got = r.last();
        if screens % 10 == 0 {
            assert_eq!((got.waveform, got.full), (Waveform::Gc16, true), "screen {screens}");
        } else {
            assert_eq!((got.waveform, got.full), (Waveform::Gl16, false), "screen {screens}");
        }
    }
}

#[test]
fn long_press_with_virtual_time() {
    let mut r = Rig::new();
    r.tap(412, 1150);
    // Finger stays down; the script ends; the long press fires from the timer.
    r.t += 300;
    let t = r.t;
    r.st.borrow_mut().script.push_back(vec![touch(TouchPhase::Down, 100, 400, t)]);
    r.run();
    assert!(matches!(r.app.screen, Screen::Details(_)), "{:?}", r.app.screen);
}
