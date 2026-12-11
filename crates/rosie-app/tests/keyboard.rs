use rosie_app::rosie_platform::sim::headless_in;
use rosie_app::rosie_platform::{Event, Key, PointerButton, PointerEv};
use rosie_app::rosie_ui::refresh::Change;
use rosie_app::rosie_ui::widget::*;
use rosie_app::{parse_script, run_with, AppEnv, Ctx, Flow, RosieApp, TypedKey};
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone)]
enum Msg {
    Typed(TypedKey),
    Key(Key),
    Devices(u8, u8),
}

#[derive(Default)]
struct Log {
    typed: Vec<TypedKey>,
    keys: Vec<Key>,
    devices: Vec<(u8, u8, bool)>,
}

struct Plain(Rc<RefCell<Log>>);
impl RosieApp for Plain {
    type Msg = Msg;
    fn view(&mut self, _cx: &Ctx) -> El<Msg> {
        column(vec![]).el()
    }
    fn update(&mut self, m: Msg, _: &mut Ctx) -> Flow {
        if let Msg::Key(k) = m {
            self.0.borrow_mut().keys.push(k);
        }
        Flow::Stay
    }
    // An old app: only `key`.
    fn key(&mut self, key: Key, _: &mut Ctx) -> Option<Msg> {
        Some(Msg::Key(key))
    }
}

struct Typing(Rc<RefCell<Log>>);
impl RosieApp for Typing {
    type Msg = Msg;
    fn view(&mut self, _cx: &Ctx) -> El<Msg> {
        column(vec![]).el()
    }
    fn update(&mut self, m: Msg, cx: &mut Ctx) -> Flow {
        match m {
            Msg::Typed(k) => self.0.borrow_mut().typed.push(k),
            Msg::Devices(k, p) => self.0.borrow_mut().devices.push((k, p, cx.has_keyboard())),
            Msg::Key(_) => {}
        }
        Flow::Redraw(Change::Content)
    }
    fn typed(&mut self, key: TypedKey, _: &mut Ctx) -> Option<Msg> {
        Some(Msg::Typed(key))
    }
    fn devices_changed(&mut self, k: u8, p: u8, _: &mut Ctx) -> Option<Msg> {
        Some(Msg::Devices(k, p))
    }
}

fn run<A: RosieApp>(app: A, script: &str) -> i32 {
    let root = tempfile::tempdir().unwrap();
    let (p, h) = headless_in(root.path());
    h.borrow_mut().script = parse_script(script).unwrap();
    run_with(app, p, AppEnv::from_lookup(|_| None)).unwrap()
}

#[test]
fn script_typed_events() {
    let s = parse_script("typed 30 a\ntyped 30 A shift\ntyped 46 - ctrl up\ntyped 14 - repeat\ntyped 57 space\n").unwrap();
    let evs: Vec<Event> = s.into_iter().flatten().collect();
    assert_eq!(evs.len(), 2 + 2 + 1 + 1 + 2);
    let Event::Typed { code, down, repeat, mods, ch, .. } = evs[2] else { panic!() };
    assert_eq!((code, down, repeat, mods.shift, ch), (30, true, false, true, Some('A')));
    let Event::Typed { down, mods, ch, .. } = evs[4] else { panic!() };
    assert!(!down && mods.ctrl && ch.is_none());
    let Event::Typed { down, repeat, .. } = evs[5] else { panic!() };
    assert!(down && repeat);
    let Event::Typed { ch, .. } = evs[6] else { panic!() };
    assert_eq!(ch, Some(' '));
}

#[test]
fn script_devices_and_pointer() {
    let s = parse_script("devices 1 2\npointer move 3 -4\npointer button right down\npointer wheel -1\n").unwrap();
    let evs: Vec<Event> = s.into_iter().flatten().collect();
    assert!(matches!(evs[0], Event::Devices { keyboards: 1, pointers: 2, .. }));
    assert!(matches!(evs[1], Event::Pointer { ev: PointerEv::Move { dx: 3, dy: -4 }, .. }));
    assert!(matches!(evs[2], Event::Pointer { ev: PointerEv::Button { button: PointerButton::Right, down: true }, .. }));
    assert!(matches!(evs[3], Event::Pointer { ev: PointerEv::Wheel { dx: 0, dy: -1 }, .. }));
}

#[test]
fn script_errors() {
    assert!(parse_script("typed 30").is_err());
    assert!(parse_script("typed 30 a bogus").is_err());
    assert!(parse_script("pointer button left sideways").is_err());
    assert!(parse_script("pointer jump").is_err());
}

#[test]
fn old_app_gets_keyboard_navigation() {
    let log = Rc::new(RefCell::new(Log::default()));
    // Right arrow, PageUp, Enter, Esc; Ctrl+Right and a letter are not navigation; Home reaches `key` too.
    let code = run(
        Plain(log.clone()),
        "typed 106 -\ntyped 104 -\ntyped 28 -\ntyped 1 -\ntyped 106 - ctrl\ntyped 30 a\ntyped 102 -\ntyped 28 -\n",
    );
    assert_eq!(code, 0);
    assert_eq!(log.borrow().keys, vec![Key::PageForward, Key::PageBack, Key::Enter, Key::Back, Key::Home, Key::Enter]);
}

#[test]
fn typed_override_sees_every_edge_and_devices() {
    let log = Rc::new(RefCell::new(Log::default()));
    run(Typing(log.clone()), "devices 1 0\ntyped 30 a\ntyped 30 a repeat\ndevices 0 1\npointer move 1 1\n");
    let l = log.borrow();
    assert_eq!(l.typed.len(), 3); // a down, a up, a repeat
    assert_eq!(l.typed[0].ch, Some('a'));
    assert!(!l.typed[1].down && l.typed[2].repeat);
    assert_eq!(l.devices, vec![(1, 0, true), (0, 1, false)]);
}

#[test]
fn key_press_mapping() {
    use rosie_app::rosie_ui::widget::KeyPress;
    let k = |code, ch, f: fn(&mut rosie_app::Mods), down| {
        let mut mods = rosie_app::Mods::default();
        f(&mut mods);
        TypedKey { code, down, repeat: false, mods, ch, time_ms: 0 }
    };
    assert_eq!(k(30, Some('A'), |m| m.shift = true, true).key_press(), Some(KeyPress::Literal('A')));
    assert_eq!(k(14, None, |_| {}, true).key_press(), Some(KeyPress::Backspace));
    assert_eq!(k(28, None, |_| {}, true).key_press(), Some(KeyPress::Enter));
    assert_eq!(k(105, None, |_| {}, true).key_press(), Some(KeyPress::Left));
    assert_eq!(k(106, None, |_| {}, true).key_press(), Some(KeyPress::Right));
    assert_eq!(k(30, Some('a'), |_| {}, false).key_press(), None);
    assert_eq!(k(30, Some('a'), |m| m.ctrl = true, true).key_press(), None);
    assert_eq!(k(103, None, |_| {}, true).key_press(), None);
    assert_eq!(k(57, Some(' '), |_| {}, true).key_press(), Some(KeyPress::Literal(' ')));
}
