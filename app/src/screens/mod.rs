//! One module per screen; shared building blocks here.
pub mod details;
pub mod home;
pub mod library;
pub mod settings;

use crate::app::{App, Msg, Tab};
use crate::mock::{Book, Status};
use rosie_ui::icons::Icon;
use rosie_ui::theme::*;
use rosie_ui::widget::*;

pub type E = El<Msg>;

/// Empty vertical space.
pub fn gap(px: u32) -> E {
    sized(None, Some(px), spacer_el()).el()
}

/// Status bar, `body` (takes the rest), and the tab bar when `tab` is given.
pub fn frame(app: &App, body: E, tab: Option<Tab>, rule: bool) -> E {
    let mut sb = status_bar(app.time()).wifi(app.wifi_on);
    if let Some(b) = app.battery() {
        sb = sb.battery(b.percent, b.charging);
    }
    let mut col = column(vec![sb.el()]);
    if rule {
        col = col.push(crate::widgets::rule().el());
    }
    col = col.flex(1, body);
    if let Some(t) = tab {
        let items = vec![(Icon::Home, "Home".to_string()), (Icon::Library, "Library".to_string()), (Icon::Settings, "Settings".to_string())];
        col = col.push(tab_bar(items, t.index(), |i| Msg::Tab(Tab::ALL[i.min(2)])).el());
    }
    col.el()
}

/// "Page 168 of 400 · 3 h 10 min left" (1.2 min per page).
pub fn reading_line(b: &Book, progress: f32) -> String {
    let page = ((progress * b.pages as f32).round() as u32).clamp(0, b.pages);
    let mins = ((b.pages - page) as f32 * 1.2).round() as u32;
    let left = if mins >= 60 { format!("{} h {:02} min", mins / 60, mins % 60) } else { format!("{mins} min") };
    format!("Page {page} of {} \u{b7} {left} left", b.pages)
}

pub fn percent(f: f32) -> String {
    format!("{} %", (f * 100.0).round() as u32)
}

/// "Author \u{b7} Series #n".
pub fn byline(b: &Book) -> String {
    match &b.series {
        Some((n, i)) => format!("{} \u{b7} {} #{}", b.author, n, index(*i)),
        None => b.author.clone(),
    }
}

pub fn index(i: f32) -> String {
    if i.fract() == 0.0 { format!("{}", i as u32) } else { format!("{i}") }
}

/// Short status text for lists.
pub fn status_text(st: Status, progress: f32) -> String {
    match st {
        Status::New => String::new(),
        Status::Reading => percent(progress),
        Status::Finished => "Finished".to_string(),
    }
}
