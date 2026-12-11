use super::*;
use crate::mock;
use rosie_platform::sim;

struct T {
    _root: mock::TempRoot,
    p: Platform,
    app: App,
}

fn rig() -> T {
    let root = mock::TempRoot::new("cal");
    let (p, _st) = sim::headless_in(root.path());
    mock::write_demo_library(&p.system.paths().books).unwrap();
    let app = App::new(&p, true);
    T { _root: root, p, app }
}

fn feed(t: &mut T, m: WMsg) {
    t.app.cal.wl.tx.send(m).unwrap();
    tick(&mut t.app, &mut t.p).unwrap();
}

#[test]
fn iso_dates() {
    assert_eq!(iso(0), "1970-01-01T00:00:00+00:00");
    assert_eq!(iso(1_700_000_000), "2023-11-14T22:13:20+00:00");
    assert_eq!(iso(951_782_400), "2000-02-29T00:00:00+00:00");
}

#[test]
fn settings_row_leads_to_the_page() {
    let t = rig();
    assert!(!settings_rows(&t.app).is_empty());
    let mut t = t;
    update(&mut t.app, &mut t.p, Msg::Open(Page::Main)).unwrap();
    assert_eq!(t.app.screen, Screen::Cal(Page::Main));
    assert_eq!(wireless_status(&t.app), "Not connected");
}

#[test]
fn editing_a_field_saves_it() {
    let mut t = rig();
    update(&mut t.app, &mut t.p, Msg::Edit(Field::Name)).unwrap();
    assert_eq!(t.app.screen, Screen::Cal(Page::Edit(Field::Name)));
    for _ in 0..5 {
        update(&mut t.app, &mut t.p, Msg::Key(KeyPress::Backspace)).unwrap();
    }
    for ch in "Den".chars() {
        update(&mut t.app, &mut t.p, Msg::Key(KeyPress::Char(ch))).unwrap();
    }
    update(&mut t.app, &mut t.p, Msg::Key(KeyPress::Enter)).unwrap();
    assert_eq!(t.app.screen, Screen::Root(crate::app::Tab::Home));
    assert_eq!(t.app.prefs.str("calibre.name"), Some("Den"));
    assert_eq!(config(&t.app).device_name, "Den");
    // Empty read column means off; a typed one is passed to the session.
    assert_eq!(config(&t.app).is_read_sync_col, None);
    t.app.prefs.set("calibre.read_col", " #read ");
    assert_eq!(config(&t.app).is_read_sync_col.as_deref(), Some("#read"));
    t.app.prefs.set("calibre.folder", "../Calibre/Books");
    assert!(root(&t.app).ends_with("Calibre/Books") && !root(&t.app).to_string_lossy().contains(".."));
}

#[test]
fn wireless_status_follows_the_session() {
    let mut t = rig();
    t.app.screen = Screen::Cal(Page::Main);
    t.app.cal.wl.phase = Phase::Waiting;
    assert_eq!(wireless_status(&t.app), "Waiting for Calibre\u{2026}");
    feed(&mut t, WMsg::Found("10.0.0.5".into()));
    assert_eq!(wireless_status(&t.app), "Connected to 10.0.0.5");
    feed(&mut t, WMsg::Event(Event::Receiving { title: "Dune".into(), index: 3, total: 7 }));
    assert_eq!(wireless_status(&t.app), "Receiving Dune 3 of 7");
    feed(&mut t, WMsg::Event(Event::BookReceived { lpath: "a.epub".into() }));
    assert_eq!(t.app.cal.wl.received, 1);
    assert_eq!(wireless_status(&t.app), "Connected to 10.0.0.5");
    t.app.cal.wl.running = true;
    feed(&mut t, WMsg::Done(Err("calibre rejected the password".into()), vec![]));
    assert_eq!(wireless_status(&t.app), "Not connected");
    assert_eq!(t.app.cal.wl.error.as_deref(), Some("calibre rejected the password"));
    assert!(!t.app.cal.wl.running);
}

#[test]
fn connect_needs_wifi_and_stops_cleanly() {
    let mut t = rig();
    t.app.wifi_on = false;
    update(&mut t.app, &mut t.p, Msg::Connect).unwrap();
    assert_eq!(t.app.cal.wl.phase, Phase::Idle);
    assert!(t.app.cal.wl.error.is_some());
    t.app.wifi_on = true;
    update(&mut t.app, &mut t.p, Msg::Connect).unwrap();
    assert_eq!(t.app.cal.wl.phase, Phase::Waiting);
    assert!(t.app.cal.wl.running && wants_tick(&t.app));
    update(&mut t.app, &mut t.p, Msg::Disconnect).unwrap();
    assert!(t.app.cal.wl.user_stopped);
    let start = Instant::now();
    while t.app.cal.wl.running && start.elapsed() < Duration::from_secs(8) {
        tick(&mut t.app, &mut t.p).unwrap();
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!t.app.cal.wl.running, "the thread did not stop");
    assert_eq!(t.app.cal.wl.phase, Phase::Idle);
    // Auto-connect leaves a user stop alone.
    t.app.prefs.set("calibre.auto", "1");
    assert!(!wants_tick(&t.app));
}

#[test]
fn calibre_read_flags_reach_the_library() {
    let mut t = rig();
    let book = t.app.lib.all(Sort::Title).unwrap().into_iter().find(|b| b.status != Status::Finished).unwrap();
    let rootp = t.app.cal.books_dir.clone();
    let (states, ids) = reading_states(&t.app, &rootp);
    let lpath = book.path.strip_prefix(&rootp).unwrap().to_string_lossy().replace('\\', "/");
    assert!(states.iter().any(|(l, s)| *l == lpath && !s.is_read));
    t.app.cal.wl.ids = ids;
    finish_session(&mut t.app, vec![(lpath.clone(), ReadState { is_read: true, last_read: None, progress: None })]);
    assert_eq!(t.app.lib.book(book.id).unwrap().status, Status::Finished);
    finish_session(&mut t.app, vec![(lpath, ReadState { is_read: false, last_read: None, progress: None })]);
    assert_ne!(t.app.lib.book(book.id).unwrap().status, Status::Finished);
}

fn rb(id: u64, title: &str) -> RemoteBook {
    RemoteBook {
        id,
        title: title.into(),
        authors: vec!["A".into()],
        series: None,
        series_index: None,
        tags: vec![],
        formats: vec!["EPUB".into()],
        comments: String::new(),
        languages: vec![],
        raw: Default::default(),
    }
}

/// The real server worker also answers the Browse request (127.0.0.1:1 refuses at once) with
/// the current token. Wait for that answer before the test feeds its own, or it can land after
/// the test's and replace the listing with "Failed" (the old flake).
fn worker_gives_up(t: &mut T) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !matches!(t.app.cal.srv.books, Load::Failed(_)) {
        assert!(std::time::Instant::now() < end, "the worker never answered");
        std::thread::sleep(std::time::Duration::from_millis(5));
        poll_server(&mut t.app);
    }
}

#[test]
fn server_replies_fill_the_listing_and_downloads_rescan() {
    let mut t = rig();
    t.app.prefs.set("calibre.server", "127.0.0.1:1");
    update(&mut t.app, &mut t.p, Msg::Browse(Src { title: "Newest".into(), query: String::new(), order: Order::Newest })).unwrap();
    assert!(matches!(t.app.cal.srv.books, Load::Loading));
    worker_gives_up(&mut t);
    let token = t.app.cal.srv.token;
    // A stale answer is ignored.
    t.app.cal.srv.reply.send(SMsg::Books { token: token - 1, lib: "x".into(), libs: vec![], res: Err("old".into()) }).unwrap();
    let items = vec![rb(1, "One"), rb(2, "Two")];
    let page = rosie_calibre::Paged { items, total: 2, offset: 0 };
    t.app.cal.srv.reply.send(SMsg::Books { token, lib: "main".into(), libs: vec![], res: Ok(page) }).unwrap();
    poll_server(&mut t.app);
    let Load::Done(b) = &t.app.cal.srv.books else { panic!("not loaded") };
    assert_eq!(b.items.len(), 2);
    let src = b.src.clone();
    assert_eq!(t.app.cal.srv.lib.as_deref(), Some("main"));
    assert!(t.app.cal.srv.known.contains_key(&2));
    // The view builds, with and without covers.
    let _ = view(&mut t.app, Page::Books(src));
    let _ = view(&mut t.app, Page::Detail(1));
    t.app.cal.srv.reply.send(SMsg::Cover { id: 1, img: Some((2, 2, vec![0, 255, 255, 0])) }).unwrap();
    t.app.cal.srv.reply.send(SMsg::Progress { id: 1, done: 5, total: 10 }).unwrap();
    poll_server(&mut t.app);
    assert!(t.app.cal.srv.covers.get(&1).is_some_and(Option::is_some));
    assert_eq!(t.app.cal.srv.dl, Some((1, 5, 10)));
    let _ = view(&mut t.app, Page::Detail(1));
    // A book file lands in the books folder; the download reply makes Rosie rescan.
    let before = t.app.lib.all(Sort::Title).unwrap().len();
    std::fs::write(t.app.cal.books_dir.join("Dl.txt"), "A downloaded book. ".repeat(200)).unwrap();
    t.app.cal.srv.reply.send(SMsg::Downloaded { id: 1, res: Ok("Dl.txt".into()) }).unwrap();
    poll_server(&mut t.app);
    assert_eq!(t.app.lib.all(Sort::Title).unwrap().len(), before + 1);
    assert_eq!(t.app.cal.srv.notice.as_deref(), Some("Added to your library"));
    assert!(t.app.cal.srv.dl.is_none());
}

#[test]
fn all_pages_build() {
    let mut t = rig();
    for pg in [Page::Main, Page::Options, Page::Edit(Field::Url), Page::Edit(Field::Search), Page::Server, Page::Groups(Category::Tags), Page::Detail(9)] {
        let _ = view(&mut t.app, pg);
    }
}

#[test]
fn server_book_list_fills_its_pages_and_covers_follow_the_shown_page() {
    let mut t = rig();
    t.app.prefs.set("calibre.server", "127.0.0.1:1");
    let src = Src { title: "Newest".into(), query: String::new(), order: Order::Newest };
    update(&mut t.app, &mut t.p, Msg::Browse(src.clone())).unwrap();
    worker_gives_up(&mut t);
    let token = t.app.cal.srv.token;
    let items: Vec<RemoteBook> = (0..40).map(|i| rb(i, &format!("Book {i}"))).collect();
    let page = rosie_calibre::Paged { items, total: 40, offset: 0 };
    t.app.cal.srv.reply.send(SMsg::Books { token, lib: "main".into(), libs: vec![], res: Ok(page) }).unwrap();
    poll_server(&mut t.app);
    t.app.show(Screen::Cal(Page::Books(src)));
    t.app.redraw(&mut t.p, rosie_ui::refresh::Change::Screen).unwrap();
    let pages = crate::screens::check_fill(&mut t.app, &mut t.p);
    assert!(pages >= 2, "40 books need several pages");
    let i = t.app.paged.get().unwrap();
    assert!(i.shown > 0 && i.first + i.shown <= 40);
}
