//! One module per screen; shared building blocks here.
pub mod details;
pub mod home;
pub mod library;
pub mod reader;
pub mod search;
pub mod settings;

use crate::app::{App, Msg, Tab};
use rosie_library::{Book, Status};
use rosie_ui::icons::Icon;
use rosie_ui::theme::*;
use rosie_ui::widget::*;

pub type E = El<Msg>;

/// Empty vertical space.
pub fn gap(px: u32) -> E {
    sized(None, Some(px), spacer_el()).el()
}

/// A small grey icon for the end of a row.
pub fn icon_el(i: Icon) -> E {
    icon(i).grey(INK_2).el()
}

/// 1204 as "1,204".
pub fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The status bar with clock, Wi-Fi and battery.
pub fn status(app: &App) -> E {
    let mut sb = status_bar(app.time()).wifi(app.wifi_on).airplane(app.quick.airplane).usb(app.usbhost.powered).vpn(app.vpn.up.is_some()).keyboard(app.hwkeys.keyboard()).mouse(app.hwkeys.pointers > 0);
    if let Some(b) = app.battery() {
        sb = sb.battery(b.percent, b.charging);
    }
    // A tap on the bar opens the quick settings.
    tappable(sb.el(), Msg::Quick(crate::quick::Msg::Toggle)).el()
}

/// A [`Paged`] list for the current page that reports its page count to the app and
/// turns with `Msg::PagePrev` / `Msg::PageNext`. Put it where it can take the rest of the
/// screen (`column(..).flex(1, list.el())`); it draws its own pager at the bottom.
pub fn paged_list(app: &App) -> Paged<Msg> {
    paged(app.page, Msg::PagePrev, Msg::PageNext).report(app.paged.clone())
}

/// Status bar, `body` (takes the rest), and the tab bar when `tab` is given.
pub fn frame(app: &App, body: E, tab: Option<Tab>, rule: bool) -> E {
    let mut col = column(vec![status(app)]);
    if rule {
        col = col.push(crate::widgets::rule().el());
    }
    col = col.flex(1, body);
    if let Some(t) = tab {
        let items = vec![
            (Icon::Home, "Home".to_string()),
            (Icon::Library, "Library".to_string()),
            (Icon::Grid, "Apps".to_string()),
            (Icon::Settings, "Settings".to_string()),
        ];
        col = col.push(tab_bar(items, t.index(), |i| Msg::Tab(Tab::ALL[i.min(Tab::ALL.len() - 1)])).el());
    }
    col.el()
}

pub fn percent(f: f32) -> String {
    format!("{} %", (f * 100.0).round() as u32)
}

/// The authors of a book, joined.
pub fn author(b: &Book) -> String {
    if b.authors.is_empty() { "Unknown author".to_string() } else { b.authors.join(", ") }
}

/// "Author \u{b7} Series #n".
pub fn byline(b: &Book) -> String {
    match &b.series {
        Some(s) => match s.index {
            Some(i) => format!("{} \u{b7} {} #{}", author(b), s.name, index(i)),
            None => format!("{} \u{b7} {}", author(b), s.name),
        },
        None => author(b),
    }
}

pub fn index(i: f64) -> String {
    if i.fract() == 0.0 { format!("{}", i as u32) } else { format!("{i}") }
}

/// "Today", "3 days ago", "2 months ago" for a time `then` seen from `now` (unix seconds).
pub fn ago(now: i64, then: i64) -> String {
    let days = ((now - then).max(0) / 86_400) as u32;
    match days {
        0 => "Today".to_string(),
        1 => "Yesterday".to_string(),
        2..=13 => format!("{days} days ago"),
        14..=59 => format!("{} weeks ago", days / 7),
        _ => format!("{} months ago", days / 30),
    }
}

/// Short status text for lists.
pub fn status_text(st: Status, progress: f32) -> String {
    match st {
        Status::New => String::new(),
        Status::Reading => percent(progress),
        Status::Finished => "Finished".to_string(),
    }
}

/// Test helper: redraw every page of the current screen and check that the `Paged` list
/// fills it (every page but the last ends with less blank than the unit that did not fit,
/// so no page could hold more). Returns the page count. Panics if the screen has no
/// `Paged`.
#[cfg(test)]
pub fn check_fill(app: &mut App, p: &mut rosie_platform::Platform) -> usize {
    use rosie_ui::refresh::Change;
    app.page = 0;
    app.redraw(p, Change::Screen).unwrap();
    let first = app.paged.get().expect("this screen has no Paged list");
    for pg in 0..first.pages {
        app.page = pg;
        app.redraw(p, Change::Content).unwrap();
        let i = app.paged.get().unwrap();
        assert_eq!(i.page, pg);
        assert!(i.used <= i.avail || i.pages == 1 || i.used <= i.unit, "page {pg} overflows: {i:?}");
        if pg + 1 < i.pages {
            assert!(i.next > 0 && i.used + i.next > i.avail.saturating_sub(16), "page {pg} of {} leaves room: {i:?}", i.pages);
            assert!(i.avail - i.used.min(i.avail) <= i.unit, "page {pg} blank more than one unit: {i:?}");
        }
    }
    app.page = 0;
    first.pages
}
