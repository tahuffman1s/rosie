use super::*;
use crate::app::{App, Screen, Tab};
use crate::mock;
use rosie_platform::{sim, Event};
use rosie_ui::refresh::Change;

fn map(text: &str) -> Keymap {
    Keymap::parse(text).unwrap().0
}

const R: Context = Context::Reader;
const U: Context = Context::Ui;

#[test]
fn defaults_match_the_old_key_behaviour() {
    let m = Keymap::default();
    for ctx in [R, U] {
        assert_eq!(m.action(ctx, Logical::PageForward, Press::Short), Action::NextPage);
        assert_eq!(m.action(ctx, Logical::PageBack, Press::Short), Action::PrevPage);
        assert_eq!(m.action(ctx, Logical::Back, Press::Short), Action::Back);
        assert_eq!(m.action(ctx, Logical::Home, Press::Short), Action::Home);
        assert_eq!(m.action(ctx, Logical::Menu, Press::Short), Action::Menu);
        assert_eq!(m.action(ctx, Logical::Power, Press::Short), Action::Sleep);
        // Holding power is the power menu (`crate::power`); nothing else has a long press.
        assert_eq!(m.action(ctx, Logical::Power, Press::Long), Action::PowerMenu);
        assert_eq!(m.action(ctx, Logical::Home, Press::Long), Action::None);
    }
    assert_eq!((m.long_press_ms, m.double_press_ms), (600, 0));
}

#[test]
fn parses_the_documented_example() {
    let m = map("version = 1\n[settings]\nlong_press_ms = 500\ndouble_press_ms = 300\n[reader]\npage_forward.long = \"next_chapter\"\nhome.double = \"toggle_frontlight\"\n[ui]\npower.short = \"none\"\npower.long = \"sleep\"\n");
    assert_eq!((m.long_press_ms, m.double_press_ms), (500, 300));
    assert_eq!(m.action(R, Logical::PageForward, Press::Long), Action::NextChapter);
    assert_eq!(m.action(U, Logical::PageForward, Press::Long), Action::None);
    assert_eq!(m.action(U, Logical::Power, Press::Short), Action::None);
    assert_eq!(m.action(R, Logical::Power, Press::Short), Action::Sleep);
    assert_eq!(m.action(U, Logical::Power, Press::Long), Action::Sleep);
}

#[test]
fn bad_files_are_rejected_and_unknowns_warned() {
    for bad in [
        "",
        "version = 2\n",
        "version = \"1\"\n",
        "version = 1\n[settings]\nlong_press_ms = 5\n",
        "version = 1\n[settings]\ndouble_press_ms = 50\n",
        "version = 1\n[settings]\nlong_press_ms = \"x\"\n",
        "version = 1\n[reader]\nhome.short = 3\n",
        "version = 1\n[reader]\nhome.short = \"back\"\nhome.short = \"home\"\n",
        "version = 1\n[reader\n",
    ] {
        assert!(Keymap::parse(bad).is_err(), "{bad:?}");
    }
    let (m, w) = Keymap::parse("version = 1\n[reader]\nhome.long = \"fly\"\nzap.short = \"home\"\nhome.triple = \"home\"\n[extra]\nx = 1\n").unwrap();
    assert_eq!(w.len(), 4, "{w:?}");
    assert!(w.iter().any(|x| x.starts_with("line 3: unknown action")), "{w:?}");
    assert!(w.iter().any(|x| x.starts_with("line 6: unknown section")), "{w:?}");
    assert_eq!(m, Keymap::default());
}

#[test]
fn missing_file_means_defaults() {
    assert_eq!(load_map(std::path::Path::new("/nonexistent/keymap.toml")), Keymap::default());
}

#[test]
fn plain_key_acts_on_down() {
    let mut k = Keys::default();
    assert_eq!(k.feed(Key::PageForward, true, 100, R), vec![Action::NextPage]);
    assert!(k.feed(Key::PageForward, false, 150, R).is_empty());
    assert_eq!(k.next_deadline_ms(150, R), None);
}

#[test]
fn long_press_fires_at_the_threshold_while_held() {
    let mut k = Keys::with_map(map("version = 1\n[reader]\npage_forward.long = \"next_chapter\"\n"));
    assert!(k.feed(Key::PageForward, true, 1000, R).is_empty());
    assert_eq!(k.next_deadline_ms(1000, R), Some(600));
    assert!(k.tick(1599, R).is_empty());
    assert_eq!(k.tick(1600, R), vec![Action::NextChapter]);
    assert!(k.feed(Key::PageForward, false, 2000, R).is_empty());
    // A short press then acts on release.
    assert!(k.feed(Key::PageForward, true, 3000, R).is_empty());
    assert_eq!(k.feed(Key::PageForward, false, 3100, R), vec![Action::NextPage]);
    // Context matters: in the ui the key has no long binding.
    assert_eq!(k.feed(Key::PageForward, true, 4000, U), vec![Action::NextPage]);
}

#[test]
fn double_press_delays_the_short() {
    let mut k = Keys::with_map(map("version = 1\n[settings]\ndouble_press_ms = 300\n[ui]\nhome.double = \"toggle_frontlight\"\n"));
    assert!(k.feed(Key::Home, true, 0, U).is_empty());
    assert!(k.feed(Key::Home, false, 50, U).is_empty());
    assert_eq!(k.next_deadline_ms(50, U), Some(301));
    assert!(k.tick(350, U).is_empty());
    assert_eq!(k.tick(351, U), vec![Action::Home]);
    // Second press inside the window.
    k.feed(Key::Home, true, 1000, U);
    k.feed(Key::Home, false, 1050, U);
    assert!(k.feed(Key::Home, true, 1200, U).is_empty());
    assert_eq!(k.feed(Key::Home, false, 1250, U), vec![Action::ToggleFrontlight]);
    assert_eq!(k.next_deadline_ms(1250, U), None);
}

#[test]
fn sim_long_press_runs_at_virtual_time() {
    let root = mock::TempRoot::new("keymap");
    let (mut p, st) = sim::headless_in(root.path());
    mock::write_demo_library(&p.system.paths().books).unwrap();
    let mut app = App::new(&p, true);
    app.redraw(&mut p, Change::Screen).unwrap();
    app.keys = Keys::with_map(map("version = 1\n[ui]\nhome.long = \"open_library\"\n"));
    st.borrow_mut().script.push_back(vec![Event::Key { key: Key::Home, down: true, time_ms: 1000 }]);
    while app.step(&mut p, None).unwrap() {}
    assert_eq!(app.screen, Screen::Root(Tab::Library));
}

#[test]
fn reload_reads_the_file_next_to_the_data_dir() {
    let root = mock::TempRoot::new("keymap-file");
    let (p, _st) = sim::headless_in(root.path());
    let mut app = App::new(&p, true);
    let path = file(&p);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "version = 1\n[ui]\nback.short = \"home\"\n").unwrap();
    reload(&mut app, &p);
    assert_eq!(app.keys.map.action(U, Logical::Back, Press::Short), Action::Home);
    std::fs::remove_file(&path).unwrap();
    reload(&mut app, &p);
    assert_eq!(app.keys.map, Keymap::default());
}
