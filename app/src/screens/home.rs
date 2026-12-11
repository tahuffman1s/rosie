//! Home: the book being read, and what was added recently.
use super::*;
use crate::app::Tab;
use rosie_ui::theme::TextStyle;

const HERO_W: u32 = 300;
const HERO_H: u32 = 450;
const COVER_W: u32 = 163;
const COVER_H: u32 = 245;
const COVER_GAP: i32 = 30;

pub fn view(app: &mut App) -> E {
    let (w, h) = app.size();
    if w > h {
        return landscape(app);
    }
    let mut items: Vec<E> = Vec::new();
    items.push(gap(XXL as u32 - 8));
    if let Some(cur) = app.current() {
        let prog = cur.progress;
        let caps = TextStyle { weight: 600, ..CAPTION };
        items.push(label("CONTINUE READING", caps).el());
        items.push(gap(L as u32));

        let cover = app.cover(&cur, HERO_W, HERO_H);
        let hero_cover = tappable(sized(Some(HERO_W), Some(HERO_H), image(cover).el()).el(), Msg::Open(cur.id)).el();
        let mut info = column(vec![label(&cur.title, HEADLINE).lines(3).el(), gap(S as u32), label(author(&cur), BODY.color(INK_2)).el()]);
        if let Some(s) = &cur.series {
            let book = s.index.map(|i| format!(" \u{b7} Book {}", index(i))).unwrap_or_default();
            info = info.push(gap(XS as u32)).push(label(format!("{}{book}", s.name), CAPTION).el());
        }
        if !cur.tags.is_empty() {
            info = info.push(gap(M as u32)).push(label(cur.tags.join(" \u{b7} "), BODY_SERIF.color(INK_2)).lines(2).el());
        }
        let last = cur.last_read.map(|t| format!("Last read: {}", ago(app.now, t).to_lowercase())).unwrap_or_default();
        info = info
            .spacer()
            .push(progress(prog).label(percent(prog)).el())
            .push(gap(S as u32))
            .push(label(last, CAPTION).el())
            .push(gap(M as u32 + 4))
            .push(primary("Continue", Msg::Read(cur.id)).el());
        let hero = row(vec![Align::new(Pos::Start, Pos::Start, hero_cover).el()]).cross(Cross::Stretch).gap(XL).flex(1, info.el());
        items.push(hero.el());
        items.push(gap(XXL as u32));
    }

    // Section header: "See all" is a quiet button; pull it right so its text meets the margin.
    items.push(
        row(vec![label("Recently added", TITLE).el()]).spacer().push(quiet("See all", Msg::SeeAll).el()).padding((0, -XL, 0, 0)).el(),
    );
    items.push(gap(M as u32));
    let recent: Vec<Book> = app.recently_added(4);
    let cells: Vec<E> = recent
        .iter()
        .map(|b| {
            let img = app.cover(b, COVER_W, COVER_H);
            let col = column(vec![
                image(img).el(),
                gap(M as u32 - 4),
                label(&b.title, BOOK_TITLE).lines(2).el(),
                gap(XS as u32),
                label(author(b), CAPTION).lines(1).el(),
            ]);
            tappable(col.el(), Msg::Open(b.id)).el()
        })
        .collect();
    items.push(grid(4, COVER_GAP, 0, cells).el());

    let body = column(items).padding((0, MARGIN, 0, MARGIN));
    frame(app, body.el(), Some(Tab::Home), true)
}

/// Landscape: the book being read on the left, the recent covers beside it (the portrait
/// stack would not fit under the tab bar).
fn landscape(app: &mut App) -> E {
    const HERO: (u32, u32) = (190, 285);
    const COVER: (u32, u32) = (108, 162);
    let caps = TextStyle { weight: 600, ..CAPTION };
    let mut left: Vec<E> = vec![label("CONTINUE READING", caps).el(), gap(L as u32)];
    if let Some(cur) = app.current() {
        let prog = cur.progress;
        let cover = app.cover(&cur, HERO.0, HERO.1);
        let hero_cover = tappable(sized(Some(HERO.0), Some(HERO.1), image(cover).el()).el(), Msg::Open(cur.id)).el();
        let mut info = column(vec![label(&cur.title, TITLE).lines(3).el(), gap(S as u32), label(author(&cur), BODY.color(INK_2)).el()]);
        if let Some(s) = &cur.series {
            let book = s.index.map(|i| format!(" \u{b7} Book {}", index(i))).unwrap_or_default();
            info = info.push(gap(XS as u32)).push(label(format!("{}{book}", s.name), CAPTION).lines(2).el());
        }
        info = info
            .spacer()
            .push(progress(prog).label(percent(prog)).el())
            .push(gap(M as u32))
            .push(primary("Continue", Msg::Read(cur.id)).el());
        left.push(row(vec![Align::new(Pos::Start, Pos::Start, hero_cover).el()]).cross(Cross::Stretch).gap(L).flex(1, info.el()).el());
    }
    let recent: Vec<Book> = app.recently_added(6);
    let cells: Vec<E> = recent
        .iter()
        .map(|b| {
            let img = app.cover(b, COVER.0, COVER.1);
            tappable(column(vec![image(img).el(), gap(S as u32), label(&b.title, BOOK_TITLE).lines(1).el()]).el(), Msg::Open(b.id)).el()
        })
        .collect();
    let right = column(vec![
        row(vec![label("Recently added", TITLE).el()]).spacer().push(quiet("See all", Msg::SeeAll).el()).padding((0, -XL, 0, 0)).el(),
        gap(M as u32),
        grid(3, L, M, cells).el(),
    ]);
    let body = row(vec![]).gap(XL).flex(1, column(left).el()).flex(1, right.el());
    let body = column(vec![gap(L as u32)]).flex(1, body.el()).padding((0, MARGIN, 0, MARGIN));
    frame(app, body.el(), Some(Tab::Home), true)
}
