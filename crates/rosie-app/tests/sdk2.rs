//! Open in reader, key edges, the sim's virtual clock, text measurement.
use rosie_app::env::REQUEST;
use rosie_app::rosie_platform::sim::headless_in;
use rosie_app::rosie_platform::{Event, Key};
use rosie_app::rosie_ui::refresh::Change;
use rosie_app::rosie_ui::theme::*;
use rosie_app::rosie_ui::widget::*;
use rosie_app::{parse_script, run_with, AppEnv, Ctx, Flow, RosieApp};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

#[derive(Clone, Debug)]
enum Msg {
    Open,
    Tick,
    Key(Key, bool),
    Swallow,
}

#[derive(Default)]
struct Log {
    ticks: Vec<u64>,
    keys: Vec<(Key, bool, u64)>,
    taps: u32,
}

struct App {
    log: Rc<RefCell<Log>>,
    every: Option<Duration>,
    raw_keys: bool,
}

impl RosieApp for App {
    type Msg = Msg;
    fn view(&mut self, _: &Ctx) -> El<Msg> {
        column(vec![primary("Open", Msg::Open).el()]).padding(Insets::xy(MARGIN, XXL)).el()
    }
    fn update(&mut self, m: Msg, cx: &mut Ctx) -> Flow {
        match m {
            Msg::Open => {
                self.log.borrow_mut().taps += 1;
                cx.open_in_reader("/mnt/ext1/Books/a \"b\".epub")
            }
            Msg::Tick => Flow::Stay,
            Msg::Key(k, d) => {
                let _ = (k, d);
                Flow::Stay
            }
            Msg::Swallow => Flow::Stay,
        }
    }
    fn key_event(&mut self, key: Key, down: bool, time_ms: u64, cx: &mut Ctx) -> Option<Msg> {
        self.log.borrow_mut().keys.push((key, down, time_ms));
        if self.raw_keys {
            return Some(Msg::Swallow);
        }
        if down {
            self.key(key, cx)
        } else {
            None
        }
    }
    fn tick(&mut self, _: &mut Ctx) -> Option<Msg> {
        let n = self.log.borrow().ticks.len() as u64;
        self.log.borrow_mut().ticks.push(n);
        Some(Msg::Tick)
    }
    fn tick_every(&self) -> Option<Duration> {
        self.every
    }
}

fn run(script: &str, every: Option<Duration>, raw_keys: bool, env: AppEnv) -> (i32, Rc<RefCell<Log>>) {
    let root = tempfile::tempdir().unwrap();
    let (p, h) = headless_in(root.path());
    h.borrow_mut().script = parse_script(script).unwrap();
    let log = Rc::new(RefCell::new(Log::default()));
    let code = run_with(App { log: log.clone(), every, raw_keys }, p, env).unwrap();
    (code, log)
}

fn env_in(data: &std::path::Path) -> AppEnv {
    let d = data.to_string_lossy().into_owned();
    AppEnv::from_lookup(move |k| (k == "ROSIE_APP_DATA").then(|| d.clone()))
}

/// Where the "Open" button is: the first control below the padding.
const OPEN: &str = "tap 400 66";

#[test]
fn open_in_reader_writes_the_request_and_exits_zero() {
    let dir = tempfile::tempdir().unwrap();
    let env = env_in(dir.path());
    assert!(env.to_vars().iter().any(|(k, v)| *k == REQUEST && v.ends_with("request.toml")));
    let (code, log) = run(OPEN, None, false, env.clone());
    assert_eq!(log.borrow().taps, 1, "the button was hit");
    assert_eq!(code, 0);
    let text = std::fs::read_to_string(dir.path().join("request.toml")).unwrap();
    assert_eq!(text, "open = \"/mnt/ext1/Books/a \\\"b\\\".epub\"\n");
    // It is valid TOML with the path intact.
    let v: toml::Table = text.parse().unwrap();
    assert_eq!(v["open"].as_str(), Some("/mnt/ext1/Books/a \"b\".epub"));
}

#[test]
fn wait_does_not_end_the_run_and_the_clock_ticks() {
    let (code, log) = run("wait 5500\nkey back\nwait 2000", Some(Duration::from_secs(1)), false, AppEnv::from_lookup(|_| None));
    assert_eq!(code, 0);
    // Virtual time: 1000 -> 6500 (5 ticks), key at 6500..6550, then 8700 (2 more).
    let n = log.borrow().ticks.len();
    assert_eq!(n, 7, "ticks {n}");
    assert_eq!(log.borrow().keys.len(), 2, "the key after a wait is still delivered");
}

#[test]
fn a_tap_after_a_wait_still_lands() {
    let dir = tempfile::tempdir().unwrap();
    let (code, log) = run(&format!("wait 300\n{OPEN}"), None, false, env_in(dir.path()));
    assert_eq!((code, log.borrow().taps), (0, 1));
    assert!(dir.path().join("request.toml").exists());
}

#[test]
fn ticks_follow_the_script_clock_between_steps() {
    // Two taps on nothing 200 ms apart each, then waits: ticks only count whole intervals.
    let (_, log) = run("tap 5 700\ntap 5 700\nwait 1000", Some(Duration::from_millis(500)), false, AppEnv::from_lookup(|_| None));
    // Script time: 1000 start, taps end at 1260/1460 (events), wait ends at 2400+... compute: 1000+200+200=1400, +1000.
    let n = log.borrow().ticks.len();
    assert!((2..=3).contains(&n), "ticks {n}");
}

#[test]
fn no_tick_without_tick_every() {
    let (_, log) = run("wait 10000", None, false, AppEnv::from_lookup(|_| None));
    assert!(log.borrow().ticks.is_empty());
}

#[test]
fn key_edges_reach_key_event_and_home_acts_on_down_only() {
    let (code, log) = run("key back\nkey home\nwait 100", None, false, AppEnv::from_lookup(|_| None));
    assert_eq!(code, 0);
    let keys = log.borrow().keys.clone();
    assert_eq!(keys.iter().map(|k| (k.0, k.1)).collect::<Vec<_>>(), [(Key::Back, true), (Key::Back, false), (Key::Home, true)], "the run ended at Home down: {keys:?}");
    assert!(keys[1].2 > keys[0].2, "times are passed on");
    // Returning a message for Home on the down edge keeps the app running.
    let (_, log) = run("key home\nkey back", None, true, AppEnv::from_lookup(|_| None));
    assert_eq!(log.borrow().keys.len(), 4, "{:?}", log.borrow().keys);
}

#[test]
fn text_can_be_measured_from_ctx() {
    struct M(Rc<RefCell<Vec<(u32, u32, usize)>>>);
    impl RosieApp for M {
        type Msg = ();
        fn view(&mut self, cx: &Ctx) -> El<()> {
            assert!(cx.text().scale() > 0.0);
            spacer_el()
        }
        fn update(&mut self, _: (), _: &mut Ctx) -> Flow {
            Flow::Redraw(Change::Content)
        }
        fn tick(&mut self, cx: &mut Ctx) -> Option<()> {
            let t = cx.text_mut();
            let one = t.measure_lines("Hello wrapped world", &BODY, None, None);
            let wrapped = t.measure_lines("Hello wrapped world", &BODY, Some(120), None);
            self.0.borrow_mut().extend([one, wrapped]);
            None
        }
        fn tick_every(&self) -> Option<Duration> {
            Some(Duration::from_millis(100))
        }
    }
    let root = tempfile::tempdir().unwrap();
    let (p, h) = headless_in(root.path());
    h.borrow_mut().script = parse_script("wait 150").unwrap();
    let out = Rc::new(RefCell::new(vec![]));
    run_with(M(out.clone()), p, AppEnv::from_lookup(|_| None)).unwrap();
    let v = out.borrow().clone();
    assert!(v.len() >= 2);
    assert_eq!(v[0].2, 1);
    assert!(v[1].2 >= 2 && v[1].0 <= 120 && v[1].1 > v[0].1, "{v:?}");
}

#[test]
fn events_type_is_unchanged() {
    // The old trait still compiles: an app that only implements `key`.
    struct Old;
    impl RosieApp for Old {
        type Msg = ();
        fn view(&mut self, _: &Ctx) -> El<()> {
            spacer_el()
        }
        fn update(&mut self, _: (), _: &mut Ctx) -> Flow {
            Flow::Exit(7)
        }
        fn key(&mut self, k: Key, _: &mut Ctx) -> Option<()> {
            (k == Key::Enter).then_some(())
        }
    }
    let root = tempfile::tempdir().unwrap();
    let (p, h) = headless_in(root.path());
    h.borrow_mut().script = vec![vec![Event::Key { key: Key::Enter, down: false, time_ms: 1000 }], vec![Event::Key { key: Key::Enter, down: true, time_ms: 1100 }]].into();
    assert_eq!(run_with(Old, p, AppEnv::from_lookup(|_| None)).unwrap(), 7, "up edge ignored, down edge delivered");
}

#[test]
fn the_open_target_travels_in_the_environment() {
    let plain = AppEnv::from_lookup(|_| None);
    assert_eq!(plain.open, None);
    assert!(!plain.to_vars().iter().any(|(k, _)| *k == "ROSIE_OPEN"));
    let started = AppEnv::from_lookup(|k| (k == "ROSIE_OPEN").then(|| "https://example.org/a b".to_string()));
    assert_eq!(started.open.as_deref(), Some("https://example.org/a b"));
    assert!(started.to_vars().contains(&("ROSIE_OPEN", "https://example.org/a b".to_string())));
}

#[test]
fn roles_in_app_toml_are_optional_and_unknown_ones_are_kept() {
    use rosie_app::manifest::Manifest;
    let base = "id = \"dev.test.x\"\nname = \"X\"\nversion = \"1.0.0\"\nexec = \"bin/x\"\n";
    assert!(Manifest::parse(base).unwrap().roles.is_empty());
    let m = Manifest::parse(&format!("{base}roles = [\"reader\", \"hologram\"]\n")).unwrap();
    assert_eq!(m.roles, ["reader", "hologram"]);
}
