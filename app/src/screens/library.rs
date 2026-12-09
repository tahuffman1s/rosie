//! Library (grid, list, authors, series), the sort sheet, and the author and series screens.
use super::*;
use crate::app::{Filter, View};
use rosie_library::{Group, Sort};
use crate::widgets::{chip, fan, panel, status_cover, CoverState};
use rosie_ui::canvas::GreyImage;
use rosie_ui::icons::Icon;
use std::rc::Rc;

const GRID_COVER_W: u32 = 196;
const AUTHOR_COVER_W: u32 = 216;

fn cover_h(w: u32) -> u32 {
    w * 3 / 2
}

const VIEW_NAMES: [&str; 6] = ["Grid", "List", "Authors", "Series", "Sets", "Folders"];
const FILTERS: [(&str, Filter); 4] = [("All", Filter::All), ("New", Filter::Unread), ("Reading", Filter::Reading), ("Finished", Filter::Finished)];
const SORTS: [(&str, &str, Sort); 4] =
    [("Recent", "Recent", Sort::Recent), ("Title", "Title", Sort::Title), ("Author", "Author", Sort::Author), ("Date added", "Added", Sort::Added)];

fn sort_short(s: Sort) -> &'static str {
    SORTS.iter().find(|x| x.2 == s).map(|x| x.1).unwrap_or("Recent")
}

fn books_for(app: &App) -> Vec<Book> {
    app.all(app.sort).iter().filter(|b| app.filter.keeps(b.status) && app.source.keeps(app.sd.on_sd(&b.path))).cloned().collect()
}

fn empty_note() -> E {
    center(label("No books here.", BODY.color(INK_2)).el()).el()
}

fn thumb(app: &mut App, b: &Book, w: u32, h: u32) -> E {
    let img = app.cover(b, w, h);
    sized(Some(w), Some(h), image(img).el()).el()
}

/// One grid cell: cover with state, title (2 lines) and author, `cw` wide.
fn book_cell(app: &mut App, b: &Book, cw: u32) -> E {
    let ch = cover_h(cw);
    let (st, prog) = (b.status, b.progress);
    let img = app.cover(b, cw, ch);
    let cs = match st {
        Status::Reading => CoverState::Reading(prog),
        Status::Finished => CoverState::Finished,
        Status::New => CoverState::New,
    };
    let col = column(vec![
        status_cover(image(img), cs).el(),
        gap(S as u32 - 2),
        label(&b.title, BOOK_TITLE).lines(2).el(),
        label(author(b), CAPTION).lines(1).el(),
    ]);
    sized(Some(cw), Some(ch + 86), tappable(col.el(), Msg::Open(b.id)).on_long(Msg::Open(b.id)).el()).el()
}

/// 3 columns of covers as many rows as fit; the pager sits at the bottom.
fn book_grid(app: &mut App, books: &[Book], cw: u32) -> Paged<Msg> {
    let gx = ((825 - 2 * MARGIN - 3 * cw as i32) / 2).max(0);
    let cells: Vec<E> = books.iter().map(|b| book_cell(app, b, cw)).collect();
    paged_list(app).padding((0, MARGIN, 0, MARGIN)).grid(3, gx, M).items(cells)
}

fn book_list(app: &mut App, books: &[Book], numbered: bool) -> Paged<Msg> {
    let rows = book_rows(app, books, numbered);
    paged_list(app).items(rows)
}

fn book_rows(app: &mut App, books: &[Book], numbered: bool) -> Vec<E> {
    let mut rows: Vec<E> = vec![];
    let n = books.len();
    for (k, b) in books.iter().enumerate() {
        let (st, prog) = (b.status, b.progress);
        let t = thumb(app, b, 64, 96);
        let leading = if numbered {
            let idx = b.series.as_ref().and_then(|s| s.index).map(index).unwrap_or_default();
            row(vec![sized(Some(56), None, label(idx, DISPLAY).el()).el(), t]).gap(S).el()
        } else {
            t
        };
        let sub = if numbered {
            match st {
                Status::New => "Not started".to_string(),
                Status::Reading => format!("Reading \u{b7} {}", percent(prog)),
                Status::Finished => "Finished".to_string(),
            }
        } else {
            byline(b)
        };
        let mut r = list_row(&b.title).title_style(BOOK_TITLE).subtitle(sub).leading(leading).on_tap(Msg::Open(b.id));
        if !numbered {
            let t = status_text(st, prog);
            if !t.is_empty() {
                r = r.trailing(Trailing::Text(t));
            }
        }
        if k + 1 == n {
            r = r.no_divider();
        }
        rows.push(r.el());
    }
    rows
}

fn author_rows(app: &App, names: &[Group]) -> Paged<Msg> {
    let mut rows: Vec<E> = vec![];
    for (k, Group { name, count: n }) in names.iter().enumerate() {
        let mut r = list_row(name)
            .subtitle(format!("{n} {}", if *n == 1 { "book" } else { "books" }))
            .trailing(Trailing::Chevron)
            .on_tap(Msg::OpenAuthor(name.clone()));
        if k + 1 == names.len() {
            r = r.no_divider();
        }
        rows.push(r.el());
    }
    paged_list(app).items(rows)
}

fn series_rows(app: &mut App, list: &[Group]) -> Paged<Msg> {
    let mut rows: Vec<E> = vec![];
    for (k, Group { name, count: n }) in list.iter().enumerate() {
        let in_series = app.lib.by_series(name).unwrap_or_default();
        let author = in_series.first().map(author).unwrap_or_default();
        let firsts: Vec<Book> = in_series.into_iter().take(3).collect();
        let imgs: Vec<rosie_ui::widget::Image> = firsts
            .iter()
            .map(|b| {
                let g: Rc<GreyImage> = app.cover(b, 56, 84);
                image(g)
            })
            .collect();
        let leading = fan(imgs, 56, 84, 20).el();
        let mut r = list_row(name)
            .title_style(BOOK_TITLE)
            .subtitle(format!("{author} \u{b7} {n} {}", if *n == 1 { "book" } else { "books" }))
            .leading(leading)
            .trailing(Trailing::Chevron)
            .on_tap(Msg::OpenSeries(name.clone()));
        if k + 1 == list.len() {
            r = r.no_divider();
        }
        rows.push(r.el());
    }
    paged_list(app).items(rows)
}

/// Calibre collections (and tags) with a fan of covers; a collection holds the books in
/// `collection_books` order.
fn collection_rows(app: &mut App, list: &[Group]) -> Paged<Msg> {
    let mut rows: Vec<E> = vec![];
    for (k, Group { name, count: n }) in list.iter().enumerate() {
        let firsts: Vec<Book> = collection_books(app, name).into_iter().take(3).collect();
        let imgs: Vec<rosie_ui::widget::Image> = firsts.iter().map(|b| image(app.cover(b, 56, 84))).collect();
        let mut r = list_row(name)
            .title_style(BOOK_TITLE)
            .subtitle(format!("{n} {}", if *n == 1 { "book" } else { "books" }))
            .leading(fan(imgs, 56, 84, 20).el())
            .trailing(Trailing::Chevron)
            .on_tap(Msg::OpenCollection(name.clone()));
        if k + 1 == list.len() {
            r = r.no_divider();
        }
        rows.push(r.el());
    }
    paged_list(app).items(rows)
}

/// What a folder shows: its sub-folders (at the top, library roots are named by where they
/// are), then the books directly in it.
fn folder_list(app: &mut App, f: &rosie_library::Folder) -> E {
    let mut rows: Vec<E> = vec![];
    let icon_of = Icon::named("folder");
    for e in &f.folders {
        let name = if f.path.is_none() {
            if app.sd.on_sd(&e.path) { "SD card".to_string() } else { "Internal storage".to_string() }
        } else {
            e.name.clone()
        };
        let n = e.count;
        let mut r = list_row(&name)
            .title_style(BOOK_TITLE)
            .subtitle(format!("{n} {}", if n == 1 { "book" } else { "books" }))
            .trailing(Trailing::Chevron)
            .on_tap(Msg::OpenFolder(e.path.clone()));
        if let Some(i) = icon_of {
            r = r.leading(icon(i).el());
        }
        rows.push(r.el());
    }
    let books = book_rows(app, &f.books, false);
    rows.extend(books);
    if rows.is_empty() {
        return empty_note();
    }
    paged_list(app).items(rows).el()
}

/// The books of a collection: books of one series stay together in series order, the
/// rest by sort title (a series sorts under its name).
pub fn collection_books(app: &App, name: &str) -> Vec<Book> {
    let mut v = app.lib.by_tag(name).unwrap_or_default();
    v.sort_by(|a, b| collection_key(a).cmp(&collection_key(b)));
    v
}

fn collection_key(b: &Book) -> (String, i64, String) {
    match &b.series {
        Some(s) => (s.name.to_lowercase(), (s.index.unwrap_or(0.0) * 1000.0).round() as i64, b.sort_title.to_lowercase()),
        None => (b.sort_title.to_lowercase(), 0, String::new()),
    }
}

pub fn view(app: &mut App) -> E {
    let hdr = header("Library").action(Icon::Sort, Msg::OpenSort).action(Icon::Search, Msg::OpenSearch).el();
    let seg = segmented(VIEW_NAMES.iter().map(|s| s.to_string()).collect(), app.view as usize, |i| Msg::SetView(View::ALL[i.min(View::ALL.len() - 1)]));

    let mut filters: Vec<E> = FILTERS.iter().map(|(n, f)| chip(*n, app.filter == *f, Msg::SetFilter(*f)).el()).collect();
    let _ = &mut filters;
    let chips = row(filters).gap(S);
    let sort_btn = quiet(sort_short(app.sort), Msg::OpenSort).icon(Icon::Sort);
    let controls = row(vec![chips.el()]).spacer().push(sort_btn.el()).padding((0, -XL, 0, 0));
    let mut top = column(vec![seg.el()]).gap(S).padding((0, MARGIN, 0, MARGIN));
    if matches!(app.view, View::Grid | View::List) {
        top = top.push(controls.el());
        // Where the books are: only when there is an SD slot and a card to choose.
        if app.sd.mounted() {
            let src: Vec<E> = crate::sd::Source::ALL.iter().map(|s| chip(s.name(), app.source == *s, Msg::SetSource(*s)).el()).collect();
            top = top.push(row(src).gap(S).el());
        }
    }

    let content: E = match app.view {
        View::Grid | View::List => {
            let books = books_for(app);
            if books.is_empty() {
                empty_note()
            } else if app.view == View::Grid {
                book_grid(app, &books, GRID_COVER_W).el()
            } else {
                book_list(app, &books, false).el()
            }
        }
        View::Authors => {
            let all = app.authors();
            author_rows(app, &all).el()
        }
        View::Series => {
            let all = app.series();
            series_rows(app, &all).el()
        }
        View::Folders => {
            let f = app.lib.folder(None).unwrap_or(rosie_library::Folder { path: None, folders: vec![], books: vec![] });
            folder_list(app, &f)
        }
        View::Collections => {
            let all = app.lib.tags().unwrap_or_default();
            if all.is_empty() {
                center(label("No collections yet. Calibre tags and collections appear here.", BODY.color(INK_2)).lines(3).center().el()).el()
            } else {
                collection_rows(app, &all).el()
            }
        }
    };

    let mut head = column(vec![hdr, top.el(), gap(XS as u32)]);
    if let Some(t) = crate::index::status_text(app) {
        head = head.push(padding((0, MARGIN, XS, MARGIN), label(t, CAPTION.color(INK_2)).lines(1).el()).el());
    }
    let body = head.flex(1, content).push(gap(S as u32));
    frame(app, body.el(), Some(Tab::Library), false)
}

pub fn author_view(app: &mut App, name: &str) -> E {
    let books: Vec<Book> = app.lib.by_author(name).unwrap_or_default();
    let grid = book_grid(app, &books, AUTHOR_COVER_W).el();
    let body = column(vec![header(name).back(Msg::Back).el(), gap(L as u32)]).flex(1, grid).push(gap(L as u32));
    frame(app, body.el(), None, false)
}

pub fn series_view(app: &mut App, name: &str) -> E {
    let books: Vec<Book> = app.lib.by_series(name).unwrap_or_default();
    let list = book_list(app, &books, true).el();
    let body = column(vec![header(name).back(Msg::Back).el(), gap(S as u32)]).flex(1, list).push(gap(L as u32));
    frame(app, body.el(), None, false)
}

pub fn collection_view(app: &mut App, name: &str) -> E {
    let books = collection_books(app, name);
    let list = book_list(app, &books, false).el();
    let body = column(vec![header(name).back(Msg::Back).el(), gap(S as u32)]).flex(1, list).push(gap(L as u32));
    frame(app, body.el(), None, false)
}

/// One folder of the card: its name as header, sub-folders and books below.
pub fn folder_view(app: &mut App, dir: &std::path::Path) -> E {
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Folder".to_string());
    let f = app.lib.folder(Some(dir)).unwrap_or(rosie_library::Folder { path: Some(dir.to_path_buf()), folders: vec![], books: vec![] });
    let list = folder_list(app, &f);
    let body = column(vec![header(&name).back(Msg::Back).el(), gap(S as u32)]).flex(1, list).push(gap(L as u32));
    frame(app, body.el(), None, false)
}

/// The sort sheet over the lower part of the screen; tapping outside closes it.
pub fn with_sort_sheet(app: &mut App, page: E) -> E {
    let mut rows = column(vec![padding((L, MARGIN, S, MARGIN), label("Sort by", TITLE).el()).el()]);
    for (k, (name, _, s)) in SORTS.iter().enumerate() {
        let mut r = list_row(*name).on_tap(Msg::SetSort(*s));
        if app.sort == *s {
            r = r.trailing(Trailing::El(icon(Icon::Check).el()));
        }
        if k + 1 == SORTS.len() {
            r = r.no_divider();
        }
        rows = rows.push(r.el());
    }
    rows = rows.push(gap(L as u32));
    let sheet = panel(rows.el(), Msg::Swallow).el();
    let backdrop = column(vec![]).flex(1, tappable(spacer_el(), Msg::Dismiss).el()).push(sheet).el();
    overlay(vec![page, backdrop]).el()
}

