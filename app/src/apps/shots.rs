//! Pictures of the Apps tab and the store for `rosie --sim`, made with fake apps and a
//! local fake store.
use super::fake::{self, Spec};
use super::*;
use rosie_platform::sim::SimHandle;
use std::sync::mpsc::channel;
use std::time::Instant;

const SPECS: [Spec; 3] = [
    Spec { id: "dev.example.chess", name: "Chess", version: "1.2.0", description: "Play against a patient computer.", script: "exit 0", seed: 1 },
    Spec { id: "dev.example.sudoku", name: "Sudoku", version: "0.9.1", description: "Pencil marks, hints and a calm board.", script: "exit 0", seed: 2 },
    Spec { id: "dev.example.notes", name: "Notes", version: "2.0.0", description: "Quick notes you can write with a keyboard.", script: "exit 0", seed: 3 },
];

fn shot(app: &mut App, p: &mut Platform, state: &SimHandle, out: &Path, name: &str) -> io::Result<()> {
    app.redraw(p, Change::Screen)?;
    let path = out.join(format!("apps-{name}.png"));
    state.borrow().save_png(&path)?;
    println!("{}", path.display());
    Ok(())
}

/// Tick until `done` or about five seconds have passed.
pub(super) fn settle(app: &mut App, p: &mut Platform, done: impl Fn(&App) -> bool) {
    let t = Instant::now();
    while !done(app) && t.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(30));
        let _ = tick(app, p);
    }
}

pub fn run(app: &mut App, p: &mut Platform, state: &SimHandle, out: &Path) -> io::Result<()> {
    let work = std::env::temp_dir().join(format!("rosie-apps-shots-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work)?;
    let saved = (app.apps.apps_root.clone(), app.apps.data_root.clone(), app.apps.base_url.clone(), app.apps.pubkey.clone());
    app.apps.apps_root = work.join("apps");
    app.apps.data_root = work.join("app-data");

    app.show(Screen::Root(Tab::Apps));
    shot(app, p, state, out, "empty")?;

    let local = [
        ("dev.example.chess", "Chess", "1.2.0", "A game of chess.", "exit 0", 1u8),
        ("dev.example.sudoku", "Sudoku", "0.9.1", "Number puzzles.", "exit 0", 2),
        ("dev.example.notes", "Notes", "2.0.0", "Quick notes.", "exit 0", 3),
        ("dev.example.clock", "World Clock", "1.0.0", "Time around the world.", "exit 0", 4),
        ("dev.example.broken", "Crashy", "0.1.0", "Always fails.", "echo boom >&2; exit 3", 0),
    ];
    for (id, name, ver, desc, script, seed) in local {
        fake::write_app(&app.apps.apps_root, id, name, ver, desc, script, seed);
    }
    app.apps.reload();
    app.show(Screen::Root(Tab::Apps));
    shot(app, p, state, out, "grid")?;

    app.apps.sheet = Some("dev.example.sudoku".into());
    shot(app, p, state, out, "sheet")?;
    app.apps.confirm = Some("dev.example.sudoku".into());
    shot(app, p, state, out, "remove-confirm")?;
    app.apps.sheet = None;
    app.apps.confirm = None;

    // Settings, Default apps: the chooser with these apps, one of them chosen.
    let was = app.prefs.str("default.reader").map(str::to_string);
    app.prefs.set("default.reader", "dev.example.notes");
    app.show(Screen::Setting(crate::settings::Page::Group(crate::settings::Group::Defaults)));
    shot(app, p, state, out, "defaults")?;
    app.show(Screen::Setting(crate::settings::Page::DefaultApp(crate::defaults::Role::Reader)));
    shot(app, p, state, out, "default-reader")?;
    match was {
        Some(v) => app.prefs.set("default.reader", v),
        None => app.prefs.remove("default.reader"),
    }
    app.show(Screen::Root(Tab::Apps));

    update(app, p, Msg::ShowDetails("dev.example.notes".into()))?;
    shot(app, p, state, out, "details")?;
    app.show(Screen::Root(Tab::Apps));

    update(app, p, Msg::Launch("dev.example.broken".into()))?;
    shot(app, p, state, out, "launch-error")?;
    app.apps.notice = None;

    // The store: no Wi-Fi, a store with nothing, then a signed one.
    {
        let mut s = state.borrow_mut();
        s.wifi.enabled = false;
        s.wifi.state = WifiState::Off;
        s.wifi.current = None;
    }
    update(app, p, Msg::OpenStore)?;
    shot(app, p, state, out, "store-nowifi")?;
    {
        let mut s = state.borrow_mut();
        s.wifi.enabled = true;
        s.wifi.state = WifiState::Connected;
        s.wifi.current = Some("Home".into());
    }
    app.apps.base_url = fake::empty_server();
    update(app, p, Msg::StoreRefresh)?;
    settle(app, p, |a| !matches!(a.apps.store, Load::Loading));
    shot(app, p, state, out, "store-empty")?;

    let store = fake::store(&work.join("store"), &SPECS, false);
    app.apps.base_url = store.base.clone();
    app.apps.pubkey = store.pubkey.clone();
    // The store offers Chess 1.2.0, but 1.1.0 is installed: an update. Notes is installed.
    fake::write_app(&app.apps.apps_root, "dev.example.chess", "Chess", "1.1.0", "A game of chess.", "exit 0", 1);
    fake::write_app(&app.apps.apps_root, "dev.example.notes", "Notes", "2.0.0", "Quick notes.", "exit 0", 3);
    app.apps.reload();
    update(app, p, Msg::StoreRefresh)?;
    settle(app, p, |a| !matches!(a.apps.store, Load::Loading));
    shot(app, p, state, out, "store")?;

    app.push(Screen::Apps(Page::StoreApp("dev.example.sudoku".into())));
    shot(app, p, state, out, "store-detail")?;

    // Progress, drawn from a job that is not really running.
    let (tx, rx) = channel();
    app.apps.job = Some(Job { id: "dev.example.sudoku".into(), name: "Sudoku".into(), kind: JobKind::Install, total: 480 << 10, done: Arc::new(AtomicU64::new(190 << 10)), rx, queued: false });
    shot(app, p, state, out, "installing")?;
    drop(tx);
    app.apps.job = None;

    // Bad signature.
    let bad = fake::store(&work.join("bad"), &SPECS, true);
    app.apps.base_url = bad.base;
    app.apps.pubkey = bad.pubkey;
    app.update(AppMsg::Back);
    update(app, p, Msg::StoreRefresh)?;
    settle(app, p, |a| !matches!(a.apps.store, Load::Loading));
    shot(app, p, state, out, "store-badsig")?;

    // Put things back.
    (app.apps.apps_root, app.apps.data_root, app.apps.base_url, app.apps.pubkey) = saved;
    app.apps.store = Load::Idle;
    app.apps.job_error = None;
    app.apps.reload();
    let _ = std::fs::remove_dir_all(&work);
    Ok(())
}
