use super::*;
use crate::app::{App, Screen, Tab};
use crate::mock;
use rosie_platform::{sim, Event, Key};
use rosie_ui::refresh::Change;

const U: Context = Context::Ui;

fn map(text: &str) -> Keymap {
    Keymap::parse(text).unwrap().0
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
