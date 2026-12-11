//! Keyboard page: the layout of USB keyboards, kept in `keyboard.conf` (`crate::hwkeys`),
//! which the platform re-reads on its own.
use super::parts::*;
use super::{Msg as SMsg, E};
use crate::app::{App, Msg as AppMsg};
use crate::hwkeys::Layout;
use rosie_platform::Platform;
use rosie_ui::icons::Icon;
use rosie_ui::refresh::Change;
use rosie_ui::theme::*;
use rosie_ui::widget::*;
use std::io;

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    SetLayout(Layout),
}

pub fn view(app: &mut App) -> E {
    let cur = crate::hwkeys::layout();
    let mut col = column(vec![header("Keyboard").back(AppMsg::Back).el(), gap(S as u32)]);
    for (i, l) in Layout::ALL.iter().enumerate() {
        let mut r = list_row(l.label()).on_tap(set(SMsg::Keyboard(Msg::SetLayout(*l))));
        if *l == cur {
            r = r.trailing(Trailing::El(icon(Icon::Check).size(32).el()));
        }
        if i == Layout::ALL.len() - 1 {
            r = r.no_divider();
        }
        col = col.push(r.el());
    }
    let n = match app.hwkeys.keyboards {
        0 => "No keyboard attached.".to_string(),
        1 => "1 keyboard attached.".to_string(),
        n => format!("{n} keyboards attached."),
    };
    col = col.push(note(n, BODY));
    col = col.push(note("The layout of USB keyboards. Turn on USB accessories to power one from the USB-C port; the on-screen keyboard is hidden while one is attached.", CAPTION.color(INK_2)));
    crate::screens::frame(app, col.el(), None, false)
}

pub fn update(_app: &mut App, _p: &mut Platform, msg: Msg) -> io::Result<Change> {
    match msg {
        Msg::SetLayout(l) => {
            if let Err(e) = crate::hwkeys::write_layout(&crate::hwkeys::conf_path(), l) {
                eprintln!("rosie: keyboard layout: {e}");
            }
            Ok(Change::Content)
        }
    }
}
