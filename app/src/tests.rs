//! Drives the app through scripted touch and key events on the simulated panel.
use crate::app::{App, Msg, Screen, Tab, View};
use crate::mock;
use rosie_library::{BookId, Sort, Status};
use rosie_platform::sim::{self, SimHandle};
use rosie_platform::{Event, Key, Platform, Rect, TouchPhase, Waveform};
use rosie_ui::refresh::Change;
use rosie_ui::widget::KeyPress;

struct Rig {
    /// Each rig has its own platform root, so tests can run in parallel.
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
        let root = mock::TempRoot::new("test");
        let (mut p, st) = sim::headless_in(root.path());
        mock::write_demo_library(&p.system.paths().books).unwrap();
        let mut app = App::new(&p, true);
        mock::apply_demo_state(&mut app.lib, false).unwrap();
        app.changed();
        app.redraw(&mut p, Change::Screen).unwrap();
        Rig { _root: root, p, st, app, t: 1000 }
    }
    fn run(&mut self) {
        while self.app.step(&mut self.p, None).unwrap() {}
    }
    fn down(&mut self, x: i32, y: i32) {
        self.t += 300;
        self.st.borrow_mut().script.push_back(vec![touch(TouchPhase::Down, x, y, self.t)]);
        self.app.step(&mut self.p, None).unwrap();
    }
    fn up(&mut self, x: i32, y: i32) {
        self.t += 80;
        self.st.borrow_mut().script.push_back(vec![touch(TouchPhase::Up, x, y, self.t)]);
        self.app.step(&mut self.p, None).unwrap();
    }
    fn tap(&mut self, x: i32, y: i32) {
        self.down(x, y);
        self.up(x, y);
    }
    fn swipe_left(&mut self) {
        self.t += 300;
        let t = self.t;
        let mut s = self.st.borrow_mut();
        s.script.push_back(vec![touch(TouchPhase::Down, 650, 600, t)]);
        s.script.push_back(vec![touch(TouchPhase::Move, 500, 600, t + 30)]);
        s.script.push_back(vec![touch(TouchPhase::Up, 300, 600, t + 60)]);
        drop(s);
        self.run();
    }
    fn key(&mut self, key: Key) {
        self.t += 300;
        self.st.borrow_mut().script.push_back(vec![Event::Key { key, down: true, time_ms: self.t }]);
        self.run();
    }
    fn refreshes(&self) -> usize {
        self.st.borrow().refreshes.len()
    }
    fn last(&self) -> rosie_platform::Refresh {
        *self.st.borrow().refreshes.last().unwrap()
    }
    /// The page of the open book.
    fn page(&self) -> usize {
        self.app.reader.as_ref().expect("a book is open").page
    }
    /// Every message on the screen that `pred` accepts, with its press rect.
    fn find_all(&self, pred: impl Fn(&Msg) -> bool) -> Vec<(Msg, Rect)> {
        let mut out: Vec<(Msg, Rect)> = Vec::new();
        for y in (0..1200).step_by(4) {
            for x in (0..825).step_by(4) {
                if let Some((m, r)) = self.app.hit(x, y) {
                    if pred(&m) && !out.iter().any(|(m2, _)| *m2 == m) {
                        out.push((m, r));
                    }
                }
            }
        }
        out
    }
    /// Press rect of the first control (scanning the screen) that sends `want`.
    fn find(&self, want: &Msg) -> Rect {
        for y in (0..1200).step_by(3) {
            for x in (0..825).step_by(3) {
                if let Some((m, r)) = self.app.hit(x, y) {
                    // Skip wide targets (a slider track also sends in-between values).
                    if &m == want && r.w <= 120 || &m == want && !matches!(m, Msg::Brightness(_)) {
                        return r;
                    }
                }
            }
        }
        panic!("no control sends {want:?}");
    }
    /// The Settings tab is paged: turn to the page that has `want` (if any does).
    fn page_to(&mut self, want: &Msg) {
        if self.app.screen != Screen::Root(Tab::Settings) {
            return;
        }
        let has = |app: &App| (0..1200).step_by(3).any(|y| (0..825).step_by(3).any(|x| app.hit(x, y).is_some_and(|(m, _)| &m == want)));
        for pg in 0..self.app.pages.max(1) {
            if has(&self.app) {
                return;
            }
            self.app.page = pg + 1;
            self.app.redraw(&mut self.p, Change::Content).unwrap();
        }
        self.app.page = 0;
        self.app.redraw(&mut self.p, Change::Content).unwrap();
    }
    fn tap_msg(&mut self, want: &Msg) {
        self.page_to(want);
        let r = self.find(want);
        self.tap(r.x + r.w as i32 / 2, r.y + r.h as i32 / 2);
    }
}

const FULL: Rect = Rect::new(0, 0, 825, 1200);

fn is_full_grey(r: &rosie_platform::Refresh) -> bool {
    r.rect == FULL && matches!(r.waveform, Waveform::Gl16 | Waveform::Gc16)
}

#[test]
fn flow() {
    let mut r = Rig::new();
    // Start: Home, whole screen GL16.
    let first = r.st.borrow().refreshes[0];
    assert_eq!((first.rect, first.waveform, first.full), (FULL, Waveform::Gl16, false));
    assert_eq!(r.app.screen, Screen::Root(Tab::Home));
    assert!(r.st.borrow().screen.iter().any(|&v| v == 0), "something was drawn");

    // Library tab.
    r.tap(309, 1150);
    assert_eq!(r.app.screen, Screen::Root(Tab::Library));
    assert_eq!(r.app.view, View::Grid);
    assert!(is_full_grey(&r.last()));

    // Swipe left: page 2.
    assert_eq!(r.app.page, 0);
    let n = r.refreshes();
    r.swipe_left();
    assert_eq!(r.app.page, 1);
    assert!(r.refreshes() > n);

    // Page keys.
    r.key(Key::PageBack);
    assert_eq!(r.app.page, 0);
    r.key(Key::PageForward);
    assert_eq!(r.app.page, 1);
    r.key(Key::PageBack);

    // A cover opens Details; Back returns to the Library.
    r.tap(100, 400);
    assert!(matches!(r.app.screen, Screen::Details(_)), "{:?}", r.app.screen);
    r.key(Key::Back);
    assert_eq!(r.app.screen, Screen::Root(Tab::Library));

    // Home and Menu keys.
    // Menu opens the quick settings over the screen, and closes them.
    r.key(Key::Menu);
    assert!(r.app.quick.open);
    assert_eq!(r.app.screen, Screen::Root(Tab::Library));
    r.key(Key::Menu);
    assert!(!r.app.quick.open);
    r.key(Key::Home);
    assert_eq!(r.app.screen, Screen::Root(Tab::Home));
}

#[test]
fn pressed_feedback_comes_first() {
    let mut r = Rig::new();
    let id = r.app.current().unwrap().id;
    let btn = r.find(&Msg::Read(id));
    let n = r.refreshes();
    r.down(btn.x + 20, btn.y + 20);
    assert_eq!(r.refreshes(), n + 1);
    let a2 = r.last();
    assert_eq!((a2.rect, a2.waveform), (btn, Waveform::A2));
    // The button is inverted on the panel.
    let px = r.st.borrow().screen[((btn.y + 20) as u32 * 825 + btn.x as u32 + 4) as usize];
    assert_eq!(px, 255, "primary button (black) shows inverted");
    assert_eq!(r.app.screen, Screen::Root(Tab::Home));
    r.up(btn.x + 20, btn.y + 20);
    assert_eq!(r.app.screen, Screen::Reader(id));
    assert!(r.refreshes() > n + 1);
    // Leaving the book is a full GC16.
    r.key(Key::Back);
    assert_eq!(r.last().waveform, Waveform::Gc16);
    assert_eq!(r.app.screen, Screen::Root(Tab::Home));
}

#[test]
fn cancelled_press_is_restored() {
    let mut r = Rig::new();
    let id = r.app.current().unwrap().id;
    let btn = r.find(&Msg::Read(id));
    let before = r.st.borrow().screen.clone();
    r.down(btn.x + 20, btn.y + 20);
    assert_ne!(r.st.borrow().screen, before);
    // Slide away, then lift: swipe-like move cancels the tap.
    r.t += 50;
    let t = r.t;
    r.st.borrow_mut().script.push_back(vec![touch(TouchPhase::Move, btn.x + 20, btn.y + 120, t)]);
    r.st.borrow_mut().script.push_back(vec![touch(TouchPhase::Up, btn.x + 20, btn.y + 120, t + 20)]);
    r.run();
    assert_eq!(r.st.borrow().screen, before);
    assert_eq!(r.app.screen, Screen::Root(Tab::Home));
}

#[test]
fn settings_slider_and_toggle() {
    let mut r = Rig::new();
    r.tap(700, 1150);
    assert_eq!(r.app.screen, Screen::Root(Tab::Settings));
    r.tap_msg(&Msg::Set(crate::settings::Msg::Open(crate::settings::Page::Frontlight)));
    assert_eq!(r.app.brightness, 60);
    let n = r.refreshes();
    r.tap_msg(&Msg::Brightness(65));
    assert_eq!(r.app.brightness, 65);
    assert!(r.refreshes() > n);
    let last = r.last();
    assert_ne!(last.rect, FULL, "a slider step is a partial refresh");
    assert!(r.st.borrow().refreshes[n..].iter().all(|x| x.rect != FULL));

    assert!(r.app.light_on);
    r.tap_msg(&Msg::ToggleLight);
    assert!(!r.app.light_on);
    assert_eq!(r.app.brightness, 65, "slider value is kept while the light is off");
    r.tap_msg(&Msg::ToggleLight);
    assert!(r.app.light_on);

    // Refresh interval (on the tab) cycles 8 -> 16 -> never -> 4 -> 8.
    r.key(Key::Back);
    assert_eq!(r.app.full_every(), 8);
    r.tap_msg(&Msg::CycleFull);
    assert_eq!(r.app.full_every(), 16);
}

#[test]
fn library_sort_sheet_and_mark_finished() {
    let mut r = Rig::new();
    r.tap(309, 1150);
    r.tap_msg(&Msg::OpenSort);
    assert!(r.app.sort_open);
    r.tap_msg(&Msg::SetSort(Sort::Title));
    assert!(!r.app.sort_open);
    assert_eq!(r.app.sort, Sort::Title);
    // Tapping outside closes without a selection.
    r.tap_msg(&Msg::OpenSort);
    r.tap(400, 150);
    assert!(!r.app.sort_open);
    assert_eq!(r.app.sort, Sort::Title);

    // Details: mark as finished toggles.
    r.tap(100, 400);
    let Screen::Details(id) = r.app.screen.clone() else { panic!("{:?}", r.app.screen) };
    r.tap_msg(&Msg::ToggleFinished(id));
    assert_eq!(r.app.lib.book(id).unwrap().status, Status::Finished, "stored in the library");
    r.tap_msg(&Msg::ToggleFinished(id));
    assert_eq!(r.app.lib.book(id).unwrap().status, Status::New);
}

#[test]
fn every_tenth_screen_change_is_gc16() {
    let mut r = Rig::new();
    // The first screen was number 1.
    let mut screens = 1;
    for i in 0..22 {
        let tab = if i % 2 == 0 { Tab::Library } else { Tab::Home };
        let n = r.refreshes();
        r.app.update(Msg::Tab(tab));
        r.app.redraw(&mut r.p, Change::Screen).unwrap();
        screens += 1;
        assert_eq!(r.refreshes(), n + 1);
        let got = r.last();
        if screens % 10 == 0 {
            assert_eq!((got.waveform, got.full), (Waveform::Gc16, true), "screen {screens}");
        } else {
            assert_eq!((got.waveform, got.full), (Waveform::Gl16, false), "screen {screens}");
        }
    }
}

#[test]
fn long_press_with_virtual_time() {
    let mut r = Rig::new();
    r.tap(309, 1150);
    // Finger stays down; the script ends; the long press fires from the timer.
    r.t += 300;
    let t = r.t;
    r.st.borrow_mut().script.push_back(vec![touch(TouchPhase::Down, 100, 400, t)]);
    r.run();
    assert!(matches!(r.app.screen, Screen::Details(_)), "{:?}", r.app.screen);
}

fn open_current(r: &mut Rig) -> BookId {
    let id = r.app.current().expect("a book is being read").id;
    // The cover on Home opens Details; its Continue button opens the book.
    r.tap_msg(&Msg::Open(id));
    assert_eq!(r.app.screen, Screen::Details(id));
    r.tap_msg(&Msg::Read(id));
    assert_eq!(r.app.screen, Screen::Reader(id));
    id
}

#[test]
fn status_bar_uses_the_platform_clock() {
    let r = Rig::new();
    assert_eq!(r.app.time(), "9:41");
}

#[test]
fn demo_library_is_loaded() {
    let r = Rig::new();
    assert_eq!(r.app.all(Sort::Title).len(), 36);
    assert!(r.app.current().is_some());
    assert_eq!(r.app.recently_added(4).len(), 4);
}

#[test]
fn reader_pages_progress_and_reopen() {
    let mut r = Rig::new();
    let id = open_current(&mut r);
    let start = r.page();
    let pages = r.app.reader.as_ref().unwrap().pages;
    assert!(pages >= 5, "{pages} pages");
    assert!(start > 0 && start < pages - 3, "demo state puts the reader mid-book: {start}");
    assert!(r.st.borrow().screen.iter().any(|&v| v == 0), "page text is drawn");

    // A page key: next page, a page-turn refresh.
    let n = r.refreshes();
    r.key(Key::PageForward);
    assert_eq!(r.page(), start + 1);
    assert!(r.refreshes() > n);
    assert!(matches!(r.last().waveform, Waveform::Gl16 | Waveform::Gc16), "{:?}", r.last());
    // A tap on the right two thirds: next; on the left third: back.
    r.tap(700, 700);
    assert_eq!(r.page(), start + 2);
    r.tap(100, 700);
    assert_eq!(r.page(), start + 1);
    r.swipe_left();
    assert_eq!(r.page(), start + 2);
    r.key(Key::PageBack);
    r.key(Key::PageBack);
    assert_eq!(r.page(), start);
    r.key(Key::PageForward);
    r.key(Key::PageForward);
    let at = r.page();
    assert_eq!(at, start + 2);

    // The place is in the library after each turn.
    let b = r.app.lib.book(id).unwrap();
    assert!((b.progress - (at + 1) as f32 / pages as f32).abs() < 1e-4, "{} at page {at}", b.progress);
    assert!(r.app.lib.location(id).unwrap().is_some());

    // Leaving: GC16, back on Details; reopening returns to the same page.
    r.key(Key::Back);
    assert_eq!(r.last().waveform, Waveform::Gc16);
    assert_eq!(r.app.screen, Screen::Details(id));
    assert!(r.app.reader.is_none());
    r.tap_msg(&Msg::Read(id));
    assert_eq!(r.page(), at);
}

#[test]
fn reader_first_page_and_last_page_clamp() {
    let mut r = Rig::new();
    // A book not started opens on its first page; going back stays there.
    let b = r.app.all(Sort::Title).iter().find(|b| b.status == Status::New).unwrap().id;
    r.app.update(Msg::Open(b));
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    r.tap_msg(&Msg::Read(b));
    assert_eq!(r.page(), 0);
    r.key(Key::PageBack);
    assert_eq!(r.page(), 0);
    // Leaving without turning does not start the book.
    r.key(Key::Back);
    assert_eq!(r.app.lib.book(b).unwrap().status, Status::New);
    r.tap_msg(&Msg::Read(b));
    for _ in 0..200 {
        r.key(Key::PageForward);
    }
    let pages = r.app.reader.as_ref().unwrap().pages;
    assert_eq!(r.page(), pages - 1);
    // The last page is the end of the book.
    assert_eq!(r.app.lib.book(b).unwrap().status, Status::Finished);
}

#[test]
fn reader_menu_text_size_and_contents() {
    let mut r = Rig::new();
    let id = open_current(&mut r);
    // The centre of the page opens the menu, a tap on the page closes it.
    assert!(!r.app.reader.as_ref().unwrap().menu);
    r.tap(412, 600);
    assert!(r.app.reader.as_ref().unwrap().menu);
    assert_eq!(r.app.screen, Screen::Reader(id));
    r.tap(412, 600);
    assert!(!r.app.reader.as_ref().unwrap().menu);
    // The top band does too.
    r.tap(600, 60);
    assert!(r.app.reader.as_ref().unwrap().menu);

    // Bigger text: more pages, the same place in the book.
    let pages = r.app.reader.as_ref().unwrap().pages;
    let loc = r.app.reader.as_ref().unwrap().location_text();
    r.tap_msg(&Msg::TextSize(1));
    r.tap_msg(&Msg::TextSize(1));
    let rd = r.app.reader.as_ref().unwrap();
    assert!(rd.pages > pages, "{} -> {}", pages, rd.pages);
    assert!(rd.menu, "the menu stays open");
    assert_eq!(r.app.font_pt, 13.0);
    assert_eq!(rd.location_text().split(':').next(), loc.split(':').next(), "same chapter");

    // Contents: a page of chapters; a tap jumps to the chapter's first page.
    r.tap_msg(&Msg::OpenToc);
    assert_eq!(r.app.screen, Screen::Contents(id));
    let gotos = r.find_all(|m| matches!(m, Msg::Goto(_)));
    assert!(gotos.len() >= 4, "{} chapters listed", gotos.len());
    let Msg::Goto(target) = gotos[2].0.clone() else { unreachable!() };
    assert!(target > 0);
    let at = gotos[2].1;
    r.tap(at.x + 100, at.y + at.h as i32 / 2);
    assert_eq!(r.app.screen, Screen::Reader(id));
    assert_eq!(r.page(), target);
    assert!(!r.app.reader.as_ref().unwrap().menu);
    // Back from Contents returns to the book without jumping.
    r.tap(412, 600);
    r.tap_msg(&Msg::OpenToc);
    r.key(Key::Back);
    assert_eq!(r.app.screen, Screen::Reader(id));
    assert_eq!(r.page(), target);
    assert!(r.app.reader.is_some());
}

#[test]
fn search_narrows_as_you_type_and_opens_details() {
    let mut r = Rig::new();
    r.tap(309, 1150);
    r.tap_msg(&Msg::OpenSearch);
    assert_eq!(r.app.screen, Screen::Search);
    assert!(r.app.search.kb_open);
    assert!(r.app.search.results.is_empty());
    let mut counts = Vec::new();
    for c in "dun".chars() {
        r.tap_msg(&Msg::Key(KeyPress::Char(c)));
        counts.push(r.app.search.results.len());
    }
    assert_eq!(r.app.search.query, "dun");
    assert!(counts[0] > counts[1] && counts[1] >= counts[2], "{counts:?}");
    assert_eq!(counts[2], 4, "the four Dune books");
    // Backspace widens again.
    r.tap_msg(&Msg::Key(KeyPress::Backspace));
    assert_eq!(r.app.search.results.len(), counts[1]);
    r.tap_msg(&Msg::Key(KeyPress::Char('n')));

    // Enter hides the keyboard; the field brings it back.
    r.tap_msg(&Msg::Key(KeyPress::Enter));
    assert!(!r.app.search.kb_open);
    assert_eq!(r.app.search.results.len(), 4);
    r.tap_msg(&Msg::ShowKeyboard);
    assert!(r.app.search.kb_open);
    r.tap_msg(&Msg::Key(KeyPress::Enter));

    // A result opens Details; Back returns to the same search.
    let opens = r.find_all(|m| matches!(m, Msg::Open(_)));
    assert_eq!(opens.len(), 4);
    let (Msg::Open(id), rect) = opens[0].clone() else { unreachable!() };
    r.tap(rect.x + 300, rect.y + rect.h as i32 / 2);
    assert_eq!(r.app.screen, Screen::Details(id));
    r.key(Key::Back);
    assert_eq!(r.app.screen, Screen::Search);
    assert_eq!(r.app.search.query, "dun");
    // Nothing found says so.
    r.tap_msg(&Msg::ShowKeyboard);
    r.tap_msg(&Msg::Key(KeyPress::Char('q')));
    assert!(r.app.search.results.is_empty());
}

#[test]
fn covers_come_from_the_library_or_a_placeholder() {
    let r = Rig::new();
    let books = r.app.all(Sort::Title);
    assert!(books.iter().all(|b| b.cover_thumb.as_ref().is_some_and(|p| p.exists())));
    let mut text = rosie_ui::text::Text::new();
    let ph = crate::widgets::placeholder(&mut text, "A Book Without a Cover", 196, 294);
    assert_eq!(ph.pixels.len(), 196 * 294);
    assert!(ph.pixels.iter().filter(|&&v| v == rosie_ui::theme::FILL).count() > 196 * 294 / 2);
    assert!(ph.pixels.iter().any(|&v| v < 60), "the title is drawn");
}

#[test]
fn library_lists_fill_their_pages() {
    let mut r = Rig::new();
    r.app.show(Screen::Root(Tab::Library));
    for v in [View::Grid, View::List, View::Authors, View::Series, View::Collections, View::Folders] {
        r.app.view = v;
        r.app.page = 0;
        r.app.redraw(&mut r.p, Change::Screen).unwrap();
        if r.app.paged.get().is_none() {
            continue;
        }
        let pages = crate::screens::check_fill(&mut r.app, &mut r.p);
        if v == View::Grid || v == View::List {
            assert!(pages >= 2, "{v:?}: {pages} pages");
        }
    }
}

#[test]
fn search_results_and_contents_fill_their_pages() {
    let mut r = Rig::new();
    r.tap(309, 1150);
    r.tap_msg(&Msg::OpenSearch);
    r.app.search.kb_open = false;
    r.app.search.query = "a".into();
    crate::screens::search::refresh(&mut r.app);
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    assert!(!r.app.search.results.is_empty());
    crate::screens::check_fill(&mut r.app, &mut r.p);

    let id = r.app.current().unwrap().id;
    r.app.show(Screen::Reader(id));
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    r.app.push(Screen::Contents(id));
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    crate::screens::check_fill(&mut r.app, &mut r.p);
}

#[test]
fn folders_view_lists_folders_and_opens_one() {
    let mut r = Rig::new();
    r.app.show(Screen::Root(Tab::Library));
    r.app.update(Msg::SetView(View::Folders));
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    // Follow folders down from the top until one that holds books directly.
    let mut f = r.app.lib.folder(None).unwrap();
    assert!(!f.folders.is_empty() || !f.books.is_empty());
    let mut opened = 0;
    while f.books.is_empty() && !f.folders.is_empty() {
        let e = f.folders[0].clone();
        assert!(e.count > 0);
        r.tap_msg(&Msg::OpenFolder(e.path.clone()));
        assert_eq!(r.app.screen, Screen::Folder(e.path.clone()));
        opened += 1;
        f = r.app.lib.folder(Some(&e.path)).unwrap();
    }
    assert!(opened >= 1 && !f.books.is_empty());
    // The books of the folder are tappable rows.
    r.find(&Msg::Open(f.books[0].id));
    // Back goes up one folder at a time, then to the Library tab on the Folders view.
    for _ in 0..opened {
        r.key(Key::Back);
    }
    assert_eq!(r.app.screen, Screen::Root(Tab::Library));
    assert_eq!(r.app.view, View::Folders);
}

#[test]
fn reader_starts_at_the_seeded_progress() {
    let mut r = Rig::new();
    let b = r.app.all(Sort::Title).iter().find(|b| b.status == Status::New).unwrap().id;
    r.app.lib.set_progress(b, 0.5, "").unwrap();
    assert!(r.app.lib.location(b).unwrap().map_or(true, |l| l.parse::<rosie_reader::Location>().is_err()));
    r.app.update(Msg::Open(b));
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    r.tap_msg(&Msg::Read(b));
    let pages = r.app.reader.as_ref().unwrap().pages;
    assert_eq!(r.page(), ((0.5f64 * pages as f64).floor() as usize).min(pages - 1));
}
