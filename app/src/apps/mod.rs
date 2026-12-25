//! Apps grid (installed apps, launching) and the App Store.
//!
//! Seam contract (called from app.rs / settings / main.rs; keep these signatures):
//! `State::new`, `Page`, `Msg`, `view`, `update`, `wants_tick`, `tick`,
//! `settings_rows`, `sim_shots`. Saved values go through `app.prefs` (crate::prefs).
//!
//! Format, install layout and launching: `docs/apps.md`. The store logic itself
//! (index, verify, install, remove) is `rosie_app::store`; network work runs on threads
//! (`net`) that `tick` polls.
pub(crate) mod fake;
pub mod host;
mod net;
mod shots;
#[cfg(test)]
mod tests;

use crate::app::{App, Msg as AppMsg, Screen, Tab};
use crate::prefs::Prefs;
use crate::screens::{frame, gap};
use crate::settings::parts::{kv, note};
use crate::widgets::{panel, placeholder};
use net::FetchError;
use rosie_app::env::AppEnv;
use rosie_app::manifest::Manifest;
use rosie_app::store::{self, Index, IndexEntry};
use rosie_platform::sim::SimHandle;
use rosie_platform::{Platform, WifiState};
use rosie_ui::canvas::GreyImage;
use rosie_ui::icons::Icon;
use rosie_ui::refresh::Change;
use rosie_ui::theme::*;
use rosie_ui::widget::*;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::time::Duration;

type E = El<AppMsg>;

/// Where the signed index and the packages are published.
pub const STORE_BASE: &str = "https://github.com/tahuffman1s/rosie-apps/releases/latest/download";
const VERSION: &str = env!("CARGO_PKG_VERSION");

const COLS: usize = 4;
const TILE_GAP: i32 = 16;
const ICON_PX: u32 = 144;
/// Icon in the grid (khome-like); the details pages show `ICON_PX`.
const GRID_ICON_PX: u32 = 104;
const TILE_H: u32 = 176;

/// What the store screen shows.
pub enum Load {
    Idle,
    Loading,
    Ready(Index),
    /// No release yet (404).
    Empty,
    Failed(String),
    NoWifi,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobKind {
    Install,
    Update,
}

/// An install or update running on a thread.
pub struct Job {
    pub id: String,
    pub name: String,
    pub kind: JobKind,
    pub total: u64,
    pub done: Arc<AtomicU64>,
    rx: Receiver<Result<Manifest, String>>,
    /// Started by "Update all" after another job: what failed before it is kept.
    queued: bool,
}

pub struct Installed {
    pub manifest: Manifest,
    pub dir: PathBuf,
}

/// This feature's state, kept in `App`.
pub struct State {
    /// Where the store is fetched from and the key its index must be signed with
    /// (replaced by tests).
    pub base_url: String,
    pub pubkey: String,
    pub apps_root: PathBuf,
    pub data_root: PathBuf,
    pub list: Vec<Installed>,
    icons: HashMap<String, Rc<GreyImage>>,
    /// What the running app shows, while the quick settings are over it ([`quick_over`]).
    pub under: Option<Rc<GreyImage>>,
    /// Long-press sheet of this app.
    pub sheet: Option<String>,
    /// Waiting for the user to confirm removing this app.
    pub confirm: Option<String>,
    /// A message waiting for OK.
    pub notice: Option<String>,
    pub store: Load,
    fetch: Option<Receiver<Result<Index, FetchError>>>,
    pub job: Option<Job>,
    /// "Update all": the apps (ids) to update after the running job, in order.
    pub queue: Vec<String>,
    /// The last install or update failed with this.
    pub job_error: Option<String>,
    /// Unpacked size of the app whose details are open.
    pub size: Option<u64>,
}

impl State {
    pub fn new(p: &Platform, _prefs: &Prefs) -> State {
        let data = p.system.paths().data;
        let base = data.parent().map(Path::to_path_buf).unwrap_or_else(|| data.clone());
        let mut s = State {
            base_url: STORE_BASE.into(),
            pubkey: rosie_update::RELEASE_PUBLIC_KEY.into(),
            apps_root: base.join("apps"),
            data_root: base.join("app-data"),
            list: Vec::new(),
            icons: HashMap::new(),
            sheet: None,
            under: None,
            confirm: None,
            notice: None,
            store: Load::Idle,
            fetch: None,
            job: None,
            queue: vec![],
            job_error: None,
            size: None,
        };
        s.reload();
        s
    }

    /// Read the installed apps again.
    pub fn reload(&mut self) {
        self.list = store::installed(&self.apps_root).into_iter().map(|(manifest, dir)| Installed { manifest, dir }).collect();
        if self.sheet.as_ref().is_some_and(|id| self.find(id).is_none()) {
            self.sheet = None;
        }
    }

    pub fn find(&self, id: &str) -> Option<&Installed> {
        self.list.iter().find(|a| a.manifest.id == id)
    }

    fn installed_pairs(&self) -> Vec<(Manifest, PathBuf)> {
        self.list.iter().map(|a| (a.manifest.clone(), a.dir.clone())).collect()
    }

    fn entry(&self, id: &str) -> Option<&IndexEntry> {
        match &self.store {
            Load::Ready(ix) => ix.apps.iter().find(|e| e.id == id),
            _ => None,
        }
    }

    fn start_fetch(&mut self, p: &mut Platform) {
        if matches!(self.store, Load::Loading) {
            return;
        }
        let online = p.wifi.as_mut().and_then(|w| w.status().ok()).is_some_and(|s| s.state == WifiState::Connected);
        if !online {
            self.store = Load::NoWifi;
            self.fetch = None;
            return;
        }
        self.store = Load::Loading;
        self.fetch = Some(net::spawn_fetch(self.base_url.clone(), self.pubkey.clone()));
    }

    fn start_job(&mut self, id: &str) {
        if self.job.is_some() {
            return;
        }
        let Some(entry) = self.entry(id).cloned() else { return };
        let kind = if self.find(id).is_some() { JobKind::Update } else { JobKind::Install };
        let done = Arc::new(AtomicU64::new(0));
        let rx = net::spawn_install(entry.clone(), self.apps_root.clone(), self.data_root.clone(), VERSION.into(), done.clone());
        // A job of "Update all" keeps what failed before it (`tick`).
        if self.queue.is_empty() {
            self.job_error = None;
        }
        self.job = Some(Job { id: entry.id, name: entry.name, kind, total: entry.size, done, rx, queued: false });
    }

    /// Icon of an installed app at `px`: its SVG rendered at that size, or its PNG reduced
    /// to grey, else the placeholder SVG.
    pub(crate) fn app_icon(&mut self, i: usize, px: u32) -> Rc<GreyImage> {
        let id = self.list[i].manifest.id.clone();
        let key = format!("{id}@{px}");
        if let Some(g) = self.icons.get(&key) {
            return g.clone();
        }
        let a = &self.list[i];
        let bytes = a.manifest.icon_path(&a.dir).and_then(|p| std::fs::read(p).ok());
        let is_svg = a.manifest.icon.as_deref().is_some_and(|n| n.to_ascii_lowercase().ends_with(".svg"));
        let g = Rc::new(icon_grey(bytes.as_deref(), is_svg, px));
        self.icons.insert(key, g.clone());
        g
    }

    fn entry_icon(&mut self, e: &IndexEntry, px: u32) -> Rc<GreyImage> {
        let key = format!("store:{}:{}@{px}", e.id, e.version);
        if let Some(g) = self.icons.get(&key) {
            return g.clone();
        }
        let g = match (e.icon_svg_bytes(), e.icon_bytes()) {
            (Some(b), _) => icon_grey(Some(&b), true, px),
            (None, Some(b)) => icon_grey(Some(&b), false, px),
            _ => icon_grey(None, false, px),
        };
        let g = Rc::new(g);
        self.icons.insert(key, g.clone());
        g
    }
}

/// The app placeholder (own work, AGPL): shown for apps without a usable icon.
const PLACEHOLDER_SVG: &[u8] = include_bytes!("../../../assets/icons/brand/app-placeholder.svg");

/// Grey tile of `px` x `px`: the SVG rendered at that size, or the PNG, or the placeholder.
fn icon_grey(bytes: Option<&[u8]>, svg: bool, px: u32) -> GreyImage {
    let g = bytes.and_then(|b| if svg { rosie_ui::svg::render_grey(b, px) } else { grey_from_png(b) });
    g.or_else(|| rosie_ui::svg::render_grey(PLACEHOLDER_SVG, px)).unwrap_or(GreyImage { width: px, height: px, pixels: vec![255; (px * px) as usize] })
}

/// Decode an image (PNG) into the grey the panel can show (alpha over white).
fn grey_from_png(bytes: &[u8]) -> Option<GreyImage> {
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    (img.width() > 0 && img.height() > 0).then(|| GreyImage::from_rgba(img.width(), img.height(), img.as_raw()))
}

/// Full screens of this feature (`Screen::Apps(Page)`).
#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    Main,
    Store,
    /// A store entry's details (id).
    StoreApp(String),
    /// An installed app's details (id).
    Details(String),
    /// A running app's picture ([`State::under`]), while Rosie's quick settings are shown
    /// over it ([`quick_over`]).
    Running,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Open(Page),
    Launch(String),
    /// Long press on a tile.
    Sheet(String),
    CloseSheet,
    ShowDetails(String),
    AskRemove(String),
    CancelRemove,
    Remove(String),
    Dismiss,
    OpenStore,
    StoreRefresh,
    /// Update every installed app the store has a newer version of, one after the other.
    UpdateAll,
    Install(String),
    OpenWifi,
}

// ---------------------------------------------------------------- update

pub fn update(app: &mut App, p: &mut Platform, msg: Msg) -> io::Result<Change> {
    match msg {
        Msg::Open(pg) => {
            app.push(Screen::Apps(pg));
            Ok(Change::Screen)
        }
        Msg::OpenStore => {
            app.apps.job_error = None;
            app.apps.start_fetch(p);
            app.push(Screen::Apps(Page::Store));
            Ok(Change::Screen)
        }
        Msg::StoreRefresh => {
            app.apps.job_error = None;
            app.apps.start_fetch(p);
            Ok(Change::Content)
        }
        Msg::OpenWifi => {
            app.push(Screen::Setting(crate::settings::Page::Wifi));
            crate::settings::refresh(app, p);
            Ok(Change::Screen)
        }
        Msg::Install(id) => {
            app.apps.start_job(&id);
            Ok(Change::Content)
        }
        Msg::UpdateAll => {
            if app.apps.job.is_none() {
                let mut ids = updatable(app);
                if !ids.is_empty() {
                    let first = ids.remove(0);
                    app.apps.job_error = None;
                    app.apps.queue = ids;
                    app.apps.start_job(&first);
                }
            }
            Ok(Change::Content)
        }
        Msg::Launch(id) => {
            app.apps.sheet = None;
            launch(app, p, &id);
            // The app drew on the panel: show Rosie again in full.
            app.force_full();
            Ok(Change::Screen)
        }
        Msg::Sheet(id) => {
            app.apps.sheet = Some(id);
            Ok(Change::Content)
        }
        Msg::CloseSheet => {
            app.apps.sheet = None;
            app.apps.confirm = None;
            Ok(Change::Content)
        }
        Msg::ShowDetails(id) => {
            app.apps.sheet = None;
            app.apps.size = app.apps.find(&id).map(|a| dir_size(&a.dir));
            app.push(Screen::Apps(Page::Details(id)));
            Ok(Change::Screen)
        }
        Msg::AskRemove(id) => {
            app.apps.confirm = Some(id);
            Ok(Change::Content)
        }
        Msg::CancelRemove => {
            app.apps.confirm = None;
            app.apps.sheet = None;
            Ok(Change::Content)
        }
        Msg::Remove(id) => {
            app.apps.confirm = None;
            app.apps.sheet = None;
            if let Err(e) = store::remove(&id, &app.apps.apps_root, &app.apps.data_root) {
                app.apps.notice = Some(format!("Could not remove the app: {e}"));
            }
            app.apps.icons.retain(|k, _| k.rsplit_once('@').map_or(k.as_str(), |x| x.0) != id);
            app.apps.reload();
            if matches!(app.screen, Screen::Apps(Page::Details(_))) {
                return Ok(app.update(AppMsg::Back));
            }
            Ok(Change::Content)
        }
        Msg::Dismiss => {
            app.apps.notice = None;
            Ok(Change::Content)
        }
    }
}

/// True while this feature needs `tick` about once a second (background work).
pub fn wants_tick(app: &App) -> bool {
    app.apps.fetch.is_some() || app.apps.job.is_some()
}

/// Called about once a second while `wants_tick`, and after each input batch.
/// `Some(change)`: redraw.
pub fn tick(app: &mut App, _p: &mut Platform) -> io::Result<Option<Change>> {
    let mut changed = false;
    let s = &mut app.apps;
    if let Some(rx) = &s.fetch {
        match rx.try_recv() {
            Ok(r) => {
                s.fetch = None;
                s.store = match r {
                    Ok(ix) => Load::Ready(ix),
                    Err(FetchError::Empty) => Load::Empty,
                    Err(FetchError::Failed(e)) => Load::Failed(e),
                };
                changed = true;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                s.fetch = None;
                s.store = Load::Failed("The store request was interrupted".into());
                changed = true;
            }
        }
    }
    if let Some(j) = &s.job {
        let r = match j.rx.try_recv() {
            Ok(r) => Some(r),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("The install was interrupted".into())),
        };
        match r {
            Some(r) => {
                let j = s.job.take().expect("job");
                let failed = r.err().map(|e| format!("{} was not installed: {e}", j.name));
                s.icons.retain(|k, _| !k.contains(&j.id));
                s.reload();
                // "Update all": the next one, also after a failure (it is told at the end).
                let earlier = s.job_error.take().filter(|_| j.queued);
                while s.job.is_none() && !s.queue.is_empty() {
                    let next = s.queue.remove(0);
                    s.start_job(&next);
                    if let Some(n) = s.job.as_mut() {
                        n.queued = true;
                    }
                }
                s.job_error = match (earlier, failed) {
                    (Some(a), Some(b)) => Some(format!("{a}\n{b}")),
                    (a, b) => a.or(b),
                };
            }
            // Still going: the progress bar moves.
            None => {}
        }
        changed = true;
    }
    let here = matches!(app.screen, Screen::Apps(_) | Screen::Root(Tab::Apps));
    Ok((changed && here).then_some(Change::Content))
}

/// Rows this feature adds to the Settings tab (a section title and nav rows).
pub fn settings_rows(_app: &App) -> Vec<E> {
    vec![]
}

// ---------------------------------------------------------------- launching

/// Run an installed app and wait for it. cwd = the app folder, environment from
/// `AppEnv::to_vars`, stdout and stderr appended to `<data>/log.txt`. Meanwhile Rosie only
/// brings the mouse and the keyboard to the app ([`host`]); afterwards the input that
/// queued up is dropped. Problems are put in
/// `app.apps.notice`. The caller redraws in full (`Msg::Launch` does).
pub fn launch(app: &mut App, p: &mut Platform, id: &str) {
    launch_with(app, p, id, None)
}

/// An app may hand on to another this many times in a row (a book to the reader app, a
/// link to the browser) before Rosie stops following.
const MAX_HANDOFFS: usize = 8;

/// [`launch`], started to open `open` (a file's path or a link: `ROSIE_OPEN`). What the app
/// asks Rosie to open when it ends goes to the app chosen for it (`crate::defaults`), which
/// is run next, or to Rosie's reader.
pub fn launch_with(app: &mut App, p: &mut Platform, id: &str, open: Option<String>) {
    let mut next = Some((id.to_string(), open));
    for _ in 0..MAX_HANDOFFS {
        let Some((id, open)) = next.take() else { return };
        let Some(request) = run_app(app, p, &id, open) else { return };
        next = open_request(app, p, &request, &id);
    }
}

/// One run of an app. Returns its request file (which may not exist); `None`: not installed.
fn run_app(app: &mut App, p: &mut Platform, id: &str, open: Option<String>) -> Option<PathBuf> {
    let Some(a) = app.apps.find(id) else {
        app.apps.notice = Some("That app is not installed any more.".into());
        return None;
    };
    let (m, dir) = (a.manifest.clone(), a.dir.clone());
    let abs = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let data = abs(&app.apps.data_root.join(id));
    let env = AppEnv {
        id: id.to_string(),
        dir: abs(&dir),
        data: data.clone(),
        books: p.system.paths().books,
        rosie_version: VERSION.into(),
        platform: p.name.to_string(),
        sim_root: None,
        sim_out: None,
        sim_script: None,
        keyboard: None,
        open,
    };
    let _ = std::fs::create_dir_all(&data);
    let request = data.join("request.toml");
    // A request left by a run that crashed is not this run's.
    let _ = std::fs::remove_file(&request);
    let translate_keys = !host::reads_keyboard(&m.exec_path(&env.dir));
    // Hosted apps draw in portrait: the UI goes back to it while one runs (see `rotate`).
    let turned = crate::rotate::enter_app(app, p);
    let outcome = run_child(app, p, &m, &env, &data, &request, translate_keys);
    crate::rotate::leave_app(app, p, turned);
    // A game that died with the display in its game mode: back to the ordinary one.
    p.display.game_mode(false);
    app.apps.notice = match outcome {
        Ok(Some(0)) => None,
        Ok(Some(c)) => Some(format!("{} stopped with an error (code {c}). Its log is in {}.", m.name, data.join("log.txt").display())),
        Ok(None) => Some(format!("{} was stopped.", m.name)),
        Err(e) => Some(format!("Could not start {}: {e}", m.name)),
    };
    // Touches made while the app ran are not for Rosie.
    for _ in 0..10_000 {
        match p.input.poll(Some(Duration::ZERO)) {
            Ok(ev) if !ev.is_empty() => {}
            _ => break,
        }
    }
    // An app (Buttons) may have changed the keymap: apply it now, not after a restart.
    crate::keymap::reload(app, p);
    // An app (Fonts) may have added or removed reader fonts.
    crate::typo::fonts_folder_changed(app);
    Some(request)
}

/// The book at `path`, added to the library first if it is not known.
fn find_book(app: &mut App, path: &Path) -> Option<rosie_library::BookId> {
    let find = |app: &App| app.all(rosie_library::Sort::Recent).iter().find(|b| b.path == path).map(|b| b.id);
    let mut id = find(app);
    if id.is_none() && path.is_file() {
        let _ = crate::index::scan(&mut app.lib);
        app.changed();
        id = find(app);
    }
    id
}

/// The app `from` asked Rosie to open something: `request.toml` with `open = "<absolute
/// path or link>"`. The file is deleted. A book opens in Rosie's reader (added to the
/// library if it is not known) unless a reader app is chosen; a link, a mail address or a
/// sound file needs an app chosen for it (`crate::defaults`). `Some`: the app to run next
/// and what it is to open. An app is never handed what it asked for itself.
fn open_request(app: &mut App, p: &mut Platform, request: &Path, from: &str) -> Option<(String, Option<String>)> {
    use crate::defaults::Role;
    let text = std::fs::read_to_string(request).ok()?;
    let _ = std::fs::remove_file(request);
    let target = text.parse::<toml::Table>().ok().and_then(|t| t.get("open")?.as_str().map(str::to_string))?;
    let role = crate::defaults::role_of(&target);
    let chosen = crate::defaults::chosen(app, role);
    if role != Role::Reader {
        return match chosen {
            Some(id) if id != from => Some((id, Some(target))),
            Some(_) => None,
            // No music app: Rosie plays the file itself, where the device has sound.
            None if role == Role::Music && app.audio.ready() && Path::new(&target).is_file() => {
                crate::player::play_path(app, Path::new(&target));
                crate::player::on_open(app, p);
                app.push(Screen::Setting(crate::settings::Page::Player));
                None
            }
            None => {
                app.apps.notice = Some(crate::defaults::none_chosen(role, &target));
                None
            }
        };
    }
    let path = PathBuf::from(&target);
    let Some(id) = find_book(app, &path) else {
        app.apps.notice = Some(format!("The app asked for a book Rosie could not find: {}", path.display()));
        return None;
    };
    match chosen {
        Some(reader) if reader != from => {
            crate::defaults::opened_elsewhere(app, id, p.clock.unix());
            Some((reader, Some(target)))
        }
        _ => {
            app.push(Screen::Reader(id));
            crate::screens::reader::open(app, id);
            None
        }
    }
}

/// Exit code (`None`: ended by a signal).
/// `translate_keys`: the app predates keyboard support (see [`host`]).
fn run_child(app: &mut App, p: &mut Platform, m: &Manifest, env: &AppEnv, data: &Path, request: &Path, translate_keys: bool) -> io::Result<Option<i32>> {
    use std::process::{Command, Stdio};
    let log = std::fs::OpenOptions::new().create(true).append(true).open(data.join("log.txt"))?;
    let log2 = log.try_clone()?;
    // The bridge must exist before the app opens its input devices.
    let mut host = host::Host::start(p, translate_keys);
    // Rosie's keyboard, for an app whose SDK knows to ask for it.
    let mut env = env.clone();
    env.keyboard = host.as_ref().and_then(|h| h.keyboard_path()).map(Path::to_path_buf);
    let env = &env;
    let mut child = None;
    let mut err = None;
    for attempt in 0..5 {
        let mut cmd = Command::new(m.exec_path(&env.dir));
        cmd.current_dir(&env.dir).envs(env.to_vars()).env("ROSIE_REQUEST", request).stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log2.try_clone()?);
        // An app must not outlive Rosie: it would go on drawing and reading touches under
        // the Rosie that is started next.
        rosie_platform::end_with_parent(&mut cmd);
        match cmd.spawn() {
            Ok(c) => {
                child = Some(c);
                break;
            }
            // A script written a moment ago may still be open in another thread.
            Err(e) if e.raw_os_error() == Some(26) && attempt < 4 => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                err = Some(e);
                break;
            }
        }
    }
    let result = match (child, err) {
        (Some(mut c), _) => wait_child(app, p, &mut c, host.as_mut()),
        (None, Some(e)) => Err(e),
        (None, None) => Err(io::Error::other("could not start")),
    };
    if let Some(h) = host {
        h.finish(p);
    }
    result
}

/// Rosie's quick settings over the running app: a swipe down from the top edge or a tap on
/// the status bar opens them in every app, also apps that know nothing about it.
///
/// The app draws on the panel and reads the touch screen itself, so while the panel is up
/// it is paused (`pause(true)`: SIGSTOP) and Rosie takes the input devices for itself; the
/// app's picture is read back from the panel, shown under the panel and put back when the
/// panel closes. Then the app goes on (`pause(false)`) and has seen none of it.
pub(crate) fn quick_over(app: &mut App, p: &mut Platform, pause: &mut dyn FnMut(bool)) -> io::Result<()> {
    let (w, h) = p.display.size();
    if app.size() != (w, h) {
        return Ok(());
    }
    pause(true);
    // What the app was drawing when it stopped is on the panel first.
    let _ = p.display.wait_idle(Duration::from_secs(2));
    let mut pic = vec![255u8; (w * h) as usize];
    match p.display.read_rect(rosie_platform::Rect::new(0, 0, w, h), &mut pic) {
        Ok(true) => {}
        other => {
            pause(false);
            return other.map(|_| ());
        }
    }
    p.input.grab_all(true);
    let back = std::mem::replace(&mut app.screen, Screen::Apps(Page::Running));
    let page = app.page;
    app.set_shown(&pic);
    app.apps.under = Some(Rc::new(GreyImage { width: w, height: h, pixels: pic }));
    app.quick.open = false;
    let shown = (|| {
        app.dispatch(p, AppMsg::Quick(crate::quick::Msg::Toggle))?;
        while app.quick.open {
            crate::idle::beat();
            if !app.quick_step(p)? {
                break;
            }
        }
        app.quick.open = false;
        app.quick.note = None;
        // The app's picture again, in full quality (nobody would clean up a fast update
        // later: Rosie's loop does not run under an app), before the app goes on drawing.
        app.redraw(p, Change::Image)?;
        app.flush_cleanup(p)?;
        let _ = p.display.wait_idle(Duration::from_secs(2));
        Ok(())
    })();
    app.screen = back;
    app.page = page;
    app.apps.under = None;
    p.input.grab_all(false);
    pause(false);
    shown
}

/// Wait for the app, bringing it the mouse and keyboard meanwhile.
fn wait_child(app: &mut App, p: &mut Platform, c: &mut std::process::Child, mut host: Option<&mut host::Host>) -> io::Result<Option<i32>> {
    loop {
        if let Some(st) = c.try_wait()? {
            return Ok(st.code());
        }
        // Rosie is alive while the app runs: the launcher must keep hearing so.
        crate::idle::beat();
        let Some(h) = host.as_deref_mut() else {
            // Nothing to translate: just wait.
            std::thread::sleep(Duration::from_millis(20));
            continue;
        };
        let mut quick = false;
        match p.input.poll(Some(h.timeout())) {
            Ok(evs) => {
                for ev in evs {
                    quick |= h.event(p, ev);
                }
            }
            Err(_) => std::thread::sleep(h.timeout()),
        }
        quick |= h.tick(p);
        if quick {
            h.hide_cursor(p);
            let pid = c.id();
            if let Err(e) = quick_over(app, p, &mut |on| rosie_platform::pause_process(pid, on)) {
                eprintln!("rosie: quick settings over the app: {e}");
            }
            h.resume();
        }
    }
}

fn dir_size(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| match e.metadata() {
                    Ok(m) if m.is_dir() => dir_size(&e.path()),
                    Ok(m) => m.len(),
                    Err(_) => 0,
                })
                .sum()
        })
        .unwrap_or(0)
}

fn human(n: u64) -> String {
    if n >= 10 << 20 {
        format!("{} MB", n >> 20)
    } else if n >= 1 << 20 {
        format!("{:.1} MB", n as f64 / (1 << 20) as f64)
    } else {
        format!("{} KB", n.div_ceil(1024).max(1))
    }
}

fn permission_text(name: &str) -> &'static str {
    match name {
        "wifi" => "Use Wi-Fi",
        "light" => "Change the frontlight",
        "power" => "Sleep, restart and power off",
        "books-read" => "Read your books",
        "books-write" => "Add and change books",
        "network" => "Use the internet",
        "audio" => "Play sound",
        _ => "Something this Rosie does not know",
    }
}

fn perm_name(p: rosie_app::Permission) -> String {
    use rosie_app::Permission::*;
    match p {
        Wifi => "wifi",
        Light => "light",
        Power => "power",
        BooksRead => "books-read",
        BooksWrite => "books-write",
        Network => "network",
        Audio => "audio",
        Unknown => "?",
    }
    .into()
}

// ---------------------------------------------------------------- views

pub fn view(app: &mut App, page: Page) -> E {
    let v = match page {
        Page::Main => main_view(app),
        Page::Store => store_view(app),
        Page::StoreApp(id) => store_app_view(app, &id),
        Page::Details(id) => details_view(app, &id),
        // The app's own picture, pixel for pixel.
        Page::Running => {
            return match &app.apps.under {
                Some(pic) => image(pic.clone()).radius(0.0).outline(false).el(),
                None => spacer_el(),
            }
        }
    };
    overlays(app, v)
}

fn icon_el(g: Rc<GreyImage>, px: u32) -> E {
    sized(Some(px), Some(px), image(g).radius(RADIUS).outline(false).el()).el()
}

fn centered_message(title: &str, text: &str, button: Option<E>) -> E {
    let mut col = column(vec![label(title, HEADLINE).center().el(), gap(S as u32), label(text, BODY.color(INK_2)).center().el()]).cross(Cross::Center).padding((0, XL * 2, 0, XL * 2));
    if let Some(b) = button {
        col = col.push(gap(XL as u32)).push(b);
    }
    center(col.el()).el()
}

fn main_view(app: &mut App) -> E {
    app.apps.reload();
    let hdr = header("Apps").action(Icon::Store, AppMsg::Apps(Msg::OpenStore)).el();
    let n = app.apps.list.len();
    if n == 0 {
        app.pages = 1;
        app.page = 0;
        let empty = centered_message("No apps yet", "Apps you install from the store appear here.", Some(primary("Open the store", AppMsg::Apps(Msg::OpenStore)).icon(Icon::Store).el()));
        let body = column(vec![hdr]).flex(1, empty);
        return frame(app, body.el(), Some(Tab::Apps), false);
    }
    let cw = ((app.size().0 as i32 - 2 * MARGIN - (COLS as i32 - 1) * TILE_GAP) / COLS as i32) as u32;
    let mut cells: Vec<E> = Vec::new();
    for i in 0..n {
        let g = app.apps.app_icon(i, GRID_ICON_PX);
        let (id, name) = (app.apps.list[i].manifest.id.clone(), app.apps.list[i].manifest.name.clone());
        let col = column(vec![icon_el(g, GRID_ICON_PX), gap(S as u32), label(name, LABEL).lines(2).center().el()]).cross(Cross::Center);
        cells.push(sized(Some(cw), Some(TILE_H), tappable(col.el(), AppMsg::Apps(Msg::Launch(id.clone()))).on_long(AppMsg::Apps(Msg::Sheet(id))).el()).el());
    }
    let grid = crate::screens::paged_list(app).items(cells).grid(COLS, TILE_GAP, M).padding((M, MARGIN, 0, MARGIN));
    let body = column(vec![hdr]).flex(1, grid.el());
    frame(app, body.el(), Some(Tab::Apps), false)
}

/// The sheet, the remove confirmation and the notice over `page`.
fn overlays(app: &mut App, page: E) -> E {
    let s = &app.apps;
    let close = AppMsg::Apps(Msg::CloseSheet);
    let sheet: Option<E> = if let Some(id) = &s.confirm {
        let name = s.find(id).map(|a| a.manifest.name.clone()).unwrap_or_default();
        let buttons = row(vec![secondary("Cancel", AppMsg::Apps(Msg::CancelRemove)).el(), primary("Remove", AppMsg::Apps(Msg::Remove(id.clone()))).el()]).gap(M).justify(Justify::End);
        let col = column(vec![
            padding((L, MARGIN, S, MARGIN), label(format!("Remove {name}?"), TITLE).el()).el(),
            note("The app and everything it saved will be deleted.", BODY.color(INK_2)),
            padding((L, MARGIN, L, MARGIN), buttons.el()).el(),
        ]);
        Some(panel(col.el(), AppMsg::Swallow).el())
    } else if let Some(id) = &s.sheet {
        let name = s.find(id).map(|a| a.manifest.name.clone()).unwrap_or_default();
        let col = column(vec![
            padding((L, MARGIN, S, MARGIN), label(name, TITLE).el()).el(),
            list_row("Open").trailing(Trailing::El(icon(Icon::Forward).grey(INK_2).el())).on_tap(AppMsg::Apps(Msg::Launch(id.clone()))).el(),
            list_row("Details").trailing(Trailing::El(icon(Icon::ChevronRight).grey(INK_2).el())).on_tap(AppMsg::Apps(Msg::ShowDetails(id.clone()))).el(),
            list_row("Remove").trailing(Trailing::El(icon(Icon::Trash).grey(INK_2).el())).on_tap(AppMsg::Apps(Msg::AskRemove(id.clone()))).no_divider().el(),
            gap(L as u32),
        ]);
        Some(panel(col.el(), AppMsg::Swallow).el())
    } else {
        None
    };
    let mut page = page;
    if let Some(sh) = sheet {
        let backdrop = column(vec![]).flex(1, tappable(spacer_el(), close).el()).push(sh).el();
        page = overlay(vec![page, backdrop]).el();
    }
    page
}

/// The notice (an app stopped with an error, nothing is chosen to open a link) over
/// `page`, on any screen: an app can be started from Home or a book's page too
/// (`crate::defaults`).
pub fn notice_over(app: &App, page: E) -> E {
    let Some(text) = &app.apps.notice else { return page };
    let col = column(vec![
        padding((L, MARGIN, S, MARGIN), label("Heads up", TITLE).el()).el(),
        note(text.clone(), BODY),
        padding((L, MARGIN, L, MARGIN), row(vec![primary("OK", AppMsg::Apps(Msg::Dismiss)).el()]).justify(Justify::End).el()).el(),
    ]);
    let backdrop = column(vec![]).flex(1, tappable(spacer_el(), AppMsg::Apps(Msg::Dismiss)).el()).push(panel(col.el(), AppMsg::Swallow).el()).el();
    overlay(vec![page, backdrop]).el()
}

fn details_view(app: &mut App, id: &str) -> E {
    let Some(i) = app.apps.list.iter().position(|a| a.manifest.id == id) else {
        let body = column(vec![header("App").back(AppMsg::Back).el()]).flex(1, centered_message("Not installed", "This app is gone.", None));
        return frame(app, body.el(), None, false);
    };
    let g = app.apps.app_icon(i, ICON_PX);
    let m = app.apps.list[i].manifest.clone();
    let size = app.apps.size.map(human).unwrap_or_default();
    let perms = if m.permissions.is_empty() { "None".to_string() } else { m.permissions.iter().map(|p| permission_text(&perm_name(*p))).collect::<Vec<_>>().join(", ") };
    let top = row(vec![icon_el(g, ICON_PX), column(vec![label(&m.name, HEADLINE).lines(2).el(), label(format!("Version {}", m.version), BODY.color(INK_2)).el()]).gap(XS).el()]).gap(L).cross(Cross::Center);
    let mut col = column(vec![padding((M, MARGIN, L, MARGIN), top.el()).el()]);
    if !m.description.is_empty() {
        col = col.push(note(&m.description, BODY));
        col = col.push(gap(M as u32));
    }
    col = col.push(kv("Author", if m.author.is_empty() { "Unknown" } else { &m.author })).push(kv("Permissions", &perms)).push(kv("Size", &size)).push(kv("Id", &m.id));
    let buttons = row(vec![primary("Open", AppMsg::Apps(Msg::Launch(id.to_string()))).el(), secondary("Remove", AppMsg::Apps(Msg::AskRemove(id.to_string()))).icon(Icon::Trash).el()]).gap(M);
    let body = column(vec![header(&m.name).back(AppMsg::Back).el()]).flex(1, col.el()).push(padding((0, MARGIN, L, MARGIN), buttons.el()).el());
    frame(app, body.el(), None, false)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Install,
    Update,
    Installed,
    /// Needs a newer Rosie.
    Newer,
}

fn status_of(app: &App, e: &IndexEntry) -> Status {
    let s = &app.apps;
    let Some(have) = s.find(&e.id) else {
        return if e.compatible_with(VERSION) { Status::Install } else { Status::Newer };
    };
    let pairs = s.installed_pairs();
    let ups = match &s.store {
        Load::Ready(ix) => store::updates(ix, &pairs, VERSION).iter().any(|u| u.id == e.id),
        _ => false,
    };
    if ups {
        Status::Update
    } else if have.manifest.version != e.version && !e.compatible_with(VERSION) {
        Status::Newer
    } else {
        Status::Installed
    }
}

/// Installed apps the store has a newer version of (ids, in the store's order).
fn updatable(app: &App) -> Vec<String> {
    match &app.apps.store {
        Load::Ready(ix) => ix.apps.iter().filter(|e| status_of(app, e) == Status::Update).map(|e| e.id.clone()).collect(),
        _ => vec![],
    }
}

/// "3 updates available" with the Update all button; nothing while a job runs or when no
/// app has an update.
fn update_all_strip(app: &App) -> Option<E> {
    if app.apps.job.is_some() {
        return None;
    }
    let n = updatable(app).len();
    if n == 0 {
        return None;
    }
    let text = if n == 1 { "1 update available".to_string() } else { format!("{n} updates available") };
    Some(
        row(vec![])
            .gap(M)
            .cross(Cross::Center)
            .flex(1, label(text, BODY).lines(1).el())
            .push(primary("Update all", AppMsg::Apps(Msg::UpdateAll)).icon(Icon::Download).el())
            .padding((S, MARGIN, S, MARGIN))
            .el(),
    )
}

fn status_button(st: Status, id: &str) -> E {
    let m = AppMsg::Apps(Msg::Install(id.to_string()));
    match st {
        Status::Install => primary("Install", m).el(),
        Status::Update => primary("Update", m).el(),
        Status::Installed => label("Installed", BODY.color(INK_2)).el(),
        Status::Newer => label("Needs newer Rosie", CAPTION).el(),
    }
}

fn job_strip(app: &App) -> Option<E> {
    let j = app.apps.job.as_ref()?;
    let done = j.done.load(Ordering::Relaxed);
    let verb = if j.kind == JobKind::Update { "Updating" } else { "Installing" };
    let frac = if j.total > 0 { done as f32 / j.total as f32 } else { 0.0 };
    let more = match app.apps.queue.len() {
        0 => String::new(),
        n => format!(" ({n} more)"),
    };
    let phase = if j.total > 0 && done >= j.total { format!("{verb} {}\u{2026}{more}", j.name) } else { format!("Downloading {}\u{2026}{more}", j.name) };
    Some(
        column(vec![label(phase, BODY).lines(1).el(), gap(S as u32), progress(frac).label(format!("{} / {}", human(done), human(j.total))).el()])
            .padding((M, MARGIN, M, MARGIN))
            .el(),
    )
}

fn error_strip(app: &App) -> Option<E> {
    app.apps.job_error.as_ref().map(|e| note(e.clone(), BODY.color(INK)))
}

fn store_view(app: &mut App) -> E {
    let hdr = header("App Store").back(AppMsg::Back).action(Icon::Refresh, AppMsg::Apps(Msg::StoreRefresh)).el();
    let mut top = column(vec![hdr]);
    if let Some(j) = job_strip(app) {
        top = top.push(j);
    }
    if let Some(e) = error_strip(app) {
        top = top.push(e);
    }
    if let Some(u) = update_all_strip(app) {
        top = top.push(u);
    }
    let content: E = match &app.apps.store {
        Load::Idle | Load::Loading => centered_message("Loading the store\u{2026}", "", None),
        Load::NoWifi => centered_message("Connect to Wi-Fi first", "The store needs a network connection.", Some(primary("Wi-Fi settings", AppMsg::Apps(Msg::OpenWifi)).icon(Icon::Wifi).el())),
        Load::Empty => centered_message("The store is empty for now", "No apps have been published yet. Check back later.", Some(secondary("Try again", AppMsg::Apps(Msg::StoreRefresh)).el())),
        Load::Failed(e) => centered_message("The store is not available", e, Some(secondary("Try again", AppMsg::Apps(Msg::StoreRefresh)).el())),
        Load::Ready(ix) if ix.apps.is_empty() => centered_message("The store is empty for now", "No apps have been published yet. Check back later.", None),
        Load::Ready(ix) => {
            let entries: Vec<IndexEntry> = ix.apps.clone();
            let mut list = crate::screens::paged_list(app);
            let last = entries.len();
            for (k, e) in entries.iter().enumerate() {
                let g = app.apps.entry_icon(e, 72);
                let st = status_of(app, e);
                let mut r = list_row(&e.name)
                    .title_style(BOOK_TITLE)
                    .subtitle(format!("v{} \u{b7} {}", e.version, e.description))
                    .leading(icon_el(g, 72))
                    .trailing(Trailing::El(status_button(st, &e.id)))
                    .on_tap(AppMsg::Apps(Msg::Open(Page::StoreApp(e.id.clone()))));
                if k + 1 == last {
                    r = r.no_divider();
                }
                list = list.item(r.el());
            }
            list.el()
        }
    };
    let body = column(vec![top.el()]).flex(1, content);
    frame(app, body.el(), None, false)
}

fn store_app_view(app: &mut App, id: &str) -> E {
    let Some(e) = app.apps.entry(id).cloned() else {
        let body = column(vec![header("App").back(AppMsg::Back).el()]).flex(1, centered_message("Not in the store", "Go back and refresh the list.", None));
        return frame(app, body.el(), None, false);
    };
    let g = app.apps.entry_icon(&e, ICON_PX);
    let st = status_of(app, &e);
    let perms = if e.permissions.is_empty() { "None".to_string() } else { e.permissions.iter().map(|p| permission_text(p)).collect::<Vec<_>>().join(", ") };
    let top = row(vec![icon_el(g, ICON_PX), column(vec![label(&e.name, HEADLINE).lines(2).el(), label(format!("Version {}", e.version), BODY.color(INK_2)).el()]).gap(XS).el()]).gap(L).cross(Cross::Center);
    let mut col = column(vec![padding((M, MARGIN, L, MARGIN), top.el()).el()]);
    if !e.description.is_empty() {
        col = col.push(note(&e.description, BODY));
        col = col.push(gap(M as u32));
    }
    col = col.push(kv("Author", if e.author.is_empty() { "Unknown" } else { &e.author })).push(kv("Permissions", &perms)).push(kv("Download", &human(e.size)));
    if e.min_rosie != "0.0.0" {
        col = col.push(kv("Needs Rosie", &e.min_rosie));
    }
    let busy_here = app.apps.job.as_ref().is_some_and(|j| j.id == e.id);
    let mut body = column(vec![header(&e.name).back(AppMsg::Back).el()]).flex(1, col.el());
    if let Some(j) = job_strip(app) {
        body = body.push(j);
    }
    if let Some(er) = error_strip(app) {
        body = body.push(er);
    }
    let action: E = if busy_here || app.apps.job.is_some() && st != Status::Installed {
        label(if busy_here { "" } else { "Another install is running." }, BODY.color(INK_2)).el()
    } else {
        match st {
            Status::Install => primary("Install", AppMsg::Apps(Msg::Install(e.id.clone()))).icon(Icon::Download).el(),
            Status::Update => primary("Update", AppMsg::Apps(Msg::Install(e.id.clone()))).icon(Icon::Download).el(),
            Status::Installed => row(vec![
                primary("Open", AppMsg::Apps(Msg::Launch(e.id.clone()))).el(),
                secondary("Remove", AppMsg::Apps(Msg::AskRemove(e.id.clone()))).icon(Icon::Trash).el(),
            ])
            .gap(M)
            .el(),
            Status::Newer => label(format!("Needs Rosie {} or newer.", e.min_rosie), BODY.color(INK_2)).el(),
        }
    };
    body = body.push(padding((0, MARGIN, L, MARGIN), action).el());
    frame(app, body.el(), None, false)
}

// ---------------------------------------------------------------- pictures

/// PNGs of this feature's screens for `rosie --sim`.
pub fn sim_shots(app: &mut App, p: &mut Platform, state: &SimHandle, out: &Path) -> io::Result<()> {
    shots::run(app, p, state, out)
}
