//! Library (grid, list, authors, series), the sort sheet, and the author and series screens.
use super::*;
use crate::app::View;
use crate::mock::{Filter, Sort};
use crate::widgets::{chip, fan, panel, status_cover, CoverState};
use rosie_ui::canvas::GreyImage;
use rosie_ui::icons::Icon;
use std::rc::Rc;

const GRID_PER_PAGE: usize = 6;
const LIST_PER_PAGE: usize = 6;
const GROUP_PER_PAGE: usize = 7;
const GRID_COVER_W: u32 = 196;
const AUTHOR_COVER_W: u32 = 216;

fn cover_h(w: u32) -> u32 {
    w * 3 / 2
}

const VIEW_NAMES: [&str; 4] = ["Grid", "List", "Authors", "Series"];
const FILTERS: [(&str, Filter); 4] = [("All", Filter::All), ("New", Filter::Unread), ("Reading", Filter::Reading), ("Finished", Filter::Finished)];
const SORTS: [(&str, &str, Sort); 4] =
    [("Recent", "Recent", Sort::Recent), ("Title", "Title", Sort::Title), ("Author", "Author", Sort::Author), ("Date added", "Added", Sort::Added)];

fn sort_short(s: Sort) -> &'static str {
    SORTS.iter().find(|x| x.2 == s).map(|x| x.1).unwrap_or("Recent")
}

fn books_for(app: &App) -> Vec<Book> {
    app.lib
        .sorted(app.sort, Filter::All)
        .into_iter()
        .filter(|b| {
            let st = app.effective(b).0;
            match app.filter {
                Filter::All => true,
                Filter::Unread => st == Status::New,
                Filter::Reading => st == Status::Reading,
                Filter::Finished => st == Status::Finished,
            }
        })
        .cloned()
        .collect()
}

fn empty_note() -> E {
    center(label("No books here.", BODY.color(INK_2)).el()).el()
}

fn thumb(app: &mut App, b: &Book, w: u32, h: u32) -> E {
    let img = app.cover(b, w, h);
    sized(Some(w), Some(h), image(img).el()).el()
}

/// 3 columns of covers with title, author and reading state; `rows` rows per page.
fn book_grid(app: &mut App, books: &[Book], cw: u32) -> E {
    let ch = cover_h(cw);
    let row_h = ch + 86;
    let mut rows: Vec<E> = Vec::new();
    for chunk in books.chunks(3) {
        let mut cells: Vec<E> = chunk
            .iter()
            .map(|b| {
                let (st, prog) = app.effective(b);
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
                    label(&b.author, CAPTION).lines(1).el(),
                ]);
                sized(Some(cw), None, tappable(col.el(), Msg::Open(b.id)).on_long(Msg::Open(b.id)).el()).el()
            })
            .collect();
        while cells.len() < 3 {
            cells.push(sized(Some(cw), Some(1), spacer_el()).el());
        }
        rows.push(row(cells).justify(Justify::SpaceBetween).cross(Cross::Start).el());
    }
    let mut col = column(vec![]).gap(L);
    for r in rows {
        col = col.fixed(row_h, r);
    }
    col.el()
}

fn book_list(app: &mut App, books: &[Book], numbered: bool) -> E {
    let mut col = column(vec![]);
    let n = books.len();
    for (k, b) in books.iter().enumerate() {
        let (st, prog) = app.effective(b);
        let t = thumb(app, b, 64, 96);
        let leading = if numbered {
            let idx = b.series.as_ref().map(|s| index(s.1)).unwrap_or_default();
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
        col = col.push(r.el());
    }
    col.el()
}

fn author_rows(app: &mut App, names: &[(String, usize)]) -> E {
    let mut col = column(vec![]);
    let _ = app;
    for (k, (name, n)) in names.iter().enumerate() {
        let mut r = list_row(name)
            .subtitle(format!("{n} {}", if *n == 1 { "book" } else { "books" }))
            .trailing(Trailing::Chevron)
            .on_tap(Msg::OpenAuthor(name.clone()));
        if k + 1 == names.len() {
            r = r.no_divider();
        }
        col = col.push(r.el());
    }
    col.el()
}

fn series_rows(app: &mut App, list: &[(String, String, usize)]) -> E {
    let mut col = column(vec![]);
    for (k, (name, author, n)) in list.iter().enumerate() {
        let firsts: Vec<Book> = app.lib.in_series(name).into_iter().take(3).cloned().collect();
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
        col = col.push(r.el());
    }
    col.el()
}

fn pager_row(app: &App, pages: usize) -> E {
    padding((0, MARGIN, 0, MARGIN), pager(app.page, pages, Msg::PagePrev, Msg::PageNext).el()).el()
}

pub fn view(app: &mut App) -> E {
    let hdr = header("Library").action(Icon::Sort, Msg::OpenSort).action(Icon::Search, Msg::Noop).el();
    let seg = segmented(VIEW_NAMES.iter().map(|s| s.to_string()).collect(), app.view as usize, |i| Msg::SetView(View::ALL[i.min(3)]));

    let mut filters: Vec<E> = FILTERS.iter().map(|(n, f)| chip(*n, app.filter == *f, Msg::SetFilter(*f)).el()).collect();
    let _ = &mut filters;
    let chips = row(filters).gap(S);
    let sort_btn = quiet(sort_short(app.sort), Msg::OpenSort).icon(Icon::Sort);
    let controls = row(vec![chips.el()]).spacer().push(sort_btn.el()).padding((0, -XL, 0, 0));
    let mut top = column(vec![seg.el()]).gap(S).padding((0, MARGIN, 0, MARGIN));
    if matches!(app.view, View::Grid | View::List) {
        top = top.push(controls.el());
    }

    let (content, pages) = match app.view {
        View::Grid | View::List => {
            let books = books_for(app);
            let per = if app.view == View::Grid { GRID_PER_PAGE } else { LIST_PER_PAGE };
            let (range, pages) = page_range(books.len(), per, app.page);
            let slice = &books[range];
            let c = if slice.is_empty() {
                empty_note()
            } else if app.view == View::Grid {
                padding((0, MARGIN, 0, MARGIN), book_grid(app, slice, GRID_COVER_W)).el()
            } else {
                book_list(app, slice, false)
            };
            (c, pages)
        }
        View::Authors => {
            let all = app.lib.authors();
            let (range, pages) = page_range(all.len(), GROUP_PER_PAGE, app.page);
            (author_rows(app, &all[range]), pages)
        }
        View::Series => {
            let all = app.lib.series();
            let (range, pages) = page_range(all.len(), GROUP_PER_PAGE, app.page);
            (series_rows(app, &all[range]), pages)
        }
    };
    app.pages = pages;
    app.page = app.page.min(pages - 1);

    let body = column(vec![hdr, top.el(), gap(XS as u32)]).flex(1, content).push(pager_row(app, pages)).push(gap(S as u32));
    frame(app, body.el(), Some(Tab::Library), false)
}

pub fn author_view(app: &mut App, name: &str) -> E {
    let books: Vec<Book> = app.lib.by_author(name).into_iter().cloned().collect();
    let (range, pages) = page_range(books.len(), GRID_PER_PAGE, app.page);
    app.pages = pages;
    app.page = app.page.min(pages - 1);
    let grid = padding((0, MARGIN, 0, MARGIN), book_grid(app, &books[range], AUTHOR_COVER_W)).el();
    let body = column(vec![header(name).back(Msg::Back).el(), gap(L as u32)]).flex(1, grid).push(pager_row(app, pages)).push(gap(L as u32));
    frame(app, body.el(), None, false)
}

pub fn series_view(app: &mut App, name: &str) -> E {
    let books: Vec<Book> = app.lib.in_series(name).into_iter().cloned().collect();
    let (range, pages) = page_range(books.len(), 7, app.page);
    app.pages = pages;
    app.page = app.page.min(pages - 1);
    let list = book_list(app, &books[range], true);
    let body = column(vec![header(name).back(Msg::Back).el(), gap(S as u32)]).flex(1, list).push(pager_row(app, pages)).push(gap(L as u32));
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

