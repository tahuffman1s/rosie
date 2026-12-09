//! The Settings tab (the pages are in `crate::settings`).
use super::*;

/// The Settings tab (rows that open the pages in `crate::settings`).
pub fn view(app: &mut App) -> E {
    crate::settings::root_view(app)
}
