//! The `ROSIE_*` environment Rosie gives an app. One source of truth: Rosie builds the
//! child's environment with [`AppEnv::to_vars`], the SDK reads it with
//! [`AppEnv::from_env`].

use std::path::PathBuf;

pub const ID: &str = "ROSIE_APP_ID";
pub const DIR: &str = "ROSIE_APP_DIR";
pub const DATA: &str = "ROSIE_APP_DATA";
pub const BOOKS: &str = "ROSIE_BOOKS";
/// File an app writes to ask Rosie for something after it exits (`<data>/request.toml`).
pub const REQUEST: &str = "ROSIE_REQUEST";
pub const VERSION: &str = "ROSIE_VERSION";
pub const PLATFORM: &str = "ROSIE_PLATFORM";
/// The file an app asks for Rosie's keyboard through (see [`crate::keyboard`]). Unset: the
/// app draws the keyboard itself.
pub const KEYBOARD: &str = "ROSIE_KEYBOARD";
/// What the app was started to open: the absolute path of a file, or a link (`https://..`,
/// `mailto:..`). Set when Rosie starts the app as the default for that kind of thing
/// (Settings, Default apps). Unset: an ordinary start.
pub const OPEN: &str = "ROSIE_OPEN";
pub const SIM_ROOT: &str = "ROSIE_SIM_ROOT";
pub const SIM_OUT: &str = "ROSIE_SIM_OUT";
pub const SIM_SCRIPT: &str = "ROSIE_SIM_SCRIPT";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppEnv {
    pub id: String,
    /// The app's install folder (also its working directory).
    pub dir: PathBuf,
    /// Per-app data folder; survives updates.
    pub data: PathBuf,
    /// Root of the books.
    pub books: PathBuf,
    /// Version of the Rosie that started the app.
    pub rosie_version: String,
    /// `eros` or `sim`.
    pub platform: String,
    pub sim_root: Option<PathBuf>,
    pub sim_out: Option<PathBuf>,
    pub sim_script: Option<PathBuf>,
    /// Where to ask for Rosie's keyboard (`ROSIE_KEYBOARD`); `None`: there is none to ask.
    pub keyboard: Option<PathBuf>,
    /// What to open at start (`ROSIE_OPEN`): a file's absolute path or a link. `None`: an
    /// ordinary start.
    pub open: Option<String>,
}

impl AppEnv {
    /// From the process environment, with fallbacks for running an app by hand:
    /// folder = working directory, data = `<dir>/data`, books = `/mnt/ext1`, platform
    /// `eros` on ARM and `sim` elsewhere.
    pub fn from_env() -> AppEnv {
        Self::from_lookup(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> AppEnv {
        let dir = get(DIR).map(PathBuf::from).unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        AppEnv {
            id: get(ID).unwrap_or_else(|| "dev.unknown".into()),
            data: get(DATA).map(PathBuf::from).unwrap_or_else(|| dir.join("data")),
            dir,
            books: get(BOOKS).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/mnt/ext1")),
            rosie_version: get(VERSION).unwrap_or_else(|| "0.0.0".into()),
            platform: get(PLATFORM).unwrap_or_else(|| if cfg!(target_arch = "arm") { "eros" } else { "sim" }.into()),
            sim_root: get(SIM_ROOT).map(PathBuf::from),
            sim_out: get(SIM_OUT).map(PathBuf::from),
            sim_script: get(SIM_SCRIPT).map(PathBuf::from),
            keyboard: get(KEYBOARD).map(PathBuf::from),
            open: get(OPEN),
        }
    }

    /// The request file: `$ROSIE_REQUEST`, else `<data>/request.toml`. See
    /// `Ctx::open_in_reader`.
    pub fn request_path(&self) -> PathBuf {
        std::env::var_os(REQUEST).filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| self.default_request_path())
    }

    /// `<data>/request.toml`: what Rosie sets `ROSIE_REQUEST` to.
    pub fn default_request_path(&self) -> PathBuf {
        self.data.join("request.toml")
    }

    /// The variables to set on the child process.
    pub fn to_vars(&self) -> Vec<(&'static str, String)> {
        let p = |p: &PathBuf| p.to_string_lossy().into_owned();
        let mut v = vec![
            (ID, self.id.clone()),
            (DIR, p(&self.dir)),
            (DATA, p(&self.data)),
            (BOOKS, p(&self.books)),
            (REQUEST, p(&self.default_request_path())),
            (VERSION, self.rosie_version.clone()),
            (PLATFORM, self.platform.clone()),
        ];
        for (k, o) in [(SIM_ROOT, &self.sim_root), (SIM_OUT, &self.sim_out), (SIM_SCRIPT, &self.sim_script), (KEYBOARD, &self.keyboard)] {
            if let Some(o) = o {
                v.push((k, p(o)));
            }
        }
        if let Some(o) = &self.open {
            v.push((OPEN, o.clone()));
        }
        v
    }
}
