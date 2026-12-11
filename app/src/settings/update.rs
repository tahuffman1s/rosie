//! Settings, System update: look for a newer eros release, show its notes, download and
//! install it (written to the inactive slot by `eros-update`), restart into it, and confirm
//! the new system after it boots. All network and process work runs on a background thread
//! (one job at a time) that sends [`Ev`] messages; `tick` applies them on the UI thread.
//!
//! The same page also updates Rosie itself, independently of the system: one "Check for
//! updates" asks both (the system release, and the signed Rosie package through the launcher
//! `rosie-launch`); a failure of one never hides the result of the other. A Rosie package is
//! installed by the launcher and takes effect when Rosie restarts.
//!
//! Prefs (`<data>/settings.txt`): `update.auto` (default on), `update.last_check` (unix time
//! of the last successful check), `update.available` (newest system version seen, drives the
//! badge), `update.rosie_available` (newest Rosie version seen, "" if none).
//! Downloads go to `<books>/eros/update` (eros: `/mnt/ext1/eros/update`), a Rosie package to
//! `update/rosie` below it; a cancelled or interrupted download keeps its `.part` file and
//! resumes.
use super::parts::*;
use super::{Msg as SMsg, Page, E};
use crate::app::{App, Msg as AppMsg, Screen};
use rosie_markdown::MarkdownView;
use rosie_platform::{BatteryState, LocalTime, Platform, WifiState};
use rosie_ui::refresh::Change;
use rosie_ui::theme::*;
use rosie_ui::widget::*;
use rosie_ui::Rect;
use rosie_ui::canvas::Canvas;
use rosie_update::launch::{self, LaunchStatus};
use rosie_update::rosiepkg::{self, CheckOutcome as RosieCheck, Signed};
use rosie_update::system::{self as sys, BootPlan, CheckOutcome, Downloaded, FetchedManifest, InstallEvent, SystemError, SystemRelease, UpdateManifest};
use std::cell::RefCell;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(test)]
#[path = "update_tests.rs"]
mod tests;

pub const PREF_AUTO: &str = "update.auto";
pub const PREF_LAST: &str = "update.last_check";
pub const PREF_AVAILABLE: &str = "update.available";
/// What the last check found about the kernel of the available release, decided the same way
/// for automatic and manual checks (`eros-update boot-status`): "" none, "kernel", "migration".
pub const PREF_AVAILABLE_BOOT: &str = "update.available_boot";
/// The newest Rosie version a check found (compatible with this system); "" when none.
pub const PREF_ROSIE_AVAILABLE: &str = "update.rosie_available";
/// The environment variable that points the check at another API (tests, mirrors).
pub const API_ENV: &str = "ROSIE_EROS_API_BASE";
/// Wait this long after starting before telling the boot loader the new system works.
pub const CONFIRM_DELAY: Duration = Duration::from_secs(30);
/// A failed automatic check is tried again no sooner than this.
const AUTO_RETRY: Duration = Duration::from_secs(15 * 60);
/// Height of the release notes area.
/// Below this charge a boot loader update is not started (unless charging).
const MIN_BATTERY: u8 = 25;

// ---------------------------------------------------------------- backend

/// Everything that touches the network or the system, so tests can replace it.
pub trait Backend: Send + Sync {
    fn running_version(&self) -> Option<String>;
    fn check(&self, current: Option<&str>) -> sys::Result<CheckOutcome>;
    fn fetch_manifest(&self, release: &SystemRelease, staging: &Path) -> sys::Result<FetchedManifest>;
    /// Asks the device whether the release's boot package must be installed. `None`: the
    /// updater on this device cannot say (old `eros-update`); use the manifest's `boot.changed`.
    fn boot_plan(&self, fetched: &FetchedManifest) -> sys::Result<Option<BootPlan>>;
    /// `want_boot`: also download the boot package.
    fn download(&self, m: &UpdateManifest, want_boot: bool, staging: &Path, progress: &mut dyn FnMut(u64, u64), cancel: &AtomicBool) -> sys::Result<Downloaded>;
    fn install(&self, fetched: &FetchedManifest, dl: &Downloaded, events: &mut dyn FnMut(InstallEvent)) -> sys::Result<()>;
    /// Marks the running system good when it is a trial boot; whether it did.
    fn confirm_good(&self) -> sys::Result<bool>;
    fn reboot(&self) -> sys::Result<()>;

    // ---- Rosie itself (through the launcher)
    /// The version of the running Rosie when it is an installed package; `None`: the built-in one.
    fn rosie_running(&self) -> Option<String>;
    /// `rosie-launch status`; `Err(Unsupported)`: this system has no launcher.
    fn launch_status(&self) -> sys::Result<LaunchStatus>;
    /// Is a newer Rosie published than `running`, and does it work with `interface`?
    fn rosie_check(&self, running: &str, interface: u32) -> sys::Result<RosieCheck>;
    fn rosie_download(&self, s: &Signed, staging: &Path, progress: &mut dyn FnMut(u64, u64)) -> sys::Result<rosiepkg::Downloaded>;
    fn rosie_install(&self, d: &rosiepkg::Downloaded, events: &mut dyn FnMut(InstallEvent)) -> sys::Result<()>;
    fn clear_notice(&self) -> sys::Result<()>;
    /// Leave Rosie so that the launcher starts the installed version. The real one tells the
    /// launcher and exits the process (it does not return); a fake just records the call.
    fn restart_rosie(&self);
}

/// The Rosie version this process is: the installed package, else the built-in one.
fn running_rosie_text() -> String {
    launch::running_version().map(|v| v.to_string()).unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

/// The real thing: GitHub releases, `eros-update`, `eros-bootctl`.
pub struct Real {
    pub api_base: String,
}

impl Backend for Real {
    fn running_version(&self) -> Option<String> {
        sys::running_version(Path::new("/")).map(|v| v.to_string())
    }
    fn check(&self, current: Option<&str>) -> sys::Result<CheckOutcome> {
        let cur = current.and_then(sys::parse_version);
        sys::check(&self.api_base, cur.as_ref())
    }
    fn fetch_manifest(&self, r: &SystemRelease, staging: &Path) -> sys::Result<FetchedManifest> {
        sys::fetch_manifest(r, staging, &running_rosie_text(), rosie_update::RELEASE_PUBLIC_KEY)
    }
    fn boot_plan(&self, f: &FetchedManifest) -> sys::Result<Option<BootPlan>> {
        sys::boot_status(Path::new(sys::EROS_UPDATE_BIN), &f.manifest_path, &f.sig_path)
    }
    fn download(&self, m: &UpdateManifest, want_boot: bool, staging: &Path, progress: &mut dyn FnMut(u64, u64), cancel: &AtomicBool) -> sys::Result<Downloaded> {
        sys::download_image(m, want_boot, staging, progress, cancel)
    }
    fn install(&self, f: &FetchedManifest, dl: &Downloaded, events: &mut dyn FnMut(InstallEvent)) -> sys::Result<()> {
        sys::install(Path::new(sys::EROS_UPDATE_BIN), &f.manifest_path, &f.sig_path, &dl.image, dl.boot.as_deref(), events)
    }
    fn confirm_good(&self) -> sys::Result<bool> {
        sys::confirm_boot_good(Path::new(sys::BOOTCTL_BIN))
    }
    fn reboot(&self) -> sys::Result<()> {
        sys::reboot(Path::new(sys::BOOTCTL_BIN))
    }
    fn rosie_running(&self) -> Option<String> {
        launch::running_version().map(|v| v.to_string())
    }
    fn launch_status(&self) -> sys::Result<LaunchStatus> {
        launch::status(Path::new(launch::LAUNCH_BIN))
    }
    fn rosie_check(&self, running: &str, interface: u32) -> sys::Result<RosieCheck> {
        let v = sys::parse_version(running).ok_or_else(|| SystemError::Manifest(format!("bad Rosie version {running}")))?;
        rosiepkg::check(&rosiepkg::default_base(), &v, interface)
    }
    fn rosie_download(&self, s: &Signed, staging: &Path, progress: &mut dyn FnMut(u64, u64)) -> sys::Result<rosiepkg::Downloaded> {
        rosiepkg::download(&s.manifest, &s.manifest_bytes, &s.sig_bytes, staging, progress)
    }
    fn rosie_install(&self, d: &rosiepkg::Downloaded, events: &mut dyn FnMut(InstallEvent)) -> sys::Result<()> {
        launch::install(Path::new(launch::LAUNCH_BIN), &d.manifest, &d.sig, &d.binary, events)
    }
    fn clear_notice(&self) -> sys::Result<()> {
        launch::clear_notice(Path::new(launch::LAUNCH_BIN))
    }
    fn restart_rosie(&self) {
        crate::idle::announce_restart();
        std::process::exit(0);
    }
}

/// The simulator without `ROSIE_EROS_API_BASE`: no network, nothing to install.
pub struct NoNetwork;

impl Backend for NoNetwork {
    fn running_version(&self) -> Option<String> {
        None
    }
    fn check(&self, _: Option<&str>) -> sys::Result<CheckOutcome> {
        Err(SystemError::Offline)
    }
    fn fetch_manifest(&self, _: &SystemRelease, _: &Path) -> sys::Result<FetchedManifest> {
        Err(SystemError::Offline)
    }
    fn boot_plan(&self, _: &FetchedManifest) -> sys::Result<Option<BootPlan>> {
        Ok(None)
    }
    fn download(&self, _: &UpdateManifest, _: bool, _: &Path, _: &mut dyn FnMut(u64, u64), _: &AtomicBool) -> sys::Result<Downloaded> {
        Err(SystemError::Offline)
    }
    fn install(&self, _: &FetchedManifest, _: &Downloaded, _: &mut dyn FnMut(InstallEvent)) -> sys::Result<()> {
        Err(SystemError::Install("no system to update in the simulator".into()))
    }
    fn confirm_good(&self) -> sys::Result<bool> {
        Ok(false)
    }
    fn reboot(&self) -> sys::Result<()> {
        Err(SystemError::Boot("cannot restart the simulator".into()))
    }
    fn rosie_running(&self) -> Option<String> {
        None
    }
    fn launch_status(&self) -> sys::Result<LaunchStatus> {
        Ok(LaunchStatus { interface: launch::INTERFACE_MAX, ..Default::default() })
    }
    fn rosie_check(&self, _: &str, _: u32) -> sys::Result<RosieCheck> {
        Err(SystemError::Offline)
    }
    fn rosie_download(&self, _: &Signed, _: &Path, _: &mut dyn FnMut(u64, u64)) -> sys::Result<rosiepkg::Downloaded> {
        Err(SystemError::Offline)
    }
    fn rosie_install(&self, _: &rosiepkg::Downloaded, _: &mut dyn FnMut(InstallEvent)) -> sys::Result<()> {
        Err(SystemError::Install("no launcher in the simulator".into()))
    }
    fn clear_notice(&self) -> sys::Result<()> {
        Ok(())
    }
    fn restart_rosie(&self) {}
}

// ---------------------------------------------------------------- model

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Retry {
    Check,
    Install,
    Restart,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Idle,
    Checking,
    UpToDate,
    Failed { msg: String, retry: Retry },
    /// A newer release with its notes (and the manifest).
    Available,
    /// The release replaces the boot loader too: ask once more.
    BootConfirm,
    Downloading { done: u64, total: u64 },
    Verifying,
    Installing(u8),
    Done,
    /// A check found a newer Rosie (and maybe a system release): both are listed with their buttons.
    Summary,
}

/// What the page is updating now (texts of the progress and done pages).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    System,
    Rosie,
}

/// What the last check said about the system.
#[derive(Clone, Debug, PartialEq)]
pub enum SysRes {
    Unchecked,
    UpToDate,
    /// Newer release; `Model::release` has it.
    Available,
    Failed(String),
}

/// What the last check said about Rosie.
#[derive(Clone, Debug, PartialEq)]
pub enum RosieRes {
    Unchecked,
    /// The system has no launcher: Rosie updates are not available.
    NoLauncher,
    UpToDate,
    Available(Box<Signed>),
    /// A newer Rosie exists but needs a newer system.
    Incompatible(String),
    Failed(String),
}

impl Phase {
    pub fn busy(&self) -> bool {
        matches!(self, Phase::Checking | Phase::Downloading { .. } | Phase::Verifying | Phase::Installing(_))
    }
}

/// The system half of a check.
pub enum SysOut {
    UpToDate,
    /// `plan`: what the device said about the boot package (None: not asked or old updater).
    Found { release: Box<SystemRelease>, fetched: Option<Box<FetchedManifest>>, plan: Option<BootPlan> },
    Err(SystemError),
}

/// The Rosie half of a check.
pub enum RosieOut {
    NoLauncher,
    UpToDate,
    Available(Box<Signed>),
    Incompatible(String),
    Err(SystemError),
}

/// What the worker tells the UI.
pub enum Ev {
    /// Both halves of a check.
    Checked { sys: SysOut, rosie: RosieOut },
    Dl(u64, u64),
    Verifying,
    Inst(u8),
    /// A step of `eros-update install` began (its name, e.g. `boot-write`).
    Stage(String),
    Done,
    Cancelled,
    Err(SystemError),
}

impl Ev {
    fn last(&self) -> bool {
        matches!(self, Ev::Checked { .. } | Ev::Done | Ev::Cancelled | Ev::Err(_))
    }
}

struct Job {
    auto: bool,
    rx: Receiver<Ev>,
    cancel: Arc<AtomicBool>,
}

pub struct Model {
    pub backend: Arc<dyn Backend>,
    pub staging: PathBuf,
    /// Where a Rosie package is downloaded (`<staging>/rosie`); emptied after a successful install.
    pub rosie_staging: PathBuf,
    /// Screen width, for laying out the notes before drawing.
    width: u32,
    pub current: Option<String>,
    pub phase: Phase,
    pub release: Option<SystemRelease>,
    pub fetched: Option<FetchedManifest>,
    /// The device's answer on the boot package; `None` falls back to `boot.changed`.
    pub plan: Option<BootPlan>,
    /// What the install is doing now (from the last known stage).
    pub stage_text: Option<&'static str>,
    md: Option<Rc<RefCell<MarkdownView>>>,
    /// A line under the buttons (a paused download).
    pub notice: Option<String>,
    /// The installed Rosie package's version; `None`: the built-in Rosie.
    pub rosie_running: Option<String>,
    pub sys_res: SysRes,
    pub rosie_res: RosieRes,
    pub target: Target,
    /// The launcher's last fallback event, shown once (then cleared in the launcher).
    pub rosie_notice: Option<String>,
    status_rx: Option<Receiver<Option<String>>>,
    pub resuming: bool,
    pub battery: Option<BatteryState>,
    job: Option<Job>,
    last_draw: Option<(Instant, u8)>,
    last_attempt: Option<Instant>,
    confirm_started: bool,
}

impl Model {
    pub fn new(p: &Platform) -> Model {
        let paths = p.system.paths();
        let sim = p.name == "sim";
        let backend: Arc<dyn Backend> = match std::env::var(API_ENV) {
            Ok(b) if !b.is_empty() => Arc::new(Real { api_base: b }),
            _ if sim => Arc::new(NoNetwork),
            _ => Arc::new(Real { api_base: sys::DEFAULT_API_BASE.to_string() }),
        };
        let staging = paths.data.parent().map(|d| d.to_path_buf()).unwrap_or_else(|| paths.data.clone()).join("update");
        Model::with_backend(backend, staging, p.display.size().0)
    }

    pub fn with_backend(backend: Arc<dyn Backend>, staging: PathBuf, width: u32) -> Model {
        let current = backend.running_version();
        let rosie_running = backend.rosie_running();
        Model {
            backend,
            rosie_staging: staging.join("rosie"),
            staging,
            width,
            current,
            phase: Phase::Idle,
            release: None,
            fetched: None,
            plan: None,
            stage_text: None,
            md: None,
            notice: None,
            rosie_running,
            sys_res: SysRes::Unchecked,
            rosie_res: RosieRes::Unchecked,
            target: Target::System,
            rosie_notice: None,
            status_rx: None,
            resuming: false,
            battery: None,
            job: None,
            last_draw: None,
            last_attempt: None,
            confirm_started: false,
        }
    }

    fn version_text(&self) -> String {
        self.current.clone().unwrap_or_else(|| "unknown".into())
    }

    /// The version being updated to (by the current target).
    fn new_version(&self) -> String {
        match (&self.target, &self.rosie_res) {
            (Target::Rosie, RosieRes::Available(s)) => s.manifest.version.clone(),
            _ => self.release.as_ref().map(|r| r.version.to_string()).unwrap_or_default(),
        }
    }

    /// The version of the fetched system release.
    fn new_version_of_release(&self) -> String {
        self.release.as_ref().map(|r| r.version.to_string()).unwrap_or_default()
    }

    fn product(&self) -> &'static str {
        match self.target {
            Target::System => "eros",
            Target::Rosie => "Rosie",
        }
    }

    fn page_title(&self) -> &'static str {
        match self.target {
            Target::System => "System update",
            Target::Rosie => "Rosie update",
        }
    }

    /// The Rosie version that is running now.
    pub fn rosie_version(&self) -> String {
        self.rosie_running.clone().unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
    }

    /// Whether the boot package (kernel) is installed too: the device's answer when there
    /// is one, else what the release changed since the previous release.
    fn boot_changed(&self) -> bool {
        boot_needed(self.fetched.as_ref(), self.plan.as_ref())
    }

    /// This install is the one-time switch to the A/B boot layout.
    fn migration(&self) -> bool {
        self.plan.as_ref().is_some_and(|p| p.needed && p.migration)
    }

    /// Bytes to download: the system image, plus the boot package when it changed.
    fn download_size(&self) -> Option<u64> {
        if let Some(f) = &self.fetched {
            let m = &f.manifest;
            return Some(m.system.size + m.boot.as_ref().filter(|_| self.boot_changed()).map_or(0, |b| b.size));
        }
        let r = self.release.as_ref()?;
        r.assets.iter().find(|a| a.name.contains("system") && a.size > 0).map(|a| a.size)
    }

    fn set_release(&mut self, r: SystemRelease, f: Option<FetchedManifest>, plan: Option<BootPlan>) {
        self.plan = plan;
        let notes = f.as_ref().map(|f| f.manifest.notes_md.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| r.notes_md.clone());
        let notes = if notes.trim().is_empty() { "No release notes.".to_string() } else { notes };
        self.md = Some(Rc::new(RefCell::new(MarkdownView::new(&notes))));
        self.release = Some(r);
        self.fetched = f;
    }

    /// Opening the page: forget a stale result, re-read the running version.
    pub fn on_open(&mut self) {
        self.current = self.backend.running_version();
        self.rosie_running = self.backend.rosie_running();
        if self.job.is_none() && matches!(self.phase, Phase::UpToDate | Phase::Failed { .. } | Phase::Summary) {
            self.phase = Phase::Idle;
            self.sys_res = SysRes::Unchecked;
            self.rosie_res = RosieRes::Unchecked;
        }
        self.notice = None;
        self.rosie_notice = None;
        self.start_status();
    }

    /// Ask the launcher for a fallback notice, off the UI thread.
    fn start_status(&mut self) {
        if self.status_rx.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let be = self.backend.clone();
        std::thread::spawn(move || {
            let _ = tx.send(be.launch_status().ok().and_then(|s| s.notice));
        });
        self.status_rx = Some(rx);
    }

    pub fn wants_tick(&self) -> bool {
        self.job.is_some() || self.status_rx.is_some()
    }
}

/// Whether an install of the fetched release includes the boot package (kernel): the device's
/// answer (`boot-status`) when there is one, else the manifest's `boot.changed` (older updater).
/// The one rule for manual and automatic checks.
pub fn boot_needed(fetched: Option<&FetchedManifest>, plan: Option<&BootPlan>) -> bool {
    match plan {
        Some(p) => p.needed,
        None => fetched.and_then(|f| f.manifest.boot.as_ref()).is_some_and(|b| b.changed),
    }
}

/// The value stored in `PREF_AVAILABLE_BOOT` for a check result.
fn boot_pref(fetched: Option<&FetchedManifest>, plan: Option<&BootPlan>) -> &'static str {
    if !boot_needed(fetched, plan) {
        ""
    } else if plan.is_some_and(|p| p.migration) {
        "migration"
    } else {
        "kernel"
    }
}

/// Is a newer system known (prefs) than the one running?
pub fn system_badge(app: &App) -> bool {
    let Some(avail) = app.prefs.str(PREF_AVAILABLE).and_then(sys::parse_version) else { return false };
    match app.settings.upd.current.as_deref().and_then(sys::parse_version) {
        Some(cur) => avail > cur,
        None => true,
    }
}

/// Is a newer Rosie known (prefs) than the one running?
pub fn rosie_badge(app: &App) -> bool {
    let known = app.prefs.str(PREF_ROSIE_AVAILABLE).and_then(sys::parse_version);
    let running = sys::parse_version(&app.settings.upd.rosie_version());
    match (known, running) {
        (Some(k), Some(r)) => k > r,
        _ => false,
    }
}

/// Is a newer system or Rosie known? Drives the badge in Settings.
pub fn badge(app: &App) -> bool {
    system_badge(app) || rosie_badge(app)
}

/// The Settings row's value: names what is available.
pub fn row_value(app: &App) -> Option<String> {
    if !badge(app) {
        return None;
    }
    match (system_badge(app), rosie_badge(app)) {
        (true, true) => Some("New + Rosie".to_string()),
        (true, false) => Some("New".to_string()),
        (false, true) => Some("New Rosie".to_string()),
        _ => None,
    }
}

/// The launcher's fallback notice (`0.3.0 abandoned: crashed at start; running 0.2.0`) as a sentence.
pub fn notice_text(n: &str) -> String {
    let n = n.trim();
    if let Some((ver, rest)) = n.split_once(" abandoned: ") {
        if let Some((why, running)) = rest.rsplit_once("; running ") {
            return format!("Rosie {ver} did not start properly ({why}) and was set aside; running {running}.");
        }
    }
    format!("Rosie: {n}")
}

// ---------------------------------------------------------------- messages

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Check,
    Install,
    /// "Install anyway" on the boot loader warning.
    ConfirmBoot,
    /// Back from the boot loader warning to the notes.
    DeclineBoot,
    CancelDownload,
    Retry,
    ToggleAuto,
    Restart,
    Later,
    /// From the results list: open the system release (notes, then install).
    ShowSystem,
    /// "Update Rosie": download, verify and install the package through the launcher.
    InstallRosie,
    /// "Restart Rosie now": leave so that the launcher starts the installed version.
    RestartRosie,
}

fn m(x: Msg) -> AppMsg {
    set(SMsg::Update(x))
}

fn spawn<F: FnOnce(Sender<Ev>, Arc<AtomicBool>) + Send + 'static>(model: &mut Model, auto: bool, f: F) {
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let c2 = cancel.clone();
    std::thread::spawn(move || f(tx, c2));
    model.job = Some(Job { auto, rx, cancel });
}

fn start_check(app: &mut App, auto: bool) {
    let u = &mut app.settings.upd;
    if u.job.is_some() {
        return;
    }
    let be = u.backend.clone();
    let staging = u.staging.clone();
    let cur = u.current.clone();
    let running = u.rosie_version();
    u.last_attempt = Some(Instant::now());
    if !auto {
        u.phase = Phase::Checking;
        u.notice = None;
        u.sys_res = SysRes::Unchecked;
        u.rosie_res = RosieRes::Unchecked;
    }
    spawn(u, auto, move |tx, _| {
        let sys = check_system(&*be, cur.as_deref(), &staging);
        let rosie = check_rosie(&*be, &running);
        let _ = tx.send(Ev::Checked { sys, rosie });
    });
}

/// The system half. Automatic and manual checks ask the same questions: the signed manifest,
/// then the device (boot-status), so what is offered never depends on how the check started.
fn check_system(be: &dyn Backend, cur: Option<&str>, staging: &Path) -> SysOut {
    match be.check(cur) {
        Ok(CheckOutcome::UpToDate) => SysOut::UpToDate,
        Ok(CheckOutcome::Available(r)) => match be.fetch_manifest(&r, staging) {
            Ok(f) => match be.boot_plan(&f) {
                Ok(plan) => SysOut::Found { release: Box::new(r), fetched: Some(Box::new(f)), plan },
                Err(e) => SysOut::Err(e),
            },
            Err(e) => SysOut::Err(e),
        },
        Err(e) => SysOut::Err(e),
    }
}

/// The Rosie half: the launcher's interface level, then the signed package manifest.
fn check_rosie(be: &dyn Backend, running: &str) -> RosieOut {
    let st = match be.launch_status() {
        Ok(st) => st,
        Err(SystemError::Unsupported(_)) => return RosieOut::NoLauncher,
        Err(e) => return RosieOut::Err(e),
    };
    match be.rosie_check(running, st.interface) {
        Ok(RosieCheck::UpToDate) => RosieOut::UpToDate,
        Ok(RosieCheck::Available(s)) => RosieOut::Available(Box::new(s)),
        Ok(RosieCheck::Incompatible(m)) => RosieOut::Incompatible(m.version),
        Err(e) => RosieOut::Err(e),
    }
}

fn has_partial(dir: &Path) -> bool {
    std::fs::read_dir(dir).map(|d| d.flatten().any(|e| e.path().extension().is_some_and(|x| x == "part"))).unwrap_or(false)
}

fn start_pipeline(app: &mut App) {
    let u = &mut app.settings.upd;
    let Some(f) = u.fetched.clone() else { return };
    if u.job.is_some() {
        return;
    }
    u.target = Target::System;
    u.resuming = has_partial(&u.staging);
    u.notice = None;
    u.last_draw = None;
    u.stage_text = None;
    let want_boot = u.boot_changed();
    let total = f.manifest.system.size + f.manifest.boot.as_ref().filter(|_| want_boot).map_or(0, |b| b.size);
    u.phase = Phase::Downloading { done: 0, total };
    let (be, staging) = (u.backend.clone(), u.staging.clone());
    spawn(u, false, move |tx, cancel| {
        let mut last = Instant::now() - Duration::from_secs(1);
        let tx2 = tx.clone();
        let mut prog = move |d: u64, t: u64| {
            if d >= t || last.elapsed() >= Duration::from_millis(150) {
                last = Instant::now();
                let _ = tx2.send(Ev::Dl(d, t));
            }
        };
        let dl = match be.download(&f.manifest, want_boot, &staging, &mut prog, &cancel) {
            Ok(d) => d,
            Err(SystemError::Cancelled) => return drop(tx.send(Ev::Cancelled)),
            Err(e) => return drop(tx.send(Ev::Err(e))),
        };
        let _ = tx.send(Ev::Verifying);
        let tx3 = tx.clone();
        let r = be.install(&f, &dl, &mut |e| {
            let _ = tx3.send(match e {
                InstallEvent::Progress(n) => Ev::Inst(n),
                InstallEvent::Stage(s) => Ev::Stage(s),
            });
        });
        let _ = tx.send(match r {
            Ok(()) => Ev::Done,
            Err(e) => Ev::Err(e),
        });
    });
}

/// Download, verify and install the Rosie package the last check found. On success the
/// staging directory is emptied; the new Rosie runs after a restart.
fn start_rosie_pipeline(app: &mut App) {
    let u = &mut app.settings.upd;
    let RosieRes::Available(signed) = &u.rosie_res else { return };
    let signed = (**signed).clone();
    if u.job.is_some() {
        return;
    }
    u.target = Target::Rosie;
    u.resuming = has_partial(&u.rosie_staging);
    u.notice = None;
    u.last_draw = None;
    u.stage_text = None;
    u.phase = Phase::Downloading { done: 0, total: signed.manifest.gz_size };
    let (be, staging) = (u.backend.clone(), u.rosie_staging.clone());
    spawn(u, false, move |tx, _| {
        let mut last = Instant::now() - Duration::from_secs(1);
        let tx2 = tx.clone();
        let mut prog = move |d: u64, t: u64| {
            if d >= t || last.elapsed() >= Duration::from_millis(150) {
                last = Instant::now();
                let _ = tx2.send(Ev::Dl(d, t));
            }
        };
        let dl = match be.rosie_download(&signed, &staging, &mut prog) {
            Ok(d) => d,
            Err(e) => return drop(tx.send(Ev::Err(e))),
        };
        let _ = tx.send(Ev::Verifying);
        let tx3 = tx.clone();
        let r = be.rosie_install(&dl, &mut |e| {
            let _ = tx3.send(match e {
                InstallEvent::Progress(n) => Ev::Inst(n),
                InstallEvent::Stage(s) => Ev::Stage(s),
            });
        });
        let _ = tx.send(match r {
            Ok(()) => {
                let _ = std::fs::remove_dir_all(&staging);
                Ev::Done
            }
            Err(e) => Ev::Err(e),
        });
    });
}

/// Tell the boot loader the new system works, once per boot, `delay` from now, on its own
/// thread. The result is logged and returned (for tests).
pub fn spawn_boot_confirm(be: Arc<dyn Backend>, delay: Duration) -> Receiver<sys::Result<bool>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        std::thread::sleep(delay);
        let r = be.confirm_good();
        match &r {
            Ok(true) => eprintln!("rosie: update: trial boot confirmed good"),
            Ok(false) => {}
            Err(e) => eprintln!("rosie: update: could not confirm the boot: {e}"),
        }
        let _ = tx.send(r);
    });
    rx
}

/// Starts the confirmation if it has not started in this run.
pub fn confirm_once(model: &mut Model, delay: Duration) -> Option<Receiver<sys::Result<bool>>> {
    if model.confirm_started {
        return None;
    }
    model.confirm_started = true;
    Some(spawn_boot_confirm(model.backend.clone(), delay))
}

/// Once at start-up, before the first screen: the trial boot is confirmed a little later.
pub fn start(app: &mut App, p: &mut Platform) {
    if p.name != "sim" {
        let _ = confirm_once(&mut app.settings.upd, CONFIRM_DELAY);
    }
}

// ---------------------------------------------------------------- update

pub fn update(app: &mut App, p: &mut Platform, msg: Msg) -> io::Result<Change> {
    let u = &mut app.settings.upd;
    match msg {
        Msg::Check => {
            if !u.phase.busy() {
                start_check(app, false);
            }
            Ok(Change::Content)
        }
        Msg::Retry => {
            let Phase::Failed { retry, .. } = u.phase.clone() else { return Ok(Change::Content) };
            match retry {
                Retry::Check => start_check(app, false),
                Retry::Install => {
                    if u.target == Target::Rosie {
                        if matches!(u.rosie_res, RosieRes::Available(_)) {
                            start_rosie_pipeline(app);
                        } else {
                            start_check(app, false);
                        }
                    } else if u.fetched.is_some() {
                        start_pipeline(app);
                    } else {
                        start_check(app, false);
                    }
                }
                Retry::Restart => return update(app, p, Msg::Restart),
            }
            Ok(Change::Content)
        }
        Msg::Install => {
            if u.phase != Phase::Available || u.fetched.is_none() {
                return Ok(Change::Content);
            }
            if u.boot_changed() {
                u.battery = p.battery.as_ref().and_then(|b| b.state());
                u.phase = Phase::BootConfirm;
            } else {
                start_pipeline(app);
            }
            Ok(Change::Content)
        }
        Msg::ConfirmBoot => {
            if u.phase == Phase::BootConfirm && !battery_blocks(u.battery) {
                start_pipeline(app);
            }
            Ok(Change::Content)
        }
        Msg::DeclineBoot => {
            if u.phase == Phase::BootConfirm {
                u.phase = Phase::Available;
            }
            Ok(Change::Content)
        }
        Msg::CancelDownload => {
            if let (Phase::Downloading { .. }, Some(j)) = (&u.phase, &u.job) {
                j.cancel.store(true, Ordering::Relaxed);
            }
            Ok(Change::Content)
        }
        Msg::ToggleAuto => {
            let on = !app.prefs.bool(PREF_AUTO, true);
            app.prefs.set(PREF_AUTO, on);
            Ok(Change::Content)
        }
        Msg::Restart => {
            match u.backend.reboot() {
                Ok(()) => {}
                Err(e) => {
                    let now = p.clock.unix();
                    u.phase = Phase::Failed { msg: friendly(&e, now, &|t| time_text(p, t)), retry: Retry::Restart };
                }
            }
            Ok(Change::Content)
        }
        Msg::Later => Ok(app.update(AppMsg::Back)),
        Msg::ShowSystem => {
            if u.phase == Phase::Summary && u.release.is_some() && u.sys_res == SysRes::Available {
                u.target = Target::System;
                u.phase = Phase::Available;
                app.page = 0;
            }
            Ok(Change::Content)
        }
        Msg::InstallRosie => {
            if u.phase == Phase::Summary && matches!(u.rosie_res, RosieRes::Available(_)) {
                start_rosie_pipeline(app);
            }
            Ok(Change::Content)
        }
        Msg::RestartRosie => {
            if u.phase == Phase::Done && u.target == Target::Rosie {
                u.backend.restart_rosie();
            }
            Ok(Change::Content)
        }
    }
}

fn battery_blocks(b: Option<BatteryState>) -> bool {
    b.is_some_and(|b| b.percent < MIN_BATTERY && !b.charging)
}

fn time_text(p: &Platform, unix: i64) -> String {
    LocalTime::from_unix(unix, p.clock.utc_offset()).clock_text(p.clock.hour24())
}

/// Whether an automatic check is due now.
pub fn auto_due(app: &App, now: i64, on_wifi: bool) -> bool {
    let u = &app.settings.upd;
    // An unset clock (before 2023) would make "daily" meaningless.
    if u.job.is_some() || now < 1_700_000_000 || u.phase.busy() {
        return false;
    }
    if u.last_attempt.is_some_and(|t| t.elapsed() < AUTO_RETRY) {
        return false;
    }
    let last = app.prefs.get_or::<u64>(PREF_LAST, 0);
    sys::should_auto_check(last, now as u64, app.prefs.bool(PREF_AUTO, true), on_wifi)
}

pub fn wants_tick(app: &App) -> bool {
    app.settings.upd.wants_tick()
}

/// Apply what the worker sent; schedule the daily check. `Some`: redraw.
pub fn tick(app: &mut App, p: &mut Platform) -> Option<Change> {
    let now = p.clock.unix();
    let mut evs = vec![];
    let mut lost = false;
    if let Some(j) = &app.settings.upd.job {
        loop {
            match j.rx.try_recv() {
                Ok(e) => {
                    let last = e.last();
                    evs.push(e);
                    if last {
                        break;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    lost = !evs.last().is_some_and(Ev::last);
                    break;
                }
            }
        }
    }
    if lost {
        evs.push(Ev::Err(SystemError::Install("the worker stopped unexpectedly".into())));
    }
    let mut change = None;
    for e in evs {
        let fmt = |t: i64| time_text(p, t);
        if let Some(c) = apply(app, e, now, &fmt) {
            change = Some(change.map_or(c, |o: Change| if o == Change::Screen { o } else { c }));
        }
    }
    let mut notice = None;
    if let Some(rx) = &app.settings.upd.status_rx {
        match rx.try_recv() {
            Ok(n) => notice = Some(n),
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => notice = Some(None),
        }
    }
    if let Some(n) = notice {
        let u = &mut app.settings.upd;
        u.status_rx = None;
        if let Some(n) = n {
            // shown with the next draw; the launcher forgets it so it is not shown again
            u.rosie_notice = Some(notice_text(&n));
            let be = u.backend.clone();
            std::thread::spawn(move || {
                if let Err(e) = be.clear_notice() {
                    eprintln!("rosie: update: could not clear the launcher notice: {e}");
                }
            });
            change = Some(Change::Content);
        }
    }
    let on_wifi = app.settings.wifi.status.as_ref().is_some_and(|s| s.state == WifiState::Connected);
    if auto_due(app, now, on_wifi) {
        start_check(app, true);
    }
    change
}

/// Progress redraws: at most once a second, and only when the percentage moved (by 2 or more).
pub fn should_redraw(last: Option<(Instant, u8)>, pct: u8) -> bool {
    match last {
        None => true,
        Some((t, l)) => pct >= l.saturating_add(2) && t.elapsed() >= Duration::from_secs(1) || pct == 100 && l < 100,
    }
}

/// One worker message. `fmt` formats a unix time as the clock shows it.
pub fn apply(app: &mut App, ev: Ev, now: i64, fmt: &dyn Fn(i64) -> String) -> Option<Change> {
    let on_screen = matches!(app.screen, Screen::Setting(Page::Update) | Screen::Root(crate::app::Tab::Settings));
    let auto = app.settings.upd.job.as_ref().is_some_and(|j| j.auto);
    if ev.last() {
        app.settings.upd.job = None;
    }
    match ev {
        Ev::Checked { sys, rosie } => {
            let ok = !matches!(sys, SysOut::Err(_)) || matches!(rosie, RosieOut::UpToDate | RosieOut::Available(_) | RosieOut::Incompatible(_));
            if ok {
                app.prefs.set(PREF_LAST, now);
            }
            match &sys {
                SysOut::UpToDate => {
                    app.prefs.remove(PREF_AVAILABLE);
                    app.prefs.remove(PREF_AVAILABLE_BOOT);
                }
                SysOut::Found { release, fetched, plan } => {
                    app.prefs.set(PREF_AVAILABLE, release.version.to_string());
                    app.prefs.set(PREF_AVAILABLE_BOOT, boot_pref(fetched.as_deref(), plan.as_ref()).to_string());
                }
                SysOut::Err(_) => {}
            }
            match &rosie {
                RosieOut::Available(s) => app.prefs.set(PREF_ROSIE_AVAILABLE, s.manifest.version.clone()),
                RosieOut::UpToDate | RosieOut::Incompatible(_) | RosieOut::NoLauncher => app.prefs.set(PREF_ROSIE_AVAILABLE, String::new()),
                RosieOut::Err(_) => {}
            }
            if !auto {
                let u = &mut app.settings.upd;
                let mut sys_failed = None;
                let mut found = false;
                u.sys_res = match sys {
                    SysOut::UpToDate => SysRes::UpToDate,
                    SysOut::Found { release, fetched, plan } => {
                        u.set_release(*release, fetched.map(|f| *f), plan);
                        found = true;
                        SysRes::Available
                    }
                    SysOut::Err(e) => {
                        let msg = friendly(&e, now, fmt);
                        sys_failed = Some(msg.clone());
                        SysRes::Failed(msg)
                    }
                };
                u.rosie_res = match rosie {
                    RosieOut::NoLauncher => RosieRes::NoLauncher,
                    RosieOut::UpToDate => RosieRes::UpToDate,
                    RosieOut::Available(s) => RosieRes::Available(s),
                    RosieOut::Incompatible(v) => RosieRes::Incompatible(v),
                    RosieOut::Err(e) => RosieRes::Failed(friendly_rosie(&e, now, fmt)),
                };
                u.target = Target::System;
                if matches!(u.rosie_res, RosieRes::Available(_)) {
                    u.phase = Phase::Summary;
                } else if found {
                    u.phase = Phase::Available;
                    app.page = 0;
                } else if let Some(msg) = sys_failed {
                    u.phase = Phase::Failed { msg, retry: Retry::Check };
                } else {
                    u.phase = Phase::UpToDate;
                }
            }
            on_screen.then_some(Change::Content)
        }
        Ev::Dl(done, total) => {
            let u = &mut app.settings.upd;
            if matches!(u.phase, Phase::Downloading { .. }) {
                u.phase = Phase::Downloading { done, total };
                let pct = pct(done, total);
                if should_redraw(u.last_draw, pct) {
                    u.last_draw = Some((Instant::now(), pct));
                    return Some(Change::Content);
                }
            }
            None
        }
        Ev::Verifying => {
            app.settings.upd.phase = Phase::Verifying;
            app.settings.upd.last_draw = None;
            Some(Change::Content)
        }
        Ev::Inst(n) => {
            let u = &mut app.settings.upd;
            u.phase = Phase::Installing(n);
            if should_redraw(u.last_draw, n) {
                u.last_draw = Some((Instant::now(), n));
                return Some(Change::Content);
            }
            None
        }
        Ev::Stage(name) => {
            let u = &mut app.settings.upd;
            let text = if u.target == Target::Rosie { rosie_stage_text(&name) } else { stage_text(&name) };
            match text {
                // Shown once the progress bar is up; the stage can come before it.
                Some(t) if u.stage_text != Some(t) => {
                    u.stage_text = Some(t);
                    matches!(u.phase, Phase::Installing(_)).then_some(Change::Content)
                }
                _ => None,
            }
        }
        Ev::Done => {
            app.settings.upd.phase = Phase::Done;
            Some(Change::Content)
        }
        Ev::Cancelled => {
            let u = &mut app.settings.upd;
            u.phase = Phase::Available;
            u.notice = Some("Download paused. What was downloaded is kept and resumes next time.".into());
            Some(Change::Content)
        }
        Ev::Err(e) => {
            let u = &mut app.settings.upd;
            let checking = u.phase == Phase::Checking;
            let retry = if checking { Retry::Check } else { Retry::Install };
            if auto {
                // Silent: try again later.
                return None;
            }
            let msg = if u.target == Target::Rosie && !checking { friendly_rosie(&e, now, fmt) } else { friendly(&e, now, fmt) };
            if checking {
                u.sys_res = SysRes::Failed(msg.clone());
            }
            u.phase = Phase::Failed { msg, retry };
            Some(Change::Content)
        }
    }
}

/// What the install is doing, from a stage name of `eros-update install`; `None` for stages
/// that keep the previous text.
pub fn stage_text(stage: &str) -> Option<&'static str> {
    Some(match stage {
        "write" => "Writing the system",
        "verify-written" => "Checking the system",
        "boot-check" => "Checking the kernel package",
        "boot-write" => "Writing the kernel",
        "boot-verify" => "Checking the kernel",
        "boot-selector" => "Installing the start-up chooser (one time)",
        "boot-activate" | "activate" => "Finishing",
        _ => return None,
    })
}

/// What the Rosie install is doing, from a stage name of `rosie-launch install`.
pub fn rosie_stage_text(stage: &str) -> Option<&'static str> {
    Some(match stage {
        "verify-signature" => "Checking the signature",
        "check" => "Checking the package",
        "copy" => "Copying Rosie",
        "verify-copy" => "Checking the copy",
        "commit" => "Installing",
        "prune" => "Cleaning up",
        _ => return None,
    })
}

fn pct(done: u64, total: u64) -> u8 {
    if total == 0 {
        0
    } else {
        (done.min(total) * 100 / total) as u8
    }
}

/// A plain sentence for an error.
pub fn friendly(e: &SystemError, now: i64, fmt: &dyn Fn(i64) -> String) -> String {
    match e {
        SystemError::Offline => "No network. Connect to Wi-Fi and try again.".into(),
        SystemError::RateLimited { reset_unix, retry_after_secs } => {
            let at = match (reset_unix, retry_after_secs) {
                (Some(r), _) => Some(*r as i64),
                (None, Some(s)) => Some(now + *s as i64),
                _ => None,
            };
            match at {
                Some(t) => format!("GitHub is limiting requests right now. Try again after {}.", fmt(t)),
                None => "GitHub is limiting requests right now. Try again later.".into(),
            }
        }
        SystemError::NoReleases => "No eros releases have been published yet.".into(),
        SystemError::MinRosie { need, have } => format!("This eros release needs Rosie {need} or newer (this is Rosie {have}). Update Rosie first."),
        SystemError::NoSpace { need, have } => format!("Not enough free space: {} needed, {} free.", size(*need), size(*have)),
        SystemError::Signature(_) => "The update could not be verified and was not used.".into(),
        SystemError::HashMismatch(_) => "The download was damaged and has been discarded. Try again.".into(),
        SystemError::Manifest(s) => format!("The release is not usable: {s}."),
        SystemError::Http(s) => format!("Could not reach the update server ({s})."),
        SystemError::Json(_) => "The update server sent something unexpected.".into(),
        SystemError::Install(s) => format!("The install failed: {s}. The current system is unchanged."),
        SystemError::Unsupported(s) => format!("This update cannot be installed on this device: {}.", s.trim().trim_end_matches('.')),
        SystemError::Boot(s) => format!("Could not restart: {s}."),
        SystemError::Io(e) => format!("Disk error: {e}."),
        SystemError::Cancelled => "Cancelled.".into(),
    }
}

/// As [`friendly`] for the Rosie half: an install error is the launcher's own text.
pub fn friendly_rosie(e: &SystemError, now: i64, fmt: &dyn Fn(i64) -> String) -> String {
    match e {
        SystemError::Install(s) => format!("The Rosie install failed: {s}. The Rosie that is running is unchanged."),
        SystemError::Unsupported(_) => "Rosie updates need a newer system.".into(),
        e => friendly(e, now, fmt),
    }
}

/// "9 Dec 2026" from an ISO 8601 timestamp.
pub fn release_date(iso: &str) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let mut it = iso.get(..10).unwrap_or("").split('-');
    match (it.next().and_then(|y| y.parse::<u32>().ok()), it.next().and_then(|m| m.parse::<usize>().ok()), it.next().and_then(|d| d.parse::<u32>().ok())) {
        (Some(y), Some(mo), Some(d)) if (1..=12).contains(&mo) => format!("{d} {} {y}", MONTHS[mo - 1]),
        _ => iso.to_string(),
    }
}

// ---------------------------------------------------------------- views

fn screen(app: &App, title: &str, parts: Vec<E>) -> E {
    let mut col = column(vec![header(title).back(AppMsg::Back).el()]);
    for p in parts {
        col = col.push(p);
    }
    crate::screens::frame(app, col.el(), None, false)
}

fn pad(el: E) -> E {
    padding((S, MARGIN, S, MARGIN), el).el()
}

fn btn_row(items: Vec<E>) -> E {
    let mut r = row(vec![]).gap(M);
    for i in items {
        r = r.flex(1, i);
    }
    padding((L, MARGIN, S, MARGIN), r.el()).el()
}

pub fn view(app: &mut App) -> E {
    let phase = app.settings.upd.phase.clone();
    app.pages = 1;
    app.page = if phase == Phase::Available { app.page } else { 0 };
    match phase {
        Phase::Idle | Phase::Checking | Phase::UpToDate | Phase::Failed { .. } | Phase::Summary => check_view(app, &phase),
        Phase::Available => available_view(app),
        Phase::BootConfirm => boot_view(app),
        Phase::Downloading { done, total } => downloading_view(app, done, total),
        Phase::Verifying => progress_view(app, "Verifying", "Checking the download\u{2026}", None),
        Phase::Installing(n) => {
            let rosie = app.settings.upd.target == Target::Rosie;
            let keep = if rosie { "Keep the device on and charged." } else { "Keep the device on and charged; do not remove the card." };
            let text = match (app.settings.upd.stage_text, rosie) {
                (Some(t), _) => format!("{t}. {keep}"),
                (None, true) => format!("Installing Rosie. {keep}"),
                (None, false) => format!("Writing the new system. {keep}"),
            };
            progress_view(app, "Installing", &text, Some(n))
        }
        Phase::Done => done_view(app),
    }
}

/// The "System: eros X" and "Rosie: X (built-in)" lines.
fn version_rows(u: &Model) -> Vec<E> {
    let how = if u.rosie_running.is_some() { "update" } else { "built-in" };
    vec![kv("System", &format!("eros {}", u.version_text())), kv("Rosie", &format!("{} ({how})", u.rosie_version()))]
}

fn check_view(app: &mut App, phase: &Phase) -> E {
    let u = &app.settings.upd;
    let mut parts = vec![gap(S as u32)];
    parts.extend(version_rows(u));
    if let Some(n) = &u.rosie_notice {
        parts.push(pad(label(n.clone(), BODY.color(INK_2)).lines(4).el()));
    }
    let kernel = |app: &App| match app.prefs.str(PREF_AVAILABLE_BOOT).unwrap_or("") {
        "" => "",
        _ => " It includes the kernel.",
    };
    let mut lines: Vec<String> = vec![];
    match phase {
        Phase::Checking => lines.push("Checking\u{2026}".into()),
        // a failed install or restart: its message alone
        Phase::Failed { msg, retry } if *retry != Retry::Check => lines.push(msg.clone()),
        Phase::Idle => {
            if system_badge(app) {
                lines.push(format!("eros {} is available.{}", app.prefs.str(PREF_AVAILABLE).unwrap_or(""), kernel(app)));
            }
            if rosie_badge(app) {
                lines.push(format!("Rosie {} is available.", app.prefs.str(PREF_ROSIE_AVAILABLE).unwrap_or("")));
            }
        }
        _ => {
            match &u.sys_res {
                SysRes::Unchecked => {}
                SysRes::UpToDate => lines.push("eros is up to date.".into()),
                SysRes::Available => lines.push(format!("eros {} is available.{}", u.new_version_of_release(), kernel(app))),
                SysRes::Failed(m) => lines.push(m.clone()),
            }
            match &u.rosie_res {
                RosieRes::Unchecked => {}
                RosieRes::NoLauncher => lines.push("Rosie updates need a newer system.".into()),
                RosieRes::UpToDate => lines.push("Rosie is up to date.".into()),
                RosieRes::Available(s) => lines.push(format!("Rosie {} is available.", s.manifest.version)),
                RosieRes::Incompatible(_) => lines.push("A newer Rosie needs a newer system.".into()),
                RosieRes::Failed(m) => lines.push(m.clone()),
            }
        }
    }
    for l in lines {
        parts.push(pad(label(l, if *phase == Phase::Checking { BODY.color(INK_2) } else { BODY }).lines(4).el()));
    }
    let rosie_ready = matches!(u.rosie_res, RosieRes::Available(_));
    let sys_ready = u.sys_res == SysRes::Available;
    if *phase == Phase::Summary {
        if rosie_ready {
            parts.push(btn_row(vec![primary("Update Rosie", m(Msg::InstallRosie)).el()]));
        }
        if sys_ready {
            parts.push(btn_row(vec![primary("Update system", m(Msg::ShowSystem)).el()]));
        }
        if rosie_ready && sys_ready {
            parts.push(pad(label("Rosie can be updated on its own; it restarts in a moment, the system needs a restart of the device.", CAPTION).lines(3).el()));
        }
    }
    if *phase != Phase::Checking {
        let (txt, msg) = match phase {
            Phase::Failed { .. } => ("Try again", Msg::Retry),
            _ => ("Check for updates", Msg::Check),
        };
        let b = if *phase == Phase::Summary { secondary(txt, m(msg)).el() } else { primary(txt, m(msg)).el() };
        parts.push(btn_row(vec![b]));
    }
    let auto = app.prefs.bool(PREF_AUTO, true);
    parts.push(gap(L as u32));
    parts.push(list_row("Check for updates automatically").trailing(Trailing::Toggle(auto)).on_tap(m(Msg::ToggleAuto)).no_divider().el());
    parts.push(note("Once a day, when connected to Wi-Fi. Updates are never downloaded without your say-so.", CAPTION));
    screen(app, "Updates", parts)
}

/// The release notes, drawn by the shared Markdown view: fills the room it is given, pages
/// to fit it and draws its own pager at the foot (reported to the app like a `Paged`).
struct Notes {
    md: Rc<RefCell<MarkdownView>>,
    page: usize,
    sink: rosie_ui::widget::PageSink,
    pager: Option<Pager<AppMsg>>,
    shown: u32,
    r: Rect,
}

impl Widget<AppMsg> for Notes {
    fn measure(&mut self, _: &mut Ctx, max_w: u32, max_h: u32) -> (u32, u32) {
        (max_w, max_h)
    }
    fn layout(&mut self, cx: &mut Ctx, r: Rect) {
        self.r = r;
        let (w, full) = (r.w.saturating_sub(2 * MARGIN as u32), r.h.saturating_sub(M as u32));
        let mut md = self.md.borrow_mut();
        md.layout(cx.text, w);
        let mut avail = full;
        let mut pages = md.page_count(avail);
        if pages > 1 {
            avail = full.saturating_sub(TARGET);
            pages = md.page_count(avail);
        }
        let page = self.page.min(pages - 1);
        self.shown = avail;
        self.sink.set(Some(PageInfo { page, pages, avail, ..Default::default() }));
        self.page = page;
        self.pager = None;
        if pages > 1 {
            let mut p = pager(page, pages, AppMsg::PagePrev, AppMsg::PageNext);
            p.layout(cx, Rect::new(r.x + MARGIN, r.bottom() - TARGET as i32, r.w.saturating_sub(2 * MARGIN as u32), TARGET));
            self.pager = Some(p);
        }
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        let area = Rect::new(self.r.x + MARGIN, self.r.y + M, self.r.w.saturating_sub(2 * MARGIN as u32), self.shown);
        self.md.borrow_mut().draw(cx.text, c, area, self.page);
        if let Some(p) = &self.pager {
            p.draw(cx, c);
        }
    }
    fn rect(&self) -> Rect {
        self.r
    }
    fn tap(&self, x: i32, y: i32) -> Option<(AppMsg, Rect)> {
        self.pager.as_ref().and_then(|p| p.tap(x, y))
    }
}

fn available_view(app: &mut App) -> E {
    let md = app.settings.upd.md.clone();
    let u = &app.settings.upd;
    let ver = u.new_version();
    let mut parts = vec![
        padding((S, MARGIN, 0, MARGIN), label(format!("eros {ver}"), DISPLAY).el()).el(),
        pad(
            label(
                format!(
                    "You have {}. Released {}.",
                    u.version_text(),
                    u.release.as_ref().map(|r| release_date(&r.date)).unwrap_or_default()
                ),
                BODY.color(INK_2),
            )
            .lines(2)
            .el(),
        ),
    ];
    if let Some(n) = u.download_size() {
        let mut s = format!("Download: {}", size(n));
        if u.boot_changed() {
            s.push_str(" (includes the kernel)");
        }
        parts.push(pad(label(s, BODY.color(INK_2)).lines(2).el()));
    }
    match &u.rosie_res {
        RosieRes::Incompatible(_) => parts.push(pad(label("A newer Rosie needs a newer system.", CAPTION).lines(2).el())),
        RosieRes::Failed(m) => parts.push(pad(label(m.clone(), CAPTION).lines(3).el())),
        _ => {}
    }
    parts.push(divider().inset(MARGIN).el());
    let mut col = column(vec![header("System update").back(AppMsg::Back).el()]);
    for p in parts {
        col = col.push(p);
    }
    match md {
        Some(md) => {
            let notes = Notes { md, page: app.page, sink: app.paged.clone(), pager: None, shown: 0, r: Rect::new(0, 0, 0, 0) };
            col = col.flex(1, notes.el());
        }
        None => col = col.flex(1, spacer_el()),
    }
    if let Some(n) = &app.settings.upd.notice {
        col = col.push(pad(label(n.clone(), CAPTION).lines(2).el()));
    }
    col = col.push(btn_row(vec![secondary("Later", m(Msg::Later)).el(), primary("Install", m(Msg::Install)).el()]));
    crate::screens::frame(app, col.el(), None, false)
}

/// Headline and body of the confirmation before the kernel is installed too.
fn boot_copy(migration: bool) -> (&'static str, &'static str) {
    if migration {
        (
            "This update also changes how eros starts (one time)",
            "This one time, eros installs a small start-up chooser, so that later kernel updates can fall back by themselves. If the power is lost during that short step, the device may need to be recovered over USB with a computer.",
        )
    } else {
        (
            "This update also replaces the kernel",
            "The new kernel is installed next to the current one, which is kept. If the new one does not start, the device goes back to the current one by itself after a few restarts. Each restart can take about 20 seconds.",
        )
    }
}

fn boot_view(app: &mut App) -> E {
    let u = &app.settings.upd;
    let low = battery_blocks(u.battery);
    let (head, body) = boot_copy(u.migration());
    let mut parts = vec![
        padding((S, MARGIN, 0, MARGIN), label(head, HEADLINE).lines(3).el()).el(),
        pad(label(body, BODY).lines(8).el()),
        pad(label("Keep the device charged or plugged in until the update is finished. Do not turn it off.", BODY).lines(3).el()),
    ];
    match u.battery {
        Some(b) => {
            let st = if b.charging { " and charging" } else { "" };
            let t = if low {
                format!("The battery is at {} %. Charge it above {MIN_BATTERY} % first.", b.percent)
            } else {
                format!("Battery: {} %{st}.", b.percent)
            };
            parts.push(pad(label(t, BODY.color(if low { INK } else { INK_2 })).lines(2).el()));
        }
        None => {}
    }
    let mut btns = vec![secondary("Cancel", m(Msg::DeclineBoot)).el()];
    if !low {
        btns.push(primary("Install anyway", m(Msg::ConfirmBoot)).el());
    }
    parts.push(btn_row(btns));
    screen(app, "System update", parts)
}

fn downloading_view(app: &mut App, done: u64, total: u64) -> E {
    let u = &app.settings.upd;
    let f = if total == 0 { 0.0 } else { done as f32 / total as f32 };
    let cancelling = u.job.as_ref().is_some_and(|j| j.cancel.load(Ordering::Relaxed));
    let head = if u.resuming { "Resuming the download" } else { "Downloading" };
    let rosie = u.target == Target::Rosie;
    let mut parts = vec![
        padding((S, MARGIN, 0, MARGIN), label(format!("{head} {} {}", u.product(), u.new_version()), HEADLINE).lines(2).el()).el(),
        gap(L as u32),
        pad(label(format!("{} of {}", size(done), size(total)), BODY).el()),
        pad(progress(f).label(format!("{} %", pct(done, total))).el()),
        gap(S as u32),
        pad(label("Keep the device on Wi-Fi and charged. You can leave this page; the download goes on.", CAPTION).lines(2).el()),
    ];
    // a Rosie download is small and cannot be cancelled; it resumes if interrupted
    if !rosie {
        parts.push(btn_row(vec![if cancelling {
            secondary("Cancelling\u{2026}", AppMsg::Swallow).el()
        } else {
            secondary("Cancel", m(Msg::CancelDownload)).el()
        }]));
    }
    let title = app.settings.upd.page_title();
    screen(app, title, parts)
}

fn progress_view(app: &mut App, head: &str, text: &str, pct: Option<u8>) -> E {
    let ver = app.settings.upd.new_version();
    let product = app.settings.upd.product();
    let mut parts = vec![padding((S, MARGIN, 0, MARGIN), label(format!("{head} {product} {ver}"), HEADLINE).lines(2).el()).el(), gap(L as u32)];
    if let Some(n) = pct {
        parts.push(pad(progress(n as f32 / 100.0).label(format!("{n} %")).el()));
        parts.push(gap(S as u32));
    }
    parts.push(pad(label(text, BODY).lines(4).el()));
    let title = app.settings.upd.page_title();
    screen(app, title, parts)
}

fn done_view(app: &mut App) -> E {
    let ver = app.settings.upd.new_version();
    if app.settings.upd.target == Target::Rosie {
        let parts = vec![
            padding((S, MARGIN, 0, MARGIN), label("Rosie update installed", HEADLINE).lines(2).el()).el(),
            gap(S as u32),
            pad(label(format!("Restart Rosie now to start Rosie {ver}. This takes a few seconds."), BODY).lines(3).el()),
            pad(label("If it does not start properly, Rosie returns to the previous version by itself.", BODY.color(INK_2)).lines(3).el()),
            btn_row(vec![secondary("Later", m(Msg::Later)).el(), primary("Restart Rosie now", m(Msg::RestartRosie)).el()]),
        ];
        return screen(app, "Rosie update", parts);
    }
    let parts = vec![
        padding((S, MARGIN, 0, MARGIN), label("Update installed", HEADLINE).el()).el(),
        gap(S as u32),
        pad(label(format!("Restart now to start eros {ver}."), BODY).lines(2).el()),
        pad(label("If it fails to start, the device returns to the current version automatically.", BODY.color(INK_2)).lines(3).el()),
        btn_row(vec![secondary("Later", m(Msg::Later)).el(), primary("Restart now", m(Msg::Restart)).el()]),
    ];
    screen(app, "System update", parts)
}
