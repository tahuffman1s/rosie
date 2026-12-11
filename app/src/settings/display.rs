//! Settings > Display > Orientation: Auto or one fixed rotation (`crate::rotate`).
use super::parts::*;
use super::{Msg as SMsg, E};
use crate::app::{App, Msg as AppMsg};
use crate::rotate::{Mode, Rotation};
use rosie_platform::Platform;
use rosie_ui::icons::Icon;
use rosie_ui::refresh::Change;
use rosie_ui::theme::*;
use rosie_ui::widget::*;
use std::io;

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Set(Mode),
}

/// The choices in the order shown: (mode, name, a line under it).
pub const CHOICES: [(Mode, &str, Option<&str>); 5] = [
    (Mode::Auto, "Auto", Some("Off by default; experimental")),
    (Mode::Fixed(Rotation::R0), "Portrait", None),
    (Mode::Fixed(Rotation::R90), "Landscape (buttons right)", None),
    (Mode::Fixed(Rotation::R180), "Portrait upside down", None),
    (Mode::Fixed(Rotation::R270), "Landscape (buttons left)", None),
];

/// The current mode as the Display row shows it.
pub fn label(app: &App) -> String {
    let m = crate::rotate::mode(app);
    CHOICES.iter().find(|c| c.0 == m).map_or("Portrait", |c| c.1).to_string()
}

pub fn view(app: &mut App) -> E {
    let cur = crate::rotate::mode(app);
    let mut col = column(vec![header("Orientation").back(AppMsg::Back).el(), gap(S as u32)]);
    for (i, (m, name, sub)) in CHOICES.iter().enumerate() {
        let mut r = list_row(*name).on_tap(set(SMsg::Display(Msg::Set(*m))));
        if let Some(s) = sub {
            r = r.subtitle(*s);
        }
        if *m == cur {
            r = r.trailing(Trailing::El(icon(Icon::Check).size(32).el()));
        }
        if i == CHOICES.len() - 1 {
            r = r.no_divider();
        }
        col = col.push(r.el());
    }
    col = col.push(note("Turning the screen redraws it once. Apps from the store are always shown in portrait.", CAPTION.color(INK_2)));
    crate::screens::frame(app, col.el(), None, false)
}

pub fn update(app: &mut App, p: &mut Platform, msg: Msg) -> io::Result<Change> {
    let Msg::Set(m) = msg;
    app.prefs.set(crate::rotate::MODE_PREF, m.pref_value());
    Ok(match m {
        Mode::Fixed(r) => crate::rotate::apply(app, p, r).unwrap_or(Change::Content),
        Mode::Auto => Change::Content,
    })
}
