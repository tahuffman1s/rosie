//! Book details.
use super::*;
use rosie_library::{BookId, Format};

const COVER_W: u32 = 280;
const COVER_H: u32 = 420;

fn size_text(bytes: u64) -> String {
    let kb = bytes / 1000;
    if kb >= 1000 { format!("{:.1} MB", kb as f32 / 1000.0) } else { format!("{kb} KB") }
}

fn format_name(f: Format) -> String {
    format!("{f:?}").to_uppercase()
}

pub fn view(app: &mut App, id: BookId) -> E {
    let Some(b) = app.book(id) else {
        return frame(app, column(vec![header("Details").back(Msg::Back).el()]).el(), None, false);
    };
    let (st, prog) = (b.status, b.progress);
    let cover = app.cover(&b, COVER_W, COVER_H);

    let mut info = column(vec![label(&b.title, HEADLINE).lines(3).el(), gap(S as u32), label(author(&b), BODY.color(INK_2)).lines(2).el()]);
    if let Some(s) = &b.series {
        let book = s.index.map(|i| format!(" \u{b7} Book {}", index(i))).unwrap_or_default();
        info = info.push(gap(XS as u32)).push(label(format!("{}{book}", s.name), CAPTION).el());
    }
    let size = std::fs::metadata(&b.path).map(|m| m.len()).unwrap_or(0);
    info = info.push(gap(S as u32)).push(label(format!("{} \u{b7} {}", format_name(b.format), size_text(size)), CAPTION).el());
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

    let top = column(vec![gap(L as u32), hero.el(), gap(XXL as u32)]).padding((0, MARGIN, 0, MARGIN));
    let status = match st {
        Status::New => "Not started".to_string(),
        Status::Reading => format!("Reading \u{b7} {}", percent(prog)),
        Status::Finished => "Finished".to_string(),
    };
    let mut meta = column(vec![list_row("Status").trailing(Trailing::Text(status)).el()]);
    meta = meta.push(list_row("Added").trailing(Trailing::Text(ago(app.now, b.added))).el());
    if let Some(t) = b.last_read {
        meta = meta.push(list_row("Last read").trailing(Trailing::Text(ago(app.now, t))).el());
    }
    if !b.tags.is_empty() {
        meta = meta.push(list_row("Tags").subtitle(b.tags.join(", ")).el());
    }
    if let Some(l) = &b.language {
        meta = meta.push(list_row("Language").trailing(Trailing::Text(l.clone())).el());
    }
    if app.sd.supported() {
        meta = meta.push(list_row("Stored on").trailing(Trailing::Text(if app.sd.on_sd(&b.path) { "SD card" } else { "Internal storage" }.into())).el());
    }
    meta = meta.push(list_row("Format").trailing(Trailing::Text(format_name(b.format))).no_divider().el());
    let body = column(vec![header("Details").back(Msg::Back).el(), top.el(), meta.el()]);
    frame(app, body.el(), None, false)
}
