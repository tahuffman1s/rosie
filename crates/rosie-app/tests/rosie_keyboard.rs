//! An app under a Rosie that owns the keyboard: the `keyboard` widget only keeps the room,
//! the app asks through `ROSIE_KEYBOARD` and takes the keys Rosie sends.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use rosie_app::rosie_platform::sim::headless_in;
use rosie_app::rosie_platform::{Event, SoftKey, TouchPhase};
use rosie_app::rosie_ui::refresh::Change;
use rosie_app::rosie_ui::widget::*;
use rosie_app::{run_with, AppEnv, Ctx, Flow, RosieApp};

#[derive(Clone)]
enum Msg {
    Key(KeyPress),
    Open,
}

struct App {
    text: Rc<RefCell<String>>,
    kb: KeyboardState,
    open: bool,
}

impl RosieApp for App {
    type Msg = Msg;
    fn view(&mut self, _: &Ctx) -> El<Msg> {
        let mut col = column(vec![primary("Open", Msg::Open).el()]).spacer();
        if self.open {
            col = col.push(keyboard(self.kb, Msg::Key).cursor_keys(true).enter_label("Go").el());
        }
        col.el()
    }
    fn update(&mut self, m: Msg, _: &mut Ctx) -> Flow {
        match m {
            Msg::Open => self.open = true,
            Msg::Key(k) => {
                let mut t = self.text.borrow_mut();
                if matches!(self.kb.apply(k, &mut t), Some(KeyPress::Hide | KeyPress::Enter)) {
                    self.open = false;
                }
            }
        }
        Flow::Redraw(Change::Content)
    }
}

const W: usize = 825;
const TOP: usize = 1200 - KEYBOARD_H as usize;

fn tap(x: i32, y: i32, t: u64) -> Vec<Vec<Event>> {
    let e = |phase, time_ms| vec![Event::Touch { id: 0, phase, x, y, time_ms }];
    vec![e(TouchPhase::Down, t), e(TouchPhase::Up, t + 60)]
}

/// Runs the app with these events; returns what it typed, what it asked, and the screen.
fn run(open: bool, with_rosie: bool, script: Vec<Vec<Event>>) -> (String, String, Vec<u8>) {
    let root = tempfile::tempdir().unwrap();
    let ask = root.path().join("ask");
    std::fs::write(&ask, "").unwrap();
    let mut env = AppEnv::from_lookup(|_| None);
    env.keyboard = with_rosie.then(|| ask.clone());
    let (p, h) = headless_in(root.path());
    // What is on the panel before the app draws: Rosie's keyboard would be there.
    h.borrow_mut().screen.fill(100);
    h.borrow_mut().script = VecDeque::from(script);
    let text = Rc::new(RefCell::new(String::new()));
    run_with(App { text: text.clone(), kb: KeyboardState::default(), open }, p, env).unwrap();
    let typed = text.borrow().clone();
    let screen = h.borrow().screen.clone();
    (typed, std::fs::read_to_string(&ask).unwrap(), screen)
}

#[test]
fn the_app_asks_for_the_keyboard_leaves_its_rows_alone_and_takes_rosies_keys() {
    let mut s = tap(40, TOP as i32 + 120, 1000); // on the band: Rosie's, not a key of ours
    for (i, k) in [SoftKey::Char('H'), SoftKey::Char('i'), SoftKey::Char(' '), SoftKey::Char('x'), SoftKey::Backspace].into_iter().enumerate() {
        s.push(vec![k.event(2000 + i as u64 * 100)]);
    }
    let (typed, asked, screen) = run(true, true, s);
    assert_eq!(typed, "Hi ");
    assert_eq!(asked, format!("show {TOP} 1 Go\n"));
    assert!(screen[(TOP - 1) * W..TOP * W].iter().all(|&v| v == 255), "the app drew its own part, down to the keyboard");
    assert!(screen[TOP * W..].iter().all(|&v| v == 100), "and nothing in the keyboard's rows");
}

#[test]
fn putting_the_keyboard_away_gives_the_rows_back() {
    let mut s = tap(400, 30, 1000); // Open
    s.push(vec![SoftKey::Char('a').event(2000)]);
    s.push(vec![SoftKey::Hide.event(2100)]);
    s.push(vec![SoftKey::Char('b').event(2200)]); // no keyboard: goes nowhere
    let (typed, asked, screen) = run(false, true, s);
    assert_eq!(typed, "a");
    assert_eq!(asked, format!("show {TOP} 1 Go\nhide\n"));
    assert!(screen[TOP * W..].iter().all(|&v| v == 255), "the rows are the app's again, drawn anew");
}

#[test]
fn without_rosies_keyboard_the_widget_draws_and_types_itself() {
    // 'q': first key of the second row.
    let (typed, asked, screen) = run(true, false, tap(40, TOP as i32 + 8 + 78 + 36, 1000));
    assert_eq!(typed, "q");
    assert_eq!(asked, "");
    assert!(screen[TOP * W..].iter().any(|&v| v < 255 && v != 100), "keys are drawn");
}
