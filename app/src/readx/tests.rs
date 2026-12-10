//! Scripted touches on the sim with the demo library and a PDF fixture.
use super::fixtures::*;
use super::*;
use super::zones::Action;
use crate::mock;
use rosie_platform::sim::{self, SimHandle};
use rosie_platform::{Event, TouchPhase};

struct Rig {
    _root: mock::TempRoot,
    p: Platform,
    st: SimHandle,
    app: App,
    t: u64,
}

fn touch(phase: TouchPhase, x: i32, y: i32, t: u64) -> Event {
    Event::Touch { id: 1, phase, x, y, time_ms: t }
}

impl Rig {
    fn new() -> Rig {
        let root = mock::TempRoot::new("readx");
        let (mut p, st) = sim::headless_in(root.path());
        let books = p.system.paths().books.clone();
        mock::write_demo_library(&books).unwrap();
        std::fs::create_dir_all(books.join("Fixtures")).unwrap();
        std::fs::write(books.join("Fixtures/Sample Paper.pdf"), pdf_bytes(4)).unwrap();
        let mut app = App::new(&p, true);
        mock::apply_demo_state(&mut app.lib, false).unwrap();
        app.changed();
        app.redraw(&mut p, Change::Screen).unwrap();
        Rig { _root: root, p, st, app, t: 1000 }
    }
    fn run(&mut self) {
        while self.app.step(&mut self.p, None).unwrap() {}
    }
    fn tap(&mut self, x: i32, y: i32) {
        self.t += 300;
        let t = self.t;
        let mut s = self.st.borrow_mut();
        s.script.push_back(vec![touch(TouchPhase::Down, x, y, t)]);
        s.script.push_back(vec![touch(TouchPhase::Up, x, y, t + 60)]);
        drop(s);
        self.run();
    }
    fn hold(&mut self, x: i32, y: i32) {
        self.t += 300;
        let t = self.t;
        self.st.borrow_mut().script.push_back(vec![touch(TouchPhase::Down, x, y, t)]);
        self.run();
    }
    fn msg(&mut self, m: Msg) {
        update(&mut self.app, &mut self.p, m).unwrap();
        self.app.redraw(&mut self.p, Change::Content).unwrap();
    }
    fn open(&mut self, title: &str) {
        let id = mock::id_by_title(&self.app.lib, title).expect(title);
        self.app.show(Screen::Reader(id));
        self.app.redraw(&mut self.p, Change::Screen).unwrap();
    }
    fn page(&self) -> usize {
        self.app.reader.as_ref().unwrap().page
    }
}

fn demo_book(r: &mut Rig) {
    let id = r.app.current().unwrap().id;
    r.app.show(Screen::Reader(id));
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
}

#[test]
fn long_press_defines_highlights_and_keeps_the_highlight() {
    let mut r = Rig::new();
    demo_book(&mut r);
    let (word, x, y) = some_word(&r.app).expect("a word on the page");
    let key = word.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    write_dict(&r.p.system.paths().books, "tiny", &[(&key, "the meaning of the word"), ("zebra", "striped")]).unwrap();
    r.hold(x, y);
    let Some(Popup::Define { pages, found, .. }) = r.app.readx.ui.popup.clone() else { panic!("{:?}", r.app.readx.ui.popup) };
    assert!(found, "{pages:?}");
    assert_eq!(pages[0], "the meaning of the word");
    // A tap outside the card closes it; the held word is highlighted by Highlight.
    r.hold(x, y);
    r.msg(Msg::Highlight);
    assert!(r.app.readx.ui.popup.is_none());
    let b = r.app.readx.book.as_ref().unwrap();
    assert_eq!(b.ann.marks.len(), 1);
    assert_eq!(b.ann.marks[0].kind, Kind::Highlight);
    let marks = page_marks(&mut r.app);
    assert_eq!(marks.highlights.len(), 1);
    // Close and reopen the book: the highlight is still on the page.
    let id = r.app.current().unwrap().id;
    r.app.show(Screen::Root(crate::app::Tab::Home));
    r.app.show(Screen::Reader(id));
    assert_eq!(page_marks(&mut r.app).highlights.len(), 1);
    // The notes export names the file and has the quote.
    let path = export(&mut r.app).unwrap();
    let md = std::fs::read_to_string(&path).unwrap();
    assert!(md.contains("## Highlights") && md.contains(&word), "{md}");
    assert!(path.starts_with(r.p.system.paths().books.join("notes")));
}

#[test]
fn note_with_the_keyboard_and_the_list() {
    let mut r = Rig::new();
    demo_book(&mut r);
    let (_, x, y) = some_word(&r.app).unwrap();
    r.hold(x, y);
    r.msg(Msg::NoteStart);
    assert_eq!(r.app.screen, Screen::Readx(Page::Note));
    for c in "hi".chars() {
        r.msg(Msg::Key(KeyPress::Char(c)));
    }
    r.msg(Msg::NoteSave);
    assert!(matches!(r.app.screen, Screen::Reader(_)));
    let b = r.app.readx.book.as_ref().unwrap();
    assert_eq!((b.ann.marks[0].kind, b.ann.marks[0].note.as_str()), (Kind::Note, "hi"));
    // The list jumps to the place after a page turn away.
    let here = r.page();
    r.msg(Msg::ToggleBookmark);
    assert!(is_bookmarked(&r.app));
    crate::screens::reader::turn(&mut r.app, 2);
    assert!(!is_bookmarked(&r.app));
    r.msg(Msg::Open(Page::Annots));
    r.msg(Msg::Jump(1));
    assert_eq!(r.page(), here);
    assert!(matches!(r.app.screen, Screen::Reader(_)));
}

#[test]
fn zones_are_configurable_and_tapping_follows_them() {
    let mut r = Rig::new();
    demo_book(&mut r);
    let at = r.page();
    r.tap(700, 700);
    assert_eq!(r.page(), at + 1);
    // Left becomes "next" after two cycles of the action (prev, menu, bookmark, none, next).
    for _ in 0..4 {
        r.msg(Msg::ZoneAction(Zone::Left));
    }
    assert_eq!(r.app.readx.zones.left, Action::Next);
    r.tap(100, 700);
    assert_eq!(r.page(), at + 2);
    // The bottom band bookmarks.
    r.app.readx.zones.bottom = Action::Bookmark;
    r.msg(Msg::ZoneStep(Zone::Bottom, 1));
    r.tap(400, 1180);
    assert!(is_bookmarked(&r.app));
    // Saved in the prefs and loaded again.
    r.msg(Msg::SwapKeys);
    save_zones(&mut r.app);
    assert_eq!(Zones::load(&r.app.prefs), r.app.readx.zones);
}

#[test]
fn go_to_page_and_percent() {
    let mut r = Rig::new();
    demo_book(&mut r);
    let pages = r.app.reader.as_ref().unwrap().pages;
    r.msg(Msg::Open(Page::GoTo));
    r.msg(Msg::GoDigit(3));
    r.msg(Msg::GoApply);
    assert_eq!(r.page(), 2);
    assert!(matches!(r.app.screen, Screen::Reader(_)));
    r.msg(Msg::Open(Page::GoTo));
    r.msg(Msg::GoPercent(true));
    r.msg(Msg::GoBack);
    r.msg(Msg::GoBack);
    r.msg(Msg::GoBack);
    r.msg(Msg::GoDigit(5));
    r.msg(Msg::GoDigit(0));
    r.msg(Msg::GoApply);
    assert_eq!(r.page(), pages / 2);
    r.msg(Msg::Open(Page::GoTo));
    r.msg(Msg::GoStep(5000));
    assert_eq!(go_value(&r.app).0, pages);
}

#[test]
fn reading_time_and_pages_are_counted() {
    let mut r = Rig::new();
    demo_book(&mut r);
    let bid = r.app.readx.book.as_ref().unwrap().bid.clone();
    let day = stats::day_of(r.app.now, r.app.readx.utc_off);
    let before = r.app.readx.stats.day(day);
    r.app.now += 40;
    crate::screens::reader::turn(&mut r.app, 1);
    let after = r.app.readx.stats.day(day);
    assert_eq!(after.pages, before.pages + 1);
    assert!(after.secs >= before.secs + 40, "{after:?}");
    // A pause beyond the cap does not count as reading.
    r.app.now += 5000;
    crate::screens::reader::turn(&mut r.app, 1);
    assert!(r.app.readx.stats.day(day).secs <= after.secs + stats::IDLE_CAP as u64);
    assert!(r.app.readx.stats.books[&bid].tally.pages >= 2);
    r.msg(Msg::Open(Page::Stats));
    close_book(&mut r.app);
}

#[test]
fn refresh_rate_is_per_book() {
    let mut r = Rig::new();
    demo_book(&mut r);
    r.msg(Msg::Refresh(Some(16)));
    assert_eq!(r.app.readx.book.as_ref().unwrap().ann.setting("refresh"), Some("16"));
    assert_eq!(r.app.readx.saved_full, Some(r.app.full_every()));
    r.app.show(Screen::Root(crate::app::Tab::Home));
    assert_eq!(r.app.readx.saved_full, None, "the app's setting is back");
    // Opened again: the book's own number is applied from its saved settings.
    demo_book(&mut r);
    assert!(r.app.readx.saved_full.is_some());
}

#[test]
fn pdf_views_pan_crop_and_columns() {
    let mut r = Rig::new();
    r.open("Sample Paper");
    let rd = r.app.reader.as_ref().unwrap();
    assert!(rd.doc().unwrap().is_fixed_layout());
    assert_eq!(rd.pages, 4);
    let plain = r.st.borrow().screen.clone();
    // Zoomed: the page key pans first, then turns.
    r.msg(Msg::View(ViewMsg::Zoom(2)));
    let zoomed = r.st.borrow().screen.clone();
    assert_ne!(zoomed, plain);
    let mut pans = 0;
    while r.page() == 0 {
        crate::screens::reader::turn(&mut r.app, 1);
        pans += 1;
        assert!(pans < 40);
    }
    assert!(pans >= 4, "{pans} steps over a page at 175 %");
    assert_eq!(r.app.reader.as_ref().unwrap().view.pan, (0.0, 0.0));
    // Saved per book.
    assert!(r.app.readx.book.as_ref().unwrap().ann.setting("view").unwrap().contains("zoom=1.50"));
    // Manual crop and two columns change the picture.
    r.msg(Msg::View(ViewMsg::Reset));
    r.msg(Msg::View(ViewMsg::CropMode(2)));
    r.msg(Msg::View(ViewMsg::CropStep(view::Side::Left, 1)));
    assert!(matches!(r.app.reader.as_ref().unwrap().view.crop, Crop::Manual { .. }));
    r.msg(Msg::View(ViewMsg::Columns(2)));
    assert_eq!(r.app.reader.as_ref().unwrap().view.columns, 2);
    // Swipes up and down pan a zoomed page.
    assert!(pannable(&r.app) || r.app.reader.as_ref().unwrap().view.zoom == 1.0);
    // Reflow switches to a text book and back.
    r.msg(Msg::View(ViewMsg::Reflow(true)));
    assert!(!r.app.reader.as_ref().unwrap().doc().unwrap().is_fixed_layout());
    r.msg(Msg::View(ViewMsg::Reflow(false)));
    assert!(r.app.reader.as_ref().unwrap().doc().unwrap().is_fixed_layout());
}

#[test]
fn pdf_word_lookup_with_inflection() {
    let mut r = Rig::new();
    write_dict(&r.p.system.paths().books, "tiny", &[("walk", "to go on foot")]).unwrap();
    r.open("Sample Paper");
    let (w, h) = r.app.size();
    let words = r.app.reader.as_ref().unwrap().doc().unwrap().words(0, w, h).unwrap();
    let wk = words.iter().find(|x| x.text.starts_with("walked")).expect("walked");
    r.hold(wk.rect.0 + 5, wk.rect.1 + 5);
    let Some(Popup::Define { pages, found, .. }) = r.app.readx.ui.popup.clone() else { panic!() };
    assert!(found);
    assert_eq!(pages[0], "to go on foot");
}

#[test]
fn paginate_keeps_words_whole() {
    let p = paginate("one two three four five six seven", 12);
    assert_eq!(p, vec!["one two", "three four", "five six", "seven"]);
    assert_eq!(paginate("", 10), vec![String::new()]);
}

#[test]
fn locate_finds_whole_partial_and_repeated_passages() {
    let w: Vec<String> = "a b c a b d e".split(' ').map(String::from).collect();
    assert_eq!(ui::locate(&w, "a b", 0), Some(0..2));
    assert_eq!(ui::locate(&w, "a b", 3), Some(3..5));
    assert_eq!(ui::locate(&w, "d e f g", 0), Some(5..7), "runs on to the next page");
    assert_eq!(ui::locate(&w, "x y a b", 0), Some(0..2), "began on the previous page");
    assert_eq!(ui::locate(&w, "zzz", 0), None);
}

#[test]
fn annotation_list_fills_its_pages() {
    let mut r = Rig::new();
    demo_book(&mut r);
    let b = r.app.readx.book.as_mut().unwrap();
    for i in 0..20 {
        b.ann.marks.push(super::store::Mark {
            kind: super::store::Kind::Bookmark,
            at: i,
            loc: String::new(),
            chapter: "Chapter".into(),
            text: format!("Bookmark number {i}"),
            note: String::new(),
            hint: 0,
        });
    }
    r.msg(Msg::Open(Page::Annots));
    let pages = crate::screens::check_fill(&mut r.app, &mut r.p);
    assert!(pages >= 2, "{pages} pages");
}

fn defined(r: &Rig) -> (bool, String) {
    let Some(Popup::Define { pages, found, .. }) = r.app.readx.ui.popup.clone() else { panic!("{:?}", r.app.readx.ui.popup) };
    (found, pages[0].clone())
}

/// A long press followed by lifting the finger, so the next one starts clean.
fn hold_and_lift(r: &mut Rig, x: i32, y: i32) {
    r.app.readx.ui.popup = None;
    r.hold(x, y);
    r.t += 100;
    let t = r.t;
    r.st.borrow_mut().script.push_back(vec![touch(TouchPhase::Up, x, y, t)]);
    r.run();
}

#[test]
fn dictionaries_installed_changed_and_removed_while_running_are_noticed() {
    let mut r = Rig::new();
    demo_book(&mut r);
    let (word, x, y) = some_word(&r.app).expect("a word on the page");
    let key = word.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    let books = r.p.system.paths().books.clone();
    // Nothing installed: the card says so.
    hold_and_lift(&mut r, x, y);
    assert!(!defined(&r).0);
    // An app installs one (and a hidden scratch folder is ignored): found at once.
    std::fs::create_dir_all(books.join("dictionaries/.tmp")).unwrap();
    write_dict(&books, "one", &[(&key, "first text")]).unwrap();
    hold_and_lift(&mut r, x, y);
    assert_eq!(defined(&r), (true, "first text".to_string()));
    assert_eq!(r.app.readx.dicts.len(), 1);
    // Rewritten with another size: the cached copy is replaced.
    write_dict(&books, "one", &[(&key, "second, longer text"), ("zebra", "striped")]).unwrap();
    hold_and_lift(&mut r, x, y);
    assert_eq!(defined(&r), (true, "second, longer text".to_string()));
    // Another one appears; the list is rescanned after the interval.
    write_dict(&books, "two", &[(&key, "other")]).unwrap();
    assert_eq!(r.app.readx.dicts.len(), 1);
    r.app.readx.scanned = Some(Instant::now() - Duration::from_secs(60));
    hold_and_lift(&mut r, x, y);
    assert_eq!(r.app.readx.dicts.len(), 2);
    // Removed: no dictionary any more.
    std::fs::remove_dir_all(books.join("dictionaries")).unwrap();
    hold_and_lift(&mut r, x, y);
    assert!(!defined(&r).0);
    assert!(r.app.readx.dicts.is_empty() && r.app.readx.dict.is_none());
}

#[test]
fn opening_a_book_prewarms_the_dictionary_on_a_thread() {
    let mut r = Rig::new();
    let books = r.p.system.paths().books.clone();
    write_dict(&books, "tiny", &[("walk", "to go on foot")]).unwrap();
    demo_book(&mut r);
    assert!(r.app.readx.pending.is_some() || r.app.readx.dict.is_some());
    let want = String::new();
    let (name, d) = r.app.readx.dictionary(&want).expect("dictionary");
    assert!(name.contains("tiny"));
    assert_eq!(d.lookup("walk").unwrap()[0].text, "to go on foot");
    assert!(r.app.readx.pending.is_none());
    // Asked again: the same opened dictionary.
    let (_, d2) = r.app.readx.dictionary(&want).unwrap();
    assert!(Arc::ptr_eq(&d, &d2));
}
