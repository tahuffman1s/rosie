//! Rosie's saved settings: one `key = value` per line in `<data>/settings.txt`, written
//! atomically on every change. Each feature uses its own key prefix (`reader.`, `ui.`,
//! `quick.`, `airplane`, `time.`, `calibre.`, `apps.`), so modules never share a struct.
//!
//! The store itself is the SDK's (`rosie_app::prefs`): apps read the same file.
pub use rosie_app::prefs::Prefs;
