//! Default apps on the simulated device, with fake apps that write down what they were
//! started to open.
use super::*;
use crate::app::{Screen, Tab};
use crate::apps::fake;
use crate::mock;
use rosie_platform::sim::{self, SimHandle};
use rosie_platform::{Event, TouchPhase};
use std::path::PathBuf;

struct Rig {
    _root: mock::TempRoot,
    p: Platform,
    st: SimHandle,
    app: App,
    books: Vec<PathBuf>,
}

/// A script that writes what it was started to open into its data folder.
const RECORD: &str = "printf '%s' \"$ROSIE_OPEN\" > \"$ROSIE_APP_DATA/opened\"";

impl Rig {
    fn new() -> Rig {
        let root = mock::TempRoot::new("defaults");
        let (mut p, st) = sim::headless_in(root.path());
        let mut app = App::new(&p, true);
        let books = mock::write_demo_library(&p.system.paths().books).unwrap();
        crate::index::scan(&mut app.lib).unwrap();
        app.changed();
        for r in Role::ALL {
            app.prefs.remove(&r.pref());
        }
        app.redraw(&mut p, Change::Screen).unwrap();
        Rig { _root: root, p, st, app, books }
    }
    fn install(&mut self, id: &str, name: &str, script: &str) {
        let root = self.app.apps.apps_root.clone();
        fake::write_app(&root, id, name, "1.0.0", "A test app.", script, 1);
        self.app.apps.reload();
    }
    /// What the app `id` was last started to open (`None`: it never ran).
    fn opened(&self, id: &str) -> Option<String> {
        std::fs::read_to_string(self.app.apps.data_root.join(id).join("opened")).ok()
    }
    fn book(&self, path: &std::path::Path) -> rosie_library::Book {
        self.app.all(rosie_library::Sort::Title).iter().find(|b| b.path == path).cloned().expect("book")
    }
    fn send(&mut self, m: AppMsg) {
        self.app.dispatch(&mut self.p, m).unwrap();
    }
    fn tap(&mut self, want: AppMsg) {
        let at = (0..1200).step_by(3).flat_map(|y| (0..825).step_by(3).map(move |x| (x, y))).find(|&(x, y)| self.app.hit(x, y).is_some_and(|(m, _)| m == want));
        let (x, y) = at.unwrap_or_else(|| panic!("no control sends {want:?} on {:?}", self.app.screen));
        for (phase, t) in [(TouchPhase::Down, 2000), (TouchPhase::Up, 2080)] {
            self.st.borrow_mut().script.push_back(vec![Event::Touch { id: 1, phase, x, y, time_ms: t }]);
            self.app.step(&mut self.p, None).unwrap();
        }
    }
}

#[test]
fn targets_are_sorted_into_roles() {
    assert_eq!(role_of("https://example.org/a.mp3?x=1"), Role::Browser);
    assert_eq!(role_of("HTTP://example.org"), Role::Browser);
    assert_eq!(role_of("mailto:someone@example.org"), Role::Email);
    assert_eq!(role_of("/mnt/ext1/Music/Song.MP3"), Role::Music);
    assert_eq!(role_of("/mnt/ext1/Audio/book.m4b"), Role::Music);
    assert_eq!(role_of("/mnt/ext1/Dune.epub"), Role::Reader);
    assert_eq!(role_of("/mnt/ext1/notes.txt"), Role::Reader);
}

#[test]
fn without_a_choice_rosie_reads_the_book_itself() {
    let mut r = Rig::new();
    r.install("dev.test.reader", "Other Reader", RECORD);
    let b = r.book(&r.books[0].clone());
    assert_eq!(label(&r.app, Role::Reader), "Rosie");
    r.send(AppMsg::Read(b.id));
    assert_eq!(r.app.screen, Screen::Reader(b.id));
    assert!(r.app.reader.is_some());
    assert_eq!(r.opened("dev.test.reader"), None);
}

#[test]
fn a_chosen_reader_app_gets_the_book() {
    let mut r = Rig::new();
    r.install("dev.test.reader", "Other Reader", RECORD);
    r.send(AppMsg::Set(SMsg::Default(Msg::Pick(Role::Reader, Some("dev.test.reader".into())))));
    assert_eq!(label(&r.app, Role::Reader), "Other Reader");
    assert_eq!(r.app.prefs.str("default.reader"), Some("dev.test.reader"));
    let path = r.books[0].clone();
    let b = r.book(&path);
    assert_eq!(b.status, rosie_library::Status::New);
    r.send(AppMsg::Read(b.id));
    assert_eq!(r.opened("dev.test.reader").as_deref(), Some(&*path.to_string_lossy()));
    // Rosie's own reader stayed shut, and the app's end left the user where they were.
    assert!(r.app.reader.is_none());
    assert_eq!(r.app.screen, Screen::Root(Tab::Home));
    assert_eq!(r.app.apps.notice, None);
    // It is the book being read now.
    assert_eq!(r.book(&path).status, rosie_library::Status::Reading);
    assert_eq!(r.app.current().map(|c| c.id), Some(b.id));

    // Back to Rosie.
    r.send(AppMsg::Set(SMsg::Default(Msg::Pick(Role::Reader, None))));
    assert_eq!(r.app.prefs.str("default.reader"), None);
    r.send(AppMsg::Read(b.id));
    assert_eq!(r.app.screen, Screen::Reader(b.id));
}

#[test]
fn a_removed_app_is_no_choice() {
    let mut r = Rig::new();
    r.app.prefs.set("default.reader", "dev.test.gone");
    assert_eq!(chosen(&r.app, Role::Reader), None);
    assert_eq!(label(&r.app, Role::Reader), "Rosie");
    let b = r.book(&r.books[0].clone());
    r.send(AppMsg::Read(b.id));
    assert_eq!(r.app.screen, Screen::Reader(b.id));
}

#[test]
fn a_reader_app_that_fails_says_so_on_the_screen_it_was_started_from() {
    let mut r = Rig::new();
    r.install("dev.test.reader", "Other Reader", "exit 4");
    r.app.prefs.set("default.reader", "dev.test.reader");
    let b = r.book(&r.books[0].clone());
    r.send(AppMsg::Read(b.id));
    assert!(r.app.apps.notice.as_deref().is_some_and(|n| n.contains("Other Reader")), "{:?}", r.app.apps.notice);
    // The notice is drawn on Home (not only on the Apps tab) and OK puts it away.
    assert_eq!(r.app.screen, Screen::Root(Tab::Home));
    r.tap(AppMsg::Apps(crate::apps::Msg::Dismiss));
    assert_eq!(r.app.apps.notice, None);
}

#[test]
fn a_link_from_an_app_goes_to_the_chosen_browser() {
    let mut r = Rig::new();
    r.install("dev.test.asker", "Asker", "echo 'open = \"https://example.org/page\"' > \"$ROSIE_REQUEST\"");
    r.install("dev.test.web", "Web", RECORD);
    // Nothing chosen: said, not opened.
    r.send(AppMsg::Apps(crate::apps::Msg::Launch("dev.test.asker".into())));
    assert_eq!(r.opened("dev.test.web"), None);
    assert!(r.app.apps.notice.as_deref().is_some_and(|n| n.contains("web browser") && n.contains("https://example.org/page")), "{:?}", r.app.apps.notice);
    r.app.apps.notice = None;
    // The browser is chosen: it is started with the link.
    r.app.prefs.set("default.browser", "dev.test.web");
    r.send(AppMsg::Apps(crate::apps::Msg::Launch("dev.test.asker".into())));
    assert_eq!(r.opened("dev.test.web").as_deref(), Some("https://example.org/page"));
    assert_eq!(r.app.apps.notice, None);
    assert!(!r.app.apps.data_root.join("dev.test.asker/request.toml").exists());
    // An ordinary start has nothing to open.
    r.send(AppMsg::Apps(crate::apps::Msg::Launch("dev.test.web".into())));
    assert_eq!(r.opened("dev.test.web").as_deref(), Some(""));
}

#[test]
fn mail_and_music_go_to_their_apps() {
    let mut r = Rig::new();
    let song = r.p.system.paths().books.join("Music/Song.mp3");
    std::fs::create_dir_all(song.parent().unwrap()).unwrap();
    std::fs::write(&song, b"not really").unwrap();
    r.install("dev.test.mail", "Mail", RECORD);
    r.install("dev.test.music", "Music", RECORD);
    r.app.prefs.set("default.email", "dev.test.mail");
    r.app.prefs.set("default.music", "dev.test.music");
    r.install("dev.test.asker", "Asker", "echo 'open = \"mailto:a@example.org\"' > \"$ROSIE_REQUEST\"");
    r.send(AppMsg::Apps(crate::apps::Msg::Launch("dev.test.asker".into())));
    assert_eq!(r.opened("dev.test.mail").as_deref(), Some("mailto:a@example.org"));
    r.install("dev.test.asker", "Asker", &format!("echo 'open = \"{}\"' > \"$ROSIE_REQUEST\"", song.display()));
    r.send(AppMsg::Apps(crate::apps::Msg::Launch("dev.test.asker".into())));
    assert_eq!(r.opened("dev.test.music").as_deref(), Some(&*song.to_string_lossy()));
    assert_eq!(r.app.apps.notice, None);
}

#[test]
fn a_book_from_an_app_goes_to_the_chosen_reader_but_never_back_to_the_asker() {
    let mut r = Rig::new();
    let path = r.books[1].clone();
    let ask = format!("{RECORD}; echo 'open = \"{}\"' > \"$ROSIE_REQUEST\"", path.display());
    r.install("dev.test.files", "Files", &ask);
    r.install("dev.test.reader", "Other Reader", RECORD);
    r.app.prefs.set("default.reader", "dev.test.reader");
    r.send(AppMsg::Apps(crate::apps::Msg::Launch("dev.test.files".into())));
    assert_eq!(r.opened("dev.test.reader").as_deref(), Some(&*path.to_string_lossy()));
    assert!(r.app.reader.is_none());

    // The asker is the reader app itself: Rosie's reader takes the book, nothing loops.
    r.app.prefs.set("default.reader", "dev.test.files");
    r.send(AppMsg::Apps(crate::apps::Msg::Launch("dev.test.files".into())));
    assert_eq!(r.app.screen, Screen::Reader(r.book(&path).id));
    assert_eq!(r.opened("dev.test.files").as_deref(), Some(""), "it ran once, as an ordinary start");
}

#[test]
fn apps_that_keep_handing_on_are_stopped() {
    let mut r = Rig::new();
    // The browser asks for a mail address and the mail app for a link, for ever.
    r.install("dev.test.web", "Web", "echo run >> \"$ROSIE_APP_DATA/runs\"; echo 'open = \"mailto:a@example.org\"' > \"$ROSIE_REQUEST\"");
    r.install("dev.test.mail", "Mail", "echo run >> \"$ROSIE_APP_DATA/runs\"; echo 'open = \"https://example.org\"' > \"$ROSIE_REQUEST\"");
    r.app.prefs.set("default.browser", "dev.test.web");
    r.app.prefs.set("default.email", "dev.test.mail");
    r.send(AppMsg::Apps(crate::apps::Msg::Launch("dev.test.web".into())));
    let runs = |id: &str| std::fs::read_to_string(r.app.apps.data_root.join(id).join("runs")).map(|s| s.lines().count()).unwrap_or(0);
    assert_eq!(runs("dev.test.web") + runs("dev.test.mail"), 8);
}

#[test]
fn the_settings_page_lists_the_roles_and_the_chooser_picks_an_app() {
    let mut r = Rig::new();
    r.install("dev.test.plain", "Plain", "exit 0");
    // Made for reading: listed before the other.
    let dir = fake::write_app(&r.app.apps.apps_root.clone(), "dev.test.zreader", "Z Reader", "1.0.0", "Reads.", RECORD, 2);
    let toml = std::fs::read_to_string(dir.join("app.toml")).unwrap();
    std::fs::write(dir.join("app.toml"), format!("{toml}roles = [\"reader\", \"something-new\"]\n")).unwrap();
    r.app.show(Screen::Root(Tab::Settings));
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    r.tap(AppMsg::Set(SMsg::Open(Page::Group(crate::settings::Group::Defaults))));
    assert_eq!(r.app.screen, Screen::Setting(Page::Group(crate::settings::Group::Defaults)));
    for role in Role::ALL {
        let open = AppMsg::Set(SMsg::Open(Page::DefaultApp(role)));
        assert!((0..1200).step_by(3).any(|y| (0..825).step_by(3).any(|x| r.app.hit(x, y).is_some_and(|(m, _)| m == open))), "{role:?}");
    }
    r.tap(AppMsg::Set(SMsg::Open(Page::DefaultApp(Role::Reader))));
    assert_eq!(r.app.screen, Screen::Setting(Page::DefaultApp(Role::Reader)));
    let y_of = |r: &Rig, id: Option<&str>| {
        let want = AppMsg::Set(SMsg::Default(Msg::Pick(Role::Reader, id.map(str::to_string))));
        (0..1200).step_by(3).find(|&y| r.app.hit(400, y).is_some_and(|(m, _)| m == want)).unwrap_or_else(|| panic!("{id:?} is not offered"))
    };
    let (none, made, plain) = (y_of(&r, None), y_of(&r, Some("dev.test.zreader")), y_of(&r, Some("dev.test.plain")));
    assert!(none < made && made < plain, "{none} {made} {plain}");
    r.tap(AppMsg::Set(SMsg::Default(Msg::Pick(Role::Reader, Some("dev.test.zreader".into())))));
    assert_eq!(chosen(&r.app, Role::Reader).as_deref(), Some("dev.test.zreader"));
    // Still on the chooser, and the other roles are untouched.
    assert_eq!(r.app.screen, Screen::Setting(Page::DefaultApp(Role::Reader)));
    assert_eq!(label(&r.app, Role::Browser), "None");
}
