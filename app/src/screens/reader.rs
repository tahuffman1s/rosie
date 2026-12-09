//! The reader: the page full screen with tap zones, the menu over it, and the contents
//! screen. The book is a `rosie_reader::Document`; progress goes to the library.
use super::*;
use crate::widgets::panel;
use rosie_library::BookId;
use rosie_reader::{Document, Location, Reflow, TocEntry};
use rosie_ui::canvas::{Canvas, GreyImage};
use rosie_ui::refresh::Change;
use rosie_ui::Rect;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// The body font, written to the data folder for the reader (it wants a file).
const FONT: &[u8] = include_bytes!("../../../assets/fonts/Literata-Regular.ttf");
const FONT_FILE: &str = "Literata-Regular.ttf";
pub const MIN_PT: f32 = 8.0;
pub const MAX_PT: f32 = 20.0;
const TOC_PER_PAGE: usize = 9;

/// An open book.
pub struct Reader {
    pub id: BookId,
    pub title: String,
    doc: Option<Document>,
    reflow: Reflow,
    pub page: usize,
    pub pages: usize,
    pub menu: bool,
    /// Why the book or the page could not be shown.
    pub error: Option<String>,
    img: Option<Rc<GreyImage>>,
    /// The page after the current one, rendered ahead.
    next: Option<(usize, Rc<GreyImage>)>,
    toc: Vec<TocEntry>,
    /// The page changed since opening: only then is the place saved on leaving.
    moved: bool,
}

fn write_font(dir: &Path) -> Option<PathBuf> {
    let path = dir.join(FONT_FILE);
    if std::fs::metadata(&path).map(|m| m.len() as usize).ok() != Some(FONT.len()) {
        std::fs::create_dir_all(dir).ok()?;
        std::fs::write(&path, FONT).ok()?;
    }
    Some(path)
}

fn render_page(doc: &Document, page: usize, w: u32, h: u32) -> Result<Rc<GreyImage>, String> {
    let g = doc.render(page, w, h).map_err(|e| e.to_string())?;
    Ok(Rc::new(GreyImage { width: g.width, height: g.height, pixels: g.pixels }))
}

impl Reader {
    /// Show the current page (from the page ahead if it was rendered).
    fn load(&mut self, w: u32, h: u32) {
        self.error = None;
        if let Some((p, img)) = self.next.take() {
            if p == self.page {
                self.img = Some(img);
                return;
            }
        }
        self.img = None;
        if let Some(doc) = &self.doc {
            match render_page(doc, self.page, w, h) {
                Ok(i) => self.img = Some(i),
                Err(e) => self.error = Some(e),
            }
        }
    }
}

impl Reader {
    /// The location of the start of the current page, as saved in the library.
    #[cfg(test)]
    pub fn location_text(&self) -> String {
        self.doc.as_ref().and_then(|d| d.location(self.page).ok()).map(|l| l.to_string()).unwrap_or_default()
    }
}

/// Opens the book and goes to the saved place. Failure is kept in `Reader::error`.
pub fn open(app: &mut App, id: BookId) {
    let (w, h) = app.size();
    let font = write_font(&app.data_dir);
    let mut r = Reader {
        id,
        title: String::new(),
        doc: None,
        reflow: Reflow { width: w, height: h, dpi: 150, font_size: app.font_pt, margin: 18.0, line_spacing: 1.4, font },
        page: 0,
        pages: 1,
        menu: false,
        error: None,
        img: None,
        next: None,
        toc: Vec::new(),
        moved: false,
    };
    match app.book(id) {
        None => r.error = Some("This book is no longer in the library.".to_string()),
        Some(b) => {
            r.title = b.title.clone();
            match Document::open(&b.path, &r.reflow) {
                Err(e) => r.error = Some(format!("This book could not be opened ({e}).")),
                Ok(doc) => {
                    r.pages = doc.page_count().max(1);
                    r.toc = doc.toc().unwrap_or_default();
                    let loc = app.lib.location(id).ok().flatten().and_then(|s| s.parse::<Location>().ok());
                    r.page = loc.and_then(|l| doc.page_of(&l).ok()).unwrap_or(0).min(r.pages - 1);
                    r.doc = Some(doc);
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
    let page = page.min(r.pages - 1);
    if page == r.page {
        let _ = was_menu;
        return Change::Content;
    }
    r.page = page;
    r.moved = true;
    r.load(w, h);
    save(app);
    Change::Book
}

/// Page turn: `d` pages forward (negative: back).
pub fn turn(app: &mut App, d: i32) -> Change {
    let Some(r) = &app.reader else { return Change::Content };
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

pub fn toggle_menu(app: &mut App) -> Change {
    if let Some(r) = &mut app.reader {
        r.menu = !r.menu;
    }
    Change::Content
}

/// Bigger or smaller text; the place in the book stays.
pub fn text_size(app: &mut App, d: i32) -> Change {
    let (w, h) = app.size();
    let pt = (app.font_pt + d as f32).clamp(MIN_PT, MAX_PT);
    let Some(r) = &mut app.reader else { return Change::Content };
    if pt == app.font_pt || r.doc.is_none() {
        return Change::Content;
    }
    app.font_pt = pt;
    r.reflow.font_size = pt;
    r.next = None;
    if let Some(doc) = &mut r.doc {
        let loc = doc.location(r.page).ok();
        match doc.relayout(&r.reflow) {
            Ok(()) => {
                r.pages = doc.page_count().max(1);
                r.toc = doc.toc().unwrap_or_default();
                r.page = loc.and_then(|l| doc.page_of(&l).ok()).unwrap_or(0).min(r.pages - 1);
            }
            Err(e) => r.error = Some(e.to_string()),
        }
    }
    r.load(w, h);
    save(app);
    Change::Book
}

/// Renders the page after this one while the panel is busy.
pub fn prefetch(app: &mut App) {
    let (w, h) = app.size();
    let Some(r) = &mut app.reader else { return };
    let want = r.page + 1;
    if want >= r.pages || r.next.as_ref().is_some_and(|(p, _)| *p == want) {
        return;
    }
    if let Some(doc) = &r.doc {
        if let Ok(img) = render_page(doc, want, w, h) {
            r.next = Some((want, img));
        }
    }
}

// ---------------------------------------------------------------- page widget

/// The page, with the tap zones: left third back, right two thirds forward, a band at
/// the top and the centre open the menu. With the menu open any tap on the page closes it.
struct PageView {
    img: Option<Rc<GreyImage>>,
    menu: bool,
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
    }
    fn rect(&self) -> Rect {
        self.r
    }
    fn tap(&self, x: i32, y: i32) -> Option<(Msg, Rect)> {
        let r = self.r;
        if !r.contains(x, y) {
            return None;
        }
        let (fx, fy) = ((x - r.x) as f32 / r.w as f32, (y - r.y) as f32 / r.h as f32);
        let msg = if self.menu || (y - r.y) < 130 || ((1.0 / 3.0..2.0 / 3.0).contains(&fx) && (0.35..0.65).contains(&fy)) {
            Msg::ReaderMenu
        } else if fx < 1.0 / 3.0 {
            Msg::ReaderTurn(-1)
        } else {
            Msg::ReaderTurn(1)
        };
        Some((msg, Rect::new(x, y, 0, 0)))
    }
}

pub fn view(app: &mut App) -> E {
    let Some(r) = &app.reader else {
        return frame(app, column(vec![header("Book").back(Msg::Back).el()]).el(), None, false);
    };
    if let Some(e) = &r.error {
        let msg = column(vec![label(e, BODY).center().lines(5).el(), gap(L as u32), secondary("Back", Msg::Back).el()]).cross(Cross::Center);
        let body = column(vec![header(&r.title).back(Msg::Back).el()]).flex(1, center(padding((0, XXL, 0, XXL), msg.el()).el()).el());
        return frame(app, body.el(), None, false);
    }
    let page = PageView { img: r.img.clone(), menu: r.menu, r: Rect::new(0, 0, 0, 0) }.el();
    if !r.menu {
        return page;
    }
    let top = panel(column(vec![status(app), header(&r.title).back(Msg::Back).el()]).el(), Msg::Swallow).bottom_edge();
    let frac = (r.page + 1) as f32 / r.pages as f32;
    let info = row(vec![label(format!("Page {} of {}", r.page + 1, r.pages), LABEL).el()])
        .spacer()
        .push(label(percent(frac), LABEL.color(INK_2)).el());
    let controls = row(vec![secondary("Contents", Msg::OpenToc).el()])
        .spacer()
        .push(label("Text size", BODY.color(INK_2)).el())
        .push(icon_button(Icon::Minus, Msg::TextSize(-1)).enabled(app.font_pt > MIN_PT).el())
        .push(sized(Some(64), None, label(format!("{} pt", app.font_pt), LABEL).center().el()).el())
        .push(icon_button(Icon::Plus, Msg::TextSize(1)).enabled(app.font_pt < MAX_PT).el())
        .gap(S)
        .cross(Cross::Center);
    let bottom_body = column(vec![info.el(), gap(S as u32), progress(frac).el(), gap(L as u32), controls.el()]).padding((L, MARGIN, XL, MARGIN));
    let bottom = panel(bottom_body.el(), Msg::Swallow);
    let bars = column(vec![top.el()]).spacer().push(bottom.el());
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
    let (range, pages) = page_range(toc.len(), TOC_PER_PAGE, app.page);
    app.pages = pages;
    app.page = app.page.min(pages - 1);
    let start = range.start;
    let mut list = column(vec![]);
    for (k, e) in toc[range.clone()].iter().enumerate() {
        let st = if current == Some(start + k) { TextStyle { weight: 600, ..BODY } } else { BODY };
        let mut row_ = list_row(&e.title).title_style(st);
        if e.level > 0 {
            row_ = row_.leading(sized(Some(e.level.min(3) * 32), Some(1), spacer_el()).el());
        }
        if let Some(p) = e.page {
            row_ = row_.trailing(Trailing::Text(format!("{}", p + 1))).on_tap(Msg::Goto(p));
        }
        if k + 1 == range.len() {
            row_ = row_.no_divider();
        }
        list = list.push(row_.el());
    }
    let content = if toc.is_empty() { center(label("This book has no table of contents.", BODY.color(INK_2)).el()).el() } else { list.el() };
    let body = column(vec![header("Contents").back(Msg::Back).el(), gap(S as u32)]).flex(1, content).push(pager_row(app, pages)).push(gap(L as u32));
    frame(app, body.el(), None, false)
}
