//! Search: a text field and the on-screen keyboard; results as list rows, updated as you
//! type.
use super::*;
use rosie_library::Book;
use rosie_ui::icons::Icon;
use rosie_ui::refresh::Change;

const PER_PAGE_KB: usize = 5;
const PER_PAGE_FULL: usize = 8;

pub struct State {
    pub query: String,
    pub kb: KeyboardState,
    /// The keyboard shows; tapping the field brings it back.
    pub kb_open: bool,
    pub results: Vec<Book>,
}

impl Default for State {
    fn default() -> Self {
        State { query: String::new(), kb: KeyboardState::default(), kb_open: true, results: Vec::new() }
    }
}

/// A fresh search.
pub fn open(app: &mut App) {
    app.search = State::default();
}

fn refresh(app: &mut App) {
    let q = app.search.query.trim().to_string();
    app.search.results = if q.is_empty() { Vec::new() } else { app.lib.search(&q).unwrap_or_default() };
    app.page = 0;
}

/// A key of the keyboard.
pub fn key(app: &mut App, k: KeyPress) -> Change {
    let mut q = std::mem::take(&mut app.search.query);
    let out = app.search.kb.apply(k, &mut q);
    let changed = q != app.search.query;
    app.search.query = q;
    match out {
        Some(KeyPress::Enter) | Some(KeyPress::Hide) => {
            app.search.kb_open = false;
            app.page = 0;
        }
        _ if changed => refresh(app),
        _ => {}
    }
    Change::Content
}

pub fn view(app: &mut App) -> E {
    let st = &app.search;
    let field = text_field(&st.query, "Search title, author, series").focused(st.kb_open).on_tap(Msg::ShowKeyboard);
    let top = row(vec![icon_button(Icon::Back, Msg::Back).el()])
        .flex(1, field.el())
        .gap(S)
        .cross(Cross::Center)
        .padding((S, MARGIN - S, S, MARGIN));

    let per = if st.kb_open { PER_PAGE_KB } else { PER_PAGE_FULL };
    let results = st.results.clone();
    let query = st.query.trim().to_string();
    let (range, pages) = page_range(results.len(), per, app.page);
    app.pages = pages;
    app.page = app.page.min(pages - 1);

    let content: E = if query.is_empty() {
        center(label("Type a title, an author or a series.", BODY.color(INK_2)).el()).el()
    } else if results.is_empty() {
        center(label(format!("No books match \u{201c}{query}\u{201d}."), BODY.color(INK_2)).el()).el()
    } else {
        let slice = &results[range];
        let mut list = column(vec![]);
        for (k, b) in slice.iter().enumerate() {
            let img = app.cover(b, 64, 96);
            let mut r = list_row(&b.title)
                .title_style(BOOK_TITLE)
                .subtitle(byline(b))
                .leading(sized(Some(64), Some(96), image(img).el()).el())
                .on_tap(Msg::Open(b.id));
            if k + 1 == slice.len() {
                r = r.no_divider();
            }
            list = list.push(r.el());
        }
        list.el()
    };

    let mut body = column(vec![top.el()]).flex(1, content);
    if pages > 1 {
        body = body.push(pager_row(app, pages));
    }
    if app.search.kb_open {
        body = body.push(keyboard(app.search.kb, Msg::Key).el());
    } else {
        body = body.push(gap(S as u32));
    }
    frame(app, body.el(), None, false)
}
