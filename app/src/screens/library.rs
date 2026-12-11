//! Library: the books as covers or a list, or grouped by author, series, collection or
//! folder; the author, series, collection and folder screens; the Hidden screen. One
//! header (scope and count, search, options), the options sheet is in `crate::shelf`.
//!
//! Every list is virtual: only the page on screen is built (`Paged::uniform`), covers
//! are fetched for those cells only, and lists are prepared once per library change
//! (`App::shelf_books` and friends).
use super::*;
use crate::app::{Filter, GroupInfo, Layout, View};
use crate::covers::Covers;
use crate::widgets::{fan, status_cover, CoverState};
use rosie_library::{Folder, Group, HiddenWhy, Sort};
use rosie_ui::icons::Icon;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// Cover width in the grid; three to a row.
const GRID_COVER_W: u32 = 216;
const COLS: usize = 3;
const GRID_COVER_W_LANDSCAPE: u32 = 156;
/// Title (two lines), author and the space between cover and text.
const CELL_TEXT: u32 = 94;
const ROW_GAP: i32 = L;
/// Height of a row with a cover, and of a row with only text.
const BOOK_ROW: u32 = 116;
const TEXT_ROW: u32 = 88;

type Covs = Rc<RefCell<Covers>>;

fn cover_h(w: u32) -> u32 {
    w * 3 / 2
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", thousands(n), if n == 1 { one } else { many })
}

fn cover(cx: &mut Ctx, covs: &Covs, b: &Book, w: u32, h: u32) -> Image {
    image(covs.borrow_mut().get(cx.text, b, w, h))
}

fn thumb(cx: &mut Ctx, covs: &Covs, b: &Book, w: u32, h: u32) -> E {
    sized(Some(w), Some(h), cover(cx, covs, b, w, h).el()).el()
}

/// One grid cell: cover with its reading state, title (2 lines) and author. A tap opens
/// the book, a long press its action sheet.
fn book_cell(cx: &mut Ctx, covs: &Covs, b: &Book, cw: u32) -> E {
    let ch = cover_h(cw);
    let cs = match b.status {
        Status::Reading => CoverState::Reading(b.progress),
        Status::Finished => CoverState::Finished,
        Status::New => CoverState::New,
    };
    let col = column(vec![
        status_cover(cover(cx, covs, b, cw, ch), cs).el(),
        gap(M as u32 - 2),
        label(&b.title, BOOK_TITLE).lines(2).el(),
        label(author(b), CAPTION).lines(1).el(),
    ]);
    let cell = tappable(col.el(), Msg::Open(b.id)).on_long(Msg::Shelf(crate::shelf::Msg::Menu(b.id)));
    sized(Some(cw), Some(ch + CELL_TEXT), cell.el()).el()
}

/// One row of a book list: small cover, title, byline and reading state. `numbered`
/// (a series) puts the number in the series in front and the state below the title.
fn book_row(cx: &mut Ctx, covs: &Covs, b: &Book, numbered: bool) -> E {
    let t = thumb(cx, covs, b, 64, 96);
    let leading = if numbered {
        let idx = b.series.as_ref().and_then(|s| s.index).map(index).unwrap_or_default();
        row(vec![sized(Some(56), None, label(idx, DISPLAY).el()).el(), t]).gap(S).el()
    } else {
        t
    };
    let sub = if numbered {
        match b.status {
            Status::New => "Not started".to_string(),
            Status::Reading => format!("Reading \u{b7} {}", percent(b.progress)),
            Status::Finished => "Finished".to_string(),
        }
    } else {
        byline(b)
    };
    let menu = Msg::Shelf(crate::shelf::Msg::Menu(b.id));
    let mut r = list_row(&b.title).title_style(BOOK_TITLE).subtitle(sub).leading(leading).on_tap(Msg::Open(b.id)).on_long(menu);
    if !numbered {
        let t = status_text(b.status, b.progress);
        if !t.is_empty() {
            r = r.trailing(Trailing::Text(t));
        }
    }
    sized(None, Some(BOOK_ROW), r.el()).el()
}

/// Columns, cover width and gap of the cover grid for a screen `w` wide: smaller covers and
/// more of them across when the UI is turned to landscape.
fn grid_dims(w: u32) -> (usize, u32, i32) {
    let (cols, cw) = if w > 1000 { (6, GRID_COVER_W_LANDSCAPE) } else { (COLS, GRID_COVER_W) };
    (cols, cw, ((w as i32 - 2 * MARGIN - cols as i32 * cw as i32) / (cols as i32 - 1)).max(0))
}

/// A virtual grid of covers (`Layout::Covers`) or list of the books.
fn books_list(app: &App, books: Rc<Vec<Book>>, grid: bool, numbered: bool) -> E {
    let covs = app.covers.clone();
    let n = books.len();
    if grid {
        let (cols, cw, gap) = grid_dims(app.size().0);
        paged_list(app)
            .padding((0, MARGIN, 0, MARGIN))
            .grid(cols, gap, ROW_GAP)
            .uniform(n, cover_h(cw) + CELL_TEXT, move |cx, i| book_cell(cx, &covs, &books[i], cw))
            .el()
    } else {
        paged_list(app).uniform(n, BOOK_ROW, move |cx, i| book_row(cx, &covs, &books[i], numbered)).el()
    }
}

fn counted(n: usize) -> String {
    plural(n, "book", "books")
}

fn author_rows(app: &App, names: Rc<Vec<Group>>) -> E {
    paged_list(app)
        .uniform(names.len(), TEXT_ROW, move |_, i| {
            let g = &names[i];
            list_row(&g.name).subtitle(counted(g.count)).trailing(Trailing::Chevron).on_tap(Msg::OpenAuthor(g.name.clone())).el()
        })
        .el()
}

/// Series or collections with a fan of their first covers.
fn group_rows(app: &App, list: Rc<Vec<Group>>, info: Rc<HashMap<String, GroupInfo>>, series: bool) -> E {
    let covs = app.covers.clone();
    paged_list(app)
        .uniform(list.len(), BOOK_ROW, move |cx, i| {
            let g = &list[i];
            let gi = info.get(&g.name).cloned().unwrap_or_default();
            let imgs: Vec<Image> = gi.firsts.iter().map(|b| cover(cx, &covs, b, 56, 84)).collect();
            let sub = if series && !gi.author.is_empty() { format!("{} \u{b7} {}", gi.author, counted(g.count)) } else { counted(g.count) };
            let open = if series { Msg::OpenSeries(g.name.clone()) } else { Msg::OpenCollection(g.name.clone()) };
            let r = list_row(&g.name).title_style(BOOK_TITLE).subtitle(sub).leading(fan(imgs, 56, 84, 20).el()).trailing(Trailing::Chevron).on_tap(open);
            sized(None, Some(BOOK_ROW), r.el()).el()
        })
        .el()
}

/// What a folder shows: its sub-folders (at the top, library roots are named by where they
/// are), then the books directly in it.
fn folder_list(app: &App, f: Rc<Folder>) -> E {
    let names: Vec<String> = f
        .folders
        .iter()
        .map(|e| if f.path.is_none() { (if app.sd.on_sd(&e.path) { "SD card" } else { "Internal storage" }).to_string() } else { e.name.clone() })
        .collect();
    let (nf, total) = (f.folders.len(), f.folders.len() + f.books.len());
    if total == 0 {
        return empty_note("Nothing here.");
    }
    let covs = app.covers.clone();
    paged_list(app)
        .uniform(total, BOOK_ROW, move |cx, i| {
            if i < nf {
                let e = &f.folders[i];
                let mut r = list_row(&names[i]).title_style(BOOK_TITLE).subtitle(counted(e.count)).trailing(Trailing::Chevron).on_tap(Msg::OpenFolder(e.path.clone()));
                if let Some(ic) = Icon::named("folder") {
                    r = r.leading(icon(ic).el());
                }
                sized(None, Some(BOOK_ROW), r.el()).el()
            } else {
                book_row(cx, &covs, &f.books[i - nf], false)
            }
        })
        .el()
}

/// The first books and the author of every series (`tags` false) or collection, from one
/// pass over the library (sorted by title). Books of a series come in series order, those
/// of a collection as in `collection_books`.
pub fn group_info(books: &[Book], tags: bool) -> HashMap<String, GroupInfo> {
    let mut m: HashMap<String, Vec<&Book>> = HashMap::new();
    for b in books {
        if tags {
            for t in &b.tags {
                m.entry(t.clone()).or_default().push(b);
            }
        } else if let Some(s) = &b.series {
            m.entry(s.name.clone()).or_default().push(b);
        }
    }
    m.into_iter()
        .map(|(k, mut v)| {
            if tags {
                v.sort_by_cached_key(|b| collection_key(b));
            } else {
                v.sort_by_cached_key(|b| (b.series.as_ref().and_then(|s| s.index).map_or(i64::MAX, |i| (i * 1000.0).round() as i64), b.sort_title.to_lowercase()));
            }
            let info = GroupInfo { author: v.first().map(|b| author(b)).unwrap_or_default(), firsts: v.iter().take(3).map(|b| (*b).clone()).collect() };
            (k, info)
        })
        .collect()
}

/// The books of a collection: books of one series stay together in series order, the
/// rest by sort title (a series sorts under its name).
pub fn collection_books(app: &App, name: &str) -> Vec<Book> {
    let mut v = app.lib.by_tag(name).unwrap_or_default();
    v.sort_by_cached_key(collection_key);
    v
}

fn collection_key(b: &Book) -> (String, i64, String) {
    match &b.series {
        Some(s) => (s.name.to_lowercase(), (s.index.unwrap_or(0.0) * 1000.0).round() as i64, b.sort_title.to_lowercase()),
        None => (b.sort_title.to_lowercase(), 0, String::new()),
    }
}

// ------------------------------------------------------------------ empty states

fn empty_note(text: &str) -> E {
    center(label(text, BODY.color(INK_2)).lines(3).center().el()).el()
}

/// "USB cable" and what to do, for the empty library.
fn how(title: &str, text: &str) -> E {
    column(vec![label(title, TITLE).center().el(), label(text, BODY.color(INK_2)).lines(2).center().el()]).gap(XS).cross(Cross::Center).el()
}

fn empty_library(app: &App) -> E {
    if app.lib.indexing().is_some_and(|i| i.listing.is_some()) {
        return empty_note("Looking for books\u{2026}");
    }
    let col = column(vec![
        icon(Icon::Library).size(64).grey(INK_3).el(),
        gap(M as u32),
        label("Your library is empty", HEADLINE).center().el(),
        gap(S as u32),
        label("Add books and they show up here.", BODY.color(INK_2)).center().el(),
        gap(XL as u32),
        how("USB cable", "Connect the reader to a computer and copy books to it."),
        gap(L as u32),
        how("Calibre wireless", "Send books from Calibre over Wi-Fi."),
        gap(L as u32),
        how("SD card", "Insert a card; the books on it are listed at once."),
        gap(XL as u32),
        secondary("Set up Calibre wireless", Msg::Cal(crate::cal::Msg::Open(crate::cal::Page::Main))).el(),
    ])
    .cross(Cross::Center)
    .padding((0, MARGIN, 0, MARGIN));
    center(col.el()).el()
}

/// Nothing matches the options: say so and offer the way back.
fn nothing_here(app: &App) -> E {
    let what = match app.filter {
        Filter::All => "No books here.",
        Filter::Unread => "No new books.",
        Filter::Reading => "No books in progress.",
        Filter::Finished => "No finished books yet.",
    };
    let mut col = column(vec![label(what, BODY.color(INK_2)).el()]).gap(M).cross(Cross::Center);
    if app.filter != Filter::All || app.source != crate::sd::Source::All {
        col = col.push(secondary("Show all books", Msg::SetFilter(Filter::All)).el());
    }
    center(col.el()).el()
}

// ------------------------------------------------------------------ the screen

/// The header text: what is shown and how many.
fn scope(app: &App) -> String {
    if app.view == View::Books && app.filter == Filter::All && app.shelf_books().is_empty() && app.all(app.sort).is_empty() {
        return "Library".to_string();
    }
    let (name, n) = match app.view {
        View::Books => {
            let name = match app.filter {
                Filter::All => "All books",
                Filter::Unread => "New",
                Filter::Reading => "Reading",
                Filter::Finished => "Finished",
            };
            (name, Some(app.shelf_books().len()))
        }
        View::Authors => ("Authors", Some(app.authors().len())),
        View::Series => ("Series", Some(app.series().len())),
        View::Collections => ("Collections", Some(app.tags().len())),
        View::Folders => ("Folders", None),
    };
    match n {
        Some(n) => format!("{name} \u{b7} {}", thousands(n)),
        None => name.to_string(),
    }
}

/// The one quiet line under the header: indexing progress, else how the books are ordered.
fn caption(app: &App) -> String {
    if let Some(t) = crate::index::status_text(app) {
        return t;
    }
    if app.view != View::Books || app.shelf_books().is_empty() {
        return String::new();
    }
    let sort = match app.sort {
        Sort::Recent => "Recently read first",
        Sort::Title => "By title",
        Sort::Author => "By author",
        Sort::Added => "Newest first",
    };
    match app.source {
        crate::sd::Source::All => sort.to_string(),
        crate::sd::Source::Internal => format!("{sort} \u{b7} Internal storage"),
        crate::sd::Source::Sd => format!("{sort} \u{b7} SD card"),
    }
}

pub fn view(app: &mut App) -> E {
    let opts = Icon::named("adjustments-horizontal").unwrap_or(Icon::Sort);
    let hdr = header(scope(app)).action(opts, Msg::OpenOptions).action(Icon::Search, Msg::OpenSearch).el();
    let line = padding((0, MARGIN, 0, MARGIN), sized(None, Some(38), label(caption(app), CAPTION).lines(1).el()).el()).el();

    let content: E = match app.view {
        View::Books => {
            let books = app.shelf_books();
            if !books.is_empty() {
                books_list(app, books, app.layout == Layout::Covers, false)
            } else if app.all(app.sort).is_empty() {
                empty_library(app)
            } else {
                nothing_here(app)
            }
        }
        View::Authors => {
            let all = app.authors();
            if all.is_empty() { empty_group(app, "No authors yet.") } else { author_rows(app, all) }
        }
        View::Series => {
            let all = app.series();
            if all.is_empty() { empty_group(app, "No series yet.") } else { group_rows(app, all, app.series_info(), true) }
        }
        View::Collections => {
            let all = app.tags();
            if all.is_empty() {
                empty_group(app, "No collections yet. Calibre tags and collections appear here.")
            } else {
                group_rows(app, all, app.tag_info(), false)
            }
        }
        View::Folders => {
            let f = app.folder(None);
            if f.folders.is_empty() && f.books.is_empty() { empty_group(app, "No folders yet.") } else { folder_list(app, f) }
        }
    };
    let body = column(vec![hdr, line]).flex(1, content).push(gap(S as u32));
    frame(app, body.el(), Some(Tab::Library), false)
}

/// An empty group list: the how-to when the whole library is empty, else a note.
fn empty_group(app: &App, text: &str) -> E {
    if app.all(Sort::Title).is_empty() { empty_library(app) } else { empty_note(text) }
}

pub fn author_view(app: &mut App, name: &str) -> E {
    let books = app.books_of('a', name);
    let grid = if books.is_empty() { empty_note("No books by this author.") } else { books_list(app, books, true, false) };
    let body = column(vec![header(name).back(Msg::Back).el(), gap(S as u32)]).flex(1, grid).push(gap(S as u32));
    frame(app, body.el(), None, false)
}

pub fn series_view(app: &mut App, name: &str) -> E {
    let books = app.books_of('s', name);
    let list = if books.is_empty() { empty_note("No books in this series.") } else { books_list(app, books, false, true) };
    let body = column(vec![header(name).back(Msg::Back).el(), gap(S as u32)]).flex(1, list).push(gap(S as u32));
    frame(app, body.el(), None, false)
}

pub fn collection_view(app: &mut App, name: &str) -> E {
    let books = app.books_of('c', name);
    let list = if books.is_empty() { empty_note("No books in this collection.") } else { books_list(app, books, false, false) };
    let body = column(vec![header(name).back(Msg::Back).el(), gap(S as u32)]).flex(1, list).push(gap(S as u32));
    frame(app, body.el(), None, false)
}

/// One folder of the card: its name as header, sub-folders and books below.
pub fn folder_view(app: &mut App, dir: &std::path::Path) -> E {
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Folder".to_string());
    let f = app.folder(Some(dir));
    let list = folder_list(app, f);
    let body = column(vec![header(&name).back(Msg::Back).el(), gap(S as u32)]).flex(1, list).push(gap(S as u32));
    frame(app, body.el(), None, false)
}

// ------------------------------------------------------------------ hidden books

/// A row of the Hidden screen: a section heading or the book at `i` of the list.
#[derive(Clone, Copy)]
enum HRow {
    Head(HiddenWhy, usize),
    Book(usize),
}

/// The Hidden screen: books the user hid, then files the automatic filter dropped. A tap
/// opens a small sheet with Show.
pub fn hidden_view(app: &mut App) -> E {
    let list = app.hidden();
    let mut rows: Vec<HRow> = vec![];
    for why in [HiddenWhy::User, HiddenWhy::Filtered] {
        let idx: Vec<usize> = (0..list.items.len()).filter(|&i| list.items[i].1 == why).collect();
        if !idx.is_empty() {
            rows.push(HRow::Head(why, idx.len()));
            rows.extend(idx.into_iter().map(HRow::Book));
        }
    }
    let content: E = if rows.is_empty() {
        let col = column(vec![
            icon(Icon::EyeOff).size(64).grey(INK_3).el(),
            gap(M as u32),
            label("Nothing is hidden", HEADLINE).el(),
            gap(S as u32),
            label("Books you hide, and files that do not look like books, are listed here so you can bring them back.", BODY.color(INK_2)).lines(4).center().el(),
        ])
        .cross(Cross::Center)
        .padding((0, MARGIN, 0, MARGIN));
        center(col.el()).el()
    } else {
        let covs = app.covers.clone();
        paged_list(app)
            .uniform(rows.len(), BOOK_ROW, move |cx, k| match rows[k] {
                HRow::Head(why, n) => {
                    let (t, sub) = match why {
                        HiddenWhy::User => ("Hidden by you", "Tap a book to show it again."),
                        HiddenWhy::Filtered => ("Not books? Filtered automatically", "Files that did not look like books. Tap one to show it."),
                    };
                    let col = column(vec![label(format!("{t} \u{b7} {n}"), TITLE).lines(1).el(), label(sub, CAPTION).lines(2).el()]).gap(XS).padding((0, MARGIN, M, MARGIN));
                    sized(None, Some(BOOK_ROW), Align::new(Pos::Start, Pos::End, col.el()).el()).el()
                }
                HRow::Book(i) => {
                    let (b, why) = &list.items[i];
                    // Where a filtered file is, so the user can tell one README from another.
                    let sub = if *why == HiddenWhy::Filtered { last_parts(&b.path, 3) } else { byline(b) };
                    let r = list_row(&b.title)
                        .title_style(BOOK_TITLE)
                        .subtitle(sub)
                        .leading(thumb(cx, &covs, b, 64, 96))
                        .trailing(Trailing::El(icon_el(Icon::Eye)))
                        .on_tap(Msg::Shelf(crate::shelf::Msg::Menu(b.id)))
                        .on_long(Msg::Shelf(crate::shelf::Msg::Menu(b.id)));
                    sized(None, Some(BOOK_ROW), r.el()).el()
                }
            })
            .el()
    };
    let body = column(vec![header("Hidden books").back(Msg::Back).el(), gap(S as u32)]).flex(1, content).push(gap(S as u32));
    frame(app, body.el(), None, false)
}

/// The last `n` components of `p` joined with '/' ("Software/Tool/README.txt").
fn last_parts(p: &std::path::Path, n: usize) -> String {
    let parts: Vec<String> = p.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    parts[parts.len().saturating_sub(n)..].join("/")
}
