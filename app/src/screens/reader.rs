//! The reader: the page full screen with tap zones, the menu over it, and the contents
//! screen. The book is a `rosie_reader::Document`; progress goes to the library.
use super::*;
use crate::widgets::panel;
use rosie_library::BookId;
use rosie_reader::{Document, Location, Reflow, TocEntry};
use rosie_ui::canvas::{Canvas, GreyImage};
use rosie_ui::refresh::Change;
use rosie_ui::Rect;
use std::rc::Rc;

pub const MIN_PT: f32 = 8.0;
pub const MAX_PT: f32 = 20.0;

/// An open book.
pub struct Reader {
    pub id: BookId,
    pub title: String,
    pub(crate) doc: Option<Document>,
    pub path: std::path::PathBuf,
    pub view: rosie_reader::View,
    reflow: Reflow,
    pub page: usize,
    pub pages: usize,
    pub menu: bool,
    /// Why the book or the page could not be shown.
    pub error: Option<String>,
    img: Option<Rc<GreyImage>>,
    /// The page after the current one, rendered ahead.
    next: Option<(usize, Rc<GreyImage>)>,
    pub(crate) toc: Vec<TocEntry>,
    /// The page changed since opening: only then is the place saved on leaving.
    moved: bool,
    /// The place the current page was laid out for, kept across settings changes until the
    /// page is turned: going back to earlier settings (bold off) then lands on the same page,
    /// where re-reading the place from each new layout's page start drifted back.
    place: Option<Location>,
    /// `Document::numbering` when `toc` and `next` were made (stale when it changes).
    numbering: u32,
}

fn render_page(doc: &Document, page: usize, w: u32, h: u32, view: &rosie_reader::View) -> Result<Rc<GreyImage>, String> {
    let g = if doc.is_fixed_layout() && *view != rosie_reader::View::default() { doc.render_view(page, w, h, view) } else { doc.render(page, w, h) }.map_err(|e| e.to_string())?;
    Ok(Rc::new(GreyImage { width: g.width, height: g.height, pixels: g.pixels }))
}

impl Reader {
    /// Show the current page (from the page ahead if it was rendered).
    fn load(&mut self, w: u32, h: u32) {
        self.error = None;
        self.sync_numbering();
        if let Some((p, img)) = self.next.take() {
            if p == self.page {
                self.img = Some(img);
                return;
            }
        }
        self.img = None;
        if let Some(doc) = &self.doc {
            match render_page(doc, self.page, w, h, &self.view) {
                Ok(i) => self.img = Some(i),
                Err(e) => self.error = Some(e),
            }
        }
    }
}

impl Reader {
    /// After page numbers changed (`Document::numbering`): the page count and contents again,
    /// and the page rendered ahead is dropped.
    fn sync_numbering(&mut self) {
        let Some(doc) = &self.doc else { return };
        let n = doc.numbering();
        if n == self.numbering {
            return;
        }
        self.numbering = n;
        self.pages = doc.page_count().max(1);
        self.toc = doc.toc().unwrap_or_default();
        self.next = None;
    }

    /// Lays the page's chapter out (its page count may be an estimate) and returns the page to
    /// show; `jump`: not a page turn.
    fn settle(&mut self, page: usize, jump: bool) -> usize {
        let Some(doc) = &mut self.doc else { return page };
        let p = doc.settle(page, jump);
        self.sync_numbering();
        p.min(self.pages - 1)
    }

    pub fn doc(&self) -> Option<&Document> {
        self.doc.as_ref()
    }
    /// Title of the chapter that holds `page`.
    pub fn chapter(&self, page: usize) -> String {
        self.toc.iter().rev().find(|e| e.page.is_some_and(|p| p <= page)).map(|e| e.title.clone()).unwrap_or_default()
    }
    /// The first page after the chapter that holds `page`.
    pub fn chapter_end(&self, page: usize) -> usize {
        self.toc.iter().filter_map(|e| e.page).filter(|p| *p > page).min().unwrap_or(self.pages)
    }
    /// The location of the start of the current page, as saved in the library.
    #[cfg(test)]
    pub fn location_text(&self) -> String {
        self.doc.as_ref().and_then(|d| d.location(self.page).ok()).map(|l| l.to_string()).unwrap_or_default()
    }
}

/// Opens the book and goes to the saved place. Failure is kept in `Reader::error`.
pub fn open(app: &mut App, id: BookId) {
    let (w, h) = app.size();
    let reflow = crate::typo::reflow(app, w, h);
    let mut r = Reader {
        id,
        title: String::new(),
        doc: None,
        path: std::path::PathBuf::new(),
        view: rosie_reader::View::default(),
        reflow,
        page: 0,
        pages: 1,
        menu: false,
        error: None,
        img: None,
        next: None,
        toc: Vec::new(),
        moved: false,
        place: None,
        numbering: 0,
    };
    match app.book(id) {
        None => r.error = Some("This book is no longer in the library.".to_string()),
        Some(b) => {
            r.title = b.title.clone();
            r.path = b.path.clone();
            let opts = crate::readx::open_book(app, id, &b.path, &b.title, &b.authors.join(", "));
            r.view = opts.view;
            let place = app.lib.location(id).ok().flatten().and_then(|s| s.parse::<Location>().ok());
            // Only the chapter at the saved place is laid out now; the other chapters are
            // counted in the background (`tick`).
            let opened = if opts.pdf_reflow {
                Document::open_pdf_reflowed(&b.path, &r.reflow).map(|d| (d, None)).or_else(|_| Document::open_at(&b.path, &r.reflow, place.as_ref()).map(|(d, p)| (d, Some(p))))
            } else {
                Document::open_at(&b.path, &r.reflow, place.as_ref()).map(|(d, p)| (d, Some(p)))
            };
            match opened {
                Err(e) => r.error = Some(format!("This book could not be opened ({e}).")),
                Ok((doc, at)) => {
                    let at = match (at, &place) {
                        (Some(p), Some(_)) => Some(p),
                        (_, Some(l)) => doc.page_of(l).ok(),
                        _ => None,
                    };
                    r.numbering = !doc.numbering(); // read page count and contents now
                    r.doc = Some(doc);
                    r.sync_numbering();
                    // No saved place but progress (e.g. from a KOReader sidecar): start there.
                    let seeded = ((b.progress as f64) * r.pages as f64).floor() as usize;
                    let start = at.unwrap_or(if b.progress > 0.0 { seeded } else { 0 }).min(r.pages - 1);
                    r.page = r.settle(start, at.is_none() && b.progress > 0.0);
                    r.place = place;
                    r.load(w, h);
                }
            }
        }
    }
    app.reader = Some(r);
}

/// Saves the place if the reader moved, and closes the book.
pub fn close(app: &mut App) {
    if app.reader.as_ref().is_some_and(|r| r.moved) {
        save(app);
    }
    crate::readx::close_book(app);
    app.reader = None;
}

/// Progress and location to the library.
fn save(app: &mut App) {
    let Some(r) = &mut app.reader else { return };
    let Some(doc) = &r.doc else { return };
    let Ok(loc) = doc.location(r.page) else { return };
    let progress = (r.page + 1) as f32 / r.pages.max(1) as f32;
    let id = r.id;
    r.moved = false;
    if let Err(e) = app.lib.set_progress(id, progress, &loc.to_string()) {
        eprintln!("rosie: saving progress: {e}");
    }
    app.changed();
}

fn go(app: &mut App, page: usize) -> Change {
    let (w, h) = app.size();
    let Some(r) = &mut app.reader else { return Change::Content };
    let was_menu = std::mem::replace(&mut r.menu, false);
    let jump = page.abs_diff(r.page) > 1;
    let numbering = r.numbering;
    let page = r.settle(page.min(r.pages - 1), jump);
    if page == r.page && r.numbering == numbering {
        let _ = was_menu;
        return Change::Content;
    }
    r.page = page;
    r.moved = true;
    r.place = None;
    r.load(w, h);
    save(app);
    crate::readx::on_page_turn(app);
    Change::Book
}

/// Page turn: `d` pages forward (negative: back).
pub fn turn(app: &mut App, d: i32) -> Change {
    let Some(r) = &app.reader else { return Change::Content };
    if let Some(c) = crate::readx::advance_view(app, d) {
        return c;
    }
    crate::orient::page_turn(app);
    let Some(r) = &app.reader else { return Change::Content };
    app.lib.hold_background(crate::index::HOLD);
    let target = (r.page as i64 + d as i64).clamp(0, r.pages as i64 - 1) as usize;
    go(app, target)
}

/// Jump to a page (from Contents).
pub fn goto(app: &mut App, page: usize) -> Change {
    match go(app, page) {
        // Same page: still a new screen (Contents closed).
        Change::Content => Change::Screen,
        c => c,
    }
}

/// Next (`d` > 0) or previous chapter by the table of contents; a book without one turns the page.
pub fn chapter(app: &mut App, d: i32) -> Change {
    let Some(r) = &app.reader else { return Change::Content };
    let here = r.page;
    let starts = r.toc.iter().filter_map(|e| e.page);
    let target = if d > 0 { starts.filter(|&p| p > here).min() } else { starts.filter(|&p| p < here).max() };
    match target {
        Some(t) => go(app, t),
        None if r.toc.is_empty() => turn(app, d.signum()),
        None => Change::Content,
    }
}

pub fn toggle_menu(app: &mut App) -> Change {
    if let Some(r) = &mut app.reader {
        r.menu = !r.menu;
    }
    Change::Content
}

/// Bigger or smaller text; the place in the book stays.
pub fn text_size(app: &mut App, d: i32) -> Change {
    let pt = (app.font_pt + d as f32).clamp(MIN_PT, MAX_PT);
    if pt == app.font_pt || app.reader.as_ref().is_none_or(|r| r.doc.is_none()) {
        return Change::Content;
    }
    app.font_pt = pt;
    crate::typo::font_pt_changed(app);
    relayout(app)
}

/// Lays the open book out again with the current settings (`crate::typo::reflow`);
/// the place in the book stays.
pub fn relayout(app: &mut App) -> Change {
    let (w, h) = app.size();
    let reflow = crate::typo::reflow(app, w, h);
    let Some(r) = &mut app.reader else { return Change::Content };
    if r.doc.is_none() || r.reflow == reflow {
        return Change::Content;
    }
    r.reflow = reflow;
    r.next = None;
    if let Some(doc) = &mut r.doc {
        // The place this page was laid out for, kept until the page is turned (see `place`).
        let place = r.place.clone().or_else(|| doc.location(r.page).ok());
        let at = match &place {
            Some(l) => doc.relayout_at(&r.reflow, l),
            None => doc.relayout(&r.reflow).map(|_| 0),
        };
        match at {
            Ok(p) => {
                r.place = place;
                r.sync_numbering();
                r.page = r.settle(p.min(r.pages - 1), false);
            }
            Err(e) => r.error = Some(e.to_string()),
        }
    }
    r.load(w, h);
    save(app);
    Change::Book
}

/// True while the open book's page numbers are still being counted in the background.
pub fn wants_tick(app: &App) -> bool {
    app.reader.as_ref().and_then(|r| r.doc.as_ref()).is_some_and(|d| d.pending())
}

/// Takes in the background page counts once they are done: the page numbers (and the
/// contents' pages) become exact; the page shown stays the same.
pub fn tick(app: &mut App, _p: &mut rosie_platform::Platform) -> std::io::Result<Option<Change>> {
    let Some(r) = &mut app.reader else { return Ok(None) };
    let Some(doc) = &mut r.doc else { return Ok(None) };
    let Some(page) = doc.refine(r.page) else {
        r.sync_numbering();
        return Ok(None);
    };
    r.page = page;
    r.sync_numbering();
    // The page itself is the same; only the menu shows page numbers.
    Ok(r.menu.then_some(Change::Content))
}

/// Renders the page after this one while the panel is busy.
pub fn prefetch(app: &mut App) {
    let (w, h) = app.size();
    let Some(r) = &mut app.reader else { return };
    if r.page + 1 >= r.pages {
        return;
    }
    let want = r.settle(r.page + 1, false);
    if want <= r.page || r.next.as_ref().is_some_and(|(p, _)| *p == want) {
        return;
    }
    if let Some(doc) = &r.doc {
        if let Ok(img) = render_page(doc, want, w, h, &r.view) {
            r.next = Some((want, img));
        }
    }
}

// ---------------------------------------------------------------- page widget

/// The page, with the tap zones (`readx::zones`), links and long press. With the menu or a
/// card open any tap on the page closes it.
struct PageView {
    img: Option<Rc<GreyImage>>,
    marks: crate::readx::PageMarks,
    modal: bool,
    zones: crate::readx::zones::Zones,
    links: Vec<(Rect, usize)>,
    r: Rect,
}

impl Widget<Msg> for PageView {
    fn measure(&mut self, _: &mut Ctx, max_w: u32, max_h: u32) -> (u32, u32) {
        (max_w, max_h)
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = r;
    }
    fn draw(&self, _: &mut Ctx, c: &mut Canvas) {
        c.fill_rect(self.r, PAPER);
        if let Some(img) = &self.img {
            c.draw_image(img, self.r);
        }
        self.marks.draw(c);
    }
    fn rect(&self) -> Rect {
        self.r
    }
    fn tap(&self, x: i32, y: i32) -> Option<(Msg, Rect)> {
        use crate::readx::{zones::Action, Msg as RMsg};
        let r = self.r;
        if !r.contains(x, y) {
            return None;
        }
        let none = Rect::new(x, y, 0, 0);
        if self.modal {
            return Some((Msg::Readx(RMsg::PageTap(x, y)), none));
        }
        if let Some((_, i)) = self.links.iter().find(|(lr, _)| lr.contains(x, y)) {
            return Some((Msg::Readx(RMsg::Link(*i)), none));
        }
        let msg = match self.zones.action_at(r.w, r.h, x - r.x, y - r.y) {
            Action::Next => Msg::ReaderTurn(1),
            Action::Prev => Msg::ReaderTurn(-1),
            Action::Menu => Msg::ReaderMenu,
            Action::Bookmark => Msg::Readx(RMsg::ZoneBookmark),
            Action::None => return Some((Msg::Swallow, none)),
        };
        Some((msg, none))
    }
    fn long_press(&self, x: i32, y: i32) -> Option<Msg> {
        self.r.contains(x, y).then(|| Msg::Readx(crate::readx::Msg::PageHold(x, y)))
    }
}

pub fn view(app: &mut App) -> E {
    if app.reader.is_none() {
        return frame(app, column(vec![header("Book").back(Msg::Back).el()]).el(), None, false);
    }
    if let Some(e) = app.reader.as_ref().and_then(|r| r.error.clone()) {
        let title = app.reader.as_ref().map(|r| r.title.clone()).unwrap_or_default();
        let msg = column(vec![label(&e, BODY).center().lines(5).el(), gap(L as u32), secondary("Back", Msg::Back).el()]).cross(Cross::Center);
        let body = column(vec![header(&title).back(Msg::Back).el()]).flex(1, center(padding((0, XXL, 0, XXL), msg.el()).el()).el());
        return frame(app, body.el(), None, false);
    }
    let marks = crate::readx::page_marks(app);
    let links = crate::readx::page_links(app).iter().enumerate().map(|(i, l)| (Rect::new(l.rect.0, l.rect.1, l.rect.2, l.rect.3), i)).collect();
    let cards = crate::readx::overlay_cards(app);
    let r = app.reader.as_ref().expect("reader");
    let page = PageView { img: r.img.clone(), marks, modal: r.menu || cards.is_some(), zones: app.readx.zones.clone(), links, r: Rect::new(0, 0, 0, 0) }.el();
    if let Some(c) = cards {
        return overlay(vec![page, c]).el();
    }
    if !r.menu {
        return page;
    }
    let top = panel(column(vec![status(app), header(&r.title).back(Msg::Back).el()]).el(), Msg::Swallow).bottom_edge();
    let bars = column(vec![top.el()]).spacer().push(crate::readx::menu_panel(app));
    overlay(vec![page, bars.el()]).el()
}

// ---------------------------------------------------------------- contents

pub fn contents_view(app: &mut App) -> E {
    let Some(r) = &app.reader else {
        return frame(app, column(vec![header("Contents").back(Msg::Back).el()]).el(), None, false);
    };
    let toc = r.toc.clone();
    let here = r.page;
    // The entry the reader is in: the last one that starts on or before this page.
    let current = toc.iter().rposition(|e| e.page.is_some_and(|p| p <= here));
    let mut rows: Vec<E> = vec![];
    for (k, e) in toc.iter().enumerate() {
        let st = if current == Some(k) { TextStyle { weight: 600, ..BODY } } else { BODY };
        let mut row_ = list_row(&e.title).title_style(st);
        if e.level > 0 {
            row_ = row_.leading(sized(Some(e.level.min(3) * 32), Some(1), spacer_el()).el());
        }
        if let Some(p) = e.page {
            row_ = row_.trailing(Trailing::Text(format!("{}", p + 1))).on_tap(Msg::Goto(p));
        }
        if k + 1 == toc.len() {
            row_ = row_.no_divider();
        }
        rows.push(row_.el());
    }
    let content = if toc.is_empty() { center(label("This book has no table of contents.", BODY.color(INK_2)).el()).el() } else { paged_list(app).items(rows).el() };
    let body = column(vec![header("Contents").back(Msg::Back).el(), gap(S as u32)]).flex(1, content).push(gap(L as u32));
    frame(app, body.el(), None, false)
}

/// Draws the current page again (after a change of view).
pub fn rerender(app: &mut App) -> Change {
    let (w, h) = app.size();
    if let Some(r) = &mut app.reader {
        r.next = None;
        r.img = None;
        r.load(w, h);
    }
    Change::Book
}

/// Opens the book again (PDF text reflow switched).
pub fn reopen(app: &mut App) {
    let Some(r) = &app.reader else { return };
    let id = r.id;
    close(app);
    open(app, id);
}
