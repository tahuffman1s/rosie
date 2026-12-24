//! Drives the app through scripted touch and key events on the simulated panel.
use crate::app::{App, Filter, Layout, Msg, Screen, Tab, View};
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
    /// On the Settings tab: go to where `want` is, the tab itself or the page of one of its
    /// categories. Stays on the tab if nothing has it.
    fn page_to(&mut self, want: &Msg) {
        use crate::settings::{Group, Msg as SMsg, Page as SPage};
        if matches!(self.app.screen, Screen::Setting(SPage::Group(_))) && !self.turn_to(want) {
            self.app.dispatch(&mut self.p, Msg::Back).unwrap();
            self.app.redraw(&mut self.p, Change::Screen).unwrap();
        }
        if self.app.screen != Screen::Root(Tab::Settings) {
            return;
        }
        if self.turn_to(want) {
            return;
        }
        for g in Group::ALL {
            self.app.dispatch(&mut self.p, Msg::Set(SMsg::Open(SPage::Group(g)))).unwrap();
            self.app.redraw(&mut self.p, Change::Screen).unwrap();
            if self.turn_to(want) {
                return;
            }
            self.app.dispatch(&mut self.p, Msg::Back).unwrap();
            self.app.redraw(&mut self.p, Change::Screen).unwrap();
        }
    }
    /// Turn the pages of the list on screen until one has `want`; back to the first if none.
    fn turn_to(&mut self, want: &Msg) -> bool {
        let has = |app: &App| (0..1200).step_by(3).any(|y| (0..825).step_by(3).any(|x| app.hit(x, y).is_some_and(|(m, _)| &m == want)));
        for pg in 0..self.app.pages.max(1) {
            if has(&self.app) {
                return true;
            }
            self.app.page = pg + 1;
            self.app.redraw(&mut self.p, Change::Content).unwrap();
        }
        self.app.page = 0;
        self.app.redraw(&mut self.p, Change::Content).unwrap();
        false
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

/// A new screen: at once in the fast mode (what changed of it), or one full flash.
fn is_navigation(rs: &[rosie_platform::Refresh]) -> bool {
    !rs.is_empty() && (rs.iter().all(|r| r.waveform == Waveform::Fast) || (rs.len() == 1 && rs[0].rect == FULL && rs[0].waveform == Waveform::Gc16))
}

#[test]
fn flow() {
    let mut r = Rig::new();
    // Start: Home, whole screen GL16.
    let first = r.st.borrow().refreshes[0];
    assert_eq!((first.rect, first.waveform, first.full), (FULL, Waveform::Gl16, false));
    assert_eq!(r.app.screen, Screen::Root(Tab::Home));
    assert!(r.st.borrow().screen.iter().any(|&v| v == 0), "something was drawn");

    // Library tab: the new screen in the fast mode, then (settled) in greys.
    let n = r.refreshes();
    r.tap(309, 1150);
    assert_eq!(r.app.screen, Screen::Root(Tab::Library));
    assert_eq!(r.app.view, View::Books);
    let nav: Vec<_> = r.st.borrow().refreshes[n..].iter().filter(|f| f.rect.h > 100).copied().collect();
    assert!(is_navigation(&nav), "{nav:?}");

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
    // The fast two-level mode (A2 where the panel has none).
    assert_eq!((a2.rect, a2.waveform), (btn, Waveform::Fast));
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

    // Refresh interval (Settings, Screen) cycles 8 -> 16 -> never -> 4 -> 8.
    r.key(Key::Back);
    assert_eq!(r.app.full_every(), 8);
    r.tap_msg(&Msg::CycleFull);
    assert_eq!(r.app.full_every(), 16);
}

#[test]
fn library_options_sheet_and_mark_finished() {
    let mut r = Rig::new();
    r.tap(309, 1150);
    r.tap_msg(&Msg::OpenOptions);
    assert!(r.app.shelf.options);
    // Choices apply at once and the sheet stays for the next one.
    r.tap_msg(&Msg::SetSort(Sort::Title));
    assert!(r.app.shelf.options);
    assert_eq!(r.app.sort, Sort::Title);
    r.tap_msg(&Msg::SetFilter(Filter::Reading));
    assert_eq!(r.app.filter, Filter::Reading);
    assert!(r.app.shelf_books().iter().all(|b| b.status == Status::Reading));
    r.tap_msg(&Msg::SetLayout(Layout::List));
    assert_eq!(r.app.layout, Layout::List);
    r.tap_msg(&Msg::SetFilter(Filter::All));
    r.tap_msg(&Msg::SetView(View::Authors));
    assert_eq!(r.app.view, View::Authors);
    // Show, sort and layout are about books: the sheet leaves them out for groups.
    assert!(r.find_all(|m| matches!(m, Msg::SetSort(_) | Msg::SetFilter(_) | Msg::SetLayout(_))).is_empty());
    r.tap_msg(&Msg::SetView(View::Books));
    // Tapping outside closes without another choice.
    r.tap(400, 150);
    assert!(!r.app.shelf.options);
    assert_eq!(r.app.sort, Sort::Title);
    // The back key closes it too.
    r.tap_msg(&Msg::OpenOptions);
    r.key(Key::Back);
    assert!(!r.app.shelf.options);
    assert_eq!(r.app.screen, Screen::Root(Tab::Library));

    // Details: mark as finished toggles.
    r.app.update(Msg::SetLayout(Layout::Covers));
    r.app.page = 0;
    r.app.redraw(&mut r.p, Change::Content).unwrap();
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
        let got = r.st.borrow().refreshes[n..].to_vec();
        if screens % 10 == 0 {
            assert_eq!((got.len(), got[0].waveform, got[0].full), (1, Waveform::Gc16, true), "screen {screens}");
        } else {
            // At once in the fast mode; its greys follow when it stands still.
            assert!(got.iter().any(|f| f.waveform == Waveform::Fast) && got.iter().all(|f| !f.full), "screen {screens}: {got:?}");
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
    // A long press on a cover opens the book's action sheet (a tap would open the book).
    assert!(matches!(r.app.screen, Screen::Root(Tab::Library)), "{:?}", r.app.screen);
    assert!(r.app.shelf.menu.is_some());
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
    // The other chapters are counted on a background thread; until its result is taken in,
    // the page numbers are estimates (on a slow machine this test used to read those).
    for _ in 0..6000 {
        crate::screens::reader::tick(&mut r.app, &mut r.p).unwrap();
        if !crate::screens::reader::wants_tick(&r.app) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!crate::screens::reader::wants_tick(&r.app), "page counting finished");
    let start = r.page();
    let pages = r.app.reader.as_ref().unwrap().pages;
    assert!(pages >= 5, "{pages} pages");
    assert!(start > 0 && start < pages - 3, "demo state puts the reader mid-book: page {start} of {pages} in {:?}", r.app.current().map(|b| b.title.clone()));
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
    for (v, l) in [(View::Books, Layout::Covers), (View::Books, Layout::List), (View::Authors, Layout::Covers), (View::Series, Layout::Covers), (View::Collections, Layout::Covers), (View::Folders, Layout::Covers)] {
        r.app.view = v;
        r.app.layout = l;
        r.app.page = 0;
        r.app.redraw(&mut r.p, Change::Screen).unwrap();
        if r.app.paged.get().is_none() {
            continue;
        }
        let pages = crate::screens::check_fill(&mut r.app, &mut r.p);
        if v == View::Books {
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

// ------------------------------------------------------------------ Library actions

use crate::shelf::Msg as Sh;

impl Rig {
    /// Hold a finger at (x, y) until the long press fires.
    fn long_press(&mut self, x: i32, y: i32) {
        self.t += 300;
        let t = self.t;
        self.st.borrow_mut().script.push_back(vec![touch(TouchPhase::Down, x, y, t)]);
        self.run();
        self.up(x, y);
    }
    /// The first book control on screen: its id and the middle of its rect.
    fn first_book(&self) -> (BookId, i32, i32) {
        let (m, r) = self.find_all(|m| matches!(m, Msg::Open(_))).into_iter().next().expect("a book on screen");
        let Msg::Open(id) = m else { unreachable!() };
        (id, r.x + r.w as i32 / 2, r.y + r.h as i32 / 2)
    }
    fn redraw(&mut self) {
        self.app.redraw(&mut self.p, Change::Content).unwrap();
    }
}

#[test]
fn long_press_opens_the_action_sheet_on_every_book_list() {
    let mut r = Rig::new();
    let lib = |r: &mut Rig| r.app.show(Screen::Root(Tab::Library));
    // Covers, then the list.
    for layout in [Layout::Covers, Layout::List] {
        lib(&mut r);
        r.app.layout = layout;
        r.redraw();
        let (id, x, y) = r.first_book();
        r.long_press(x, y);
        assert_eq!(r.app.shelf.menu, Some(id), "{layout:?}");
        assert_eq!(r.app.screen, Screen::Root(Tab::Library), "a long press does not open the book");
        // The sheet offers the actions; a tap outside closes it.
        for m in [Msg::Open(id), Msg::ToggleFinished(id), Msg::Shelf(Sh::Hide(id)), Msg::Shelf(Sh::AskDelete(id))] {
            r.find(&m);
        }
        r.tap(400, 100);
        assert_eq!(r.app.shelf.menu, None);
    }
    // An author's books, a series, a folder and search results.
    let author = r.app.authors()[0].name.clone();
    r.app.show(Screen::Author(author));
    r.redraw();
    let (id, x, y) = r.first_book();
    r.long_press(x, y);
    assert_eq!(r.app.shelf.menu, Some(id));
    r.app.show(Screen::SeriesBooks("Earthsea Cycle".into()));
    r.redraw();
    let (id, x, y) = r.first_book();
    r.long_press(x, y);
    assert_eq!(r.app.shelf.menu, Some(id));
    r.app.show(Screen::Search);
    r.app.search.kb_open = false;
    r.app.search.query = "a".into();
    crate::screens::search::refresh(&mut r.app);
    r.redraw();
    let (id, x, y) = r.first_book();
    r.long_press(x, y);
    assert_eq!(r.app.shelf.menu, Some(id));
}

/// The first book's path and id on the Library screen, the sheet open on it.
fn menu_on_first(r: &mut Rig) -> (BookId, std::path::PathBuf) {
    r.app.show(Screen::Root(Tab::Library));
    r.app.layout = Layout::List;
    r.redraw();
    let (id, x, y) = r.first_book();
    r.long_press(x, y);
    assert_eq!(r.app.shelf.menu, Some(id));
    (id, r.app.lib.book(id).unwrap().path)
}

#[test]
fn delete_asks_first_and_cancel_keeps_the_file() {
    let mut r = Rig::new();
    let (id, path) = menu_on_first(&mut r);
    // "Delete..." only asks; nothing is removed by one tap.
    r.tap_msg(&Msg::Shelf(Sh::AskDelete(id)));
    assert_eq!(r.app.shelf.confirm, Some(id));
    assert!(path.exists() && r.app.book(id).is_some());
    // The confirmation names the book, says where it goes from and offers Cancel and Delete.
    r.find(&Msg::Shelf(Sh::CancelDelete));
    r.find(&Msg::Shelf(Sh::Delete(id)));
    // Tapping outside, or Back, cancels too.
    r.tap(400, 100);
    assert!(r.app.shelf.confirm.is_none() && path.exists());
    r.app.update(Msg::Shelf(Sh::AskDelete(id)));
    r.redraw();
    r.tap_msg(&Msg::Shelf(Sh::CancelDelete));
    assert!(r.app.shelf.confirm.is_none() && r.app.shelf.menu.is_none());
    assert!(path.exists(), "cancel keeps the file");
    assert!(r.app.all(Sort::Recent).iter().any(|b| b.id == id), "and the entry");
}

/// Needs the engine's `delete`.
#[test]
fn delete_removes_the_file_and_the_entry() {
    let mut r = Rig::new();
    let (id, path) = menu_on_first(&mut r);
    let before = r.app.all(Sort::Recent).len();
    r.tap_msg(&Msg::Shelf(Sh::AskDelete(id)));
    let n = r.refreshes();
    r.tap_msg(&Msg::Shelf(Sh::Delete(id)));
    assert!(!path.exists(), "the file is gone");
    assert!(r.app.shelf.notice.is_none(), "{:?}", r.app.shelf.notice);
    assert_eq!(r.app.all(Sort::Recent).len(), before - 1);
    assert!(r.app.all(Sort::Recent).iter().all(|b| b.id != id));
    assert!(!r.app.shelf.any());
    assert_eq!(r.app.screen, Screen::Root(Tab::Library));
    // A content update, not a full refresh.
    assert!(r.refreshes() > n && !is_full_grey(&r.last()), "{:?}", r.last());
}

/// Needs the engine's `delete` (an error leaves everything as it was).
#[test]
fn delete_failure_shows_a_message_and_changes_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let mut r = Rig::new();
    let (id, path) = menu_on_first(&mut r);
    let dir = path.parent().unwrap().to_path_buf();
    // A folder that cannot be written to: removing the file fails (not as root).
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let writable = std::fs::write(dir.join(".probe"), b"x").is_ok();
    let _ = std::fs::remove_file(dir.join(".probe"));
    r.tap_msg(&Msg::Shelf(Sh::AskDelete(id)));
    r.tap_msg(&Msg::Shelf(Sh::Delete(id)));
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    if writable {
        return; // running as root: no way to make a failing disk here
    }
    let note = r.app.shelf.notice.clone().expect("a message");
    assert!(note.starts_with("Could not delete: "), "{note}");
    assert!(path.exists() && r.app.book(id).is_some());
    assert!(r.app.all(Sort::Recent).iter().any(|b| b.id == id));
    // OK dismisses it.
    r.tap_msg(&Msg::Shelf(Sh::CloseNotice));
    assert!(r.app.shelf.notice.is_none());
}

/// Needs the engine's `set_hidden` and `hidden`.
#[test]
fn hide_removes_from_the_list_and_show_brings_it_back() {
    let mut r = Rig::new();
    let (id, path) = menu_on_first(&mut r);
    let title = r.app.lib.book(id).unwrap().title;
    let total = r.app.all(Sort::Recent).len();
    r.tap_msg(&Msg::Shelf(Sh::Hide(id)));
    assert!(r.app.shelf.notice.is_none(), "{:?}", r.app.shelf.notice);
    assert!(path.exists(), "the file stays");
    assert_eq!(r.app.all(Sort::Recent).len(), total - 1);
    assert!(r.app.shelf_books().iter().all(|b| b.id != id));
    assert!(r.app.search_hay().len() == total - 1);
    // It is listed on the Hidden screen, reached from the options sheet.
    r.tap_msg(&Msg::OpenOptions);
    r.tap_msg(&Msg::Shelf(Sh::OpenHidden));
    assert_eq!(r.app.screen, Screen::Hidden);
    r.redraw();
    r.find(&Msg::Shelf(Sh::Menu(id)));
    assert!(r.app.hidden().items.iter().any(|(b, why)| b.title == title && *why == rosie_library::HiddenWhy::User));
    // A tap on the row opens a small sheet with Show.
    r.tap_msg(&Msg::Shelf(Sh::Menu(id)));
    r.tap_msg(&Msg::Shelf(Sh::Show(id)));
    assert!(r.app.hidden().items.iter().all(|(b, _)| b.id != id));
    assert_eq!(r.app.all(Sort::Recent).len(), total);
    // Back on the Library it is there again.
    r.key(Key::Back);
    assert_eq!(r.app.screen, Screen::Root(Tab::Library));
    assert!(r.app.shelf_books().iter().any(|b| b.id == id));
}

#[test]
fn hidden_screen_has_a_friendly_empty_state() {
    let mut r = Rig::new();
    r.app.show(Screen::Hidden);
    r.redraw();
    if r.app.hidden().items.is_empty() {
        assert!(r.find_all(|m| matches!(m, Msg::Shelf(Sh::Menu(_)))).is_empty());
    }
}

/// Deleting a book of Rosie's Calibre store takes it out of that store too.
#[test]
fn delete_updates_the_calibre_store() {
    use rosie_calibre::{CalibreBook, DeviceStorage, DirStorage};
    let mut r = Rig::new();
    let books = r.p.system.paths().books;
    let dir = books.join("Calibre");
    std::fs::create_dir_all(&dir).unwrap();
    let src = std::fs::read_dir(books.join("Ursula K. Le Guin")).unwrap().flatten().next().unwrap().path();
    let bytes = std::fs::read(&src).unwrap();
    let book = CalibreBook { lpath: "Wireless Book.epub".into(), metadata: Default::default() };
    DirStorage::new(&dir).unwrap().store_book(&book, &mut bytes.as_slice(), bytes.len() as u64).unwrap();
    crate::index::scan(&mut r.app.lib).unwrap();
    r.app.changed();
    let id = r.app.all(Sort::Title).iter().find(|b| b.path.ends_with("Wireless Book.epub")).expect("scanned").id;
    r.app.update(Msg::Shelf(Sh::AskDelete(id)));
    r.app.update(Msg::Shelf(Sh::Delete(id)));
    assert!(r.app.shelf.notice.is_none(), "{:?}", r.app.shelf.notice);
    assert!(!dir.join("Wireless Book.epub").exists());
    assert!(DirStorage::new(&dir).unwrap().books().unwrap().is_empty(), "forgotten by the store");
    let list = std::fs::read_to_string(dir.join("metadata.calibre")).unwrap();
    assert!(!list.contains("Wireless Book.epub"), "{list}");
}

// ------------------------------------------------------------------ big libraries

/// A page of the Library builds a page of cells and fetches a page of covers, however
/// many books there are; page turns do not grow the cover cache beyond its bound.
#[test]
fn big_library_builds_only_the_page_shown() {
    let root = mock::TempRoot::new("big");
    let (mut p, _st) = sim::headless_in(root.path());
    crate::perf::write_big_library(&p.system.paths().books, 800);
    let mut app = App::new(&p, true);
    assert_eq!(app.all(Sort::Title).len(), 800);
    app.show(Screen::Root(Tab::Library));
    app.redraw(&mut p, Change::Screen).unwrap();
    let i = app.paged.get().unwrap();
    assert!(i.per_page > 0 && i.per_page <= 12, "{i:?}");
    assert_eq!((i.shown, i.pages), (i.per_page, 800usize.div_ceil(i.per_page)));
    let held = app.covers.borrow().len();
    assert!(held <= 2 * i.shown, "{held} covers for {} cells", i.shown);
    // Turn through every page of both layouts; the cache stays bounded.
    for layout in [Layout::Covers, Layout::List] {
        app.layout = layout;
        app.page = 0;
        for _ in 0..40 {
            app.update(Msg::PageNext);
            app.redraw(&mut p, Change::Content).unwrap();
            let i = app.paged.get().unwrap();
            assert!(i.shown <= i.per_page && i.per_page <= 12);
        }
        assert!(app.covers.borrow().len() <= 300, "{}", app.covers.borrow().len());
    }
    // Search narrows by an in-memory list and shows a page of results.
    app.show(Screen::Search);
    for c in "Number 00010".chars() {
        app.update(Msg::Key(KeyPress::Char(c)));
    }
    app.redraw(&mut p, Change::Content).unwrap();
    assert_eq!(app.search.results.len(), 1);
    // The groups are prepared once: the series list does not ask the library per row.
    app.show(Screen::Root(Tab::Library));
    app.view = View::Series;
    app.redraw(&mut p, Change::Screen).unwrap();
    assert!(app.paged.get().unwrap().pages > 1);
}

#[test]
fn indexing_status_line_texts() {
    let mut r = Rig::new();
    r.app.idx.fake = Some(rosie_library::Indexing { done: 0, total: 0, listing: Some(1204) });
    assert_eq!(crate::index::status_text(&r.app).as_deref(), Some("Finding books\u{2026} 1,204 found"));
    r.app.idx.fake = Some(rosie_library::Indexing { done: 120, total: 900, listing: None });
    assert_eq!(crate::index::status_text(&r.app).as_deref(), Some("Reading covers 120 of 900"));
    r.app.show(Screen::Root(Tab::Library));
    r.redraw();
    // Books stay on screen while it runs.
    r.first_book();
    r.app.idx.fake = None;
    assert_eq!(crate::index::status_text(&r.app), None);
}

#[test]
fn an_empty_library_says_how_to_add_books() {
    let root = mock::TempRoot::new("empty");
    let (mut p, _st) = sim::headless_in(root.path());
    std::fs::create_dir_all(p.system.paths().books).unwrap();
    let mut app = App::new(&p, true);
    app.show(Screen::Root(Tab::Library));
    app.redraw(&mut p, Change::Screen).unwrap();
    assert!(app.paged.get().is_none(), "no list, a message");
    assert_eq!(app.all(Sort::Recent).len(), 0);
}
