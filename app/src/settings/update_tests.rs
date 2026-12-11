//! The System update page with a fake backend: no network, no processes.
use super::*;
use crate::app::Tab;
use rosie_platform::sim::{self, SimHandle};
use rosie_platform::{Event, Key, WifiStatus};
use rosie_update::rosiepkg::PackageManifest;
use rosie_update::system::{BootPackage, BootPlan, SystemAsset, SystemImage};
use std::sync::atomic::AtomicUsize;
use std::sync::Mutex;

const NOTES: &str = "\
A calmer, faster release with a new update system.

## What's new

- **Faster boot**: the reader is on screen in *under ten seconds*.
- Wi-Fi reconnects after sleep without a full scan.
- Page turns use `A2` mode more often, so they feel snappier.

## Fixes

1. The clock no longer drifts after a long sleep.
2. Fixed a crash when the SD card is removed while a book is open.
3. The frontlight keeps its warmth setting across restarts.
4. Dictionary look-ups work again for hyphenated words.

## Upgrading

Plug the device in first. Nothing is changed until the new system has been written and
checked; if it does not start, the old one returns by itself.

```
eros-update status
slot B: trial, 1 of 3 tries
```

Known problems are listed in the [release notes](https://example.org/eros/1.4.0).

## Older changes

### 1.3.2

- Corrected the Wi-Fi country code list.
- The status bar shows the charging state.
- The sleep image is cached between boots, which saves a second on every wake.

### 1.3.1

- Smaller kernel, with the unused file systems left out.
- Quieter log output.
- Faster resume from sleep when the battery is nearly flat.
";

struct Fake {
    version: Option<String>,
    check: Mutex<Box<dyn Fn() -> sys::Result<CheckOutcome> + Send>>,
    boot: bool,
    /// `boot.changed` in the manifest.
    changed: AtomicBool,
    /// What `boot-status` answers: `Ok(None)` is an old updater.
    plan: Mutex<Result<Option<BootPlan>, String>>,
    plans: AtomicUsize,
    /// `want_boot` of the last download; whether the last install got a boot package.
    want_boot: Mutex<Option<bool>>,
    install_boot: Mutex<Option<bool>>,
    hold: AtomicBool,
    install_fails: AtomicBool,
    checks: AtomicUsize,
    downloads: AtomicUsize,
    installs: AtomicUsize,
    confirms: AtomicUsize,
    reboots: AtomicUsize,
    // ---- Rosie. `launch`: None = a system without the launcher.
    rosie_running: Mutex<Option<String>>,
    launch: Mutex<Option<LaunchStatus>>,
    rosie_check: Mutex<Box<dyn Fn() -> sys::Result<RosieCheck> + Send>>,
    rosie_install_err: Mutex<Option<String>>,
    rosie_checks: AtomicUsize,
    rosie_downloads: AtomicUsize,
    rosie_installs: AtomicUsize,
    rosie_restarts: AtomicUsize,
    notices_cleared: AtomicUsize,
}

fn signed(v: &str) -> Signed {
    Signed {
        manifest: PackageManifest {
            format: 1,
            kind: "rosie-package".into(),
            version: v.into(),
            rev: "0".repeat(40),
            target: rosiepkg::TARGET.into(),
            interface_min: 1,
            interface_max: 1,
            size: 20_000_000,
            sha256: "0".repeat(64),
            gz_url: "http://x/rosie.gz".into(),
            gz_size: 8_000_000,
            gz_sha256: "0".repeat(64),
            toolchain: String::new(),
            built: String::new(),
            notes_md: String::new(),
        },
        manifest_bytes: b"{}".to_vec(),
        sig_bytes: b"sig".to_vec(),
    }
}

fn launch_ok(notice: Option<&str>) -> Option<LaunchStatus> {
    Some(LaunchStatus { interface: 1, selected: "builtin".into(), notice: notice.map(String::from), ..Default::default() })
}

fn release(v: &str) -> SystemRelease {
    SystemRelease {
        version: sys::parse_version(v).unwrap(),
        tag: format!("v{v}"),
        date: "2026-12-01T10:00:00Z".into(),
        notes_md: NOTES.into(),
        assets: vec![SystemAsset { name: format!("eros-system-v{v}.img.gz"), browser_download_url: "http://x/img".into(), size: 231_000_000 }],
    }
}

impl Fake {
    fn new(boot: bool) -> Arc<Fake> {
        Arc::new(Fake {
            version: Some("1.3.2".into()),
            check: Mutex::new(Box::new(|| Ok(CheckOutcome::Available(release("1.4.0"))))),
            boot,
            changed: AtomicBool::new(true),
            plan: Mutex::new(Ok(None)),
            plans: AtomicUsize::new(0),
            want_boot: Mutex::new(None),
            install_boot: Mutex::new(None),
            hold: AtomicBool::new(false),
            install_fails: AtomicBool::new(false),
            checks: AtomicUsize::new(0),
            downloads: AtomicUsize::new(0),
            installs: AtomicUsize::new(0),
            confirms: AtomicUsize::new(0),
            reboots: AtomicUsize::new(0),
            rosie_running: Mutex::new(None),
            launch: Mutex::new(None),
            rosie_check: Mutex::new(Box::new(|| Ok(RosieCheck::UpToDate))),
            rosie_install_err: Mutex::new(None),
            rosie_checks: AtomicUsize::new(0),
            rosie_downloads: AtomicUsize::new(0),
            rosie_installs: AtomicUsize::new(0),
            rosie_restarts: AtomicUsize::new(0),
            notices_cleared: AtomicUsize::new(0),
        })
    }
    fn set_plan(&self, needed: bool, migration: bool) {
        *self.plan.lock().unwrap() = Ok(Some(BootPlan { needed, migration, reason: "test".into() }));
    }
    fn set_check(&self, f: impl Fn() -> sys::Result<CheckOutcome> + Send + 'static) {
        *self.check.lock().unwrap() = Box::new(f);
    }
    /// A system with the launcher; the check says `f`.
    fn set_rosie(&self, f: impl Fn() -> sys::Result<RosieCheck> + Send + 'static) {
        *self.launch.lock().unwrap() = launch_ok(None);
        *self.rosie_check.lock().unwrap() = Box::new(f);
    }
}

impl Backend for Fake {
    fn running_version(&self) -> Option<String> {
        self.version.clone()
    }
    fn check(&self, _: Option<&str>) -> sys::Result<CheckOutcome> {
        self.checks.fetch_add(1, Ordering::SeqCst);
        (self.check.lock().unwrap())()
    }
    fn fetch_manifest(&self, r: &SystemRelease, staging: &Path) -> sys::Result<FetchedManifest> {
        let manifest = UpdateManifest {
            format: 1,
            version: r.version.to_string(),
            notes_md: String::new(),
            system: SystemImage { url: "http://x/img".into(), size: 231_000_000, sha256: "0".into(), sha256_uncompressed: String::new() },
            boot: self.boot.then(|| BootPackage { url: "http://x/boot".into(), size: 1_200_000, sha256: "0".into(), changed: self.changed.load(Ordering::SeqCst), sha256_slot: String::new(), layout: Some(1) }),
            min_rosie: None,
        };
        Ok(FetchedManifest { manifest, manifest_path: staging.join("m.json"), sig_path: staging.join("m.json.minisig") })
    }
    fn boot_plan(&self, _: &FetchedManifest) -> sys::Result<Option<BootPlan>> {
        self.plans.fetch_add(1, Ordering::SeqCst);
        self.plan.lock().unwrap().clone().map_err(SystemError::Unsupported)
    }
    fn download(&self, m: &UpdateManifest, want_boot: bool, staging: &Path, progress: &mut dyn FnMut(u64, u64), cancel: &AtomicBool) -> sys::Result<Downloaded> {
        self.downloads.fetch_add(1, Ordering::SeqCst);
        *self.want_boot.lock().unwrap() = Some(want_boot);
        let total = m.system.size;
        progress(total / 10, total);
        if self.hold.load(Ordering::SeqCst) {
            let t = Instant::now();
            while !cancel.load(Ordering::Relaxed) && t.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(5));
            }
            if cancel.load(Ordering::Relaxed) {
                return Err(SystemError::Cancelled);
            }
        }
        progress(total, total);
        Ok(Downloaded { image: staging.join("i.img.gz"), boot: want_boot.then(|| staging.join("b.pkg")) })
    }
    fn install(&self, _: &FetchedManifest, dl: &Downloaded, ev: &mut dyn FnMut(InstallEvent)) -> sys::Result<()> {
        self.installs.fetch_add(1, Ordering::SeqCst);
        *self.install_boot.lock().unwrap() = Some(dl.boot.is_some());
        ev(InstallEvent::Stage("write".into()));
        ev(InstallEvent::Progress(40));
        if self.install_fails.load(Ordering::SeqCst) {
            return Err(SystemError::Install("exit 3: slot B is not writable".into()));
        }
        ev(InstallEvent::Stage("boot-write".into()));
        ev(InstallEvent::Progress(100));
        Ok(())
    }
    fn confirm_good(&self) -> sys::Result<bool> {
        self.confirms.fetch_add(1, Ordering::SeqCst);
        Ok(true)
    }
    fn reboot(&self) -> sys::Result<()> {
        self.reboots.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn rosie_running(&self) -> Option<String> {
        self.rosie_running.lock().unwrap().clone()
    }
    fn launch_status(&self) -> sys::Result<LaunchStatus> {
        self.launch.lock().unwrap().clone().ok_or_else(|| SystemError::Unsupported("this system has no rosie-launch".into()))
    }
    fn rosie_check(&self, _: &str, _: u32) -> sys::Result<RosieCheck> {
        self.rosie_checks.fetch_add(1, Ordering::SeqCst);
        (self.rosie_check.lock().unwrap())()
    }
    fn rosie_download(&self, s: &Signed, staging: &Path, progress: &mut dyn FnMut(u64, u64)) -> sys::Result<rosiepkg::Downloaded> {
        self.rosie_downloads.fetch_add(1, Ordering::SeqCst);
        std::fs::create_dir_all(staging)?;
        std::fs::write(staging.join("rosie"), b"binary")?;
        std::fs::write(staging.join("rosie-package.json"), &s.manifest_bytes)?;
        progress(s.manifest.gz_size / 2, s.manifest.gz_size);
        progress(s.manifest.gz_size, s.manifest.gz_size);
        Ok(rosiepkg::Downloaded { binary: staging.join("rosie"), manifest: staging.join("rosie-package.json"), sig: staging.join("rosie-package.json.minisig") })
    }
    fn rosie_install(&self, _: &rosiepkg::Downloaded, ev: &mut dyn FnMut(InstallEvent)) -> sys::Result<()> {
        self.rosie_installs.fetch_add(1, Ordering::SeqCst);
        ev(InstallEvent::Stage("copy".into()));
        ev(InstallEvent::Progress(50));
        if let Some(e) = self.rosie_install_err.lock().unwrap().clone() {
            return Err(SystemError::Install(e));
        }
        ev(InstallEvent::Stage("commit".into()));
        ev(InstallEvent::Progress(100));
        Ok(())
    }
    fn clear_notice(&self) -> sys::Result<()> {
        self.notices_cleared.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn restart_rosie(&self) {
        self.rosie_restarts.fetch_add(1, Ordering::SeqCst);
    }
}

struct Rig {
    p: Platform,
    st: SimHandle,
    app: App,
    fake: Arc<Fake>,
    dir: tempfile::TempDir,
    t: u64,
}

impl Rig {
    fn new(boot: bool) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let (p, st) = sim::headless_in(dir.path());
        let mut app = App::new(&p, true);
        let fake = Fake::new(boot);
        app.settings.upd = Model::with_backend(fake.clone(), dir.path().join("update"), 825);
        app.screen = Screen::Root(Tab::Settings);
        Rig { p, st, app, fake, dir, t: 1000 }
    }
    fn open(&mut self) {
        super::super::update(&mut self.app, &mut self.p, SMsg::Open(Page::Update)).unwrap();
        self.app.redraw(&mut self.p, Change::Screen).unwrap();
    }
    fn send(&mut self, msg: Msg) {
        update(&mut self.app, &mut self.p, msg).unwrap();
    }
    /// Tick until `done` (or ten seconds), redrawing like the main loop.
    fn settle(&mut self, done: impl Fn(&Model) -> bool) {
        let t = Instant::now();
        while !done(&self.app.settings.upd) {
            assert!(t.elapsed() < Duration::from_secs(10), "timed out in {:?}", self.app.settings.upd.phase);
            std::thread::sleep(Duration::from_millis(5));
            if tick(&mut self.app, &mut self.p).is_some() {
                self.app.redraw(&mut self.p, Change::Content).unwrap();
            }
        }
        self.app.redraw(&mut self.p, Change::Content).unwrap();
    }
    fn phase(&self) -> Phase {
        self.app.settings.upd.phase.clone()
    }
    fn key(&mut self, key: Key) {
        self.t += 300;
        let t = self.t;
        self.st.borrow_mut().script.push_back(vec![Event::Key { key, down: true, time_ms: t }]);
        while self.app.step(&mut self.p, None).unwrap() {}
    }
    fn shot(&mut self, name: &str) {
        self.app.redraw(&mut self.p, Change::Screen).unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let dir = root.join(std::env::var("CARGO_TARGET_DIR").unwrap_or_else(|_| "target".into())).join("shots");
        std::fs::create_dir_all(&dir).unwrap();
        self.st.borrow().save_png(&dir.join(format!("{name}.png"))).unwrap();
    }
    fn check_summary(&mut self) {
        self.open();
        self.send(Msg::Check);
        self.settle(|u| u.phase == Phase::Summary);
    }
    fn check_available(&mut self) {
        self.open();
        self.send(Msg::Check);
        self.settle(|u| u.phase == Phase::Available);
    }
}

#[test]
fn up_to_date() {
    let mut r = Rig::new(false);
    r.fake.set_check(|| Ok(CheckOutcome::UpToDate));
    r.open();
    assert_eq!(r.phase(), Phase::Idle);
    r.send(Msg::Check);
    assert_eq!(r.phase(), Phase::Checking);
    r.settle(|u| u.phase == Phase::UpToDate);
    assert!(!badge(&r.app));
    assert_eq!(r.app.prefs.get_or::<i64>(PREF_LAST, 0), sim::SIM_UNIX);
}

#[test]
fn offline_gives_a_friendly_message_and_retry_works() {
    let mut r = Rig::new(false);
    r.fake.set_check(|| Err(SystemError::Offline));
    r.open();
    r.send(Msg::Check);
    r.settle(|u| matches!(u.phase, Phase::Failed { .. }));
    let Phase::Failed { msg, retry } = r.phase() else { unreachable!() };
    assert_eq!(msg, "No network. Connect to Wi-Fi and try again.");
    assert_eq!(retry, Retry::Check);
    r.fake.set_check(|| Ok(CheckOutcome::UpToDate));
    r.send(Msg::Retry);
    r.settle(|u| u.phase == Phase::UpToDate);
    assert_eq!(r.fake.checks.load(Ordering::SeqCst), 2);
}

#[test]
fn error_messages() {
    let at = |t: i64| format!("<{t}>");
    let rl = SystemError::RateLimited { reset_unix: Some(5000), retry_after_secs: None };
    assert_eq!(friendly(&rl, 0, &at), "GitHub is limiting requests right now. Try again after <5000>.");
    let rl = SystemError::RateLimited { reset_unix: None, retry_after_secs: Some(600) };
    assert!(friendly(&rl, 1000, &at).contains("<1600>"));
    assert!(friendly(&SystemError::NoReleases, 0, &at).contains("No eros releases"));
    assert!(friendly(&SystemError::MinRosie { need: "0.5.0".into(), have: "0.4.0".into() }, 0, &at).contains("0.5.0"));
    assert!(friendly(&SystemError::NoSpace { need: 300 << 20, have: 100 << 20 }, 0, &at).contains("300 MB"));
    assert_eq!(release_date("2026-12-01T10:00:00Z"), "1 Dec 2026");
}

#[test]
fn rate_limit_time_uses_the_clock_format() {
    let mut r = Rig::new(false);
    let reset = sim::SIM_UNIX + 3600;
    r.fake.set_check(move || Err(SystemError::RateLimited { reset_unix: Some(reset as u64), retry_after_secs: None }));
    r.open();
    r.send(Msg::Check);
    r.settle(|u| matches!(u.phase, Phase::Failed { .. }));
    let Phase::Failed { msg, .. } = r.phase() else { unreachable!() };
    let expect = time_text(&r.p, reset);
    assert!(msg.contains(&format!("after {expect}.")), "{msg}");
}

#[test]
fn available_notes_page_with_keys_and_buttons() {
    let mut r = Rig::new(false);
    r.check_available();
    assert!(badge(&r.app));
    assert_eq!(row_value(&r.app).as_deref(), Some("New"));
    assert!(r.app.pages > 1, "notes should need several pages, got {}", r.app.pages);
    let pages = r.app.pages;
    assert_eq!(r.app.page, 0);
    // The on-screen next button turns the page.
    let (x, y) = (0..1200)
        .step_by(4)
        .find_map(|y| (0..825).step_by(4).find(|&x| r.app.hit(x, y).is_some_and(|(m, _)| m == AppMsg::PageNext)).map(|x| (x, y)))
        .expect("next button");
    let msg = r.app.hit(x, y).unwrap().0;
    r.app.dispatch(&mut r.p, msg).unwrap();
    assert_eq!(r.app.page, 1);
    // The page keys do the same.
    r.key(Key::PageBack);
    assert_eq!(r.app.page, 0);
    r.key(Key::PageForward);
    assert_eq!(r.app.page, 1);
    for _ in 0..pages + 2 {
        r.key(Key::PageForward);
    }
    assert_eq!(r.app.page, pages - 1);
}

#[test]
fn install_without_boot_change_goes_straight_to_download_then_done() {
    let mut r = Rig::new(false);
    r.check_available();
    r.send(Msg::Install);
    assert!(matches!(r.phase(), Phase::Downloading { .. }));
    r.settle(|u| u.phase == Phase::Done);
    assert_eq!(r.fake.installs.load(Ordering::SeqCst), 1);
    r.send(Msg::Restart);
    assert_eq!(r.fake.reboots.load(Ordering::SeqCst), 1);
}

#[test]
fn boot_loader_change_needs_a_second_confirmation() {
    let mut r = Rig::new(true);
    r.check_available();
    assert!(r.app.settings.upd.boot_changed());
    r.send(Msg::Install);
    assert_eq!(r.phase(), Phase::BootConfirm);
    r.app.redraw(&mut r.p, Change::Content).unwrap();
    assert_eq!(r.fake.downloads.load(Ordering::SeqCst), 0);
    // Cancel returns to the notes, still nothing downloaded.
    r.send(Msg::DeclineBoot);
    assert_eq!(r.phase(), Phase::Available);
    r.send(Msg::Install);
    r.send(Msg::ConfirmBoot);
    assert!(matches!(r.phase(), Phase::Downloading { .. }));
    r.settle(|u| u.phase == Phase::Done);
    assert_eq!(r.fake.downloads.load(Ordering::SeqCst), 1);
}

#[test]
fn a_flat_battery_blocks_the_boot_loader_update() {
    let mut r = Rig::new(true);
    r.check_available();
    r.send(Msg::Install);
    r.app.settings.upd.battery = Some(BatteryState { percent: 12, charging: false });
    r.send(Msg::ConfirmBoot);
    assert_eq!(r.phase(), Phase::BootConfirm);
    assert!(battery_blocks(r.app.settings.upd.battery));
    assert!(!battery_blocks(Some(BatteryState { percent: 12, charging: true })));
}

#[test]
fn cancel_keeps_the_partial_and_the_next_run_resumes() {
    let mut r = Rig::new(false);
    r.fake.hold.store(true, Ordering::SeqCst);
    r.check_available();
    r.send(Msg::Install);
    r.settle(|u| matches!(u.phase, Phase::Downloading { done, .. } if done > 0));
    r.send(Msg::CancelDownload);
    r.settle(|u| u.phase == Phase::Available);
    assert!(r.app.settings.upd.notice.as_deref().unwrap().contains("kept"));
    assert_eq!(r.fake.installs.load(Ordering::SeqCst), 0);
    std::fs::create_dir_all(&r.app.settings.upd.staging).unwrap();
    std::fs::write(r.app.settings.upd.staging.join("eros.img.gz.part"), b"abc").unwrap();
    r.fake.hold.store(false, Ordering::SeqCst);
    r.send(Msg::Install);
    assert!(r.app.settings.upd.resuming);
    r.settle(|u| u.phase == Phase::Done);
}

#[test]
fn progress_redraws_are_throttled() {
    assert!(should_redraw(None, 3));
    let now = Instant::now();
    assert!(!should_redraw(Some((now, 10)), 11), "one percent is not worth a panel update");
    assert!(!should_redraw(Some((now, 10)), 20), "not within a second");
    let old = now - Duration::from_secs(2);
    assert!(should_redraw(Some((old, 10)), 12));
    assert!(!should_redraw(Some((old, 10)), 11));
    assert!(should_redraw(Some((now, 98)), 100));
}

#[test]
fn install_error_is_shown_and_retry_succeeds() {
    let mut r = Rig::new(false);
    r.fake.install_fails.store(true, Ordering::SeqCst);
    r.check_available();
    r.send(Msg::Install);
    r.settle(|u| matches!(u.phase, Phase::Failed { .. }));
    let Phase::Failed { msg, retry } = r.phase() else { unreachable!() };
    assert!(msg.contains("slot B is not writable") && msg.contains("unchanged"), "{msg}");
    assert_eq!(retry, Retry::Install);
    r.fake.install_fails.store(false, Ordering::SeqCst);
    r.send(Msg::Retry);
    r.settle(|u| u.phase == Phase::Done);
    assert_eq!(r.fake.installs.load(Ordering::SeqCst), 2);
}

#[test]
fn auto_check_schedule() {
    let r = Rig::new(false);
    let now = sim::SIM_UNIX;
    assert!(auto_due(&r.app, now, true));
    assert!(!auto_due(&r.app, now, false), "only on Wi-Fi");
    assert!(!auto_due(&r.app, 1000, true), "unset clock");
    let mut r = r;
    r.app.prefs.set(PREF_AUTO, false);
    assert!(!auto_due(&r.app, now, true));
    r.app.prefs.set(PREF_AUTO, true);
    r.app.prefs.set(PREF_LAST, now - 3600);
    assert!(!auto_due(&r.app, now, true), "checked an hour ago");
    r.app.prefs.set(PREF_LAST, now - 86_400);
    assert!(auto_due(&r.app, now, true));
}

#[test]
fn auto_check_sets_the_badge_and_never_downloads() {
    let mut r = Rig::new(false);
    r.app.settings.wifi.status = Some(WifiStatus { state: WifiState::Connected, ssid: Some("Hearth".into()), ip: None, mac: None, signal: Some(80) });
    assert!(!badge(&r.app));
    assert!(tick(&mut r.app, &mut r.p).is_none());
    assert!(r.app.settings.upd.wants_tick(), "the check started by itself");
    r.settle(|u| !u.wants_tick());
    assert_eq!(r.fake.checks.load(Ordering::SeqCst), 1);
    assert!(badge(&r.app));
    assert_eq!(r.app.prefs.str(PREF_AVAILABLE), Some("1.4.0"));
    assert_eq!(r.app.prefs.get_or::<i64>(PREF_LAST, 0), sim::SIM_UNIX);
    assert_eq!(r.fake.downloads.load(Ordering::SeqCst), 0);
    assert_eq!(r.phase(), Phase::Idle, "an automatic check does not open anything");
    // Checked today: no second check.
    tick(&mut r.app, &mut r.p);
    assert!(!r.app.settings.upd.wants_tick());
    // The Settings tab shows the badge.
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    // After installing and restarting, the running version catches up and the badge goes.
    r.app.settings.upd.current = Some("1.4.0".into());
    assert!(!badge(&r.app));
}

/// An automatic check asks the device about the kernel (boot-status) like a manual one, and keeps
/// the answer: the idle page then says what a manual check would offer.
fn auto_rig(boot: bool) -> Rig {
    let mut r = Rig::new(boot);
    r.app.settings.wifi.status = Some(WifiStatus { state: WifiState::Connected, ssid: None, ip: None, mac: None, signal: None });
    r
}
fn run_auto(r: &mut Rig) {
    tick(&mut r.app, &mut r.p);
    assert!(r.app.settings.upd.wants_tick(), "the check started by itself");
    r.settle(|u| !u.wants_tick());
}

#[test]
fn auto_check_asks_the_device_about_the_kernel() {
    // device says needed although the manifest says unchanged
    let mut r = auto_rig(true);
    r.fake.changed.store(false, Ordering::SeqCst);
    r.fake.set_plan(true, false);
    run_auto(&mut r);
    assert_eq!(r.fake.plans.load(Ordering::SeqCst), 1, "boot-status asked by the automatic check");
    assert_eq!(r.app.prefs.str(PREF_AVAILABLE_BOOT), Some("kernel"));
    assert_eq!(r.fake.downloads.load(Ordering::SeqCst), 0);
    assert_eq!(r.phase(), Phase::Idle);
    // the manual check that follows offers the same thing
    r.check_available();
    assert!(r.app.settings.upd.boot_changed());
    assert_eq!(r.app.prefs.str(PREF_AVAILABLE_BOOT), Some("kernel"));

    // device says not needed although the manifest says changed
    let mut r = auto_rig(true);
    r.fake.set_plan(false, false);
    run_auto(&mut r);
    assert_eq!(r.app.prefs.str(PREF_AVAILABLE_BOOT), Some(""));
    r.check_available();
    assert!(!r.app.settings.upd.boot_changed());

    // the one-time migration
    let mut r = auto_rig(true);
    r.fake.set_plan(true, true);
    run_auto(&mut r);
    assert_eq!(r.app.prefs.str(PREF_AVAILABLE_BOOT), Some("migration"));
    r.open();
    assert_eq!(r.phase(), Phase::Idle);

    // an older updater (no boot-status): the manifest's boot.changed, as a manual check
    let mut r = auto_rig(true);
    run_auto(&mut r);
    assert_eq!(r.app.prefs.str(PREF_AVAILABLE_BOOT), Some("kernel"));
}

#[test]
fn auto_check_that_cannot_install_here_stays_silent() {
    let mut r = auto_rig(true);
    *r.fake.plan.lock().unwrap() = Err("this release needs boot layout 2".into());
    run_auto(&mut r);
    assert_eq!(r.phase(), Phase::Idle, "silent, like any failed automatic check");
    assert!(!badge(&r.app), "nothing offered that a manual check would refuse");
    assert_eq!(r.fake.downloads.load(Ordering::SeqCst), 0);
}

#[test]
fn a_failed_auto_check_is_silent_and_not_retried_at_once() {
    let mut r = Rig::new(false);
    r.fake.set_check(|| Err(SystemError::Offline));
    r.app.settings.wifi.status = Some(WifiStatus { state: WifiState::Connected, ssid: None, ip: None, mac: None, signal: None });
    tick(&mut r.app, &mut r.p);
    r.settle(|u| !u.wants_tick());
    assert_eq!(r.phase(), Phase::Idle);
    tick(&mut r.app, &mut r.p);
    assert!(!r.app.settings.upd.wants_tick());
    assert_eq!(r.fake.checks.load(Ordering::SeqCst), 1);
}

#[test]
fn toggling_the_automatic_check_is_saved() {
    let mut r = Rig::new(false);
    assert!(r.app.prefs.bool(PREF_AUTO, true));
    r.send(Msg::ToggleAuto);
    assert!(!r.app.prefs.bool(PREF_AUTO, true));
    r.send(Msg::ToggleAuto);
    assert!(r.app.prefs.bool(PREF_AUTO, true));
}

#[test]
fn boot_is_confirmed_once() {
    let mut r = Rig::new(false);
    let rx = confirm_once(&mut r.app.settings.upd, Duration::ZERO).expect("first call starts it");
    assert!(matches!(rx.recv_timeout(Duration::from_secs(5)), Ok(Ok(true))));
    assert!(confirm_once(&mut r.app.settings.upd, Duration::ZERO).is_none());
    assert_eq!(r.fake.confirms.load(Ordering::SeqCst), 1);
    // The simulator never calls it.
    let mut r2 = Rig::new(false);
    start(&mut r2.app, &mut r2.p);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(r2.fake.confirms.load(Ordering::SeqCst), 0);
    let _ = &r.dir;
}

#[test]
fn page_opens_from_settings_root() {
    let mut r = Rig::new(false);
    r.app.prefs.set(PREF_AVAILABLE, "1.4.0");
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    // The System update row is on the Device & updates page.
    r.app.dispatch(&mut r.p, AppMsg::Set(SMsg::Open(Page::Group(crate::settings::Group::Device)))).unwrap();
    let want = AppMsg::Set(SMsg::Open(Page::Update));
    let mut found = false;
    for pg in 0..4 {
        r.app.page = pg;
        r.app.redraw(&mut r.p, Change::Screen).unwrap();
        if (0..1200).step_by(4).any(|y| (0..825).step_by(4).any(|x| r.app.hit(x, y).is_some_and(|(m, _)| m == want))) {
            found = true;
            break;
        }
    }
    assert!(found, "no System update row");
}

#[test]
fn screenshots() {
    let mut r = Rig::new(true);
    // The Device & updates page with the badge on the row.
    r.app.prefs.set(PREF_AVAILABLE, "1.4.0");
    r.app.dispatch(&mut r.p, AppMsg::Set(SMsg::Open(Page::Group(crate::settings::Group::Device)))).unwrap();
    let want = AppMsg::Set(SMsg::Open(Page::Update));
    for pg in 0..4 {
        r.app.page = pg;
        r.app.redraw(&mut r.p, Change::Screen).unwrap();
        if (0..1200).step_by(4).any(|y| (0..825).step_by(4).any(|x| r.app.hit(x, y).is_some_and(|(m, _)| m == want))) {
            break;
        }
    }
    r.shot("update-settings-badge");
    r.app.prefs.remove(PREF_AVAILABLE);
    r.app.dispatch(&mut r.p, AppMsg::Back).unwrap();
    r.app.page = 0;
    r.open();
    r.shot("update-check");
    r.send(Msg::Check);
    r.settle(|u| u.phase == Phase::Available);
    r.shot("update-notes");
    r.key(Key::PageForward);
    r.shot("update-notes-2");
    r.send(Msg::Install);
    r.shot("update-boot-confirm");
    r.fake.hold.store(true, Ordering::SeqCst);
    r.send(Msg::ConfirmBoot);
    r.settle(|u| matches!(u.phase, Phase::Downloading { done, .. } if done > 0));
    r.shot("update-downloading");
    r.send(Msg::CancelDownload);
    r.settle(|u| u.phase == Phase::Available);
    r.fake.hold.store(false, Ordering::SeqCst);
    r.send(Msg::Install);
    r.send(Msg::ConfirmBoot);
    r.settle(|u| u.phase == Phase::Done);
    r.shot("update-done");
}

// ---------------------------------------------------------------- the device decides

#[test]
fn old_updater_falls_back_to_boot_changed() {
    // Ok(None) from boot-status: boot.changed decides.
    let mut r = Rig::new(true);
    r.check_available();
    assert_eq!(r.fake.plans.load(Ordering::SeqCst), 1);
    assert!(r.app.settings.upd.plan.is_none() && r.app.settings.upd.boot_changed());
    assert!(!r.app.settings.upd.migration());
    r.send(Msg::Install);
    assert_eq!(r.phase(), Phase::BootConfirm);
    r.send(Msg::ConfirmBoot);
    r.settle(|u| u.phase == Phase::Done);
    assert_eq!(*r.fake.want_boot.lock().unwrap(), Some(true));
    assert_eq!(*r.fake.install_boot.lock().unwrap(), Some(true));
    // unchanged and no plan: no boot package
    let mut r = Rig::new(true);
    r.fake.changed.store(false, Ordering::SeqCst);
    r.check_available();
    r.send(Msg::Install);
    assert!(matches!(r.phase(), Phase::Downloading { .. }));
    r.settle(|u| u.phase == Phase::Done);
    assert_eq!(*r.fake.install_boot.lock().unwrap(), Some(false));
}

#[test]
fn the_plan_overrides_boot_changed_both_ways() {
    // changed=false but the device needs the kernel: confirm, download and install with it.
    let mut r = Rig::new(true);
    r.fake.changed.store(false, Ordering::SeqCst);
    r.fake.set_plan(true, false);
    r.check_available();
    assert!(r.app.settings.upd.boot_changed());
    assert_eq!(r.app.settings.upd.download_size(), Some(231_000_000 + 1_200_000));
    r.send(Msg::Install);
    assert_eq!(r.phase(), Phase::BootConfirm);
    r.send(Msg::ConfirmBoot);
    assert_eq!(r.phase(), Phase::Downloading { done: 0, total: 231_000_000 + 1_200_000 });
    r.settle(|u| u.phase == Phase::Done);
    assert_eq!(*r.fake.want_boot.lock().unwrap(), Some(true));
    assert_eq!(*r.fake.install_boot.lock().unwrap(), Some(true));
    // changed=true but the device has this kernel already: straight to the pipeline, no --boot.
    let mut r = Rig::new(true);
    r.fake.set_plan(false, false);
    r.check_available();
    assert!(!r.app.settings.upd.boot_changed());
    assert_eq!(r.app.settings.upd.download_size(), Some(231_000_000));
    r.send(Msg::Install);
    assert_eq!(r.phase(), Phase::Downloading { done: 0, total: 231_000_000 });
    r.settle(|u| u.phase == Phase::Done);
    assert_eq!(*r.fake.want_boot.lock().unwrap(), Some(false));
    assert_eq!(*r.fake.install_boot.lock().unwrap(), Some(false));
}

#[test]
fn confirm_screen_has_an_ordinary_and_a_migration_variant() {
    let mut r = Rig::new(true);
    r.fake.set_plan(true, false);
    r.check_available();
    r.send(Msg::Install);
    assert_eq!(r.phase(), Phase::BootConfirm);
    assert!(!r.app.settings.upd.migration());
    let (h, b) = boot_copy(r.app.settings.upd.migration());
    assert!(h.contains("replaces the kernel") && b.contains("kept") && b.contains("20 seconds") && !b.contains("USB"), "{h} {b}");
    r.shot("update-boot-confirm");

    let mut r = Rig::new(true);
    r.fake.set_plan(true, true);
    r.check_available();
    r.send(Msg::Install);
    assert_eq!(r.phase(), Phase::BootConfirm);
    assert!(r.app.settings.upd.migration());
    let (h, b) = boot_copy(r.app.settings.upd.migration());
    assert!(h.contains("one time") && b.contains("start-up chooser") && b.contains("USB"), "{h} {b}");
    r.shot("update-boot-confirm-migration");
    // A migration that is not needed is no migration.
    r.app.settings.upd.plan = Some(BootPlan { needed: false, migration: true, reason: String::new() });
    assert!(!r.app.settings.upd.migration());
}

#[test]
fn boot_status_error_is_an_install_error_and_nothing_is_downloaded() {
    let mut r = Rig::new(true);
    *r.fake.plan.lock().unwrap() = Err("needs boot layout 2; update from the USB image".into());
    r.open();
    r.send(Msg::Check);
    r.settle(|u| matches!(u.phase, Phase::Failed { .. }));
    let Phase::Failed { msg, retry } = r.phase() else { unreachable!() };
    assert_eq!(msg, "This update cannot be installed on this device: needs boot layout 2; update from the USB image.");
    assert_eq!(retry, Retry::Check);
    assert_eq!(r.fake.downloads.load(Ordering::SeqCst), 0);
    let at = |t: i64| format!("<{t}>");
    assert_eq!(
        friendly(&SystemError::Unsupported("too old.".into()), 0, &at),
        "This update cannot be installed on this device: too old."
    );
    assert!(friendly(&SystemError::Install("x".into()), 0, &at).ends_with("The current system is unchanged."));
}

#[test]
fn stage_names_become_status_text() {
    assert_eq!(stage_text("write"), Some("Writing the system"));
    assert_eq!(stage_text("verify-written"), Some("Checking the system"));
    assert_eq!(stage_text("boot-check"), Some("Checking the kernel package"));
    assert_eq!(stage_text("boot-write"), Some("Writing the kernel"));
    assert_eq!(stage_text("boot-verify"), Some("Checking the kernel"));
    assert_eq!(stage_text("boot-selector"), Some("Installing the start-up chooser (one time)"));
    assert_eq!(stage_text("boot-activate"), Some("Finishing"));
    assert_eq!(stage_text("activate"), Some("Finishing"));
    for unknown in ["start", "verify-signature", "select-slot", "check-size", "something-new"] {
        assert_eq!(stage_text(unknown), None, "{unknown}");
    }
}

#[test]
fn install_stage_updates_the_status_and_unknown_stages_keep_it() {
    let mut r = Rig::new(false);
    r.check_available();
    r.app.settings.upd.phase = Phase::Installing(10);
    let fmt = |t: i64| format!("<{t}>");
    // before the bar is up the text is kept but nothing is redrawn
    r.app.settings.upd.phase = Phase::Verifying;
    assert!(apply(&mut r.app, Ev::Stage("write".into()), 0, &fmt).is_none());
    assert_eq!(r.app.settings.upd.stage_text, Some("Writing the system"));
    r.app.settings.upd.phase = Phase::Installing(10);
    assert!(apply(&mut r.app, Ev::Stage("boot-write".into()), 0, &fmt).is_some());
    assert_eq!(r.app.settings.upd.stage_text, Some("Writing the kernel"));
    assert!(apply(&mut r.app, Ev::Stage("something-new".into()), 0, &fmt).is_none());
    assert_eq!(r.app.settings.upd.stage_text, Some("Writing the kernel"));
    // the same stage again is not worth a redraw
    assert!(apply(&mut r.app, Ev::Stage("boot-write".into()), 0, &fmt).is_none());
    // a full run ends on the last known stage
    let mut r = Rig::new(false);
    r.check_available();
    r.send(Msg::Install);
    r.settle(|u| u.phase == Phase::Done);
    assert_eq!(r.app.settings.upd.stage_text, Some("Writing the kernel"));
}

// ---------------------------------------------------------------- Rosie

fn rosie_available() -> sys::Result<RosieCheck> {
    Ok(RosieCheck::Available(signed("0.3.0")))
}

/// What the page's check view lists, as the model has it.
fn results(r: &Rig) -> (SysRes, RosieRes) {
    (r.app.settings.upd.sys_res.clone(), r.app.settings.upd.rosie_res.clone())
}

#[test]
fn both_up_to_date() {
    let mut r = Rig::new(false);
    r.fake.set_check(|| Ok(CheckOutcome::UpToDate));
    r.fake.set_rosie(|| Ok(RosieCheck::UpToDate));
    r.open();
    r.send(Msg::Check);
    r.settle(|u| u.phase == Phase::UpToDate);
    assert_eq!(results(&r), (SysRes::UpToDate, RosieRes::UpToDate));
    assert_eq!(r.fake.checks.load(Ordering::SeqCst), 1);
    assert_eq!(r.fake.rosie_checks.load(Ordering::SeqCst), 1);
    assert!(!badge(&r.app));
    assert_eq!(r.app.prefs.str(PREF_ROSIE_AVAILABLE), Some(""));
    assert_eq!(row_value(&r.app), None);
}

#[test]
fn version_rows_say_built_in_or_update() {
    let mut r = Rig::new(false);
    assert_eq!(r.app.settings.upd.rosie_version(), env!("CARGO_PKG_VERSION"));
    r.open();
    r.shot("update-versions-builtin");
    *r.fake.rosie_running.lock().unwrap() = Some("0.2.0".into());
    r.open();
    assert_eq!(r.app.settings.upd.rosie_version(), "0.2.0");
    assert_eq!(r.app.settings.upd.rosie_running.as_deref(), Some("0.2.0"));
    r.shot("update-versions-package");
}

#[test]
fn only_rosie_available_installs_and_offers_the_restart() {
    let mut r = Rig::new(false);
    r.fake.set_check(|| Ok(CheckOutcome::UpToDate));
    r.fake.set_rosie(rosie_available);
    r.check_summary();
    assert_eq!(results(&r).0, SysRes::UpToDate);
    assert!(matches!(results(&r).1, RosieRes::Available(_)));
    assert_eq!(r.app.prefs.str(PREF_ROSIE_AVAILABLE), Some("0.3.0"));
    assert!(rosie_badge(&r.app) && badge(&r.app) && !system_badge(&r.app));
    assert_eq!(row_value(&r.app).as_deref(), Some("New Rosie"));
    r.shot("update-summary-rosie");
    // the staging directory is below the system one
    assert_eq!(r.app.settings.upd.rosie_staging, r.app.settings.upd.staging.join("rosie"));
    r.send(Msg::InstallRosie);
    assert_eq!(r.phase(), Phase::Downloading { done: 0, total: 8_000_000 });
    r.settle(|u| u.phase == Phase::Done);
    assert_eq!(r.fake.rosie_downloads.load(Ordering::SeqCst), 1);
    assert_eq!(r.fake.rosie_installs.load(Ordering::SeqCst), 1);
    assert_eq!(r.fake.installs.load(Ordering::SeqCst), 0, "the system is not touched");
    assert!(!r.app.settings.upd.rosie_staging.exists(), "staging cleaned after the install");
    assert_eq!(r.app.settings.upd.stage_text, Some("Installing"));
    r.shot("update-rosie-done");
    assert_eq!(r.fake.rosie_restarts.load(Ordering::SeqCst), 0, "Later keeps running");
    r.send(Msg::RestartRosie);
    assert_eq!(r.fake.rosie_restarts.load(Ordering::SeqCst), 1);
    assert_eq!(r.fake.reboots.load(Ordering::SeqCst), 0);
}

#[test]
fn restart_rosie_only_after_a_rosie_install() {
    let mut r = Rig::new(false);
    r.fake.set_rosie(rosie_available);
    r.check_summary();
    r.send(Msg::RestartRosie);
    assert_eq!(r.fake.rosie_restarts.load(Ordering::SeqCst), 0);
}

#[test]
fn rosie_install_progress_texts() {
    assert_eq!(rosie_stage_text("verify-signature"), Some("Checking the signature"));
    assert_eq!(rosie_stage_text("copy"), Some("Copying Rosie"));
    assert_eq!(rosie_stage_text("commit"), Some("Installing"));
    assert_eq!(rosie_stage_text("write"), None);
    assert_eq!(stage_text("copy"), None);
    let mut r = Rig::new(false);
    r.fake.set_rosie(rosie_available);
    r.check_summary();
    r.send(Msg::InstallRosie);
    r.settle(|u| u.phase == Phase::Done);
    r.app.settings.upd.phase = Phase::Installing(50);
    let fmt = |t: i64| format!("<{t}>");
    assert!(apply(&mut r.app, Ev::Stage("copy".into()), 0, &fmt).is_some());
    assert_eq!(r.app.settings.upd.stage_text, Some("Copying Rosie"));
    r.app.redraw(&mut r.p, Change::Content).unwrap();
}

#[test]
fn only_system_available_is_as_before() {
    let mut r = Rig::new(false);
    r.fake.set_rosie(|| Ok(RosieCheck::UpToDate));
    r.check_available();
    assert_eq!(results(&r), (SysRes::Available, RosieRes::UpToDate));
    assert_eq!(row_value(&r.app).as_deref(), Some("New"));
    r.send(Msg::Install);
    r.settle(|u| u.phase == Phase::Done);
    assert_eq!(r.fake.installs.load(Ordering::SeqCst), 1);
    assert_eq!(r.fake.rosie_installs.load(Ordering::SeqCst), 0);
    r.send(Msg::Restart);
    assert_eq!(r.fake.reboots.load(Ordering::SeqCst), 1);
    assert_eq!(r.fake.rosie_restarts.load(Ordering::SeqCst), 0);
}

#[test]
fn both_available_are_listed_and_independent() {
    let mut r = Rig::new(false);
    r.fake.set_rosie(rosie_available);
    r.check_summary();
    assert_eq!(results(&r).0, SysRes::Available);
    assert!(matches!(results(&r).1, RosieRes::Available(_)));
    assert_eq!(row_value(&r.app).as_deref(), Some("New + Rosie"));
    r.shot("update-summary-both");
    // both buttons are on the page
    let has = |r: &Rig, want: Msg| (0..1200).step_by(4).any(|y| (0..825).step_by(4).any(|x| r.app.hit(x, y).is_some_and(|(m, _)| m == AppMsg::Set(SMsg::Update(want.clone())))));
    assert!(has(&r, Msg::InstallRosie) && has(&r, Msg::ShowSystem));
    // the system part opens its notes and installs as before
    r.send(Msg::ShowSystem);
    assert_eq!(r.phase(), Phase::Available);
    r.send(Msg::Install);
    r.settle(|u| u.phase == Phase::Done);
    assert_eq!(r.fake.installs.load(Ordering::SeqCst), 1);
    assert_eq!(r.fake.rosie_installs.load(Ordering::SeqCst), 0);
}

#[test]
fn a_system_release_that_needs_a_newer_rosie_says_so_next_to_the_rosie_update() {
    let mut r = Rig::new(false);
    r.fake.set_check(|| Err(SystemError::MinRosie { need: "0.3.0".into(), have: "0.2.0".into() }));
    r.fake.set_rosie(rosie_available);
    r.check_summary();
    let SysRes::Failed(m) = results(&r).0 else { panic!("{:?}", results(&r)) };
    assert!(m.contains("needs Rosie 0.3.0") && m.contains("Update Rosie first"), "{m}");
    assert!(matches!(results(&r).1, RosieRes::Available(_)), "the system failure does not hide Rosie");
    r.shot("update-summary-min-rosie");
    r.send(Msg::InstallRosie);
    r.settle(|u| u.phase == Phase::Done);
}

#[test]
fn rosie_check_fails_but_the_system_result_stands() {
    let mut r = Rig::new(false);
    r.fake.set_rosie(|| Err(SystemError::Offline));
    r.check_available();
    let RosieRes::Failed(m) = results(&r).1 else { panic!() };
    assert_eq!(m, "No network. Connect to Wi-Fi and try again.");
    assert_eq!(results(&r).0, SysRes::Available);
    assert_eq!(r.app.prefs.str(PREF_AVAILABLE), Some("1.4.0"));
    assert_eq!(r.app.prefs.str(PREF_ROSIE_AVAILABLE), None, "a failure leaves the stored value alone");
    r.app.redraw(&mut r.p, Change::Content).unwrap();
    // system up to date, Rosie failing: the page is up to date and shows the Rosie failure
    let mut r = Rig::new(false);
    r.fake.set_check(|| Ok(CheckOutcome::UpToDate));
    r.fake.set_rosie(|| Err(SystemError::Signature("x".into())));
    r.open();
    r.send(Msg::Check);
    r.settle(|u| u.phase == Phase::UpToDate);
    assert!(matches!(results(&r), (SysRes::UpToDate, RosieRes::Failed(_))));
    r.shot("update-rosie-check-failed");
}

#[test]
fn system_check_fails_but_the_rosie_result_stands() {
    let mut r = Rig::new(false);
    r.fake.set_check(|| Err(SystemError::Offline));
    r.fake.set_rosie(|| Ok(RosieCheck::UpToDate));
    r.open();
    r.send(Msg::Check);
    r.settle(|u| matches!(u.phase, Phase::Failed { .. }));
    let Phase::Failed { msg, retry } = r.phase() else { unreachable!() };
    assert_eq!((msg.as_str(), retry), ("No network. Connect to Wi-Fi and try again.", Retry::Check));
    assert_eq!(results(&r).1, RosieRes::UpToDate);
    r.shot("update-system-check-failed");
    // the retry works
    r.fake.set_check(|| Ok(CheckOutcome::UpToDate));
    r.send(Msg::Retry);
    r.settle(|u| u.phase == Phase::UpToDate);
}

#[test]
fn incompatible_rosie_has_no_button() {
    let mut r = Rig::new(false);
    r.fake.set_check(|| Ok(CheckOutcome::UpToDate));
    r.fake.set_rosie(|| Ok(RosieCheck::Incompatible(signed("0.9.0").manifest)));
    r.open();
    r.send(Msg::Check);
    r.settle(|u| u.phase == Phase::UpToDate);
    assert_eq!(results(&r).1, RosieRes::Incompatible("0.9.0".into()));
    assert_eq!(r.app.prefs.str(PREF_ROSIE_AVAILABLE), Some(""), "not offered");
    r.send(Msg::InstallRosie);
    assert_eq!(r.phase(), Phase::UpToDate);
    assert_eq!(r.fake.rosie_downloads.load(Ordering::SeqCst), 0);
    r.shot("update-rosie-incompatible");
}

#[test]
fn a_system_without_the_launcher_only_updates_the_system() {
    let mut r = Rig::new(false);
    r.fake.set_check(|| Ok(CheckOutcome::UpToDate));
    // `launch` stays None; the Rosie check must not even be asked
    r.open();
    r.send(Msg::Check);
    r.settle(|u| u.phase == Phase::UpToDate);
    assert_eq!(results(&r).1, RosieRes::NoLauncher);
    assert_eq!(r.fake.rosie_checks.load(Ordering::SeqCst), 0);
    assert_eq!(r.app.prefs.str(PREF_ROSIE_AVAILABLE), Some(""));
    r.shot("update-no-launcher");
}

#[test]
fn the_launcher_notice_is_shown_once_and_then_cleared() {
    assert_eq!(
        notice_text("0.3.0 abandoned: crashed at start; running 0.2.0"),
        "Rosie 0.3.0 did not start properly (crashed at start) and was set aside; running 0.2.0."
    );
    assert_eq!(notice_text("something else"), "Rosie: something else");
    let mut r = Rig::new(false);
    *r.fake.launch.lock().unwrap() = launch_ok(Some("0.3.0 abandoned: hung; running 0.2.0"));
    r.open();
    r.settle(|u| u.rosie_notice.is_some());
    assert_eq!(r.app.settings.upd.rosie_notice.as_deref(), Some("Rosie 0.3.0 did not start properly (hung) and was set aside; running 0.2.0."));
    let t = Instant::now();
    while r.fake.notices_cleared.load(Ordering::SeqCst) == 0 {
        assert!(t.elapsed() < Duration::from_secs(5), "never cleared");
        std::thread::sleep(Duration::from_millis(5));
    }
    r.shot("update-rosie-notice");
    // the launcher forgot it: the next time the page opens there is none
    *r.fake.launch.lock().unwrap() = launch_ok(None);
    r.open();
    r.settle(|u| !u.wants_tick());
    assert_eq!(r.app.settings.upd.rosie_notice, None);
    assert_eq!(r.fake.notices_cleared.load(Ordering::SeqCst), 1);
}

#[test]
fn auto_check_stores_the_rosie_version_and_never_downloads() {
    let mut r = auto_rig(false);
    r.fake.set_check(|| Ok(CheckOutcome::UpToDate));
    r.fake.set_rosie(rosie_available);
    run_auto(&mut r);
    assert_eq!(r.app.prefs.str(PREF_ROSIE_AVAILABLE), Some("0.3.0"));
    assert_eq!(r.app.prefs.str(PREF_AVAILABLE), None);
    assert!(badge(&r.app));
    assert_eq!(row_value(&r.app).as_deref(), Some("New Rosie"));
    assert_eq!(r.fake.rosie_downloads.load(Ordering::SeqCst), 0);
    assert_eq!(r.phase(), Phase::Idle, "an automatic check does not open anything");
    // the idle page names it
    r.open();
    r.shot("update-idle-rosie-known");
    // once running, the badge goes
    *r.fake.rosie_running.lock().unwrap() = Some("0.3.0".into());
    r.open();
    assert!(!rosie_badge(&r.app));
    // both known
    r.app.prefs.set(PREF_AVAILABLE, "1.4.0");
    *r.fake.rosie_running.lock().unwrap() = None;
    r.open();
    assert_eq!(row_value(&r.app).as_deref(), Some("New + Rosie"));
}

#[test]
fn auto_check_with_a_failing_rosie_part_keeps_the_system_result() {
    let mut r = auto_rig(false);
    r.fake.set_rosie(|| Err(SystemError::Offline));
    run_auto(&mut r);
    assert_eq!(r.app.prefs.str(PREF_AVAILABLE), Some("1.4.0"));
    assert_eq!(r.app.prefs.str(PREF_ROSIE_AVAILABLE), None);
    assert_eq!(r.phase(), Phase::Idle);
}

#[test]
fn rosie_install_error_shows_the_launchers_text_and_retry_works() {
    let mut r = Rig::new(false);
    r.fake.set_check(|| Ok(CheckOutcome::UpToDate));
    r.fake.set_rosie(rosie_available);
    *r.fake.rosie_install_err.lock().unwrap() = Some("0.3.0 is not newer than the built-in".into());
    r.check_summary();
    r.send(Msg::InstallRosie);
    r.settle(|u| matches!(u.phase, Phase::Failed { .. }));
    let Phase::Failed { msg, retry } = r.phase() else { unreachable!() };
    assert!(msg.contains("0.3.0 is not newer than the built-in") && msg.contains("unchanged") && !msg.contains("system"), "{msg}");
    assert_eq!(retry, Retry::Install);
    r.shot("update-rosie-install-failed");
    *r.fake.rosie_install_err.lock().unwrap() = None;
    r.send(Msg::Retry);
    r.settle(|u| u.phase == Phase::Done);
    assert_eq!(r.fake.rosie_installs.load(Ordering::SeqCst), 2);
    assert_eq!(r.fake.installs.load(Ordering::SeqCst), 0);
}

#[test]
fn rosie_error_messages() {
    let at = |t: i64| format!("<{t}>");
    assert!(friendly_rosie(&SystemError::Install("boom".into()), 0, &at).starts_with("The Rosie install failed: boom."));
    assert_eq!(friendly_rosie(&SystemError::Unsupported("x".into()), 0, &at), "Rosie updates need a newer system.");
    assert_eq!(friendly_rosie(&SystemError::Offline, 0, &at), friendly(&SystemError::Offline, 0, &at));
}
