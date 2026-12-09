use rosie_app::rosie_platform::sim::headless_in;
use rosie_app::rosie_platform::{Event, Key, TouchPhase};
use rosie_app::rosie_ui::icons::Icon;
use rosie_app::rosie_ui::refresh::Change;
use rosie_app::rosie_ui::theme::*;
use rosie_app::rosie_ui::widget::*;
use rosie_app::{app_frame, run_with, AppEnv, Ctx, Flow, RosieApp};
use std::cell::Cell;
use std::rc::Rc;

#[derive(Clone)]
enum Msg {
    Inc,
    Dec,
    Close,
}

struct Hello {
    count: Rc<Cell<i32>>,
}

impl RosieApp for Hello {
    type Msg = Msg;
    fn view(&mut self, cx: &Ctx) -> El<Msg> {
        let body = column(vec![
            label(format!("Count: {}", self.count.get()), HEADLINE).center().el(),
            row(vec![]).gap(L).flex(1, secondary("", Msg::Dec).icon(Icon::Minus).el()).flex(1, primary("", Msg::Inc).icon(Icon::Plus).el()).el(),
            quiet("Close", Msg::Close).el(),
        ])
        .gap(XL)
        .padding(Insets::xy(MARGIN, XXL));
        app_frame(cx, "Hello", Msg::Close, body.el())
    }
    fn update(&mut self, m: Msg, _: &mut Ctx) -> Flow {
        match m {
            Msg::Inc => self.count.set(self.count.get() + 1),
            Msg::Dec => self.count.set(self.count.get() - 1),
            Msg::Close => return Flow::Exit(3),
        }
        Flow::Redraw(Change::Content)
    }
}

fn tap(x: i32, y: i32, t: u64) -> Vec<Vec<Event>> {
    let e = |phase, time_ms| vec![Event::Touch { id: 0, phase, x, y, time_ms }];
    vec![e(TouchPhase::Down, t), e(TouchPhase::Up, t + 50)]
}

fn env() -> AppEnv {
    AppEnv::from_lookup(|_| None)
}

/// Where the hello app's buttons are: found by running it once and looking.
fn run_script(script: Vec<Vec<Event>>) -> (i32, i32, rosie_app::rosie_platform::sim::SimHandle) {
    let root = tempfile::tempdir().unwrap();
    let (p, h) = headless_in(root.path());
    h.borrow_mut().script = script.into();
    let count = Rc::new(Cell::new(0));
    let code = run_with(Hello { count: count.clone() }, p, env()).unwrap();
    (code, count.get(), h)
}

#[test]
fn taps_change_the_count_and_home_exits_with_zero() {
    // The "+" button is the right half of the row below the label.
    let mut script = Vec::new();
    for i in 0..3 {
        script.extend(tap(600, 270, 1000 + i * 300));
    }
    script.extend(tap(200, 270, 3000));
    script.push(vec![Event::Key { key: Key::Home, down: true, time_ms: 4000 }]);
    let (code, count, h) = run_script(script);
    assert_eq!(code, 0);
    assert_eq!(count, 2, "three plus, one minus");
    assert!(h.borrow().refreshes.len() > 1);

    let target = std::path::PathBuf::from(std::env::var("CARGO_TARGET_DIR").unwrap_or_else(|_| "target".into()));
    let target = if target.is_absolute() { target } else { std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(target) };
    let out = target.join("screens");
    std::fs::create_dir_all(&out).unwrap();
    h.borrow().save_png(&out.join("app-hello.png")).unwrap();
}

#[test]
fn close_button_exits_with_the_apps_code() {
    // The X button in the header, left side, below the 40 px status bar.
    let (code, count, _) = run_script(tap(60, 76, 1000));
    assert_eq!((code, count), (3, 0));
}

#[test]
fn script_end_leaves_a_sim_run_with_zero() {
    assert_eq!(run_script(vec![]).0, 0);
}

#[test]
fn power_key_suspends_then_redraws_full() {
    let root = tempfile::tempdir().unwrap();
    let (p, h) = headless_in(root.path());
    h.borrow_mut().script = vec![vec![Event::Key { key: Key::Power, down: true, time_ms: 1000 }]].into();
    run_with(Hello { count: Rc::new(Cell::new(0)) }, p, env()).unwrap();
    let s = h.borrow();
    assert!(s.power_log.iter().any(|l| l == "suspend"), "{:?}", s.power_log);
    assert!(s.refreshes.last().unwrap().full);
}
