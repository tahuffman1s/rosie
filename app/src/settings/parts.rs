//! Small widgets and helpers shared by the settings pages: the SDK's
//! (`rosie_ui::widget::parts`, `rosie_ui::format`), under the names the pages use.
use super::Msg;
use crate::app::Msg as AppMsg;

/// Wrap a settings message for the app.
pub fn set(m: Msg) -> AppMsg {
    AppMsg::Set(m)
}

pub use rosie_ui::format::{duration, size};
pub use rosie_ui::widget::parts::{bars, gap, kv, lock, nav_row, note, raw, section, section_cont};
