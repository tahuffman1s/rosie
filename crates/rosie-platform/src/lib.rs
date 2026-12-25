//! What differs between the device and the computer. Everything above this crate sees
//! a portrait screen of 8-bit grey (0 black .. 255 white), touch in the same
//! coordinates, named keys, and small traits for the light, battery, power and clock.
//!
//! Implementations: `eros` (the PocketBook InkPad Lite running eros) and `sim` (the
//! computer: headless PNG frames and scripted events).
//!
//! This file is the contract between the workstreams: change it only in agreement.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub mod eros;
pub mod keyboard;
pub mod mdns;
pub mod sim;
pub mod storage;
pub mod ntp;
pub mod tz;

/// A rectangle in portrait screen coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: u32, h: u32) -> Self {
        Rect { x, y, w, h }
    }
    pub fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0
    }
    pub fn right(&self) -> i32 {
        self.x + self.w as i32
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h as i32
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }
    /// The smallest rectangle holding both (an empty one is ignored).
    pub fn union(&self, o: &Rect) -> Rect {
        if self.is_empty() {
            return *o;
        }
        if o.is_empty() {
            return *self;
        }
        let x = self.x.min(o.x);
        let y = self.y.min(o.y);
        Rect::new(x, y, (self.right().max(o.right()) - x) as u32, (self.bottom().max(o.bottom()) - y) as u32)
    }
    pub fn intersect(&self, o: &Rect) -> Rect {
        let x = self.x.max(o.x);
        let y = self.y.max(o.y);
        let r = self.right().min(o.right());
        let b = self.bottom().min(o.bottom());
        if r <= x || b <= y {
            Rect::default()
        } else {
            Rect::new(x, y, (r - x) as u32, (b - y) as u32)
        }
    }
}

/// The panel's update modes (eros driver: `EROS_WF_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waveform {
    /// Flash the area to white from any state.
    Init,
    /// Fast, to pure black or white only.
    Du,
    /// 16 greys, flashing: clears ghosting.
    Gc16,
    /// 16 greys, less flashing.
    Gl16,
    /// Fastest, black and white only (pressed buttons, dragging).
    A2,
    /// Fast, 4 greys.
    Du4,
    /// Fast two-level mode: the panel shows the area thresholded at 128 (below: black,
    /// else white). The area must later get a quality (non-Fast) refresh; the planner
    /// schedules that.
    Fast,
    /// Direct two-level mode, for moving pictures: as `Fast`, but each pixel is driven
    /// straight to its side, so it is seen to move at once and is there in half the time
    /// (eros driver: `EROS_WF_DIRECT`). The driver keeps count of what a pixel is owed for
    /// it and pays it when the pixel turns back or is cleaned, so the area must later get
    /// a quality refresh, as after `Fast`. Where the panel has no such mode
    /// ([`DisplayCaps::direct`]) it is shown as `Fast`.
    Direct,
}

/// One area to show, and how.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refresh {
    pub rect: Rect,
    pub waveform: Waveform,
    /// Drive every pixel of the area, changed or not (clears ghosting).
    pub full: bool,
}

/// A whole screen of grey, portrait, row-major, `width * height` bytes.
#[derive(Clone, Copy, Debug)]
pub struct Frame<'a> {
    pub width: u32,
    pub height: u32,
    pub pixels: &'a [u8],
}

pub trait Display {
    /// Portrait size in pixels (825 x 1200 on the PB970).
    fn size(&self) -> (u32, u32);
    /// Pixels per inch (150 on the PB970).
    fn dpi(&self) -> u32;
    /// Copy the given areas of `frame` to the panel and start their updates. Must not
    /// wait for the panel.
    fn present(&mut self, frame: &Frame, refresh: &[Refresh]) -> io::Result<()>;
    /// Wait until every update started so far has finished (or the timeout passes).
    fn wait_idle(&mut self, timeout: Duration) -> io::Result<()>;
    /// What the panel can do right now (may change with temperature).
    fn caps(&mut self) -> DisplayCaps {
        DisplayCaps::default()
    }
    /// Read back what the panel shows in `r` (portrait, row-major, `r.w * r.h` bytes into
    /// `out`), including what another process drew. `false`: not supported. Rosie uses it to
    /// draw the mouse cursor over an app.
    fn read_rect(&mut self, _r: Rect, _out: &mut [u8]) -> io::Result<bool> {
        Ok(false)
    }
    /// The screen mode for moving pictures (games); off again with `false`. While it is on:
    ///
    /// - an update does not wait for pixels still being driven by an earlier one where
    ///   turning them around is quicker (eros: `EROS_UPD_TURN`; a system without it shows
    ///   the same pictures, later);
    /// - the panel stays powered between updates, so the first update after a pause does
    ///   not pay for power-up;
    /// - `present` never waits for the panel: when it cannot take another update right
    ///   now the error is `WouldBlock`, and the caller shows that picture a moment later.
    ///
    /// It costs battery: use it while a game is being played, not in its menus. Apps use
    /// it through `rosie_app::game`. Default: nothing changes.
    fn game_mode(&mut self, _on: bool) {}
    /// How `Waveform::Gl16` is shown. Off (as it starts): as a partial update of the
    /// flashing 16-grey mode, which is exact and leaves nothing behind. On: in the panel's
    /// own less flashing mode, which takes about half the time and has been seen to leave
    /// faint shadows of the page before. Default: nothing changes.
    fn quick_greys(&mut self, _on: bool) {}
}

/// What a display can do at the moment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisplayCaps {
    /// `Waveform::Fast` is available.
    pub fast: bool,
    /// `Waveform::Direct` is available (else it is shown as `Fast`). It can come and go
    /// while a program runs: the panel has it only when warm enough and when the
    /// driver's `direct` setting allows it.
    pub direct: bool,
    /// Panel temperature in degrees C at the last measurement, when known.
    pub temperature: Option<i32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchPhase {
    Down,
    Move,
    Up,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    PageBack,
    PageForward,
    Home,
    Menu,
    Back,
    Enter,
    Power,
    Other(u16),
}

/// Modifier keys held on a full (USB) keyboard when a key event happened.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// Right Alt on layouts that use it as AltGr (UK, DE, FR); plain Alt on US.
    pub altgr: bool,
    pub meta: bool,
    pub caps_lock: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerButton {
    Left,
    Right,
    Middle,
    /// Any other button by its evdev code (BTN_SIDE, BTN_EXTRA, gaming-mouse extras).
    Other(u16),
}

/// One step of a mouse (relative pointer), coalesced per evdev report (one SYN_REPORT).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerEv {
    /// Relative motion in device counts (REL_X / REL_Y summed over the report).
    Move { dx: i32, dy: i32 },
    Button { button: PointerButton, down: bool },
    /// Wheel detents: `dy` > 0 is away from the user (REL_WHEEL), `dx` > 0 right (REL_HWHEEL).
    Wheel { dx: i32, dy: i32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// One finger (`id` tells fingers apart), in portrait screen coordinates.
    Touch { id: u32, phase: TouchPhase, x: i32, y: i32, time_ms: u64 },
    /// A device key (bezel, home, power) or a page-turn accessory, already mapped.
    Key { key: Key, down: bool, time_ms: u64 },
    /// A key of a full keyboard (USB). `code` is the evdev code; `ch` is the character the
    /// key types under the chosen layout with `mods` (None for keys that type nothing, for
    /// modifiers and for a dead key that waits for the next key); `repeat` marks autorepeat.
    /// Consumers without text entry turn it into navigation with [`nav_key`].
    Typed { code: u16, down: bool, repeat: bool, mods: Mods, ch: Option<char>, time_ms: u64 },
    /// A mouse.
    Pointer { ev: PointerEv, time_ms: u64 },
    /// The set of attached full keyboards and pointers changed (hot-plug).
    Devices { keyboards: u8, pointers: u8, time_ms: u64 },
}

impl Event {
    pub fn time_ms(&self) -> u64 {
        match *self {
            Event::Touch { time_ms, .. }
            | Event::Key { time_ms, .. }
            | Event::Typed { time_ms, .. }
            | Event::Pointer { time_ms, .. }
            | Event::Devices { time_ms, .. } => time_ms,
        }
    }
}

/// What a full-keyboard key means for navigation when nothing takes text: page keys,
/// arrows and space turn pages, Enter activates, Esc goes back, Home goes home.
/// `None` for every other key (and for modifier combinations other than Shift).
pub fn nav_key(code: u16, mods: Mods) -> Option<Key> {
    if mods.ctrl || mods.alt || mods.altgr || mods.meta {
        return None;
    }
    Some(match code {
        104 | 105 | 103 => Key::PageBack,          // PAGEUP, LEFT, UP
        109 | 106 | 108 | 57 => Key::PageForward,  // PAGEDOWN, RIGHT, DOWN, SPACE
        28 | 96 => Key::Enter,                     // ENTER, KPENTER
        1 => Key::Back,                            // ESC
        102 => Key::Home,                          // HOME
        127 | 139 => Key::Menu,                    // COMPOSE, MENU
        _ => return None,
    })
}

pub trait Input {
    /// Events that have arrived, waiting up to `timeout` for the first one (`None`:
    /// wait as long as it takes). An empty list means the timeout passed.
    fn poll(&mut self, timeout: Option<Duration>) -> io::Result<Vec<Event>>;
    /// While an app process runs: a channel that feeds it touches and keys as if they came
    /// from an input device of its own (the mouse as touch, keyboard fallback for apps that
    /// predate [`Event::Typed`]). Create it before the app starts; dropping it removes it.
    /// `None`: not supported here.
    fn app_input(&mut self) -> io::Result<Option<Box<dyn AppInput>>> {
        Ok(None)
    }
    /// Take USB keyboards for this process alone (`true`), or give them back. While taken,
    /// other processes (an app) get nothing from them.
    fn grab_keyboards(&mut self, _on: bool) {}
    /// Take every input device (touch, keys, keyboards, mice) for this process alone
    /// (`true`), or give them back (keyboards taken with [`grab_keyboards`](Self::grab_keyboards)
    /// stay taken). Rosie uses it while its quick settings are shown over a paused app:
    /// what is touched then is not for the app.
    fn grab_all(&mut self, _on: bool) {}
}

/// A key of Rosie's on-screen keyboard as Rosie sends it to an app. Rosie draws the keyboard
/// over the app and keeps its Shift and symbol pages, so an app gets finished characters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoftKey {
    /// A character as it is to be typed (a space too).
    Char(char),
    Backspace,
    Enter,
    Left,
    Right,
    /// The keyboard's "put away" key: the app closes its text field's keyboard.
    Hide,
}

/// The `code` of the [`Event::Typed`] that carries a [`SoftKey`] (no evdev key has it); the
/// key is in `ch` ([`SoftKey::from_char`]).
pub const SOFT_KEY_CODE: u16 = 0xff00;

impl SoftKey {
    /// One character on the wire: the character itself, or a control character for the rest.
    pub fn to_char(self) -> char {
        match self {
            SoftKey::Char(c) => c,
            SoftKey::Backspace => '\u{8}',
            SoftKey::Enter => '\r',
            SoftKey::Left => '\u{2}',
            SoftKey::Right => '\u{6}',
            SoftKey::Hide => '\u{1b}',
        }
    }

    pub fn from_char(c: char) -> Option<SoftKey> {
        Some(match c {
            '\u{8}' => SoftKey::Backspace,
            '\r' => SoftKey::Enter,
            '\u{2}' => SoftKey::Left,
            '\u{6}' => SoftKey::Right,
            '\u{1b}' => SoftKey::Hide,
            c if c.is_control() => return None,
            c => SoftKey::Char(c),
        })
    }

    /// The event an app's input makes of it.
    pub fn event(self, time_ms: u64) -> Event {
        Event::Typed { code: SOFT_KEY_CODE, down: true, repeat: false, mods: Mods::default(), ch: Some(self.to_char()), time_ms }
    }
}

/// See [`Input::app_input`]. Positions are portrait screen pixels, as in [`Event::Touch`].
pub trait AppInput {
    /// A key of the on-screen keyboard Rosie shows over the app. Default: not supported.
    fn soft_key(&mut self, _key: SoftKey) -> io::Result<()> {
        Ok(())
    }
    /// One finger (the mouse) down, moved or up.
    fn touch(&mut self, phase: TouchPhase, x: i32, y: i32) -> io::Result<()>;
    /// A key press and release with this evdev code (as the built-in keys send it).
    fn key(&mut self, code: u16) -> io::Result<()>;
}

/// An accelerometer. One call is one one-shot conversion (sysfs reads make the chip
/// measure), so it is cheap but not free: callers poll slowly, never in a loop.
pub trait Accel: Send {
    /// Acceleration in m/s^2 along the sensor's own axes (at rest, gravity: about 9.8 in
    /// total), with the mount matrix applied when the kernel gives one.
    fn read(&mut self) -> io::Result<[f32; 3]>;
    /// The kernel gave a real (not identity) mount matrix: `read` is in the screen frame
    /// (x right, y up, z out of the screen), so no axis mapping needs learning.
    fn screen_frame(&self) -> bool {
        false
    }
}

/// USB host mode: the USB-C port powers an accessory (keyboard, mouse, page-turn pedal)
/// and becomes the host. The kernel gate defaults to "forbidden".
pub trait UsbHost {
    /// The kernel can do host mode at all (otherwise the setting is hidden).
    fn available(&self) -> bool;
    /// Allow (`true`) or forbid the port to power an accessory; forbidding cuts VBUS at once.
    fn set_allowed(&mut self, on: bool) -> io::Result<()>;
    /// An accessory is attached and the port is the power source.
    fn powered(&self) -> bool;
    /// Battery discharge current in mA, only while the device runs on the battery
    /// (`None`: on external power, or not readable). The board has no over-current signal;
    /// Rosie watches this while `powered`.
    fn discharge_ma(&self) -> Option<u32>;
}

pub trait Light {
    /// Brightness 0..=100 (0 off) and warmth 0..=100 (0 coldest).
    fn set(&mut self, brightness: u8, warmth: u8) -> io::Result<()>;
    fn get(&self) -> (u8, u8);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatteryState {
    pub percent: u8,
    pub charging: bool,
}

pub trait Battery {
    fn state(&self) -> Option<BatteryState>;
}

/// What to start after a reboot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootTarget {
    /// eros, as usual.
    Normal,
    /// The recovery system (flag defined by the boot stage, see eros `docs/boot-own.md`).
    Recovery,
    /// The SoC's USB download mode (FEL), for `sunxi-fel` on a computer.
    Fel,
}

pub trait Power {
    fn power_off(&mut self) -> io::Result<()>;
    fn reboot(&mut self) -> io::Result<()>;
    /// Reboot into `target`. `Unsupported` where the platform cannot.
    fn reboot_to(&mut self, target: BootTarget) -> io::Result<()> {
        match target {
            BootTarget::Normal => self.reboot(),
            _ => Err(io::Error::from(io::ErrorKind::Unsupported)),
        }
    }
    /// Sleep (eros: s2idle) until a key wakes the device; returns after waking. The
    /// caller draws the sleep image first and waits for the panel to finish.
    fn suspend(&mut self) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
    /// Arm the RTC wake alarm for the next sleep at this Unix time (`None`: clear it).
    fn set_wake_alarm(&mut self, _at_unix: Option<i64>) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
    /// Why the last `suspend` returned.
    fn last_wake(&self) -> WakeReason {
        WakeReason::Other
    }
    /// Put the lights back that an alarm wake left off (`suspend` keeps them off then).
    fn restore_lights(&mut self) {}
}

/// What ended a sleep.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WakeReason {
    /// The RTC alarm armed with `set_wake_alarm` went off.
    Alarm,
    /// A key, the touch panel, or unknown.
    #[default]
    Other,
}

/// Run `f` again while it fails with EBUSY: up to `retries` more times, `gap` apart.
/// (eros: writing `freeze` to `/sys/power/state` is refused while a driver is busy.)
pub fn retry_busy<T>(retries: u32, gap: Duration, mut f: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut left = retries;
    loop {
        match f() {
            Err(e) if e.raw_os_error() == Some(libc_ebusy()) && left > 0 => {
                left -= 1;
                std::thread::sleep(gap);
            }
            r => return r,
        }
    }
}

/// How often and how far apart `suspend` retries an EBUSY.
pub const SUSPEND_RETRIES: u32 = 3;
pub const SUSPEND_RETRY_GAP: Duration = Duration::from_millis(300);

const fn libc_ebusy() -> i32 {
    16 // EBUSY on Linux, every architecture
}

/// Local wall-clock time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct LocalTime {
    pub year: i32,
    /// 1..=12
    pub month: u8,
    /// 1..=31
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    /// 0 = Monday .. 6 = Sunday
    pub weekday: u8,
}

impl LocalTime {
    /// "9:41" (24-hour) or "9:41 AM" / "12:00 PM" (12-hour). The one place clock text is made.
    pub fn clock_text(&self, h24: bool) -> String {
        fmt_clock(self.hour, self.minute, h24)
    }
    /// Break `unix + offset` seconds into a calendar date (proleptic Gregorian).
    pub fn from_unix(unix: i64, offset_s: i32) -> LocalTime {
        let t = unix + offset_s as i64;
        let days = t.div_euclid(86_400);
        let secs = t.rem_euclid(86_400);
        // Howard Hinnant's civil_from_days.
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
        let year = (yoe + era * 400 + if month <= 2 { 1 } else { 0 }) as i32;
        LocalTime {
            year,
            month,
            day,
            hour: (secs / 3600) as u8,
            minute: (secs / 60 % 60) as u8,
            second: (secs % 60) as u8,
            weekday: (days + 3).rem_euclid(7) as u8,
        }
    }
}

/// "9:41" or "9:41 PM" (0:xx is 12:xx AM, 12:xx is PM).
pub fn fmt_clock(hour: u8, minute: u8, h24: bool) -> String {
    if h24 {
        format!("{hour}:{minute:02}")
    } else {
        let h = match hour % 12 {
            0 => 12,
            h => h,
        };
        format!("{h}:{minute:02} {}", if hour < 12 { "AM" } else { "PM" })
    }
}

pub trait Clock {
    /// Seconds since the Unix epoch, UTC.
    fn unix(&self) -> i64;
    /// Local time minus UTC, in seconds (eros: from `TZ` or Rosie's setting).
    fn utc_offset(&self) -> i32;
    fn local(&self) -> LocalTime {
        LocalTime::from_unix(self.unix(), self.utc_offset())
    }
    /// Set the system clock (and the RTC where there is one).
    fn set_unix(&mut self, _secs: i64) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
    fn set_utc_offset(&mut self, offset_s: i32) -> io::Result<()>;
    /// 24-hour display (the user's choice in Settings, Date and time); default on.
    fn hour24(&self) -> bool {
        true
    }
    /// Remember the display format where apps started later can see it.
    fn set_hour24(&mut self, _on: bool) -> io::Result<()> {
        Ok(())
    }
    /// The local time as text in the chosen format (status bars of apps).
    fn time_text(&self) -> String {
        self.local().clock_text(self.hour24())
    }
}

/// One network seen by a scan, best signal per SSID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiNetwork {
    pub ssid: String,
    /// 0..=100
    pub signal: u8,
    pub secured: bool,
    /// Rosie has its password (or it is open and was joined before).
    pub saved: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WifiState {
    /// The radio is off.
    Off,
    Disconnected,
    Scanning,
    /// Associating or authenticating (the 4-way handshake included).
    Connecting,
    /// Joined (the supplicant is COMPLETED) but no IP address yet.
    GettingAddress,
    Connected,
    /// The last connect failed (wrong password, no answer, ...).
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiStatus {
    pub state: WifiState,
    pub ssid: Option<String>,
    pub ip: Option<String>,
    pub mac: Option<String>,
    /// 0..=100 for the current network.
    pub signal: Option<u8>,
}

/// The Wi-Fi chip's firmware as the system reports it (eros: `/run/eros/wifi-firmware`).
/// The text is a one-line detail for people (may be empty).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FirmwareState {
    Ok(String),
    /// This device has no firmware.
    Missing(String),
    /// The stored copy is damaged.
    Invalid(String),
    /// The files are there but the driver did not start with them.
    Error(String),
}

impl FirmwareState {
    pub fn is_ok(&self) -> bool {
        matches!(self, FirmwareState::Ok(_))
    }
    pub fn detail(&self) -> &str {
        match self {
            FirmwareState::Ok(d)
            | FirmwareState::Missing(d)
            | FirmwareState::Invalid(d)
            | FirmwareState::Error(d) => d,
        }
    }
}

pub trait Wifi {
    /// The firmware state when the system reports one (`None`: it does not, so Wi-Fi
    /// behaves as without this mechanism).
    fn firmware(&self) -> Option<FirmwareState> {
        None
    }
    /// An import of the firmware can be started.
    fn can_import_firmware(&self) -> bool {
        false
    }
    /// Start importing the firmware from the SD card or the data partition. Returns at
    /// once; `poll_import` reports the result.
    fn import_firmware(&mut self) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
    /// `Some` once, when a started import has finished.
    fn poll_import(&mut self) -> Option<FirmwareState> {
        None
    }
    fn enabled(&self) -> bool;
    /// Radio and supplicant on or off.
    fn set_enabled(&mut self, on: bool) -> io::Result<()>;
    /// Start a scan; results arrive in `results` a few seconds later.
    fn scan(&mut self) -> io::Result<()>;
    /// What the last scan found, strongest first, one entry per SSID.
    fn results(&mut self) -> io::Result<Vec<WifiNetwork>>;
    fn status(&mut self) -> io::Result<WifiStatus>;
    /// SSIDs of saved networks.
    fn saved(&mut self) -> io::Result<Vec<String>>;
    /// Join `ssid` (saving it). `psk: None` for an open or an already saved network.
    /// Returns at once; follow progress with `status`.
    fn connect(&mut self, ssid: &str, psk: Option<&str>) -> io::Result<()>;
    fn forget(&mut self, ssid: &str) -> io::Result<()>;
    fn disconnect(&mut self) -> io::Result<()>;
}

/// Where things live on this platform.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    /// Root of the books (eros: `/mnt/ext1`, the SD card's FAT partition).
    pub books: PathBuf,
    /// Rosie's own data: database, thumbnails, settings (eros: `/mnt/ext1/eros/rosie`).
    pub data: PathBuf,
    /// Images the user put there for the boot logo and sleep screen
    /// (eros: `/mnt/ext1/eros/logos`).
    pub logos: PathBuf,
    /// Read by the boot stage and by Rosie on sleep (eros: `/mnt/ext1/boot-assets`;
    /// format in `docs/boot-assets.md`).
    pub boot_assets: PathBuf,
}

/// Static facts about the device and system, for the Device info screen. `None` or
/// empty where unknown.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceInfo {
    pub model: String,
    pub soc: String,
    pub cpu: String,
    pub ram_total_kb: Option<u64>,
    pub ram_free_kb: Option<u64>,
    /// (label, total bytes, free bytes) per mounted storage.
    pub storage: Vec<(String, u64, u64)>,
    pub screen: String,
    pub wifi_mac: Option<String>,
    /// `PRETTY_NAME` / `VERSION` from `/etc/os-release`.
    pub os: String,
    /// `uname -r` and build string.
    pub kernel: String,
    pub uptime_s: Option<u64>,
    pub serial: Option<String>,
}

/// State of the SSH over Wi-Fi switch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SshWifi {
    pub on: bool,
    pub keys: bool,
}

/// Why SSH over Wi-Fi cannot be turned on.
pub const SSH_NO_KEYS: &str = "No authorized_keys file";

/// A free-space query (`path` -> (total, free)) that may run on any thread.
pub type SpaceFn = std::sync::Arc<dyn Fn(&Path) -> Option<(u64, u64)> + Send + Sync>;

pub trait System {
    fn paths(&self) -> Paths;
    fn info(&self) -> DeviceInfo;
    /// The last `max` lines of the system log (oldest first).
    fn logs(&self, max: usize) -> Vec<String>;

    /// Where the SD card is mounted when it is (eros: `/mnt/sd`); `None` on a platform
    /// without an SD slot.
    fn sd_mount_point(&self) -> Option<PathBuf> {
        None
    }
    /// The SD card's state; `None` on a platform without an SD slot. Cheap: a small file
    /// read, so it can be polled.
    fn sd_state(&self) -> Option<storage::SdState> {
        None
    }
    /// Sync and unmount the card (eros: `eros-sdmount eject`). Fails with
    /// [`storage::SD_BUSY`] when files are still open.
    fn sd_eject(&mut self) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
    /// Mount the card again after an eject, without reinserting it (`eros-sdmount mount`).
    fn sd_mount(&mut self) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
    /// (total, free) bytes of the file system at `path`. Synchronous: on a FAT32 card the
    /// first call after a mount reads the whole FAT and can block for many seconds, so the
    /// UI thread must use [`System::space_fn`] on a worker thread instead.
    fn space(&self, path: &Path) -> Option<(u64, u64)> {
        storage::space(path)
    }
    /// The same query as [`System::space`] as a function that can move to another thread.
    fn space_fn(&self) -> SpaceFn {
        std::sync::Arc::new(storage::space)
    }
    /// USB drive mode: what `/run/eros/usb` says; `None` on a platform without it.
    /// Cheap (a small file read), so it can be polled.
    fn usb_state(&self) -> Option<storage::UsbState> {
        None
    }
    /// Export the internal storage and the SD card to the computer (eros:
    /// `eros-usbdrive connect`, which syncs and unmounts them first). The error text is
    /// the reason (a busy file system).
    fn usb_connect(&mut self) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
    /// Stop exporting and mount the storage again (`eros-usbdrive disconnect`).
    fn usb_disconnect(&mut self) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
    /// SSH over Wi-Fi: the saved choice (`<books>/eros/ssh-wifi`, off by default) and whether
    /// a key file (`<books>/eros/ssh/authorized_keys`, at least one key) exists.
    fn ssh_wifi(&self) -> SshWifi {
        SshWifi::default()
    }
    /// Save the choice and apply it (eros: `eros-ssh apply`). Turning it on without a key
    /// file is refused with the reason as the error text; the choice then stays off.
    fn set_ssh_wifi(&mut self, _on: bool) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
    /// What the status light shows (missing or garbage file: `Charging`).
    fn status_light(&self) -> storage::StatusLight {
        storage::StatusLight::Charging
    }
    /// Save the choice (`<books>/eros/status-light`) and apply it (eros: `eros-led apply`).
    fn set_status_light(&mut self, _l: storage::StatusLight) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
    /// Ask the system to make its next start a quick one (eros: `eros-quickstart arm`);
    /// Rosie asks right before it switches the device off after a long sleep. A system
    /// without the command fails here, which the caller ignores.
    fn quickstart_arm(&mut self) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
}

/// Everything Rosie talks to, for one run.
pub type WifiProbe = Box<dyn FnMut() -> Option<Box<dyn Wifi>>>;

pub struct Platform {
    pub name: &'static str,
    pub display: Box<dyn Display>,
    pub input: Box<dyn Input>,
    pub light: Option<Box<dyn Light>>,
    /// The accelerometer, when the kernel has a driver for it.
    pub accel: Option<Box<dyn Accel>>,
    /// USB host mode, when the kernel has it (`None`: no such feature).
    pub usbhost: Option<Box<dyn UsbHost>>,
    pub battery: Option<Box<dyn Battery>>,
    pub power: Option<Box<dyn Power>>,
    pub clock: Box<dyn Clock>,
    pub wifi: Option<Box<dyn Wifi>>,
    /// Looks for the Wi-Fi interface again (it may appear late at boot: driver probe race).
    /// `Some(wifi)` once it exists.
    pub wifi_probe: Option<WifiProbe>,
    pub system: Box<dyn System>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_union_and_intersect() {
        let a = Rect::new(0, 0, 10, 10);
        let b = Rect::new(5, 5, 10, 10);
        assert_eq!(a.union(&b), Rect::new(0, 0, 15, 15));
        assert_eq!(a.intersect(&b), Rect::new(5, 5, 5, 5));
        assert!(a.intersect(&Rect::new(20, 20, 1, 1)).is_empty());
        assert_eq!(Rect::default().union(&b), b);
    }

    #[test]
    fn retry_busy_gives_up_after_the_retries() {
        let busy = || Err::<(), _>(io::Error::from_raw_os_error(16));
        let mut n = 0;
        assert!(retry_busy(3, Duration::ZERO, || { n += 1; busy() }).is_err());
        assert_eq!(n, 4);
        let mut n = 0;
        let r = retry_busy(3, Duration::ZERO, || {
            n += 1;
            if n < 3 { Err(io::Error::from_raw_os_error(16)) } else { Ok(n) }
        });
        assert_eq!(r.unwrap(), 3);
        // Other errors are not retried.
        let mut n = 0;
        assert!(retry_busy(3, Duration::ZERO, || { n += 1; Err::<(), _>(io::Error::other("x")) }).is_err());
        assert_eq!(n, 1);
    }

    #[test]
    fn local_time_from_unix() {
        // 2026-12-08 09:41:05 UTC was a Tuesday.
        let t = LocalTime::from_unix(1_796_722_865, 0);
        assert_eq!((t.year, t.month, t.day, t.hour, t.minute, t.second, t.weekday), (2026, 12, 8, 9, 41, 5, 1));
        let t = LocalTime::from_unix(0, -3600);
        assert_eq!((t.year, t.month, t.day, t.hour), (1969, 12, 31, 23));
    }
}

/// Have the process `cmd` starts end (SIGTERM) when this one dies, however it dies. Call
/// from the thread that spawns and then waits for it (the signal is tied to that thread).
pub fn end_with_parent(cmd: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    let parent = unsafe { libc::getpid() };
    // Safety: only async-signal-safe calls between fork and exec.
    unsafe {
        cmd.pre_exec(move || {
            #[cfg(target_os = "linux")]
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM as libc::c_ulong, 0, 0, 0);
            // The parent died before the line above took effect.
            if libc::getppid() != parent {
                libc::_exit(1);
            }
            Ok(())
        });
    }
}

/// Stop a process where it is (`true`, SIGSTOP) or let it go on (SIGCONT). Rosie pauses a
/// hosted app while its own quick settings are shown over the app's picture.
pub fn pause_process(pid: u32, pause: bool) {
    let sig = if pause { libc::SIGSTOP } else { libc::SIGCONT };
    // Safety: kill has no memory effects; a pid that is gone is an error we ignore.
    unsafe { libc::kill(pid as libc::pid_t, sig) };
}

/// Make a FIFO at `path` (replacing one left over there) and open it for reading without
/// blocking. The descriptor is opened read-write, so the reader never sees end-of-file when
/// a writer goes away. Rosie reads an app's keyboard requests through one.
pub fn read_fifo(path: &std::path::Path) -> io::Result<std::fs::File> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_fifo()) {
        let _ = std::fs::remove_file(path);
    }
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(io::Error::other)?;
    // Safety: `c` is a valid C string for the duration of the call.
    if unsafe { libc::mkfifo(c.as_ptr(), 0o600) } != 0 {
        return Err(io::Error::last_os_error());
    }
    std::fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC).open(path)
}
