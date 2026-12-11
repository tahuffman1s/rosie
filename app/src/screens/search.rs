//! Search: a text field and the on-screen keyboard; results as list rows, updated as you
//! type.
use super::*;
use rosie_library::{Book, Sort};
use std::rc::Rc;
use rosie_ui::icons::Icon;
use rosie_ui::refresh::Change;


pub struct State {
    pub query: String,
    pub kb: KeyboardState,
    /// The keyboard shows; tapping the field brings it back.
    pub kb_open: bool,
    /// Positions of the matches in `base`.
    pub results: Vec<usize>,
    /// The books searched (`App::all` by title) when `results` was made, and the library
    /// generation it belongs to.
    base: Option<Rc<Vec<Book>>>,
    gen: u64,
}

impl Default for State {
    fn default() -> Self {
        State { query: String::new(), kb: KeyboardState::default(), kb_open: true, results: Vec::new(), base: None, gen: 0 }
    }
}

/// A fresh search.
pub fn open(app: &mut App) {
    app.search = State::default();
}

/// Match the query against the prepared text of every book: each word of the query must
/// occur in the title, an author, the series or a tag. Nothing is read from the library.
fn recompute(app: &mut App) {
    let q = app.search.query.trim().to_lowercase();
    let base = app.all(Sort::Title);
    let hay = app.search_hay();
    let words: Vec<&str> = q.split_whitespace().collect();
    app.search.results = if words.is_empty() { Vec::new() } else { (0..base.len()).filter(|&i| words.iter().all(|w| hay[i].contains(w))).collect() };
    app.search.base = Some(base);
    app.search.gen = app.gen;
}

pub(crate) fn refresh(app: &mut App) {
    recompute(app);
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
    // The library changed under the results (indexing, hide, delete): match again.
    if app.search.gen != app.gen || app.search.base.is_none() {
        recompute(app);
    }
    let st = &app.search;
    let field = text_field(&st.query, "Search title, author, series").focused(st.kb_open).on_tap(Msg::ShowKeyboard);
    let top = row(vec![icon_button(Icon::Back, Msg::Back).el()])
        .flex(1, field.el())
        .gap(S)
        .cross(Cross::Center)
        .padding((S, MARGIN - S, S, MARGIN));

    let query = st.query.trim().to_string();
    let content: E = if query.is_empty() {
        center(label("Type a title, an author or a series.", BODY.color(INK_2)).el()).el()
    } else if st.results.is_empty() {
        center(label(format!("No books match \u{201c}{query}\u{201d}."), BODY.color(INK_2)).el()).el()
    } else {
        let (base, hits) = (st.base.clone().unwrap_or_default(), st.results.clone());
        let covs = app.covers.clone();
        paged_list(app)
            .uniform(hits.len(), 116, move |cx, i| {
                let b = &base[hits[i]];
                let img = covs.borrow_mut().get(cx.text, b, 64, 96);
                let r = list_row(&b.title)
                    .title_style(BOOK_TITLE)
                    .subtitle(byline(b))
                    .leading(sized(Some(64), Some(96), image(img).el()).el())
                    .on_tap(Msg::Open(b.id))
                    .on_long(Msg::Shelf(crate::shelf::Msg::Menu(b.id)));
                sized(None, Some(116), r.el()).el()
            })
            .el()
    };

    let mut body = column(vec![top.el()]).flex(1, content);
    if app.search.kb_open && crate::hwkeys::osk(app) {
        body = body.push(keyboard(app.search.kb, Msg::Key).el());
    } else {
        body = body.push(gap(S as u32));
    }
    frame(app, body.el(), None, false)
}
