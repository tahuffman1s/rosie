//! Shared screen furniture, per docs/streams/B-design.md.

use crate::runtime::Ctx;
use rosie_ui::icons::Icon;
use rosie_ui::theme::*;
use rosie_ui::widget::*;

/// Rosie's status bar (time, battery), a header with a close (X) button on the left and
/// the title in Title type, and `body` filling the rest. The body gets the full width:
/// pad it with `MARGIN` yourself where you want the screen margin.
pub fn app_frame<M: Clone + 'static>(cx: &Ctx, title: &str, close: M, body: El<M>) -> El<M> {
    let mut bar = status_bar(cx.time_text());
    if let Some(b) = cx.battery() {
        bar = bar.battery(b.percent, b.charging);
    }
    let header = row(vec![icon_button(Icon::Close, close).el(), label(title, TITLE).lines(1).el()])
        .gap(S)
        .padding(Insets::new(0, MARGIN, 0, MARGIN - S))
        .cross(Cross::Center);
    column(vec![]).fixed(STATUS_H, bar.el()).fixed(72, header.el()).flex(1, body).el()
}
