//! The computer standing in for the device: a screen kept in memory (written out as
//! PNG on request), and input from a script. Used by tests and by `rosie --sim`.

use crate::{
    Battery, BatteryState, BootTarget, Display, Event, Frame, Input, Light, Platform, Power,
    Refresh, Wifi, WifiNetwork, WifiState, WifiStatus,
};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::io;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

/// The PB970 in portrait.
pub const WIDTH: u32 = 825;
pub const HEIGHT: u32 = 1200;
pub const DPI: u32 = 150;

/// What a test can look at and drive while the app runs.
#[derive(Default)]
pub struct SimState {
    /// How long every free-space query sleeps (a FAT32 card's first statvfs is slow); tests
    /// set it to prove the UI does not wait for it.
    pub space_delay_ms: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// How many free-space queries ran.
    pub space_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// What the sim's power control was asked to do, in order ("power_off", "reboot",
    /// "reboot_to Fel", "suspend", ...); a quick-start request (`System::quickstart_arm`)
    /// is in it too, as "quickstart arm", so its place before "power_off" can be checked.
    pub power_log: Vec<String>,
    /// The next this many suspend attempts fail with EBUSY (as eros's driver may).
    pub suspend_busy: u32,
    /// The wake alarm last armed (`None`: cleared).
    pub wake_alarm: Option<i64>,
    /// The next this many suspends end by the alarm (as an overnight wake does).
    pub alarm_wakes: u32,
    /// Why the last suspend returned.
    pub last_wake: crate::WakeReason,
    /// The sim's Wi-Fi radio and world; tests may change it between steps.
    pub wifi: SimWifiState,
    /// Whether the Wi-Fi interface exists (a probe finds it only then).
    pub wifi_present: bool,
    /// The screen as the panel would show it after every update so far.
    pub screen: Vec<u8>,
    /// Pixels shown by a `Waveform::Fast` refresh and not yet cleaned by a quality
    /// refresh (same size as `screen`).
    pub fast: Vec<bool>,
    /// Tests set this to make the sim report no Fast mode in `Display::caps`.
    pub fast_unavailable: bool,
    /// [`Display::game_mode`] is on.
    pub game: bool,
    pub width: u32,
    pub height: u32,
    /// Every refresh asked for, in order.
    pub refreshes: Vec<Refresh>,
    /// Batches of events still to be delivered; each `poll` hands out one batch.
    pub script: VecDeque<Vec<Event>>,
    /// The sim's SD slot (see `SimSd`).
    pub sd: SimSd,
    /// The sim's USB connection to a computer (see `SimUsb`).
    pub usb: SimUsb,
    /// The sim's USB host mode (`ROSIE_SIM_USBHOST`, see `SimUsbHost`).
    pub usbhost: SimUsbHostState,
    /// What the status light tool was asked to do ("apply charging+storage", ...).
    pub led_log: Vec<String>,
}

/// The sim's SD card. Its files are the folder `<root>/sd` (`SimSystem::sd_mount_point`),
/// which exists whatever the state, as a real card's content stays in the card: the app
/// must go by the state.
#[derive(Default)]
pub struct SimSd {
    pub state: crate::storage::SdState,
    /// Eject is refused with "SD card is busy" while set.
    pub busy: bool,
    /// How many ejects succeeded.
    pub ejects: u32,
}

/// The sim's USB port. Tests drive it like a person and a computer would: `usb_plug`,
/// `usb_unplug`, `usb_eject`. `usb_connect` hides the books folder (`<root>/books` becomes
/// `<root>/books.exported`, where `host_dir` writes as the computer) as an unmounted
/// partition is hidden, so anything that still reads it shows up as a failure.
#[derive(Default)]
pub struct SimUsb {
    pub state: crate::storage::UsbState,
    /// Connect is refused with this reason while set (a file system is busy).
    pub busy: Option<String>,
    pub connects: u32,
    pub disconnects: u32,
}

impl SimState {
    /// Plug in a computer (not a charger): the host enumerates the device.
    pub fn usb_plug(&mut self) {
        if !self.usb.state.plugged() {
            self.usb.state = crate::storage::UsbState::Host;
        }
    }
    /// Unplug the cable (or leave it on a charger): whatever was exported is gone.
    pub fn usb_unplug(&mut self) {
        self.usb.state = crate::storage::UsbState::Idle;
    }
    /// The computer ejects the drives: the daemon takes the storage back and mounts it.
    pub fn usb_eject(&mut self) {
        if self.usb.state.is_exported() {
            self.usb.state = crate::storage::UsbState::Host;
        }
    }
}

impl SimState {
    /// Put a card in: mounted at once, as `eros-sdmount` does.
    pub fn sd_insert(&mut self) {
        self.sd.state = crate::storage::SdState::Mounted { dev: "/dev/mmcblk0p1".into(), fstype: "vfat".into() };
    }
    /// Pull the card out.
    pub fn sd_remove(&mut self) {
        self.sd.state = crate::storage::SdState::Absent;
    }
}

impl SimState {
    /// How many pixels are marked as shown by Fast and not yet cleaned.
    pub fn fast_pixels(&self) -> usize {
        self.fast.iter().filter(|&&f| f).count()
    }
    /// Bounding box of the marked Fast pixels.
    pub fn fast_rect(&self) -> Option<crate::Rect> {
        let w = self.width as usize;
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
        for (i, _) in self.fast.iter().enumerate().filter(|(_, &f)| f) {
            let (x, y) = (i % w, i / w);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + 1);
            y1 = y1.max(y + 1);
        }
        (x1 > 0).then(|| crate::Rect::new(x0 as i32, y0 as i32, (x1 - x0) as u32, (y1 - y0) as u32))
    }
    /// Write the screen as an 8-bit grey PNG.
    pub fn save_png(&self, path: &Path) -> io::Result<()> {
        let file = std::fs::File::create(path)?;
        let mut enc = png::Encoder::new(io::BufWriter::new(file), self.width, self.height);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().map_err(io::Error::other)?;
        w.write_image_data(&self.screen).map_err(io::Error::other)
    }
}

pub type SimHandle = Rc<RefCell<SimState>>;

struct SimDisplay(SimHandle);

impl Display for SimDisplay {
    fn size(&self) -> (u32, u32) {
        let s = self.0.borrow();
        (s.width, s.height)
    }
    fn dpi(&self) -> u32 {
        DPI
    }
    fn present(&mut self, frame: &Frame, refresh: &[Refresh]) -> io::Result<()> {
        let mut s = self.0.borrow_mut();
        let full = crate::Rect::new(0, 0, s.width, s.height);
        for r in refresh {
            let a = r.rect.intersect(&full);
            for y in a.y..a.bottom() {
                let start = (y as u32 * s.width + a.x as u32) as usize;
                let end = start + a.w as usize;
                if matches!(r.waveform, crate::Waveform::Fast | crate::Waveform::Direct) {
                    for i in start..end {
                        s.screen[i] = if frame.pixels[i] < 128 { 0 } else { 255 };
                        s.fast[i] = true;
                    }
                } else {
                    s.screen[start..end].copy_from_slice(&frame.pixels[start..end]);
                    s.fast[start..end].fill(false);
                }
            }
            s.refreshes.push(*r);
        }
        Ok(())
    }
    fn wait_idle(&mut self, _timeout: Duration) -> io::Result<()> {
        Ok(())
    }
    fn caps(&mut self) -> crate::DisplayCaps {
        crate::DisplayCaps { fast: !self.0.borrow().fast_unavailable, direct: false, temperature: Some(22) }
    }
    fn game_mode(&mut self, on: bool) {
        self.0.borrow_mut().game = on;
    }
    fn read_rect(&mut self, r: crate::Rect, out: &mut [u8]) -> io::Result<bool> {
        let s = self.0.borrow();
        let r = r.intersect(&crate::Rect::new(0, 0, s.width, s.height));
        for (i, y) in (r.y..r.bottom()).enumerate() {
            let start = (y as u32 * s.width + r.x as u32) as usize;
            out[i * r.w as usize..(i + 1) * r.w as usize].copy_from_slice(&s.screen[start..start + r.w as usize]);
        }
        Ok(true)
    }
}

struct SimInput(SimHandle);

impl Input for SimInput {
    fn poll(&mut self, _timeout: Option<Duration>) -> io::Result<Vec<Event>> {
        Ok(self.0.borrow_mut().script.pop_front().unwrap_or_default())
    }
}

/// A headless device: white screen, light (60, 40), battery 76 %, recording power
/// control, Wi-Fi, and files under the system temp dir (`rosie-sim`).
pub fn headless() -> (Platform, SimHandle) {
    headless_in(&std::env::temp_dir().join("rosie-sim"))
}

/// `headless`, with books, data, logos and boot assets under `root` (see `SimSystem`).
pub fn headless_in(root: &Path) -> (Platform, SimHandle) {
    headless_with(root, true)
}

/// `headless_in` whose Wi-Fi interface does not exist yet: it appears when a test sets
/// `SimState::wifi_present` (what the driver probe race does on the device).
pub fn headless_late_wifi_in(root: &Path) -> (Platform, SimHandle) {
    headless_with(root, false)
}

fn headless_with(root: &Path, wifi_present: bool) -> (Platform, SimHandle) {
    let state = Rc::new(RefCell::new(SimState {
        screen: vec![255; (WIDTH * HEIGHT) as usize],
        fast: vec![false; (WIDTH * HEIGHT) as usize],
        game: false,
        width: WIDTH,
        height: HEIGHT,
        wifi_present,
        usbhost: SimUsbHostState::from_env(),
        ..Default::default()
    }));
    let platform = Platform {
        name: "sim",
        display: Box::new(SimDisplay(state.clone())),
        input: Box::new(SimInput(state.clone())),
        light: Some(Box::new(SimLight { value: (60, 40) })),
        usbhost: SimUsbHost::available_from_env().then(|| Box::new(SimUsbHost(state.clone())) as Box<dyn crate::UsbHost>),
        accel: SimAccel::from_env().map(|a| Box::new(a) as Box<dyn crate::Accel>),
        battery: Some(Box::new(SimBattery {
            state: BatteryState {
                percent: 76,
                charging: false,
            },
        })),
        power: Some(Box::new(SimPower(state.clone()))),
        clock: Box::new(SimClock {
            unix: SIM_UNIX,
            offset: 0,
            h12: false,
        }),
        wifi: wifi_present.then(|| Box::new(SimWifi(state.clone())) as Box<dyn Wifi>),
        wifi_probe: Some({
            let st = state.clone();
            Box::new(move || st.borrow().wifi_present.then(|| Box::new(SimWifi(st.clone())) as Box<dyn Wifi>))
        }),
        system: Box::new(SimSystem {
            root: root.to_path_buf(),
            sim: state.clone(),
        }),
    };
    (platform, state)
}

/// The sim retries as eros does, without making tests wait 300 ms.
const SUSPEND_RETRY_GAP: Duration = Duration::from_millis(1);

/// 2026-12-08 09:41 UTC: the sim's clock stands still so pictures are deterministic.
pub const SIM_UNIX: i64 = 1_796_722_860;

pub struct SimClock {
    pub unix: i64,
    pub offset: i32,
    pub h12: bool,
}

impl crate::Clock for SimClock {
    fn unix(&self) -> i64 {
        self.unix
    }
    fn utc_offset(&self) -> i32 {
        self.offset
    }
    fn set_unix(&mut self, secs: i64) -> io::Result<()> {
        self.unix = secs;
        Ok(())
    }
    fn set_utc_offset(&mut self, offset_s: i32) -> io::Result<()> {
        self.offset = offset_s;
        Ok(())
    }
    fn hour24(&self) -> bool {
        !self.h12
    }
    fn set_hour24(&mut self, on: bool) -> io::Result<()> {
        self.h12 = !on;
        Ok(())
    }
}

pub struct SimLight {
    pub value: (u8, u8),
}

impl Light for SimLight {
    fn set(&mut self, brightness: u8, warmth: u8) -> io::Result<()> {
        self.value = (brightness.min(100), warmth.min(100));
        Ok(())
    }
    fn get(&self) -> (u8, u8) {
        self.value
    }
}

pub struct SimBattery {
    pub state: BatteryState,
}

impl Battery for SimBattery {
    fn state(&self) -> Option<BatteryState> {
        Some(self.state)
    }
}

/// Records what it was asked into `SimState::power_log`; never stops anything.
pub struct SimPower(pub SimHandle);

impl Power for SimPower {
    fn power_off(&mut self) -> io::Result<()> {
        self.0.borrow_mut().power_log.push("power_off".into());
        Ok(())
    }
    fn reboot(&mut self) -> io::Result<()> {
        self.0.borrow_mut().power_log.push("reboot".into());
        Ok(())
    }
    fn reboot_to(&mut self, target: BootTarget) -> io::Result<()> {
        let line = match target {
            BootTarget::Normal => "reboot".to_string(),
            t => format!("reboot_to {t:?}"),
        };
        self.0.borrow_mut().power_log.push(line);
        Ok(())
    }
    fn suspend(&mut self) -> io::Result<()> {
        let st = self.0.clone();
        crate::retry_busy(crate::SUSPEND_RETRIES, SUSPEND_RETRY_GAP, move || {
            let mut s = st.borrow_mut();
            if s.suspend_busy > 0 {
                s.suspend_busy -= 1;
                s.power_log.push("suspend busy".into());
                return Err(io::Error::from_raw_os_error(16));
            }
            s.power_log.push("suspend".into());
            s.last_wake = if s.alarm_wakes > 0 && s.wake_alarm.is_some() {
                s.alarm_wakes -= 1;
                crate::WakeReason::Alarm
            } else {
                crate::WakeReason::Other
            };
            s.wake_alarm = None;
            Ok(())
        })
    }
    fn set_wake_alarm(&mut self, at_unix: Option<i64>) -> io::Result<()> {
        let mut s = self.0.borrow_mut();
        s.wake_alarm = at_unix;
        if let Some(t) = at_unix {
            s.power_log.push(format!("alarm {t}"));
        }
        Ok(())
    }
    fn last_wake(&self) -> crate::WakeReason {
        self.0.borrow().last_wake
    }
    fn restore_lights(&mut self) {
        self.0.borrow_mut().power_log.push("lights".into());
    }
}

/// The sim's Wi-Fi world.
#[derive(Clone, Debug)]
pub struct SimWifiState {
    pub enabled: bool,
    pub state: WifiState,
    /// SSID joined (or being joined, or last failed).
    pub current: Option<String>,
    /// What a scan finds (all of it, strongest first).
    pub networks: Vec<WifiNetwork>,
    /// Saved SSIDs.
    pub saved: Vec<String>,
    /// The passphrase every secured network accepts.
    pub password: String,
    pub ip: String,
    pub mac: String,
    /// Scans asked for.
    pub scans: u32,
}

impl Default for SimWifiState {
    fn default() -> Self {
        let net = |ssid: &str, signal, secured| WifiNetwork {
            ssid: ssid.into(),
            signal,
            secured,
            saved: false,
        };
        let mut s = SimWifiState {
            enabled: true,
            state: WifiState::Connected,
            current: Some("Hearth".into()),
            networks: vec![
                net("Hearth", 80, true),
                net("Library Guest", 64, false),
                net("Meridian 5G", 45, true),
                net("Corner Cafe", 30, true),
            ],
            saved: vec!["Hearth".into(), "Corner Cafe".into()],
            password: "password".into(),
            ip: "192.168.1.42".into(),
            mac: SIM_MAC.into(),
            scans: 0,
        };
        s.mark_saved();
        s
    }
}

pub const SIM_MAC: &str = "02:0a:3b:4c:5d:6e";

impl SimWifiState {
    fn mark_saved(&mut self) {
        let saved = self.saved.clone();
        for n in &mut self.networks {
            n.saved = saved.contains(&n.ssid);
        }
    }
}

pub struct SimWifi(pub SimHandle);

impl Wifi for SimWifi {
    fn enabled(&self) -> bool {
        self.0.borrow().wifi.enabled
    }
    fn set_enabled(&mut self, on: bool) -> io::Result<()> {
        let w = &mut self.0.borrow_mut().wifi;
        w.enabled = on;
        if on {
            // Auto-join the strongest saved network in range.
            let best = w
                .networks
                .iter()
                .find(|n| w.saved.contains(&n.ssid))
                .map(|n| n.ssid.clone());
            w.state = if best.is_some() {
                WifiState::Connected
            } else {
                WifiState::Disconnected
            };
            w.current = best;
        } else {
            w.state = WifiState::Off;
            w.current = None;
        }
        Ok(())
    }
    fn scan(&mut self) -> io::Result<()> {
        let w = &mut self.0.borrow_mut().wifi;
        if !w.enabled {
            return Err(io::Error::other("Wi-Fi is off"));
        }
        w.scans += 1;
        Ok(())
    }
    fn results(&mut self) -> io::Result<Vec<WifiNetwork>> {
        let w = &mut self.0.borrow_mut().wifi;
        if !w.enabled {
            return Ok(Vec::new());
        }
        w.mark_saved();
        let mut v = w.networks.clone();
        v.sort_by(|a, b| b.signal.cmp(&a.signal));
        Ok(v)
    }
    fn status(&mut self) -> io::Result<WifiStatus> {
        let st = self.0.borrow();
        let w = &st.wifi;
        let connected = w.state == WifiState::Connected;
        let signal = w
            .current
            .as_ref()
            .filter(|_| connected)
            .and_then(|c| w.networks.iter().find(|n| &n.ssid == c))
            .map(|n| n.signal);
        Ok(WifiStatus {
            state: w.state.clone(),
            ssid: w.current.clone().filter(|_| connected),
            ip: connected.then(|| w.ip.clone()),
            mac: w.enabled.then(|| w.mac.clone()),
            signal,
        })
    }
    fn saved(&mut self) -> io::Result<Vec<String>> {
        Ok(self.0.borrow().wifi.saved.clone())
    }
    fn connect(&mut self, ssid: &str, psk: Option<&str>) -> io::Result<()> {
        let w = &mut self.0.borrow_mut().wifi;
        if !w.enabled {
            return Err(io::Error::other("Wi-Fi is off"));
        }
        let Some(net) = w.networks.iter().find(|n| n.ssid == ssid).cloned() else {
            w.state = WifiState::Failed("Network not found".into());
            w.current = None;
            return Ok(());
        };
        let known = w.saved.iter().any(|s| s == ssid);
        let ok = match (net.secured, psk) {
            (false, _) => true,
            (true, Some(p)) => p == w.password,
            (true, None) => known,
        };
        if ok {
            if !known {
                w.saved.push(ssid.to_string());
            }
            w.state = WifiState::Connected;
            w.current = Some(ssid.to_string());
        } else {
            w.state = WifiState::Failed(
                if psk.is_some() {
                    "Wrong password"
                } else {
                    "Password needed"
                }
                .into(),
            );
            w.current = None;
        }
        w.mark_saved();
        Ok(())
    }
    fn forget(&mut self, ssid: &str) -> io::Result<()> {
        let w = &mut self.0.borrow_mut().wifi;
        w.saved.retain(|s| s != ssid);
        if w.current.as_deref() == Some(ssid) && w.state == WifiState::Connected {
            w.current = None;
            w.state = if w.enabled {
                WifiState::Disconnected
            } else {
                WifiState::Off
            };
        }
        w.mark_saved();
        Ok(())
    }
    fn disconnect(&mut self) -> io::Result<()> {
        let w = &mut self.0.borrow_mut().wifi;
        if w.enabled {
            w.state = WifiState::Disconnected;
            w.current = None;
        }
        Ok(())
    }
}

/// Fixed uptime for the Device info screen.
pub const SIM_UPTIME_S: u64 = 3 * 3600 + 25 * 60 + 12;

/// Paths under `root`; fixed device facts.
pub struct SimSystem {
    pub root: std::path::PathBuf,
    pub sim: SimHandle,
}

impl crate::System for SimSystem {
    fn space(&self, path: &Path) -> Option<(u64, u64)> {
        (self.space_fn())(path)
    }
    fn space_fn(&self) -> crate::SpaceFn {
        let sd = self.root.join("sd");
        let (delay, calls) = {
            let s = self.sim.borrow();
            (s.space_delay_ms.clone(), s.space_calls.clone())
        };
        std::sync::Arc::new(move |path: &Path| {
            const GB: u64 = 1024 * 1024 * 1024;
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let ms = delay.load(std::sync::atomic::Ordering::SeqCst);
            if ms > 0 {
                std::thread::sleep(Duration::from_millis(ms));
            }
            if path.starts_with(&sd) {
                Some((29 * GB + GB / 2, 21 * GB + GB / 4))
            } else {
                Some((6 * GB + GB * 7 / 10, 4 * GB + GB / 4))
            }
        })
    }
    fn paths(&self) -> crate::Paths {
        crate::Paths {
            books: self.root.join("books"),
            data: self.root.join("data"),
            logos: self.root.join("logos"),
            boot_assets: self.root.join("boot-assets"),
        }
    }
    fn info(&self) -> crate::DeviceInfo {
        const GB: u64 = 1024 * 1024 * 1024;
        let storage = vec![
            ("Internal storage".to_string(), 6 * GB + GB * 7 / 10, 4 * GB + GB / 4),
            ("System".to_string(), 96 * 1024 * 1024, 41 * 1024 * 1024),
        ];
        crate::DeviceInfo {
            model: "PocketBook InkPad Lite (PB970)".into(),
            soc: "Allwinner B288".into(),
            cpu: "2 x Cortex-A7, 1.0 GHz".into(),
            ram_total_kb: Some(512 * 1024),
            ram_free_kb: Some(231_412),
            storage,
            screen: "825 x 1200, 150 dpi, 16 greys".into(),
            wifi_mac: Some(SIM_MAC.into()),
            os: "eros 0.1".into(),
            kernel: "7.4.0-eros #12 SMP PREEMPT Mon Dec 7 21:08:44 UTC 2026".into(),
            uptime_s: Some(SIM_UPTIME_S),
            serial: Some("B288-0000-1337".into()),
        }
    }
    fn sd_mount_point(&self) -> Option<std::path::PathBuf> {
        Some(self.root.join("sd"))
    }
    fn sd_state(&self) -> Option<crate::storage::SdState> {
        Some(self.sim.borrow().sd.state.clone())
    }
    fn sd_eject(&mut self) -> io::Result<()> {
        use crate::storage::SdState;
        let mut s = self.sim.borrow_mut();
        if !s.sd.state.is_mounted() {
            return Err(io::Error::other("no SD card is mounted"));
        }
        if s.sd.busy {
            return Err(io::Error::other(crate::storage::SD_BUSY));
        }
        s.sd.state = SdState::Ejected;
        s.sd.ejects += 1;
        Ok(())
    }
    fn sd_mount(&mut self) -> io::Result<()> {
        let mut s = self.sim.borrow_mut();
        if s.sd.state == crate::storage::SdState::Ejected {
            s.sd_insert();
            Ok(())
        } else {
            Err(io::Error::other("no SD card to mount"))
        }
    }
    fn usb_state(&self) -> Option<crate::storage::UsbState> {
        let s = self.sim.borrow();
        let hidden = self.root.join("books.exported").exists();
        // The files return when the state leaves `exported` (unplug, eject), as on eros.
        if hidden && !s.usb.state.is_exported() {
            let _ = std::fs::rename(self.root.join("books.exported"), self.root.join("books"));
        }
        Some(s.usb.state.clone())
    }
    fn usb_connect(&mut self) -> io::Result<()> {
        use crate::storage::UsbState;
        let mut s = self.sim.borrow_mut();
        if s.usb.state != UsbState::Host {
            return Err(io::Error::other("not connected to a computer"));
        }
        if let Some(r) = s.usb.busy.clone() {
            s.usb.state = UsbState::Busy(r.clone());
            return Err(io::Error::other(r));
        }
        match std::fs::rename(self.root.join("books"), self.root.join("books.exported")) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => std::fs::create_dir_all(self.root.join("books.exported"))?,
            r => r?,
        }
        s.usb.state = UsbState::Exported { internal: true, sd: s.sd.state.is_mounted() };
        s.usb.connects += 1;
        Ok(())
    }
    fn usb_disconnect(&mut self) -> io::Result<()> {
        use crate::storage::UsbState;
        let mut s = self.sim.borrow_mut();
        if self.root.join("books.exported").exists() {
            std::fs::rename(self.root.join("books.exported"), self.root.join("books"))?;
        }
        if s.usb.state.is_exported() {
            s.usb.state = UsbState::Host;
            s.usb.disconnects += 1;
        }
        Ok(())
    }
    fn ssh_wifi(&self) -> crate::SshWifi {
        let on = std::fs::read_to_string(self.root.join("books/eros/ssh-wifi")).map(|t| t.trim() == "on").unwrap_or(false);
        crate::SshWifi { on, keys: crate::storage::has_ssh_keys(&self.root.join("books/eros/ssh/authorized_keys")) }
    }
    fn set_ssh_wifi(&mut self, on: bool) -> io::Result<()> {
        if on && !self.ssh_wifi().keys {
            return Err(io::Error::other(crate::SSH_NO_KEYS));
        }
        let f = self.root.join("books/eros/ssh-wifi");
        if let Some(d) = f.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(f, if on { "on\n" } else { "off\n" })?;
        self.sim.borrow_mut().led_log.push(format!("ssh-wifi {}", if on { "on" } else { "off" }));
        Ok(())
    }
    fn status_light(&self) -> crate::storage::StatusLight {
        std::fs::read_to_string(self.root.join("books/eros/status-light")).map(|t| crate::storage::StatusLight::parse(&t)).unwrap_or_default()
    }
    fn set_status_light(&mut self, l: crate::storage::StatusLight) -> io::Result<()> {
        let f = self.root.join("books/eros/status-light");
        if let Some(d) = f.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(f, format!("{}\n", l.word()))?;
        self.sim.borrow_mut().led_log.push(format!("apply {}", l.word()));
        Ok(())
    }
    fn quickstart_arm(&mut self) -> io::Result<()> {
        self.sim.borrow_mut().power_log.push("quickstart arm".into());
        Ok(())
    }
    fn logs(&self, max: usize) -> Vec<String> {
        let all = sim_logs();
        let skip = all.len().saturating_sub(max);
        all[skip..].to_vec()
    }
}

fn sim_logs() -> Vec<String> {
    const L: &[&str] = &[
        "[    0.000000] Booting Linux on physical CPU 0x0",
        "[    0.000000] Linux version 7.4.0-eros (eros@build) #12 SMP PREEMPT",
        "[    0.000000] CPU: ARMv7 Processor [410fc075] revision 5 (ARMv7), cr=10c5387d",
        "[    0.000000] Machine model: PocketBook InkPad Lite (PB970)",
        "[    0.000000] Memory: 497204K/524288K available",
        "[    0.103312] smp: Brought up 1 node, 2 CPUs",
        "[    0.241907] sunxi-mmc 1c0f000.mmc: initialized, max. request size: 16384 KB",
        "[    0.318440] mmc0: new high speed SDHC card at address aaaa",
        "[    0.320118] mmcblk0: mmc0:aaaa SD32G 29.7 GiB",
        "[    0.402251] axp20x-i2c 0-0034: AXP221 found",
        "[    0.512887] input: axp20x-pek as /devices/axp20x-pek/input/input0",
        "[    0.690012] eros-eink: panel 1200x825, waveform loaded (EWF)",
        "[    0.771204] input: ft5x06 as /devices/soc/1c2ac00.i2c/input/input1",
        "[    0.880391] gpio-keys: 2 keys registered",
        "[    1.002277] usb0: eros gadget ready, 192.168.7.2",
        "[    1.204910] EXT4-fs (mmcblk0p2): mounted filesystem, readonly",
        "[    1.250311] init: mounted /mnt/ext1",
        "[    1.301118] init: dropbear started",
        "[    1.512006] init: starting rosie",
        "[    2.114503] eros-eink: first update, full GC16",
        "[    3.440912] xradio: firmware loaded",
        "[    3.612387] wlan0: link up",
        "[   12.043110] wlan0: associated with Hearth",
        "[   12.610443] wlan0: DHCP lease 192.168.1.42",
        "[  240.118820] rosie: opened book, page 1",
        "[  911.402271] rosie: frontlight 60/40",
        "[ 3120.771902] PM: suspend entry (s2idle)",
        "[ 3121.203318] PM: suspend exit",
        "[ 3121.480006] wlan0: link up",
        "[ 3122.017654] rosie: woke by power key",
    ];
    L.iter().map(|s| s.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headless_fills_everything() {
        let (mut p, st) = headless_in(&std::env::temp_dir().join("rosie-sim-test"));
        assert_eq!(p.light.as_ref().unwrap().get(), (60, 40));
        assert_eq!(
            p.battery.as_ref().unwrap().state(),
            Some(BatteryState {
                percent: 76,
                charging: false
            })
        );
        p.power
            .as_mut()
            .unwrap()
            .reboot_to(BootTarget::Fel)
            .unwrap();
        p.power.as_mut().unwrap().suspend().unwrap();
        assert_eq!(st.borrow().power_log, ["reboot_to Fel", "suspend"]);
        assert_eq!(p.clock.local().hour, 9);
        assert_eq!(p.system.logs(5).len(), 5);
        assert!(p.system.logs(1000).len() >= 30);
        assert_eq!(p.system.info().ram_total_kb, Some(524288));
    }

    #[test]
    fn wifi_flow() {
        let (mut p, st) = headless();
        let w = p.wifi.as_mut().unwrap();
        let s = w.status().unwrap();
        assert_eq!(
            (s.state, s.ssid.as_deref(), s.ip.as_deref(), s.signal),
            (
                WifiState::Connected,
                Some("Hearth"),
                Some("192.168.1.42"),
                Some(80)
            )
        );
        let r = w.results().unwrap();
        assert_eq!(
            r.iter().map(|n| n.ssid.as_str()).collect::<Vec<_>>(),
            ["Hearth", "Library Guest", "Meridian 5G", "Corner Cafe"]
        );
        assert_eq!(
            r.iter().map(|n| n.saved).collect::<Vec<_>>(),
            [true, false, false, true]
        );
        w.connect("Meridian 5G", Some("nope")).unwrap();
        assert_eq!(
            w.status().unwrap().state,
            WifiState::Failed("Wrong password".into())
        );
        w.connect("Meridian 5G", Some("password")).unwrap();
        assert_eq!(w.status().unwrap().ssid.as_deref(), Some("Meridian 5G"));
        assert!(w.saved().unwrap().contains(&"Meridian 5G".to_string()));
        w.connect("Library Guest", None).unwrap();
        assert_eq!(w.status().unwrap().state, WifiState::Connected);
        w.forget("Library Guest").unwrap();
        assert_eq!(w.status().unwrap().state, WifiState::Disconnected);
        w.connect("Corner Cafe", None).unwrap();
        assert_eq!(w.status().unwrap().signal, Some(30));
        w.set_enabled(false).unwrap();
        assert_eq!(w.status().unwrap().state, WifiState::Off);
        assert!(w.results().unwrap().is_empty());
        w.set_enabled(true).unwrap();
        assert_eq!(w.status().unwrap().ssid.as_deref(), Some("Hearth"));
        assert_eq!(st.borrow().wifi.scans, 0);
    }

    #[test]
    fn clock_is_settable() {
        let (mut p, _) = headless();
        p.clock.set_utc_offset(3600).unwrap();
        assert_eq!(p.clock.local().hour, 10);
    }

    fn grey_frame(buf: &[u8]) -> Frame<'_> {
        Frame { width: WIDTH, height: HEIGHT, pixels: buf }
    }
    fn rf(rect: crate::Rect, waveform: crate::Waveform) -> Refresh {
        Refresh { rect, waveform, full: false }
    }

    #[test]
    fn fast_thresholds_and_marks() {
        let (mut p, st) = headless_in(&std::env::temp_dir().join("rosie-sim-test"));
        let mut buf = vec![200u8; (WIDTH * HEIGHT) as usize];
        buf[0] = 127;
        buf[1] = 128;
        let r = crate::Rect::new(0, 0, 4, 2);
        p.display.present(&grey_frame(&buf), &[rf(r, crate::Waveform::Fast)]).unwrap();
        let s = st.borrow();
        assert_eq!((s.screen[0], s.screen[1], s.screen[2]), (0, 255, 255));
        assert_eq!(s.fast_pixels(), 8);
        assert_eq!(s.fast_rect(), Some(r));
    }

    #[test]
    fn quality_refresh_restores_greys_and_clears_marks() {
        let (mut p, st) = headless_in(&std::env::temp_dir().join("rosie-sim-test"));
        let buf = vec![100u8; (WIDTH * HEIGHT) as usize];
        let r = crate::Rect::new(10, 10, 20, 20);
        p.display.present(&grey_frame(&buf), &[rf(r, crate::Waveform::Fast)]).unwrap();
        assert_eq!(st.borrow().screen[(10 * WIDTH + 10) as usize], 0);
        p.display.present(&grey_frame(&buf), &[rf(r, crate::Waveform::Gl16)]).unwrap();
        let s = st.borrow();
        assert_eq!(s.screen[(10 * WIDTH + 10) as usize], 100);
        assert_eq!(s.fast_pixels(), 0);
        assert_eq!(s.fast_rect(), None);
    }

    #[test]
    fn partial_overlap_clears_only_covered_marks() {
        let (mut p, st) = headless_in(&std::env::temp_dir().join("rosie-sim-test"));
        let buf = vec![100u8; (WIDTH * HEIGHT) as usize];
        p.display
            .present(&grey_frame(&buf), &[rf(crate::Rect::new(0, 0, 10, 10), crate::Waveform::Fast)])
            .unwrap();
        p.display
            .present(&grey_frame(&buf), &[rf(crate::Rect::new(5, 0, 20, 10), crate::Waveform::Du)])
            .unwrap();
        let s = st.borrow();
        assert_eq!(s.fast_pixels(), 50);
        assert_eq!(s.fast_rect(), Some(crate::Rect::new(0, 0, 5, 10)));
    }

    #[test]
    fn caps_follow_fast_unavailable() {
        let (mut p, st) = headless_in(&std::env::temp_dir().join("rosie-sim-test"));
        assert_eq!(p.display.caps(), crate::DisplayCaps { fast: true, direct: false, temperature: Some(22) });
        st.borrow_mut().fast_unavailable = true;
        assert!(!p.display.caps().fast);
    }
}

/// The sim accelerometer: `ROSIE_SIM_ACCEL="x,y,z"` (m/s^2) is a fixed reading, or
/// `ROSIE_SIM_ACCEL_TRACE=path` replays lines `t_ms x y z` (the last line at or before the
/// elapsed time); `ROSIE_SIM_ACCEL_DELAY_MS` makes every read sleep that
/// long (a real sysfs read of the SC7A20 blocks for seconds; for perf runs). None when none
/// of the first two is set.
pub struct SimAccel {
    fixed: [f32; 3],
    trace: Vec<(u64, [f32; 3])>,
    start: std::time::Instant,
    delay: std::time::Duration,
}

impl SimAccel {
    pub fn fixed(v: [f32; 3]) -> SimAccel {
        SimAccel { fixed: v, trace: Vec::new(), start: std::time::Instant::now(), delay: std::time::Duration::ZERO }
    }

    /// A trace of `(t_ms, reading)`, sorted by time.
    pub fn trace(trace: Vec<(u64, [f32; 3])>) -> SimAccel {
        let fixed = trace.first().map_or([0.0, 9.8, 0.0], |t| t.1);
        SimAccel { trace, ..SimAccel::fixed(fixed) }
    }

    pub fn with_delay(mut self, d: std::time::Duration) -> SimAccel {
        self.delay = d;
        self
    }

    /// Parse trace text: `t_ms x y z` per line, `#` comments and blank lines ignored.
    pub fn parse_trace(text: &str) -> Vec<(u64, [f32; 3])> {
        let mut out: Vec<(u64, [f32; 3])> = text
            .lines()
            .filter_map(|l| {
                let n: Vec<&str> = l.split_whitespace().collect();
                if n.len() != 4 || n[0].starts_with('#') {
                    return None;
                }
                Some((n[0].parse().ok()?, [n[1].parse().ok()?, n[2].parse().ok()?, n[3].parse().ok()?]))
            })
            .collect();
        out.sort_by_key(|t| t.0);
        out
    }

    pub fn from_env() -> Option<SimAccel> {
        let delay = std::env::var("ROSIE_SIM_ACCEL_DELAY_MS").ok().and_then(|v| v.trim().parse().ok()).map(std::time::Duration::from_millis);
        let a = if let Some(path) = std::env::var_os("ROSIE_SIM_ACCEL_TRACE") {
            let t = SimAccel::parse_trace(&std::fs::read_to_string(path).ok()?);
            (!t.is_empty()).then(|| SimAccel::trace(t))?
        } else {
            let v = std::env::var("ROSIE_SIM_ACCEL").ok()?;
            let n: Vec<f32> = v.split(',').filter_map(|t| t.trim().parse().ok()).collect();
            (n.len() == 3).then(|| SimAccel::fixed([n[0], n[1], n[2]]))?
        };
        Some(match delay {
            Some(d) => a.with_delay(d),
            None => a,
        })
    }
}

impl crate::Accel for SimAccel {
    fn read(&mut self) -> std::io::Result<[f32; 3]> {
        if !self.delay.is_zero() {
            std::thread::sleep(self.delay);
        }
        if self.trace.is_empty() {
            return Ok(self.fixed);
        }
        let t = self.start.elapsed().as_millis() as u64;
        let i = self.trace.partition_point(|s| s.0 <= t);
        Ok(self.trace[i.saturating_sub(1)].1)
    }
}

/// State of the sim's USB host mode; tests change it between steps.
#[derive(Clone, Debug, Default)]
pub struct SimUsbHostState {
    /// What the gate was last set to (`set_allowed`).
    pub allowed: bool,
    /// An accessory is plugged in (it is powered only while `allowed`).
    pub accessory: bool,
    /// Battery discharge current reported, mA (`None`: on external power).
    pub discharge_ma: Option<u32>,
    /// Every `set_allowed` call, in order.
    pub log: Vec<bool>,
}

impl SimUsbHostState {
    /// `ROSIE_SIM_USBHOST`: unset or `off`: no host mode; `1` / `on`: available;
    /// `powered`: available with an accessory plugged in (powered while allowed).
    pub fn from_env() -> Self {
        let v = std::env::var("ROSIE_SIM_USBHOST").unwrap_or_default();
        SimUsbHostState { accessory: v == "powered", discharge_ma: Some(300), ..Default::default() }
    }
}

/// USB host mode of the sim, over the shared [`SimState`].
pub struct SimUsbHost(pub Rc<RefCell<SimState>>);

impl SimUsbHost {
    pub fn available_from_env() -> bool {
        matches!(std::env::var("ROSIE_SIM_USBHOST").as_deref(), Ok("1") | Ok("on") | Ok("powered"))
    }
}

impl crate::UsbHost for SimUsbHost {
    fn available(&self) -> bool {
        true
    }
    fn set_allowed(&mut self, on: bool) -> std::io::Result<()> {
        let mut s = self.0.borrow_mut();
        s.usbhost.allowed = on;
        s.usbhost.log.push(on);
        Ok(())
    }
    fn powered(&self) -> bool {
        let s = self.0.borrow();
        s.usbhost.allowed && s.usbhost.accessory
    }
    fn discharge_ma(&self) -> Option<u32> {
        self.0.borrow().usbhost.discharge_ma
    }
}
