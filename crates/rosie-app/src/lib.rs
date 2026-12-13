//! The app format and SDK of Rosie, the eros e-reader UI. See `docs/apps.md`.
//!
//! An app implements [`RosieApp`] (an elm-style view/update pair over `rosie_ui`
//! widgets) and calls [`run`]. Rosie starts it as a child process with the `ROSIE_*`
//! environment ([`AppEnv`]); the app describes itself in `app.toml` ([`Manifest`]).

pub use rosie_platform;
/// Modifier state of a [`TypedKey`].
pub use rosie_platform::Mods;
pub use rosie_ui;
/// The icon set: `Icon`, `Icon::named`, `Style`, `names`, `by_name` (docs/apps.md, Icons).
pub use rosie_ui::icons::{self, by_name, names, Icon, Style};

pub mod env;
pub mod game;
pub mod keyboard;
pub mod manifest;
mod runtime;
pub mod ui;

#[cfg(feature = "store")]
pub mod store;

pub use env::AppEnv;
pub use manifest::{Manifest, ManifestError, Permission};
pub use runtime::{parse_script, run, run_with, Ctx, Flow, RosieApp, TypedKey, SDK_INPUT_MARK};
pub use ui::app_frame;
