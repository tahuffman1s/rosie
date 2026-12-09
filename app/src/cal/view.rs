//! The Calibre pages.
use super::*;
use crate::screens::{frame, gap, pager_row};
use crate::settings::parts::{note, nav_row, section};
use rosie_ui::icons::Icon;
use rosie_ui::theme::*;

pub const BOOKS_PER_PAGE: usize = 6;
const GROUPS_PER_PAGE: usize = 7;

fn c(m: Msg) -> AppMsg {
    AppMsg::Cal(m)
}

pub fn view(app: &mut App, page: Page) -> E {
    match page {
        Page::Main => main(app),
        Page::Options => options(app),
        Page::Edit(f) => edit(app, f),
        Page::Server => server(app),
        Page::Books(src) => books(app, &src),
        Page::Groups(cat) => groups(app, cat),
        Page::Detail(id) => detail(app, id),
    }
}

fn status_text(app: &App) -> String {
    let w = &app.cal.wl;
    let mut s = wireless_status(app);
    if let (Phase::Connected, true, None) = (&w.phase, !w.library.is_empty(), &w.receiving) {
        s = format!("{s} \u{b7} {}", w.library);
    }
    s
}

fn main(app: &mut App) -> E {
    let w = &app.cal.wl;
    let mut col = column(vec![header("Calibre").back(AppMsg::Back).el(), section("Wireless connection")]);
    col = col.push(padding((0, MARGIN, 0, MARGIN), label(status_text(app), TITLE).lines(2).el()).el());
    let hint = match w.phase {
        Phase::Idle => "In Calibre choose Connect/share, then Start wireless device connection. Then tap Connect here.".to_string(),
        Phase::Waiting => "Make sure Calibre's wireless connection is started and this reader is on the same Wi-Fi.".to_string(),
        Phase::Connected => {
            let mut t = String::new();
            if w.received > 0 {
                t = format!("{} received", w.received);
            }
            if w.removed > 0 {
                t.push_str(&format!("{}{} removed", if t.is_empty() { "" } else { " \u{b7} " }, w.removed));
            }
            t
        }
    };
    if !hint.is_empty() {
        col = col.push(note(hint, BODY.color(INK_2)));
    }
    if let Some(e) = &w.error {
        col = col.push(note(format!("Failed: {e}"), BODY));
    } else if let Some(n) = &w.note {
        col = col.push(note(n.clone(), BODY.color(INK_2)));
    }
    let btn = if w.phase == Phase::Idle { primary("Connect", c(Msg::Connect)).icon(Icon::Wifi).el() } else { secondary("Disconnect", c(Msg::Disconnect)).el() };
    col = col.push(padding((S, MARGIN, M, MARGIN), btn).el());
    col = col.push(section("More"));
    col = col.push(nav_row("Options", Some(device_name(app)), c(Msg::Open(Page::Options)), false));
    let url = pref(app, Field::Url);
    col = col.push(nav_row("Content server", Some(if url.is_empty() { "Not set".into() } else { url }), c(Msg::Open(Page::Server)), true));
    frame(app, col.el(), None, false)
}

fn value_row(app: &App, f: Field, last: bool) -> E {
    let v = pref(app, f);
    let shown = if f.secret() && !v.is_empty() { "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}".to_string() } else if v.is_empty() { "None".to_string() } else { v };
    let mut r = list_row(f.title()).trailing(Trailing::Text(shown)).on_tap(c(Msg::Edit(f)));
    if last {
        r = r.no_divider();
    }
    r.el()
}

fn options(app: &mut App) -> E {
    let col = column(vec![
        header("Wireless options").back(AppMsg::Back).el(),
        gap(S as u32),
        value_row(app, Field::Name, false),
        value_row(app, Field::Password, false),
        value_row(app, Field::Folder, false),
        section("Sync with Calibre columns"),
        value_row(app, Field::ReadCol, false),
        value_row(app, Field::DateCol, true),
        gap(M as u32),
        list_row("Connect when Wi-Fi is up")
            .subtitle("Look for Calibre in the background")
            .trailing(Trailing::Toggle(auto(app)))
            .on_tap(c(Msg::ToggleAuto))
            .no_divider()
            .el(),
    ]);
    frame(app, col.el(), None, false)
}

fn edit(app: &mut App, f: Field) -> E {
    let e = &app.cal.edit;
    let mut fld = text_field(&e.text, f.title()).focused(true);
    if f.secret() {
        fld = fld.masked(e.masked).trailing_icon(if e.masked { Icon::Eye } else { Icon::EyeOff }, c(Msg::ToggleMask));
    }
    let col = column(vec![
        header(f.title()).back(AppMsg::Back).el(),
        gap(S as u32),
        note(f.hint(), BODY.color(INK_2)),
        padding((S, MARGIN, S, MARGIN), fld.el()).el(),
    ])
    .flex(1, spacer_el())
    .push(keyboard(e.kb, |k| c(Msg::Key(k))).enter_label(if f == Field::Search { "Search" } else { "Save" }).el());
    frame(app, col.el(), None, false)
}

fn server(app: &mut App) -> E {
    let s = &app.cal.srv;
    let mut col = column(vec![header("Content server").back(AppMsg::Back).el(), gap(S as u32), value_row(app, Field::Url, false), value_row(app, Field::User, false), value_row(app, Field::ServerPass, true)]);
    if s.libs.len() > 1 {
        let name = s.libs.iter().find(|l| Some(&l.id) == s.lib.as_ref()).map_or("", |l| l.name.as_str()).to_owned();
        col = col.push(list_row("Library").trailing(Trailing::Text(name)).on_tap(c(Msg::NextLibrary)).no_divider().el());
    }
    col = col.push(section("Browse"));
    let newest = Src { title: "Newest".into(), query: String::new(), order: Order::Newest };
    let title = Src { title: "By title".into(), query: String::new(), order: Order::Title };
    col = col.push(nav_row("Newest", None, c(Msg::Browse(newest)), false));
    col = col.push(nav_row("Titles", None, c(Msg::Browse(title)), false));
    col = col.push(nav_row("Authors", None, c(Msg::Groups(Category::Authors)), false));
    col = col.push(nav_row("Series", None, c(Msg::Groups(Category::Series)), false));
    col = col.push(nav_row("Tags", None, c(Msg::Groups(Category::Tags)), false));
    col = col.push(nav_row("Search", None, c(Msg::Edit(Field::Search)), true));
    if let Some(n) = &s.notice {
        col = col.push(note(n.clone(), BODY));
    }
    frame(app, col.el(), None, false)
}

fn cover(app: &mut App, id: u64, title: &str, w: u32, h: u32) -> Rc<GreyImage> {
    match app.cal.srv.covers.get(&id) {
        Some(Some(img)) => img.clone(),
        _ => Rc::new(crate::widgets::placeholder(&mut app.text, title, w, h)),
    }
}

fn byline(b: &RemoteBook) -> String {
    let a = if b.authors.is_empty() { "Unknown".to_string() } else { b.authors.join(" & ") };
    match (&b.series, b.series_index) {
        (Some(s), Some(i)) => format!("{a} \u{b7} {s} #{}", crate::screens::index(i)),
        (Some(s), None) => format!("{a} \u{b7} {s}"),
        _ => a,
    }
}

fn busy_body(app: &mut App, what: &Load<()>, retry: bool) -> Option<E> {
    let _ = retry;
    match what {
        Load::Loading => Some(center(label("Loading\u{2026}", BODY.color(INK_2)).el()).el()),
        Load::Failed(e) => Some(
            column(vec![gap(L as u32), note(format!("Failed: {e}"), BODY), padding((S, MARGIN, 0, MARGIN), secondary("Try again", c(Msg::Retry)).el()).el()]).el(),
        )
        .map(|x| {
            let _ = &app;
            x
        }),
        _ => None,
    }
}

fn books(app: &mut App, src: &Src) -> E {
    let hdr = header(src.title.clone()).back(AppMsg::Back).el();
    let state = match &app.cal.srv.books {
        Load::Idle => Load::Idle,
        Load::Loading => Load::Loading,
        Load::Failed(e) => Load::Failed(e.clone()),
        Load::Done(_) => Load::Done(()),
    };
    let fresh = app.cal.srv.books_src.as_ref() == Some(src);
    let state = if fresh { state } else { Load::Loading };
    if let Some(b) = busy_body(app, &state, true) {
        app.pages = 1;
        let body = column(vec![hdr, gap(S as u32)]).flex(1, b);
        return frame(app, body.el(), None, false);
    }
    let items: Vec<RemoteBook> = match &app.cal.srv.books {
        Load::Done(b) => b.items.clone(),
        _ => vec![],
    };
    let total = match &app.cal.srv.books {
        Load::Done(b) => b.total,
        _ => 0,
    };
    let (range, pages) = page_range(items.len(), BOOKS_PER_PAGE, app.page);
    app.pages = pages;
    app.page = app.page.min(pages - 1);
    let slice = &items[range];
    let mut list = column(vec![]);
    if slice.is_empty() {
        list = list.push(center(label("Nothing found.", BODY.color(INK_2)).el()).el());
    }
    for (k, b) in slice.iter().enumerate() {
        let img = cover(app, b.id, &b.title, 64, 96);
        let mut r = list_row(&b.title)
            .title_style(BOOK_TITLE)
            .subtitle(byline(b))
            .leading(sized(Some(64), Some(96), image(img).el()).el())
            .trailing(Trailing::Text(rosie_calibre::best_format(&b.formats).unwrap_or_default()))
            .on_tap(c(Msg::Open(Page::Detail(b.id))));
        if k + 1 == slice.len() {
            r = r.no_divider();
        }
        list = list.push(r.el());
    }
    let mut body = column(vec![hdr, gap(S as u32)]).flex(1, list.el());
    if total > items.len() {
        body = body.push(note(format!("Showing the first {} of {total}. Search to narrow it down.", items.len()), CAPTION));
    }
    body = body.push(pager_row(app, pages)).push(gap(S as u32));
    frame(app, body.el(), None, false)
}

fn groups(app: &mut App, cat: Category) -> E {
    let hdr = header(cat.title()).back(AppMsg::Back).el();
    let state = match &app.cal.srv.groups {
        Load::Idle => Load::Idle,
        Load::Loading => Load::Loading,
        Load::Failed(e) => Load::Failed(e.clone()),
        Load::Done(_) => Load::Done(()),
    };
    let state = if app.cal.srv.groups_cat == Some(cat) { state } else { Load::Loading };
    if let Some(b) = busy_body(app, &state, true) {
        app.pages = 1;
        let body = column(vec![hdr, gap(S as u32)]).flex(1, b);
        return frame(app, body.el(), None, false);
    }
    let all = match &app.cal.srv.groups {
        Load::Done(g) => g.clone(),
        _ => vec![],
    };
    let (range, pages) = page_range(all.len(), GROUPS_PER_PAGE, app.page);
    app.pages = pages;
    app.page = app.page.min(pages - 1);
    let slice = &all[range];
    let mut list = column(vec![]);
    for (k, g) in slice.iter().enumerate() {
        let mut r = list_row(&g.name)
            .subtitle(format!("{} {}", g.count, if g.count == 1 { "book" } else { "books" }))
            .trailing(Trailing::Chevron)
            .on_tap(c(Msg::Group(cat, g.name.clone())));
        if k + 1 == slice.len() {
            r = r.no_divider();
        }
        list = list.push(r.el());
    }
    let body = column(vec![hdr, gap(S as u32)]).flex(1, list.el()).push(pager_row(app, pages)).push(gap(S as u32));
    frame(app, body.el(), None, false)
}

fn detail(app: &mut App, id: u64) -> E {
    let Some(b) = app.cal.srv.known.get(&id).cloned() else {
        return frame(app, column(vec![header("Book").back(AppMsg::Back).el()]).el(), None, false);
    };
    let img = cover(app, id, &b.title, 240, 360);
    let mut info = column(vec![label(&b.title, DISPLAY).lines(4).el(), gap(S as u32), label(byline(&b), BODY.color(INK_2)).lines(3).el()]).gap(S);
    if let Some(f) = rosie_calibre::best_format(&b.formats) {
        let more = b.formats.len().saturating_sub(1);
        info = info.push(label(if more > 0 { format!("{f} (and {more} more)") } else { f }, CAPTION).el());
    }
    if !b.tags.is_empty() {
        info = info.push(label(b.tags.join(", "), CAPTION).lines(3).el());
    }
    let top = row(vec![sized(Some(240), Some(360), image(img).el()).el()]).gap(L).cross(Cross::Start).flex(1, info.el());
    let mut col = column(vec![header("Book").back(AppMsg::Back).el(), gap(S as u32), padding((0, MARGIN, 0, MARGIN), top.el()).el()]);
    if !b.comments.is_empty() {
        col = col.push(padding((L, MARGIN, 0, MARGIN), label(&b.comments, BODY).lines(7).el()).el());
    }
    col = col.push(gap(L as u32));
    let s = &app.cal.srv;
    let saved = s.saved.contains_key(&id) || root(app).join(rosie_calibre::lpath_for(&b, &rosie_calibre::best_format(&b.formats).unwrap_or_default().to_lowercase())).is_file();
    match s.dl {
        Some((did, done, total)) if did == id => {
            let frac = if total > 0 { done as f32 / total as f32 } else { 0.0 };
            let lbl = if total > 0 { format!("{} of {}", crate::settings::parts::size(done), crate::settings::parts::size(total)) } else { "Starting\u{2026}".into() };
            col = col.push(padding((0, MARGIN, S, MARGIN), progress(frac).label(lbl).el()).el());
            col = col.push(padding((0, MARGIN, M, MARGIN), secondary("Cancel", c(Msg::CancelDownload)).el()).el());
        }
        _ => {
            if let Some(n) = &s.notice {
                col = col.push(note(n.clone(), BODY));
            }
            let label_ = if saved { "Download again" } else { "Download" };
            let btn = if saved { secondary(label_, c(Msg::Download(id))) } else { primary(label_, c(Msg::Download(id))) };
            col = col.push(padding((0, MARGIN, M, MARGIN), btn.icon(Icon::Download).el()).el());
        }
    }
    frame(app, col.el(), None, false)
}
