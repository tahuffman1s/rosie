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
