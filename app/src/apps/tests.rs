use super::fake::{self, Spec};
use super::shots::settle;
use super::*;
use crate::app::Screen;
use crate::mock;
use rosie_platform::sim::{self, SimHandle};
use rosie_platform::{Event, Rect, TouchPhase, Waveform};

struct Rig {
    _root: mock::TempRoot,
    p: Platform,
    st: SimHandle,
    app: App,
}

impl Rig {
    fn new() -> Rig {
        let root = mock::TempRoot::new("apps");
        let (mut p, st) = sim::headless_in(root.path());
        let mut app = App::new(&p, true);
        {
            let mut s = st.borrow_mut();
            s.wifi.enabled = true;
            s.wifi.state = WifiState::Connected;
            s.wifi.current = Some("Home".into());
        }
        app.show(Screen::Root(Tab::Apps));
        app.redraw(&mut p, Change::Screen).unwrap();
        Rig { _root: root, p, st, app }
    }
    fn send(&mut self, m: Msg) {
        self.app.dispatch(&mut self.p, AppMsg::Apps(m)).unwrap();
    }
    fn settle(&mut self, f: impl Fn(&App) -> bool) {
        settle(&mut self.app, &mut self.p, &f);
        assert!(f(&self.app), "timed out");
        self.app.redraw(&mut self.p, Change::Content).unwrap();
    }
    fn find(&self, want: &Msg) -> Rect {
        let want = AppMsg::Apps(want.clone());
        for y in (0..1200).step_by(3) {
            for x in (0..825).step_by(3) {
                if let Some((m, r)) = self.app.hit(x, y) {
                    if m == want {
                        return r;
                    }
                }
            }
        }
        panic!("no control sends {want:?}");
    }
    fn screen_has_ink(&self) -> bool {
        self.st.borrow().screen.iter().any(|&v| v == 0)
    }
}

const SPEC: [Spec; 1] = [Spec { id: "dev.test.fake", name: "Fake", version: "1.0.0", description: "A fake app.", script: "echo out; echo err >&2; exit 3", seed: 7 }];

#[test]
fn empty_tab_offers_the_store() {
    let mut r = Rig::new();
    assert!(r.app.apps.list.is_empty());
    r.find(&Msg::OpenStore);
    r.send(Msg::OpenStore);
    assert_eq!(r.app.screen, Screen::Apps(Page::Store));
}

#[test]
fn install_launch_remove() {
    let mut r = Rig::new();
    let work = r.p.system.paths().data.parent().unwrap().join("store-work");
    let store = fake::store(&work, &SPEC, false);
    r.app.apps.base_url = store.base;
    r.app.apps.pubkey = store.pubkey;

    r.send(Msg::OpenStore);
    assert!(matches!(r.app.apps.store, Load::Loading));
    r.settle(|a| !matches!(a.apps.store, Load::Loading));
    assert!(matches!(r.app.apps.store, Load::Ready(_)), "store");
    r.send(Msg::Install("dev.test.fake".into()));
    assert!(r.app.apps.job.is_some());
    r.settle(|a| a.apps.job.is_none());
    assert_eq!(r.app.apps.job_error, None);
    assert_eq!(r.app.apps.list.len(), 1);
    assert!(r.app.apps.apps_root.join("dev.test.fake/bin/run").is_file());
    assert!(r.app.apps.data_root.join("dev.test.fake").is_dir());

    // The tile shows on the Apps tab.
    r.app.show(Screen::Root(Tab::Apps));
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    let tile = r.find(&Msg::Launch("dev.test.fake".into()));

    // Events queued while the app runs are dropped.
    r.st.borrow_mut().script.push_back(vec![Event::Touch { id: 1, phase: TouchPhase::Down, x: 10, y: 10, time_ms: 5 }]);
    r.send(Msg::Launch("dev.test.fake".into()));
    assert!(r.st.borrow().script.is_empty(), "pending input drained");
    let _ = tile;
    // Exit code 3: a message, and a full GC16 redraw.
    let n = r.app.apps.notice.clone().expect("notice");
    assert!(n.contains("Fake") && n.contains("code 3"), "{n}");
    let last = *r.st.borrow().refreshes.last().unwrap();
    assert_eq!((last.waveform, last.full), (Waveform::Gc16, true));
    let log = std::fs::read_to_string(r.app.apps.data_root.join("dev.test.fake/log.txt")).unwrap();
    assert!(log.contains("out") && log.contains("err"), "{log}");
    r.find(&Msg::Dismiss);
    r.send(Msg::Dismiss);
    assert!(r.app.apps.notice.is_none());

    // Remove (with confirmation): the app and its data go.
    r.send(Msg::Sheet("dev.test.fake".into()));
    r.send(Msg::AskRemove("dev.test.fake".into()));
    assert!(r.app.apps.confirm.is_some());
    r.send(Msg::Remove("dev.test.fake".into()));
    assert!(r.app.apps.list.is_empty());
    assert!(!r.app.apps.apps_root.join("dev.test.fake").exists());
    assert!(!r.app.apps.data_root.join("dev.test.fake").exists());
    assert!(r.screen_has_ink());
}

/// The launcher kills a Rosie it has not heard from for 180 s: one that waits for an app
/// keeps sending its heartbeat.
#[test]
fn heartbeat_goes_on_while_an_app_runs() {
    let mut r = Rig::new();
    let root = r.app.apps.apps_root.clone();
    fake::write_app(&root, "dev.test.slow", "Slow", "1.0.0", "", "sleep 0.2", 1);
    r.app.apps.reload();
    let before = crate::idle::BEATS.with(|b| b.get());
    r.send(Msg::Launch("dev.test.slow".into()));
    assert_eq!(r.app.apps.notice, None);
    assert!(crate::idle::BEATS.with(|b| b.get()) > before + 1, "no heartbeat while the app ran");
}

#[test]
fn launch_environment_and_success() {
    let mut r = Rig::new();
    let root = r.app.apps.apps_root.clone();
    fake::write_app(&root, "dev.test.env", "Env", "1.0.0", "", "pwd > \"$ROSIE_APP_DATA/pwd\"; echo \"$ROSIE_APP_ID $ROSIE_PLATFORM $ROSIE_VERSION\" > \"$ROSIE_APP_DATA/env\"", 1);
    r.app.apps.reload();
    r.send(Msg::Launch("dev.test.env".into()));
    assert_eq!(r.app.apps.notice, None);
    let data = r.app.apps.data_root.join("dev.test.env");
    let env = std::fs::read_to_string(data.join("env")).unwrap();
    assert_eq!(env.trim(), format!("dev.test.env sim {VERSION}"));
    let pwd = std::fs::read_to_string(data.join("pwd")).unwrap();
    assert!(pwd.trim().ends_with("dev.test.env"), "{pwd}");
}

#[test]
fn bad_signature_installs_nothing() {
    let mut r = Rig::new();
    let work = r.p.system.paths().data.parent().unwrap().join("store-bad");
    let store = fake::store(&work, &SPEC, true);
    r.app.apps.base_url = store.base;
    r.app.apps.pubkey = store.pubkey;
    r.send(Msg::OpenStore);
    r.settle(|a| !matches!(a.apps.store, Load::Loading));
    match &r.app.apps.store {
        Load::Failed(e) => assert!(e.contains("trusted"), "{e}"),
        _ => panic!("expected a failure"),
    }
    r.send(Msg::Install("dev.test.fake".into()));
    assert!(r.app.apps.job.is_none());
    assert!(r.app.apps.list.is_empty());
    assert!(!r.app.apps.apps_root.join("dev.test.fake").exists());
}

#[test]
fn wrong_key_is_refused() {
    let mut r = Rig::new();
    let work = r.p.system.paths().data.parent().unwrap().join("store-key");
    let store = fake::store(&work, &SPEC, false);
    r.app.apps.base_url = store.base;
    // The real release key did not sign this store.
    r.send(Msg::OpenStore);
    r.settle(|a| !matches!(a.apps.store, Load::Loading));
    assert!(matches!(r.app.apps.store, Load::Failed(_)));
}

#[test]
fn missing_release_and_no_wifi_are_polite() {
    let mut r = Rig::new();
    r.app.apps.base_url = fake::empty_server();
    r.send(Msg::OpenStore);
    r.settle(|a| !matches!(a.apps.store, Load::Loading));
    assert!(matches!(r.app.apps.store, Load::Empty));

    {
        let mut s = r.st.borrow_mut();
        s.wifi.enabled = false;
        s.wifi.state = WifiState::Off;
    }
    r.send(Msg::StoreRefresh);
    assert!(matches!(r.app.apps.store, Load::NoWifi));
    r.find(&Msg::OpenWifi);
    r.send(Msg::OpenWifi);
    assert_eq!(r.app.screen, Screen::Setting(crate::settings::Page::Wifi));
}

#[test]
fn update_is_offered() {
    let mut r = Rig::new();
    let work = r.p.system.paths().data.parent().unwrap().join("store-up");
    let store = fake::store(&work, &SPEC, false);
    r.app.apps.base_url = store.base;
    r.app.apps.pubkey = store.pubkey;
    let root = r.app.apps.apps_root.clone();
    fake::write_app(&root, "dev.test.fake", "Fake", "0.5.0", "", "exit 0", 7);
    r.app.apps.reload();
    r.send(Msg::OpenStore);
    r.settle(|a| !matches!(a.apps.store, Load::Loading));
    let e = r.app.apps.entry("dev.test.fake").cloned().unwrap();
    assert!(status_of(&r.app, &e) == Status::Update);
    r.send(Msg::Install("dev.test.fake".into()));
    r.settle(|a| a.apps.job.is_none());
    assert_eq!(r.app.apps.find("dev.test.fake").unwrap().manifest.version, "1.0.0");
    let e = r.app.apps.entry("dev.test.fake").cloned().unwrap();
    assert!(status_of(&r.app, &e) == Status::Installed);
}

#[test]
fn app_can_ask_for_a_book() {
    let mut r = Rig::new();
    let book = mock::write_demo_library(&r.p.system.paths().books).unwrap().remove(0);
    // Not scanned yet: Rosie adds the book itself.
    let root = r.app.apps.apps_root.clone();
    let script = format!("echo 'open = \"{}\"' > \"$ROSIE_REQUEST\"", book.display());
    fake::write_app(&root, "dev.test.req", "Req", "1.0.0", "", &script, 1);
    r.app.apps.reload();
    r.send(Msg::Launch("dev.test.req".into()));
    assert!(matches!(r.app.screen, Screen::Reader(_)), "{:?} {:?}", r.app.screen, r.app.apps.notice);
    assert!(!r.app.apps.data_root.join("dev.test.req/request.toml").exists());
    r.app.show(Screen::Root(Tab::Apps));
}

#[test]
fn apps_grid_fills_its_pages_and_reports_what_it_shows() {
    let mut r = Rig::new();
    for i in 0..30 {
        fake::write_app(&r.app.apps.apps_root, &format!("dev.test.a{i:02}"), &format!("App {i:02}"), "1.0.0", "x", "exit 0", 7);
    }
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    let info = r.app.paged.get().expect("the grid reports");
    assert!(info.pages >= 2, "30 apps need several pages: {info:?}");
    assert_eq!((info.first, info.shown % COLS), (0, 0), "full rows on a non-last page: {info:?}");
    let pages = crate::screens::check_fill(&mut r.app, &mut r.p);
    assert!(pages >= 2);
}

#[test]
fn few_apps_share_one_page_without_a_pager() {
    let mut r = Rig::new();
    for i in 0..5 {
        fake::write_app(&r.app.apps.apps_root, &format!("dev.test.a{i}"), &format!("App {i}"), "1.0.0", "x", "exit 0", 7);
    }
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    let info = r.app.paged.get().unwrap();
    assert_eq!((info.pages, info.first, info.shown), (1, 0, 5));
}

#[test]
fn store_list_fills_its_pages() {
    let mut r = Rig::new();
    let apps = (0..40)
        .map(|i| IndexEntry {
            id: format!("dev.test.s{i}"),
            name: format!("Store app {i}"),
            version: "1.0.0".into(),
            description: "A store app with a description.".into(),
            author: "A".into(),
            min_rosie: "0.0.0".into(),
            permissions: vec![],
            url: String::new(),
            sha256: String::new(),
            size: 1000,
            icon_png: None,
            icon_svg: None,
        })
        .collect();
    r.app.apps.store = Load::Ready(Index { format: 1, generated: String::new(), apps });
    r.app.show(Screen::Apps(Page::Store));
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    let pages = crate::screens::check_fill(&mut r.app, &mut r.p);
    assert!(pages >= 2, "40 store apps need several pages");
}

#[test]
fn fonts_added_by_an_app_are_listed_when_it_exits() {
    let mut r = Rig::new();
    let root = r.app.apps.apps_root.clone();
    let script = "mkdir -p \"$ROSIE_BOOKS/fonts\" && printf x > \"$ROSIE_BOOKS/fonts/Added-Regular.ttf\"";
    fake::write_app(&root, "dev.test.fonts", "Fonts", "1.0.0", "", script, 1);
    r.app.apps.reload();
    assert!(!r.app.typo.families.iter().any(|f| f.id == "user:Added"));
    r.send(Msg::Launch("dev.test.fonts".into()));
    assert_eq!(r.app.apps.notice, None);
    assert!(r.app.typo.families.iter().any(|f| f.id == "user:Added"), "listed without a restart");
}

#[test]
fn update_all_updates_every_app_with_a_newer_version() {
    const TWO: [Spec; 3] = [
        Spec { id: "dev.test.one", name: "One", version: "1.0.0", description: "First.", script: "exit 0", seed: 1 },
        Spec { id: "dev.test.two", name: "Two", version: "2.0.0", description: "Second.", script: "exit 0", seed: 2 },
        Spec { id: "dev.test.new", name: "New", version: "1.0.0", description: "Not installed.", script: "exit 0", seed: 3 },
    ];
    let mut r = Rig::new();
    let work = r.p.system.paths().data.parent().unwrap().join("store-all");
    let store = fake::store(&work, &TWO, false);
    r.app.apps.base_url = store.base;
    r.app.apps.pubkey = store.pubkey;
    let root = r.app.apps.apps_root.clone();
    fake::write_app(&root, "dev.test.one", "One", "0.5.0", "", "exit 0", 1);
    fake::write_app(&root, "dev.test.two", "Two", "1.9.0", "", "exit 0", 2);
    r.app.apps.reload();
    r.send(Msg::OpenStore);
    r.settle(|a| !matches!(a.apps.store, Load::Loading));
    assert_eq!(updatable(&r.app), ["dev.test.one", "dev.test.two"]);
    // The button is on the store page; one tap does both, one after the other.
    let b = r.find(&Msg::UpdateAll);
    assert!(b.w > 0);
    r.send(Msg::UpdateAll);
    assert_eq!(r.app.apps.job.as_ref().map(|j| j.id.as_str()), Some("dev.test.one"));
    assert_eq!(r.app.apps.queue, ["dev.test.two"]);
    r.settle(|a| a.apps.job.is_none() && a.apps.queue.is_empty());
    assert_eq!(r.app.apps.find("dev.test.one").unwrap().manifest.version, "1.0.0");
    assert_eq!(r.app.apps.find("dev.test.two").unwrap().manifest.version, "2.0.0");
    assert!(r.app.apps.find("dev.test.new").is_none(), "an app that is not installed is not installed by it");
    assert_eq!(r.app.apps.job_error, None);
    assert!(updatable(&r.app).is_empty());
    // Nothing left to update: the button is gone.
    assert!((0..1200).step_by(3).all(|y| (0..825).step_by(3).all(|x| r.app.hit(x, y).map(|(m, _)| m) != Some(AppMsg::Apps(Msg::UpdateAll)))));
}
