//! Storage (internal and SD card, eject) and the status light page.
use super::parts::*;
use super::{Msg as SMsg, E};
use crate::app::{App, Msg as AppMsg};
use rosie_platform::storage::{SdState, StatusLight};
use rosie_platform::Platform;
use rosie_ui::icons::Icon;
use rosie_ui::refresh::Change;
use rosie_ui::theme::*;
use rosie_ui::widget::*;
use std::io;

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    /// Close the book from the card, sync and unmount.
    Eject,
    /// Mount an ejected card again.
    Mount,
    SetLight(StatusLight),
}

fn m(x: Msg) -> AppMsg {
    set(SMsg::Storage(x))
}

/// Looks at the card and the free space (page opened).
pub fn on_open(app: &mut App, p: &mut Platform) {
    app.sd.note = None;
    crate::sd::poll(app, p, true);
    // Asked in the background; the rows say "Checking..." until the numbers arrive.
    crate::sd::load_space(app, p);
}

pub fn update(app: &mut App, p: &mut Platform, msg: Msg) -> io::Result<Change> {
    match msg {
        Msg::Eject => {
            let left_book = crate::sd::leave_card_book(app);
            crate::sd::eject(app, p);
            Ok(if left_book { Change::LeaveBook } else { Change::Content })
        }
        Msg::Mount => {
            crate::sd::mount(app, p);
            Ok(Change::Content)
        }
        Msg::SetLight(l) => {
            crate::sd::set_light(app, p, l);
            Ok(Change::Content)
        }
    }
}

/// "4.2 GB free of 6.7 GB".
fn space_text(s: Option<(u64, u64)>, checking: bool) -> String {
    match s {
        Some((total, free)) => format!("{} free of {}", size(free), size(total)),
        None if checking => "Checking\u{2026}".to_string(),
        None => "Unknown".to_string(),
    }
}

/// The value on the Storage row of the Settings root.
pub fn row_value(app: &App) -> Option<String> {
    app.sd.supported().then(|| app.sd.summary())
}

pub fn storage_view(app: &mut App) -> E {
    let sd = &app.sd;
    let mut col = column(vec![
        header("Storage").back(AppMsg::Back).el(),
        section("Internal storage"),
        kv("Books and data", &space_text(sd.internal_space, sd.internal_checking())),
        nav_row("Books folder", Some(crate::folder::row_value(app)), set(SMsg::Open(super::Page::BooksFolder)), false),
    ]);
    if let Some(state) = &sd.state {
        col = col.push(section("SD card"));
        col = col.push(kv("Status", &state.label()));
        match state {
            SdState::Mounted { fstype, .. } => {
                col = col.push(kv("Space", &space_text(sd.sd_space, sd.sd_checking())));
                if !fstype.is_empty() {
                    col = col.push(kv("Format", &fstype.to_uppercase()));
                }
                col = col.push(padding((M, MARGIN, S, MARGIN), secondary("Eject SD card", m(Msg::Eject)).el()).el());
            }
            SdState::Ejected => {
                col = col.push(padding((M, MARGIN, S, MARGIN), secondary("Mount SD card", m(Msg::Mount)).el()).el());
            }
            _ => {}
        }
        if let Some(n) = &sd.note {
            col = col.push(note(n.clone(), BODY));
        }
        col = col.push(note("Rosie only reads books from the card. Its library data stays in the internal storage.", CAPTION.color(INK_2)));
    } else {
        col = col.push(note("This device has no SD card slot Rosie can use.", BODY.color(INK_2)));
    }
    crate::screens::frame(app, col.el(), None, false)
}

pub fn light_view(app: &mut App) -> E {
    let cur = app.sd.light;
    let mut col = column(vec![header("Status light").back(AppMsg::Back).el(), gap(S as u32)]);
    for (i, l) in StatusLight::ALL.iter().enumerate() {
        let mut r = list_row(l.label()).on_tap(m(Msg::SetLight(*l)));
        if *l == cur {
            r = r.trailing(Trailing::El(icon(Icon::Check).size(32).el()));
        }
        if i == StatusLight::ALL.len() - 1 {
            r = r.no_divider();
        }
        col = col.push(r.el());
    }
    if let Some(n) = &app.sd.note {
        col = col.push(note(n.clone(), BODY));
    }
    col = col.push(note("The light beside the screen. Charging is the usual indicator; storage activity also blinks while the internal storage or the SD card is read or written.", CAPTION.color(INK_2)));
    crate::screens::frame(app, col.el(), None, false)
}
