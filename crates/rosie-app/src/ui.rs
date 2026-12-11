//! Shared screen furniture, per docs/streams/B-design.md.

use crate::runtime::Ctx;
use rosie_ui::icons::Icon;
use rosie_ui::theme::*;
use rosie_ui::widget::*;

/// Rosie's status bar (time, Wi-Fi, an attached keyboard or mouse, battery), a header with a close (X) button on the left and
/// the title in Title type, and `body` filling the rest. The body gets the full width:
/// pad it with `MARGIN` yourself where you want the screen margin.
pub fn app_frame<M: Clone + 'static>(cx: &Ctx, title: &str, close: M, body: El<M>) -> El<M> {
    let mut bar = app_status_bar(cx);
    let header = row(vec![icon_button(Icon::Close, close).el(), label(title, TITLE).lines(1).el()])
        .gap(S)
        .padding(Insets::new(0, MARGIN, 0, MARGIN - S))
        .cross(Cross::Center);
    column(vec![]).fixed(STATUS_H, bar.el()).fixed(72, header.el()).flex(1, body).el()
}

/// The status bar as Rosie shows it: the time in the user's format, Wi-Fi, an attached USB
/// keyboard or mouse, the battery. [`app_frame`] puts it on top; an app with its own frame
/// uses this (`.el()`, `STATUS_H` high). A swipe down from the top edge or a tap on it opens
/// Rosie's quick settings over the app (Rosie does that, the app has nothing to do).
pub fn app_status_bar(cx: &Ctx) -> StatusBar {
    let mut bar = status_bar(cx.time_text()).keyboard(cx.keyboards() > 0).mouse(cx.pointers() > 0);
    if let Some(on) = cx.wifi_connected() {
        bar = bar.wifi(on);
    }
    if let Some(b) = cx.battery() {
        bar = bar.battery(b.percent, b.charging);
    }
    bar
}
