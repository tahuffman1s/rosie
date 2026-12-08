//! Book details, and the reader placeholder.
use super::*;
use crate::mock::Status;

const COVER_W: u32 = 280;
const COVER_H: u32 = 420;

fn size_text(kb: u32) -> String {
    if kb >= 1000 { format!("{:.1} MB", kb as f32 / 1000.0) } else { format!("{kb} KB") }
}

fn ago(days: u32) -> String {
    match days {
        0 => "Today".to_string(),
        1 => "Yesterday".to_string(),
        2..=13 => format!("{days} days ago"),
        14..=59 => format!("{} weeks ago", days / 7),
        _ => format!("{} months ago", days / 30),
    }
}

pub fn view(app: &mut App, id: u32) -> E {
    let Some(b) = app.lib.get(id).cloned() else {
        return frame(app, column(vec![header("Details").back(Msg::Back).el()]).el(), None, false);
    };
    let (st, prog) = app.effective(&b);
    let cover = app.cover(&b, COVER_W, COVER_H);

    let mut info = column(vec![label(&b.title, HEADLINE).lines(3).el(), gap(S as u32), label(&b.author, BODY.color(INK_2)).el()]);
    if let Some((s, i)) = &b.series {
        info = info.push(gap(XS as u32)).push(label(format!("{s} \u{b7} Book {}", index(*i)), CAPTION).el());
    }
    info = info.push(gap(S as u32)).push(label(format!("{} \u{b7} {} \u{b7} {} pages", b.format, size_text(b.size_kb), b.pages), CAPTION).el());
    if st == Status::Reading {
        info = info.push(gap(M as u32)).push(progress(prog).label(percent(prog)).el());
    }
    info = info
        .spacer()
        .push(primary(if st == Status::Reading { "Continue" } else { "Read" }, Msg::Read(id)).el())
        .push(gap(M as u32))
        .push(secondary(if st == Status::Finished { "Mark as unread" } else { "Mark as finished" }, Msg::ToggleFinished(id)).el());

    let hero = row(vec![Align::new(Pos::Start, Pos::Start, sized(Some(COVER_W), Some(COVER_H), image(cover).el()).el()).el()])
        .cross(Cross::Stretch)
        .gap(XL)
        .flex(1, info.el());

    let top = column(vec![gap(L as u32), hero.el(), gap(XXL as u32 - 4), label(&b.description, BODY_SERIF).el(), gap(XL as u32 + 8)])
        .padding((0, MARGIN, 0, MARGIN));
    let mut meta = column(vec![list_row("Added").trailing(Trailing::Text(ago(b.added_days_ago))).el()]);
    meta = meta.push(list_row("Tags").subtitle(b.tags.join(", ")).el());
    meta = meta.push(list_row("Format").trailing(Trailing::Text(b.format.to_string())).no_divider().el());
    let body = column(vec![header("Details").back(Msg::Back).el(), top.el(), meta.el()]);
    frame(app, body.el(), None, false)
}

pub fn reader_view(app: &mut App, id: u32) -> E {
    let title = app.lib.get(id).map(|b| b.title.clone()).unwrap_or_default();
    let body = column(vec![header(title).back(Msg::Back).el()])
        .flex(1, center(label("The reader arrives in M3.", HEADLINE).center().el()).el());
    frame(app, body.el(), None, false)
}
