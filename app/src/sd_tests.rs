//! The SD card as a library source, the eject action and the status light, on the sim.
use crate::app::{App, Msg, Screen, Tab};
use crate::mock;
use crate::sd::{self, Source};
use crate::settings::{Msg as SMsg, Page};
use rosie_library::{Book, Sort};
use rosie_platform::sim::{self, SimHandle};
use rosie_platform::storage::{SdState, StatusLight};
use rosie_platform::Platform;
use rosie_ui::refresh::Change;
use std::path::{Path, PathBuf};

struct Rig {
    _root: mock::TempRoot,
    p: Platform,
    st: SimHandle,
    app: App,
    sd: PathBuf,
}

/// Every file below `dir` with its size, sorted.
fn files(dir: &Path) -> Vec<(PathBuf, u64)> {
    let mut out = vec![];
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let md = e.metadata().unwrap();
            if md.is_dir() {
                todo.push(e.path());
            } else {
                out.push((e.path(), md.len()));
            }
        }
    }
    out.sort();
    out
}

impl Rig {
    /// A demo library inside, two of its books copied to the card (which is not inserted).
    fn new() -> Rig {
        let root = mock::TempRoot::new("sd");
        let (p, st) = sim::headless_in(root.path());
        let books = p.system.paths().books;
        let written = mock::write_demo_library(&books).unwrap();
        let sd = p.system.sd_mount_point().unwrap();
        std::fs::create_dir_all(sd.join("Novels")).unwrap();
        for (i, f) in written.iter().take(2).enumerate() {
            std::fs::copy(f, sd.join("Novels").join(format!("card{i}.epub"))).unwrap();
        }
        let mut app = App::new(&p, true);
        app.screen = Screen::Root(Tab::Library);
        Rig { _root: root, p, st, app, sd }
    }
    fn count(&self) -> usize {
        self.app.all(Sort::Title).len()
    }
    fn on_card(&self) -> Vec<Book> {
        self.app.all(Sort::Title).iter().filter(|b| self.app.sd.on_sd(&b.path)).cloned().collect()
    }
    /// The next tick looks at the card (the real one waits a couple of seconds).
    fn tick(&mut self) {
        self.app.sd.last = None;
        self.app.tick(&mut self.p).unwrap();
    }
    fn insert(&mut self) {
        self.st.borrow_mut().sd_insert();
        self.tick();
    }
    fn set(&mut self, m: crate::settings::storage::Msg) {
        self.app.dispatch(&mut self.p, Msg::Set(SMsg::Storage(m))).unwrap();
    }
    fn find(&self, want: &Msg) -> bool {
        (0..1200).step_by(3).any(|y| (0..825).step_by(3).any(|x| self.app.hit(x, y).is_some_and(|(m, _)| &m == want)))
    }
}

#[test]
fn state_decides_the_sources() {
    let sd = Path::new("/mnt/sd");
    assert_eq!(sd::sources(Some(sd), true), (vec![sd.to_path_buf()], vec![]));
    assert_eq!(sd::sources(Some(sd), false), (vec![], vec![sd.to_path_buf()]));
    assert_eq!(sd::sources(None, false), (vec![], vec![]));
    assert!(Source::Sd.keeps(true) && !Source::Sd.keeps(false));
    assert!(Source::Internal.keeps(false) && !Source::Internal.keeps(true));
    assert!(Source::All.keeps(true) && Source::All.keeps(false));
}

#[test]
fn the_card_is_not_excluded_and_rosies_folders_are() {
    for sd in ["/mnt/sd", "/mnt/sd/books"] {
        let paths = rosie_platform::Paths {
            books: "/mnt/ext1".into(),
            data: "/mnt/ext1/eros/rosie".into(),
            logos: "/mnt/ext1/eros/logos".into(),
            boot_assets: "/mnt/ext1/boot-assets".into(),
        };
        let ex = sd::exclude_list(&paths);
        for dir in ["/mnt/ext1/eros/rosie", "/mnt/ext1/eros/logos", "/mnt/ext1/boot-assets", "/mnt/ext1/eros/apps", "/mnt/ext1/eros/app-data"] {
            assert!(ex.contains(&PathBuf::from(dir)), "{dir} must be skipped");
        }
        // The library skips a folder when the walk reaches exactly that path.
        assert!(!ex.iter().any(|e| Path::new(sd).starts_with(e) || e.starts_with("/mnt/sd")));
    }
}

#[test]
fn insert_shows_the_books_and_eject_removes_them() {
    let mut r = Rig::new();
    let internal = r.count();
    assert_eq!(internal, 36);
    assert!(!r.app.sd.mounted());
    // Insert: noticed by the tick, scanned.
    r.insert();
    assert!(r.app.sd.mounted());
    assert_eq!(r.count(), 38);
    let card = r.on_card();
    assert_eq!(card.len(), 2);
    let id = card[0].id;
    // The Library offers the source filter now.
    r.app.screen = Screen::Root(Tab::Library);
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    assert!(!r.find(&Msg::SetSource(Source::Sd)), "the storage choice is in the options sheet");
    r.app.update(Msg::OpenOptions);
    r.app.redraw(&mut r.p, Change::Content).unwrap();
    assert!(r.find(&Msg::SetSource(Source::Sd)));
    r.app.update(Msg::SetSource(Source::Sd));
    assert_eq!(r.app.source, Source::Sd);
    // Eject from the Storage page.
    r.app.dispatch(&mut r.p, Msg::Set(SMsg::Open(Page::Storage))).unwrap();
    assert!(r.find(&Msg::Set(SMsg::Storage(crate::settings::storage::Msg::Eject))));
    r.set(crate::settings::storage::Msg::Eject);
    assert_eq!(r.app.sd.note.as_deref(), Some("Safe to remove the SD card"));
    assert_eq!(r.st.borrow().sd.state, SdState::Ejected);
    assert!(!r.app.sd.mounted());
    assert_eq!(r.count(), 36);
    assert_eq!(r.app.source, Source::All);
    assert!(r.app.book(id).is_none());
    // Mount again: the same books come back with the same ids.
    r.set(crate::settings::storage::Msg::Mount);
    assert!(r.app.sd.mounted());
    assert_eq!(r.count(), 38);
    assert!(r.app.book(id).is_some());
    // Pulled out without ejecting.
    r.st.borrow_mut().sd_remove();
    r.tick();
    assert_eq!(r.app.sd.state, Some(SdState::Absent));
    assert_eq!(r.count(), 36);
}

#[test]
fn a_busy_card_stays_mounted_with_the_reason() {
    let mut r = Rig::new();
    r.insert();
    r.st.borrow_mut().sd.busy = true;
    r.set(crate::settings::storage::Msg::Eject);
    assert_eq!(r.app.sd.note.as_deref(), Some("SD card is busy"));
    assert!(r.app.sd.mounted());
    assert_eq!(r.count(), 38);
    r.st.borrow_mut().sd.busy = false;
    r.set(crate::settings::storage::Msg::Eject);
    assert_eq!(r.app.sd.note.as_deref(), Some("Safe to remove the SD card"));
}

#[test]
fn ejecting_closes_the_open_book_and_a_removed_book_does_not_open() {
    let mut r = Rig::new();
    r.insert();
    let id = r.on_card()[0].id;
    r.app.show(Screen::Reader(id));
    assert!(r.app.reader.as_ref().is_some_and(|x| x.error.is_none() && x.doc().is_some()));
    // Eject while reading (as a keypress from quick settings would): the book closes.
    r.set(crate::settings::storage::Msg::Eject);
    assert!(r.app.reader.is_none());
    assert_eq!(r.app.screen, Screen::Root(Tab::Library));
    // Opening it now fails with a message, not a crash.
    r.app.show(Screen::Reader(id));
    let err = r.app.reader.as_ref().unwrap().error.clone();
    assert!(err.is_some_and(|e| e.contains("no longer in the library")));
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    // The card pulled out while a book is open: left at once.
    r.set(crate::settings::storage::Msg::Mount);
    r.app.show(Screen::Reader(id));
    assert!(r.app.reader.as_ref().is_some_and(|x| x.doc().is_some()));
    r.st.borrow_mut().sd_remove();
    r.tick();
    assert!(r.app.reader.is_none());
    assert_eq!(r.app.screen, Screen::Root(Tab::Library));
}

#[test]
fn rosie_never_writes_to_the_card() {
    let mut r = Rig::new();
    let before = files(&r.sd);
    r.insert();
    let id = r.on_card()[0].id;
    r.app.show(Screen::Details(id));
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    r.app.show(Screen::Reader(id));
    r.app.update(Msg::PageNext);
    r.app.update(Msg::ToggleFinished(id));
    r.app.show(Screen::Root(Tab::Home));
    r.set(crate::settings::storage::Msg::Eject);
    r.set(crate::settings::storage::Msg::Mount);
    assert_eq!(files(&r.sd), before, "something was written to the card");
    // Reading state is kept in the internal database, thumbnails in its data folder.
    let b = r.app.book(id).unwrap();
    assert!(b.cover_thumb.is_none_or(|t| !r.app.sd.on_sd(&t)));
}

#[test]
fn status_light_is_a_word_in_the_books_eros_folder() {
    let mut r = Rig::new();
    let f = r.p.system.paths().books.join("eros/status-light");
    assert_eq!(r.app.sd.light, StatusLight::Charging);
    r.set(crate::settings::storage::Msg::SetLight(StatusLight::ChargingStorage));
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "charging+storage\n");
    assert_eq!(r.st.borrow().led_log, ["apply charging+storage"]);
    r.set(crate::settings::storage::Msg::SetLight(StatusLight::Off));
    assert_eq!(std::fs::read_to_string(&f).unwrap().trim(), "off");
    assert_eq!(r.p.system.status_light(), StatusLight::Off);
    // The page shows the three choices.
    r.app.dispatch(&mut r.p, Msg::Set(SMsg::Open(Page::StatusLight))).unwrap();
    for l in StatusLight::ALL {
        assert!(r.find(&Msg::Set(SMsg::Storage(crate::settings::storage::Msg::SetLight(l)))), "{l:?}");
    }
    // A garbage file reads as Charging, also after a restart.
    std::fs::write(&f, "blue\n").unwrap();
    assert_eq!(App::new(&r.p, true).sd.light, StatusLight::Charging);
}

#[test]
fn storage_page_and_root_rows() {
    let mut r = Rig::new();
    r.insert();
    r.app.dispatch(&mut r.p, Msg::Set(SMsg::Open(Page::Storage))).unwrap();
    sd::settle_space(&mut r.app, &r.p);
    assert!(r.app.sd.internal_space.is_some() && r.app.sd.sd_space.is_some());
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    assert!(r.find(&Msg::Set(SMsg::Storage(crate::settings::storage::Msg::Eject))));
    assert_eq!(r.app.sd.summary(), "SD card: ready");
}

// ---- free space is never asked for on the UI thread

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

impl Rig {
    fn slow(&self, ms: u64) {
        self.st.borrow().space_delay_ms.store(ms, Ordering::SeqCst);
    }
    fn calls(&self) -> usize {
        self.st.borrow().space_calls.load(Ordering::SeqCst)
    }
    /// Tick until the background answers are in (the way the event loop does).
    fn wait_space(&mut self) {
        let until = Instant::now() + Duration::from_secs(10);
        while self.app.wants_tick() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
            self.app.tick(&mut self.p).unwrap();
        }
    }
}

#[test]
fn card_insert_and_storage_page_do_not_wait_for_free_space() {
    let mut r = Rig::new();
    r.slow(3000);
    let t = Instant::now();
    r.insert();
    r.app.dispatch(&mut r.p, Msg::Set(SMsg::Open(Page::Storage))).unwrap();
    assert!(t.elapsed() < Duration::from_millis(2000), "the UI thread waited for statvfs: {:?}", t.elapsed());
    // The placeholder, and the loop is told to wake for the answer.
    assert!(r.app.sd.internal_checking() && r.app.sd.sd_checking());
    assert!(r.app.sd.sd_space.is_none() && r.app.wants_tick());
    // Then the values arrive by tick, and the page can be redrawn with them.
    r.wait_space();
    assert!(!r.app.wants_tick());
    assert!(r.app.sd.internal_space.is_some() && r.app.sd.sd_space.is_some());
    assert!(!r.app.sd.sd_checking());
    r.app.redraw(&mut r.p, Change::Content).unwrap();
}

#[test]
fn answer_arrives_as_a_content_change() {
    let mut r = Rig::new();
    r.insert();
    r.app.dispatch(&mut r.p, Msg::Set(SMsg::Open(Page::Storage))).unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    let mut got = None;
    while got.is_none() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
        got = sd::tick(&mut r.app, &mut r.p).unwrap();
    }
    assert_eq!(got, Some(Change::Content));
    assert!(r.app.sd.sd_space.is_some());
}

#[test]
fn free_space_is_cached_per_mount_and_dropped_by_changes() {
    let mut r = Rig::new();
    r.insert();
    r.app.dispatch(&mut r.p, Msg::Set(SMsg::Open(Page::Storage))).unwrap();
    r.wait_space();
    assert_eq!(r.calls(), 2, "internal and card, once each");
    // Leaving and reopening the page: a cache hit, no new query.
    r.app.dispatch(&mut r.p, Msg::Back).unwrap();
    r.app.dispatch(&mut r.p, Msg::Set(SMsg::Open(Page::Storage))).unwrap();
    r.wait_space();
    assert_eq!(r.calls(), 2);
    assert!(r.app.sd.sd_space.is_some() && !r.app.wants_tick());
    // Rosie wrote to a volume: asked again (both volumes, one query each).
    sd::space_changed(&mut r.app);
    r.tick();
    r.wait_space();
    assert_eq!(r.calls(), 4);
    // The card taken out: its number goes at once and nothing is asked for it.
    r.st.borrow_mut().sd_remove();
    r.tick();
    assert!(r.app.sd.sd_space.is_none() && !r.app.sd.sd_checking());
    r.wait_space();
    // A card put in again is a new mount: asked again, and "Checking..." until it answers.
    let before = r.calls();
    r.slow(200);
    r.insert();
    assert!(r.app.sd.sd_space.is_none() && r.app.sd.sd_checking());
    r.wait_space();
    assert!(r.app.sd.sd_space.is_some());
    assert!(r.calls() > before);
}

#[test]
fn an_answer_for_an_ejected_card_is_dropped() {
    let mut r = Rig::new();
    r.slow(300);
    r.insert();
    r.app.dispatch(&mut r.p, Msg::Set(SMsg::Open(Page::Storage))).unwrap();
    r.set(crate::settings::storage::Msg::Eject);
    assert!(!r.app.sd.mounted());
    r.slow(0);
    r.wait_space();
    assert!(r.app.sd.sd_space.is_none(), "the old card's number was kept");
    assert!(!r.app.sd.sd_checking());
}

#[test]
fn no_free_space_query_without_a_screen_that_shows_it() {
    let mut r = Rig::new();
    r.insert();
    r.app.dispatch(&mut r.p, Msg::Tab(Tab::Library)).unwrap();
    r.app.dispatch(&mut r.p, Msg::Tab(Tab::Settings)).unwrap();
    r.tick();
    assert_eq!(r.calls(), 0);
    assert!(!r.app.wants_tick());
}
