//! Touch and keys from /dev/input/event*.
//!
//! Every `event*` node in the input directory is opened non-blocking and polled together.
//! Multitouch (protocol B) frames are turned into [`Event::Touch`] on `SYN_REPORT`; key
//! presses into [`Event::Key`]. See the module docs of `eros` for the key map.
//!
//! Each node is classified once by what it can do (`EVIOCGBIT`, `EVIOCGID`, see [`classify`]):
//! a full keyboard (USB or Bluetooth, letters) and any other USB/Bluetooth key device (presenter,
//! pedal, consumer keys) give [`Event::Typed`] (characters from [`crate::keyboard`]); a mouse
//! (relative X/Y and a left button) gives [`Event::Pointer`]; everything else (the bezel keys,
//! the touch panel) is the built-in path. [`Event::Devices`] tells when keyboards or mice come
//! and go.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::raw::c_ulong;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::keyboard::{KeyboardState, LayoutConf};
use crate::{AppInput, Event, Key, PointerButton, PointerEv, SoftKey, TouchPhase};

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const EV_ABS: u16 = 3;
const EV_MSC: u16 = 4;
/// Not a kernel code: Rosie's bridge sends a key of its on-screen keyboard with it, the
/// value being the character ([`SoftKey::to_char`]). Other programs skip it as unknown.
const MSC_SOFT_KEY: u16 = 0x40;
const REL_X: u16 = 0;
const REL_Y: u16 = 1;
const REL_HWHEEL: u16 = 6;
const REL_WHEEL: u16 = 8;
const BTN_LEFT: u16 = 0x110;
const SYN_REPORT: u16 = 0;
const SYN_DROPPED: u16 = 3;
const ABS_MT_SLOT: u16 = 0x2f;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const ABS_MT_TRACKING_ID: u16 = 0x39;

const WIDTH: i32 = 825;
const HEIGHT: i32 = 1200;
const MAX_SLOTS: usize = 32;

/// `struct input_event` as the kernel writes it: `unsigned long` time fields (not
/// `libc::input_event`, whose time fields may be 64-bit on 32-bit musl).
#[repr(C)]
#[derive(Clone, Copy)]
struct RawEvent {
    sec: c_ulong,
    usec: c_ulong,
    type_: u16,
    code: u16,
    value: i32,
}

const RAW_SIZE: usize = std::mem::size_of::<RawEvent>();

/// `EVIOCGID` = `_IOR('E', 0x02, struct input_id)`; the struct is four u16, bus type first.
const EVIOCGID: u32 = 0x8008_4502;
/// `BUS_USB`.
const BUS_USB: u16 = 0x03;
/// `BUS_BLUETOOTH`.
const BUS_BLUETOOTH: u16 = 0x05;
/// Highest key code + 1 is 0x300: 96 bytes hold the `EV_KEY` bitmap.
const KEY_BYTES: usize = 96;

/// `EVIOCSCLOCKID` = `_IOW('E', 0xa0, int)`.
const EVIOCSCLOCKID: u32 = 0x4004_45a0;

#[derive(Clone, Copy, Default)]
struct Adjust {
    swap: bool,
    mirror_x: bool,
    mirror_y: bool,
}

impl Adjust {
    fn parse(spec: &str) -> Adjust {
        let mut a = Adjust::default();
        for part in spec.split(',') {
            match part.trim() {
                "swap" => a.swap = true,
                "mirror_x" => a.mirror_x = true,
                "mirror_y" => a.mirror_y = true,
                _ => {}
            }
        }
        a
    }

    /// Screen position to the raw panel position that [`apply`](Self::apply) turns into it.
    fn unapply(&self, mut x: i32, mut y: i32) -> (i32, i32) {
        if self.mirror_x {
            x = WIDTH - 1 - x;
        }
        if self.mirror_y {
            y = HEIGHT - 1 - y;
        }
        if self.swap {
            std::mem::swap(&mut x, &mut y);
        }
        (x, y)
    }

    fn apply(&self, mut x: i32, mut y: i32) -> (i32, i32) {
        if self.swap {
            std::mem::swap(&mut x, &mut y);
        }
        if self.mirror_x {
            x = WIDTH - 1 - x;
        }
        if self.mirror_y {
            y = HEIGHT - 1 - y;
        }
        (x, y)
    }
}

#[derive(Clone, Copy)]
struct Slot {
    /// Tracking id of the finger currently down, -1 if none.
    active: i32,
    /// A new tracking id arrived in this frame.
    new_id: Option<i32>,
    /// The active finger was lifted (or replaced) in this frame.
    end: bool,
    moved: bool,
    x: i32,
    y: i32,
}

impl Slot {
    const EMPTY: Slot = Slot { active: -1, new_id: None, end: false, moved: false, x: 0, y: 0 };
}

struct Device {
    file: File,
    /// The node it was opened from (`None`: handed in by the caller). Hotplug rescans skip
    /// nodes that are open already.
    path: Option<PathBuf>,
    kind: Kind,
    /// Identifies the device in the shared keyboard state (modifiers held).
    id: u32,
    /// Pointer motion and wheel accumulated since the last `SYN_REPORT`.
    rel: [i32; 4],
    buf: Vec<u8>,
    slots: [Slot; MAX_SLOTS],
    cur: Option<usize>,
    dropped: bool,
}

impl Device {
    fn is_keyboard(&self) -> bool {
        matches!(self.kind, Kind::Keyboard | Kind::TypedOther)
    }

    /// `EVIOCGRAB`: this descriptor alone gets the device's events (best effort).
    fn set_grab(&self, on: bool) {
        // _IOW('E', 0x90, int)
        const EVIOCGRAB: u32 = 0x4004_4590;
        let v: libc::c_int = on as libc::c_int;
        unsafe { libc::ioctl(self.file.as_raw_fd(), EVIOCGRAB as _, v as libc::c_ulong) };
    }

    fn new(file: File, path: Option<PathBuf>) -> Device {
        let kind = probe(&file, path.as_deref()).map(|c| classify(&c)).unwrap_or(Kind::Builtin);
        let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Device { file, path, kind, id, rel: [0; 4], buf: Vec::new(), slots: [Slot::EMPTY; MAX_SLOTS], cur: Some(0), dropped: false }
    }

    /// Read everything available. Returns false when the device is gone (EOF or error).
    fn drain(&mut self, adjust: &Adjust, sh: &mut Shared, out: &mut VecDeque<Event>) -> bool {
        let mut chunk = [0u8; 4096];
        let mut alive = true;
        loop {
            match self.file.read(&mut chunk) {
                Ok(0) => {
                    alive = false;
                    break;
                }
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    alive = false;
                    break;
                }
            }
        }
        let whole = self.buf.len() / RAW_SIZE * RAW_SIZE;
        let bytes: Vec<u8> = self.buf.drain(..whole).collect();
        for rec in bytes.chunks_exact(RAW_SIZE) {
            // SAFETY: rec is exactly RAW_SIZE bytes and RawEvent is plain old data.
            let raw = unsafe { std::ptr::read_unaligned(rec.as_ptr() as *const RawEvent) };
            self.handle(raw, adjust, sh, out);
        }
        alive
    }

    fn handle(&mut self, raw: RawEvent, adjust: &Adjust, sh: &mut Shared, out: &mut VecDeque<Event>) {
        let time_ms = (raw.sec as u64).wrapping_mul(1000).wrapping_add(raw.usec as u64 / 1000);
        match raw.type_ {
            EV_SYN => match raw.code {
                SYN_REPORT => match self.kind {
                    Kind::Pointer => self.flush_pointer(time_ms, out),
                    Kind::Builtin => self.flush(time_ms, adjust, out),
                    _ => {}
                },
                SYN_DROPPED if self.kind == Kind::Pointer => self.rel = [0; 4],
                SYN_DROPPED => {
                    self.dropped = true;
                    for s in self.slots.iter_mut() {
                        s.new_id = None;
                        s.end = false;
                        s.moved = false;
                    }
                }
                _ => {}
            },
            EV_KEY => match self.kind {
                Kind::Builtin => {
                    if raw.value != 0 && raw.value != 1 {
                        return;
                    }
                    let code = raw.code;
                    if (0x100..=0x15f).contains(&code) {
                        return;
                    }
                    raw_log_push(code, raw.value == 1);
                    out.push_back(Event::Key { key: map_key(code), down: raw.value == 1, time_ms });
                }
                Kind::Pointer => {
                    if raw.value != 0 && raw.value != 1 || !(0x100..=0x15f).contains(&raw.code) {
                        return;
                    }
                    // Motion that came before the button in the same report goes first.
                    self.flush_pointer(time_ms, out);
                    let button = match raw.code {
                        BTN_LEFT => PointerButton::Left,
                        0x111 => PointerButton::Right,
                        0x112 => PointerButton::Middle,
                        c => PointerButton::Other(c),
                    };
                    out.push_back(Event::Pointer { ev: PointerEv::Button { button, down: raw.value == 1 }, time_ms });
                }
                Kind::Keyboard | Kind::TypedOther => self.typed(raw, time_ms, sh, out),
            },
            // Only the detent wheel codes: the hi-res ones (REL_WHEEL_HI_RES and friends) are ignored.
            EV_REL if self.kind == Kind::Pointer => match raw.code {
                REL_X => self.rel[0] = self.rel[0].saturating_add(raw.value),
                REL_Y => self.rel[1] = self.rel[1].saturating_add(raw.value),
                REL_HWHEEL => self.rel[2] = self.rel[2].saturating_add(raw.value),
                REL_WHEEL => self.rel[3] = self.rel[3].saturating_add(raw.value),
                _ => {}
            },
            EV_ABS if !self.dropped => self.abs(raw.code, raw.value),
            EV_MSC if raw.code == MSC_SOFT_KEY => {
                if let Some(k) = u32::try_from(raw.value).ok().and_then(char::from_u32).and_then(SoftKey::from_char) {
                    out.push_back(k.event(time_ms));
                }
            }
            _ => {}
        }
    }

    /// A key of a keyboard-like USB/Bluetooth device.
    fn typed(&mut self, raw: RawEvent, time_ms: u64, sh: &mut Shared, out: &mut VecDeque<Event>) {
        if !(0..=2).contains(&raw.value) {
            return;
        }
        let code = raw.code;
        if raw.value < 2 {
            raw_log_push(code, raw.value == 1);
        }
        // One stat per key press on a full keyboard keeps the layout choice current.
        let layout = if self.kind == Kind::Keyboard && raw.value == 1 { sh.conf.layout() } else { sh.conf.cached() };
        let (mods, ch) = sh.kb.feed_dev(self.id, layout, code, raw.value);
        out.push_back(Event::Typed { code, down: raw.value != 0, repeat: raw.value == 2, mods, ch, time_ms });
        if let Some(q) = sh.kb.take_queued() {
            // A dead key plus a key it does not compose with: the accent came above, the
            // character follows as a synthetic event with code 0 (KEY_RESERVED).
            out.push_back(Event::Typed { code: 0, down: true, repeat: false, mods, ch: Some(q), time_ms });
        }
    }

    /// Emit the pointer motion and wheel of the report (nothing for zero).
    fn flush_pointer(&mut self, time_ms: u64, out: &mut VecDeque<Event>) {
        let [dx, dy, wx, wy] = std::mem::take(&mut self.rel);
        if dx != 0 || dy != 0 {
            out.push_back(Event::Pointer { ev: PointerEv::Move { dx, dy }, time_ms });
        }
        if wx != 0 || wy != 0 {
            out.push_back(Event::Pointer { ev: PointerEv::Wheel { dx: wx, dy: wy }, time_ms });
        }
    }

    fn abs(&mut self, code: u16, value: i32) {
        if code == ABS_MT_SLOT {
            self.cur = usize::try_from(value).ok().filter(|&i| i < MAX_SLOTS);
            return;
        }
        let Some(i) = self.cur else { return };
        let s = &mut self.slots[i];
        match code {
            ABS_MT_TRACKING_ID => {
                if value >= 0 {
                    if s.active >= 0 {
                        s.end = true;
                    }
                    s.new_id = Some(value);
                } else {
                    if s.active >= 0 {
                        s.end = true;
                    }
                    s.new_id = None;
                }
            }
            ABS_MT_POSITION_X => {
                s.x = value;
                s.moved = true;
            }
            ABS_MT_POSITION_Y => {
                s.y = value;
                s.moved = true;
            }
            _ => {}
        }
    }

    fn flush(&mut self, time_ms: u64, adjust: &Adjust, out: &mut VecDeque<Event>) {
        if self.dropped {
            // Resync: whatever was down is lifted; the next frames start from scratch.
            for s in self.slots.iter_mut() {
                if s.active >= 0 {
                    let (x, y) = adjust.apply(s.x, s.y);
                    out.push_back(Event::Touch { id: s.active as u32, phase: TouchPhase::Up, x, y, time_ms });
                }
                *s = Slot::EMPTY;
            }
            self.dropped = false;
            return;
        }
        for s in self.slots.iter_mut() {
            let (x, y) = adjust.apply(s.x, s.y);
            if s.end {
                if s.active >= 0 {
                    out.push_back(Event::Touch { id: s.active as u32, phase: TouchPhase::Up, x, y, time_ms });
                }
                s.active = -1;
            }
            if let Some(id) = s.new_id {
                s.active = id;
                out.push_back(Event::Touch { id: id as u32, phase: TouchPhase::Down, x, y, time_ms });
            } else if s.moved && s.active >= 0 && !s.end {
                out.push_back(Event::Touch { id: s.active as u32, phase: TouchPhase::Move, x, y, time_ms });
            }
            s.new_id = None;
            s.end = false;
            s.moved = false;
        }
    }
}

/// evdev code to Rosie key: the one table to adjust. Codes come from
/// eros `kernel/dts/pb970-input.dtsi`: gpio-keys PB14 page up (104), PB11 page
/// down (109); owner-confirmed on the device: the PB11 key (109) is the physical
/// page BACK key, PB14 (104) page FORWARD, lradc 114 the Home/Menu key; lradc ladder volume up (115) / down (114), home (102), enter (28),
/// back (158), channel up/down (402/403); axp20x-pek power (116).
// Measured on the PB970 with the eros kernel (2026-12-09, owner pressing each key):
// page back = 109 (gpio-keys), page forward = 104 (gpio-keys), home = 114 (lradc),
// power = 116 (axp20x-pek). The DT names are misleading (PAGEDOWN on the back key).
const KEY_TABLE: &[(u16, Key)] = &[
    (109, Key::PageBack),
    (115, Key::PageBack),
    (402, Key::PageBack),
    (104, Key::PageForward),
    (403, Key::PageForward),
    (114, Key::Home),
    (102, Key::Home),
    (139, Key::Menu),
    (158, Key::Back),
    (28, Key::Enter),
    (116, Key::Power),
];

// The evdev code behind each key event, for the Developer "Key test" page: `Event::Key`
// carries only the mapped `Key`. Recorded only while a page asks for it, in event order
// (one entry per `Event::Key`).
static RAW_LOG_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static RAW_LOG: std::sync::Mutex<Vec<(u16, bool)>> = std::sync::Mutex::new(Vec::new());

/// Start or stop recording raw key codes (stopping also clears them).
pub fn raw_log(on: bool) {
    RAW_LOG_ON.store(on, std::sync::atomic::Ordering::Relaxed);
    if !on {
        RAW_LOG.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

/// The recorded `(code, down)` pairs since the last call, oldest first.
pub fn raw_log_take() -> Vec<(u16, bool)> {
    std::mem::take(&mut *RAW_LOG.lock().unwrap_or_else(|e| e.into_inner()))
}

fn raw_log_push(code: u16, down: bool) {
    if RAW_LOG_ON.load(std::sync::atomic::Ordering::Relaxed) {
        let mut l = RAW_LOG.lock().unwrap_or_else(|e| e.into_inner());
        if l.len() < 64 {
            l.push((code, down));
        }
    }
}

/// The first evdev code that maps to `key` (when the raw code is not known).
pub fn canonical_code(key: Key) -> Option<u16> {
    match key {
        Key::Other(c) => Some(c),
        k => KEY_TABLE.iter().find(|(_, m)| *m == k).map(|(c, _)| *c),
    }
}

/// What an input node can do, as far as the classification cares.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Caps {
    /// Bus type (`EVIOCGID`): `BUS_USB` 3, `BUS_BLUETOOTH` 5, ...
    bus: u16,
    ev_key: bool,
    /// How many of the keys A to Z it has.
    letters: u8,
    rel_x: bool,
    rel_y: bool,
    btn_left: bool,
}

/// What a node is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// Bezel keys, power key, touch panel: [`Event::Key`] and [`Event::Touch`].
    Builtin,
    /// A full keyboard (USB or Bluetooth): [`Event::Typed`], counted in [`Event::Devices`].
    Keyboard,
    /// Another USB or Bluetooth key device (presenter, page-turn pedal, consumer keys): [`Event::Typed`].
    TypedOther,
    /// A mouse: [`Event::Pointer`], counted in [`Event::Devices`].
    Pointer,
}

/// Sort a node by its capabilities. A mouse needs relative X and Y and a left button, on any
/// bus. Of the rest, USB and Bluetooth devices with keys are `Typed` (a keyboard when most
/// letters are there); anything else, including every non-USB device, is built-in.
fn classify(c: &Caps) -> Kind {
    if c.rel_x && c.rel_y && c.btn_left {
        Kind::Pointer
    } else if (c.bus == BUS_USB || c.bus == BUS_BLUETOOTH) && c.ev_key {
        if c.letters >= 20 {
            Kind::Keyboard
        } else {
            Kind::TypedOther
        }
    } else {
        Kind::Builtin
    }
}

static NEXT_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

/// `EVIOCGBIT(ev, len)` = `_IOC(_IOC_READ, 'E', 0x20 + ev, len)`.
fn eviocgbit(ev: u32, len: usize) -> u32 {
    (2 << 30) | ((len as u32) << 16) | (0x45 << 8) | (0x20 + ev)
}

fn bit(buf: &[u8], n: usize) -> bool {
    buf.get(n / 8).is_some_and(|b| b & (1 << (n % 8)) != 0)
}

/// Ask the kernel what an event device is (`None` when the ioctls fail: not an event device).
fn probe(f: &File, path: Option<&Path>) -> Option<Caps> {
    #[cfg(test)]
    if let Some(p) = path {
        if let Some((_, c)) = test_caps().lock().unwrap().iter().find(|(q, _)| q == p) {
            return Some(*c);
        }
    }
    let _ = path;
    let fd = f.as_raw_fd();
    let mut id = [0u16; 4];
    if unsafe { libc::ioctl(fd, EVIOCGID as _, id.as_mut_ptr()) } < 0 {
        return None;
    }
    let mut c = Caps { bus: id[0], ..Caps::default() };
    let mut types = [0u8; 4];
    if unsafe { libc::ioctl(fd, eviocgbit(0, 4) as _, types.as_mut_ptr()) } < 0 {
        return Some(c);
    }
    c.ev_key = bit(&types, EV_KEY as usize);
    if c.ev_key {
        let mut keys = [0u8; KEY_BYTES];
        if unsafe { libc::ioctl(fd, eviocgbit(EV_KEY as u32, KEY_BYTES) as _, keys.as_mut_ptr()) } >= 0 {
            let letters = (16..=25).chain(30..=38).chain(44..=50);
            c.letters = letters.filter(|&k| bit(&keys, k)).count() as u8;
            c.btn_left = bit(&keys, BTN_LEFT as usize);
        }
    }
    if bit(&types, EV_REL as usize) {
        let mut rel = [0u8; 2];
        if unsafe { libc::ioctl(fd, eviocgbit(EV_REL as u32, 2) as _, rel.as_mut_ptr()) } >= 0 {
            c.rel_x = bit(&rel, REL_X as usize);
            c.rel_y = bit(&rel, REL_Y as usize);
        }
    }
    Some(c)
}

/// Test hook: capabilities by node path, since the ioctls fail on the fifos the tests use.
#[cfg(test)]
fn test_caps() -> &'static std::sync::Mutex<Vec<(PathBuf, Caps)>> {
    static M: std::sync::Mutex<Vec<(PathBuf, Caps)>> = std::sync::Mutex::new(Vec::new());
    &M
}

/// Milliseconds on the monotonic clock (the clock of the event timestamps).
fn mono_ms() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1000 + ts.tv_nsec as u64 / 1_000_000
}

/// State shared by all devices: the keyboards' modifiers and the layout choice.
struct Shared {
    kb: KeyboardState,
    conf: LayoutConf,
}

fn map_key(code: u16) -> Key {
    KEY_TABLE.iter().find(|(c, _)| *c == code).map(|(_, k)| *k).unwrap_or(Key::Other(code))
}

/// Open an event node non-blocking, on the monotonic clock. `None` when it cannot be opened.
fn open_node(path: &Path) -> Option<File> {
    let f = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC).open(path).ok()?;
    let clock: libc::c_int = libc::CLOCK_MONOTONIC;
    // Best effort; fails harmlessly on anything that is not an event device.
    unsafe { libc::ioctl(f.as_raw_fd(), EVIOCSCLOCKID as _, &clock as *const libc::c_int) };
    Some(f)
}

/// An inotify descriptor watching `dir` for new entries (`None` if inotify is unavailable).
fn watch_dir(dir: &Path) -> Option<File> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::io::FromRawFd;
    let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    if fd < 0 {
        return None;
    }
    // SAFETY: fd is a fresh descriptor that nothing else owns.
    let f = unsafe { File::from_raw_fd(fd) };
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let w = unsafe { libc::inotify_add_watch(fd, c.as_ptr(), libc::IN_CREATE | libc::IN_MOVED_TO) };
    (w >= 0).then_some(f)
}

// ---------------------------------------------------------------- app bridge

/// The bridges this process made: its own input never opens them (they are for the app).
static OWN_BRIDGES: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

fn is_own_bridge(path: &Path) -> bool {
    OWN_BRIDGES.lock().map(|b| b.iter().any(|p| p == path)).unwrap_or(false)
}

/// Input for an app process (see [`crate::Input::app_input`]): a FIFO in the input directory
/// named like an event node (`event90`..`event99`). An app opens every `event*` node when it
/// starts, whatever SDK it was built with, and reads `struct input_event` records from it as
/// from the touch panel (the clock ioctl fails harmlessly on a FIFO). This process holds the
/// write end (opened read-write, so the app never sees end-of-file while it runs) and writes
/// multitouch frames and key presses the way the panel and the bezel keys do.
pub struct Bridge {
    path: PathBuf,
    file: File,
    adjust: Adjust,
    down: bool,
}

impl Bridge {
    fn create(dir: &Path, adjust: Adjust) -> io::Result<Bridge> {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::FileTypeExt;
        for n in 90..100 {
            let path = dir.join(format!("event{n}"));
            let c = std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(io::Error::other)?;
            if unsafe { libc::mkfifo(c.as_ptr(), 0o600) } != 0 {
                let e = io::Error::last_os_error();
                if e.kind() != io::ErrorKind::AlreadyExists {
                    return Err(e);
                }
                // Left over from a Rosie that died: take it over; a real node: next name.
                match std::fs::symlink_metadata(&path) {
                    Ok(m) if m.file_type().is_fifo() => {
                        let _ = std::fs::remove_file(&path);
                        if unsafe { libc::mkfifo(c.as_ptr(), 0o600) } != 0 {
                            continue;
                        }
                    }
                    _ => continue,
                }
            }
            if let Ok(mut b) = OWN_BRIDGES.lock() {
                b.push(path.clone());
            }
            let file = match OpenOptions::new().read(true).write(true).custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC).open(&path) {
                Ok(f) => f,
                Err(e) => {
                    forget_bridge(&path);
                    let _ = std::fs::remove_file(&path);
                    return Err(e);
                }
            };
            return Ok(Bridge { path, file, adjust, down: false });
        }
        Err(io::Error::new(io::ErrorKind::AlreadyExists, "no free event90..event99 name for the app bridge"))
    }

    /// The node's path (tests).
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn send(&mut self, recs: &[(u16, u16, i32)]) -> io::Result<()> {
        use std::io::Write;
        let t = mono_ms();
        let mut buf = Vec::with_capacity(recs.len() * RAW_SIZE);
        for &(type_, code, value) in recs.iter().chain(std::iter::once(&(EV_SYN, SYN_REPORT, 0))) {
            let raw = RawEvent { sec: (t / 1000) as c_ulong, usec: ((t % 1000) * 1000) as c_ulong, type_, code, value };
            // SAFETY: RawEvent is plain old data of RAW_SIZE bytes.
            buf.extend_from_slice(unsafe { std::slice::from_raw_parts(&raw as *const RawEvent as *const u8, RAW_SIZE) });
        }
        // One write below PIPE_BUF is atomic. A full pipe (the app does not read) drops it.
        match self.file.write(&buf) {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(()),
            Err(e) => Err(e),
        }
    }
}

fn forget_bridge(path: &Path) {
    if let Ok(mut b) = OWN_BRIDGES.lock() {
        b.retain(|p| p != path);
    }
}

/// The touch id of the bridge's finger.
const BRIDGE_TRACKING_ID: i32 = 99;

impl AppInput for Bridge {
    fn touch(&mut self, phase: TouchPhase, x: i32, y: i32) -> io::Result<()> {
        let (rx, ry) = self.adjust.unapply(x.clamp(0, WIDTH - 1), y.clamp(0, HEIGHT - 1));
        let recs: Vec<(u16, u16, i32)> = match phase {
            TouchPhase::Down => {
                self.down = true;
                vec![(EV_ABS, ABS_MT_SLOT, 0), (EV_ABS, ABS_MT_TRACKING_ID, BRIDGE_TRACKING_ID), (EV_ABS, ABS_MT_POSITION_X, rx), (EV_ABS, ABS_MT_POSITION_Y, ry)]
            }
            TouchPhase::Move if self.down => vec![(EV_ABS, ABS_MT_SLOT, 0), (EV_ABS, ABS_MT_POSITION_X, rx), (EV_ABS, ABS_MT_POSITION_Y, ry)],
            TouchPhase::Move => return Ok(()),
            TouchPhase::Up => {
                self.down = false;
                vec![(EV_ABS, ABS_MT_SLOT, 0), (EV_ABS, ABS_MT_POSITION_X, rx), (EV_ABS, ABS_MT_POSITION_Y, ry), (EV_ABS, ABS_MT_TRACKING_ID, -1)]
            }
        };
        self.send(&recs)
    }

    fn key(&mut self, code: u16) -> io::Result<()> {
        self.send(&[(EV_KEY, code, 1)])?;
        self.send(&[(EV_KEY, code, 0)])
    }

    fn soft_key(&mut self, key: SoftKey) -> io::Result<()> {
        self.send(&[(EV_MSC, MSC_SOFT_KEY, key.to_char() as i32)])
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        if self.down {
            let _ = self.touch(TouchPhase::Up, 0, 0);
        }
        let _ = std::fs::remove_file(&self.path);
        forget_bridge(&self.path);
    }
}

pub struct ErosInput {
    devices: Vec<Device>,
    /// The directory the devices came from and its inotify watch: nodes that appear later
    /// (a USB keyboard) are opened, nodes that vanish are dropped by their hang-up.
    dir: Option<PathBuf>,
    notify: Option<File>,
    adjust: Adjust,
    pending: VecDeque<Event>,
    shared: Shared,
    /// The last (keyboards, pointers) count told in an [`Event::Devices`].
    announced: (u8, u8),
    /// Keyboards are grabbed (see [`crate::Input::grab_keyboards`]); new ones too.
    grab: bool,
    /// Every device is grabbed (see [`crate::Input::grab_all`]); new ones too.
    grab_all: bool,
}

impl ErosInput {
    /// Open every `event*` node in `dir`, ordered by number. `touch_adjust` is the
    /// `EROS_TOUCH` string (`swap`, `mirror_x`, `mirror_y`, comma separated).
    pub fn open_dir(dir: &Path, touch_adjust: &str) -> io::Result<Self> {
        let mut nodes: Vec<(u32, std::path::PathBuf)> = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if let Some(n) = name.strip_prefix("event").and_then(|n| n.parse::<u32>().ok()) {
                if !is_own_bridge(&entry.path()) {
                    nodes.push((n, entry.path()));
                }
            }
        }
        nodes.sort();
        let mut devices = Vec::new();
        for (_, path) in nodes {
            if let Some(f) = open_node(&path) {
                devices.push(Device::new(f, Some(path)));
            }
        }
        if devices.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("no input devices in {}", dir.display()),
            ));
        }
        let mut me = Self::from_devices(devices, touch_adjust);
        me.dir = Some(dir.to_path_buf());
        me.notify = watch_dir(dir);
        Ok(me)
    }

    fn from_devices(devices: Vec<Device>, touch_adjust: &str) -> Self {
        let mut me = ErosInput {
            devices,
            dir: None,
            notify: None,
            adjust: Adjust::parse(touch_adjust),
            pending: VecDeque::new(),
            shared: Shared { kb: KeyboardState::new(), conf: LayoutConf::new() },
            announced: (0, 0),
            grab: false,
            grab_all: false,
        };
        me.announce();
        me
    }

    /// Queue an [`Event::Devices`] when the number of keyboards or mice differs from the last one told
    /// (at start: when there is any).
    fn announce(&mut self) {
        let count = |k: Kind| self.devices.iter().filter(|d| d.kind == k).count().min(255) as u8;
        let now = (count(Kind::Keyboard), count(Kind::Pointer));
        if now != self.announced {
            self.announced = now;
            self.pending.push_back(Event::Devices { keyboards: now.0, pointers: now.1, time_ms: mono_ms() });
        }
    }

    /// A device went away: its held modifiers are released (as key-up events).
    fn forget(&mut self, d: &Device) {
        let time_ms = mono_ms();
        for code in self.shared.kb.release_device(d.id) {
            let mods = self.shared.kb.mods(self.shared.conf.cached());
            self.pending.push_back(Event::Typed { code, down: false, repeat: false, mods, ch: None, time_ms });
        }
    }

    /// Open the `event*` nodes of the watched directory that are not open yet.
    fn rescan(&mut self) {
        let Some(dir) = self.dir.clone() else { return };
        let Ok(rd) = std::fs::read_dir(&dir) else { return };
        let mut nodes: Vec<(u32, PathBuf)> = rd
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let n = e.file_name().to_str()?.strip_prefix("event")?.parse::<u32>().ok()?;
                Some((n, e.path()))
            })
            .filter(|(_, p)| !is_own_bridge(p))
            .collect();
        nodes.sort();
        for (_, path) in nodes {
            if self.devices.iter().any(|d| d.path.as_deref() == Some(path.as_path())) {
                continue;
            }
            if let Some(f) = open_node(&path) {
                let d = Device::new(f, Some(path));
                if self.grab_all || (self.grab && d.is_keyboard()) {
                    d.set_grab(true);
                }
                self.devices.push(d);
            }
        }
        self.announce();
    }

    /// For tests and callers that opened the devices themselves (non-blocking).
    pub fn from_files(files: Vec<File>, touch_adjust: &str) -> Self {
        Self::from_devices(files.into_iter().map(|f| Device::new(f, None)).collect(), touch_adjust)
    }

    /// Same, from raw descriptors (ownership passes to the returned value).
    ///
    /// # Safety
    /// Every fd must be open and owned by the caller, who gives up ownership.
    pub unsafe fn from_fds(fds: Vec<i32>, touch_adjust: &str) -> Self {
        use std::os::unix::io::FromRawFd;
        Self::from_files(fds.into_iter().map(|fd| File::from_raw_fd(fd)).collect(), touch_adjust)
    }
}

impl crate::Input for ErosInput {
    fn app_input(&mut self) -> io::Result<Option<Box<dyn AppInput>>> {
        let Some(dir) = self.dir.clone() else { return Ok(None) };
        Ok(Some(Box::new(Bridge::create(&dir, self.adjust)?)))
    }

    fn grab_keyboards(&mut self, on: bool) {
        self.grab = on;
        for d in self.devices.iter().filter(|d| d.is_keyboard()) {
            d.set_grab(on || self.grab_all);
        }
    }

    fn grab_all(&mut self, on: bool) {
        self.grab_all = on;
        for d in &self.devices {
            d.set_grab(on || (self.grab && d.is_keyboard()));
        }
    }

    fn poll(&mut self, timeout: Option<Duration>) -> io::Result<Vec<Event>> {
        let start = Instant::now();
        loop {
            if !self.pending.is_empty() {
                return Ok(self.pending.drain(..).collect());
            }
            let remaining = timeout.map(|t| t.saturating_sub(start.elapsed()));
            if self.devices.is_empty() && self.notify.is_none() {
                return match remaining {
                    None => Err(io::Error::new(io::ErrorKind::NotFound, "no input devices left")),
                    Some(r) => {
                        std::thread::sleep(r);
                        Ok(Vec::new())
                    }
                };
            }
            let ms: libc::c_int = match remaining {
                None => -1,
                // Round up so a sub-millisecond rest does not spin.
                Some(r) => r.as_micros().div_ceil(1000).min(i32::MAX as u128) as libc::c_int,
            };
            let mut fds: Vec<libc::pollfd> = self
                .devices
                .iter()
                .map(|d| libc::pollfd { fd: d.file.as_raw_fd(), events: libc::POLLIN, revents: 0 })
                .collect();
            // The hotplug watch comes last.
            let ndev = fds.len();
            if let Some(n) = &self.notify {
                fds.push(libc::pollfd { fd: n.as_raw_fd(), events: libc::POLLIN, revents: 0 });
            }
            let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) };
            if n < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e);
            }
            if n == 0 {
                if timeout.is_some() {
                    return Ok(Vec::new());
                }
                continue;
            }
            let mut gone = Vec::new();
            let mut rescan = false;
            for (i, pfd) in fds.iter().enumerate() {
                if i >= ndev {
                    if pfd.revents != 0 {
                        // Empty the watch (the events themselves do not matter), then look.
                        if let Some(n) = self.notify.as_mut() {
                            let mut sink = [0u8; 1024];
                            while matches!(n.read(&mut sink), Ok(k) if k > 0) {}
                        }
                        rescan = true;
                    }
                    continue;
                }
                if pfd.revents == 0 {
                    continue;
                }
                let readable = pfd.revents & libc::POLLIN != 0;
                let dead = pfd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0;
                let mut alive = true;
                if readable || dead {
                    alive = self.devices[i].drain(&self.adjust, &mut self.shared, &mut self.pending);
                }
                if dead || !alive {
                    gone.push(i);
                }
            }
            let removed = !gone.is_empty();
            for i in gone.into_iter().rev() {
                let d = self.devices.remove(i);
                self.forget(&d);
            }
            if removed {
                self.announce();
            }
            if rescan {
                self.rescan();
            }
            if self.pending.is_empty() {
                if let Some(t) = timeout {
                    if start.elapsed() >= t {
                        return Ok(Vec::new());
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Input;
    use std::ffi::CString;
    use std::io::Write;
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;

    struct Rig {
        dir: PathBuf,
    }

    impl Rig {
        fn new(tag: &str, n: usize) -> Rig {
            let dir = std::env::temp_dir().join(format!("rosie-input-{}-{}", std::process::id(), tag));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            for i in 0..n {
                let p = CString::new(dir.join(format!("event{i}")).as_os_str().as_bytes()).unwrap();
                assert_eq!(unsafe { libc::mkfifo(p.as_ptr(), 0o600) }, 0);
            }
            Rig { dir }
        }
        fn writer(&self, i: usize) -> File {
            OpenOptions::new().write(true).open(self.dir.join(format!("event{i}"))).unwrap()
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn rec(sec: u64, usec: u64, t: u16, c: u16, v: i32) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(&(sec as c_ulong).to_ne_bytes());
        b.extend_from_slice(&(usec as c_ulong).to_ne_bytes());
        b.extend_from_slice(&t.to_ne_bytes());
        b.extend_from_slice(&c.to_ne_bytes());
        b.extend_from_slice(&v.to_ne_bytes());
        b
    }

    fn syn(sec: u64, usec: u64) -> Vec<u8> {
        rec(sec, usec, EV_SYN, SYN_REPORT, 0)
    }

    fn abs(c: u16, v: i32) -> Vec<u8> {
        rec(0, 0, EV_ABS, c, v)
    }

    fn cat(parts: &[Vec<u8>]) -> Vec<u8> {
        parts.concat()
    }

    const T: Option<Duration> = Some(Duration::from_millis(500));

    fn touch(id: u32, phase: TouchPhase, x: i32, y: i32, time_ms: u64) -> Event {
        Event::Touch { id, phase, x, y, time_ms }
    }

    #[test]
    fn raw_event_size_matches_kernel() {
        assert_eq!(RAW_SIZE, 2 * std::mem::size_of::<c_ulong>() + 8);
    }

    #[test]
    fn one_finger_tap() {
        let rig = Rig::new("tap", 1);
        let mut inp = ErosInput::open_dir(&rig.dir, "").unwrap();
        let mut w = rig.writer(0);
        let data = cat(&[
            abs(ABS_MT_SLOT, 0),
            abs(ABS_MT_TRACKING_ID, 7),
            abs(ABS_MT_POSITION_X, 100),
            abs(ABS_MT_POSITION_Y, 200),
            rec(5, 123_456, EV_ABS, 0x00, 100), // single-touch ABS_X, ignored
            rec(5, 123_456, EV_KEY, 330, 1),    // BTN_TOUCH, ignored
            syn(5, 123_456),
            abs(ABS_MT_POSITION_X, 110),
            syn(5, 200_000),
            abs(ABS_MT_TRACKING_ID, -1),
            rec(6, 1_999, EV_KEY, 330, 0),
            syn(6, 1_999),
        ]);
        w.write_all(&data).unwrap();
        let ev = inp.poll(T).unwrap();
        assert_eq!(
            ev,
            vec![
                touch(7, TouchPhase::Down, 100, 200, 5123),
                touch(7, TouchPhase::Move, 110, 200, 5200),
                touch(7, TouchPhase::Up, 110, 200, 6001),
            ]
        );
    }

    #[test]
    fn two_fingers_one_frame() {
        let rig = Rig::new("two", 1);
        let mut inp = ErosInput::open_dir(&rig.dir, "").unwrap();
        let mut w = rig.writer(0);
        let data = cat(&[
            abs(ABS_MT_SLOT, 0),
            abs(ABS_MT_TRACKING_ID, 1),
            abs(ABS_MT_POSITION_X, 10),
            abs(ABS_MT_POSITION_Y, 20),
            abs(ABS_MT_SLOT, 1),
            abs(ABS_MT_TRACKING_ID, 2),
            abs(ABS_MT_POSITION_X, 30),
            abs(ABS_MT_POSITION_Y, 40),
            syn(1, 0),
            abs(ABS_MT_SLOT, 1),
            abs(ABS_MT_POSITION_Y, 45),
            abs(ABS_MT_SLOT, 0),
            abs(ABS_MT_TRACKING_ID, -1),
            syn(2, 0),
        ]);
        w.write_all(&data).unwrap();
        let ev = inp.poll(T).unwrap();
        assert_eq!(
            ev,
            vec![
                touch(1, TouchPhase::Down, 10, 20, 1000),
                touch(2, TouchPhase::Down, 30, 40, 1000),
                touch(1, TouchPhase::Up, 10, 20, 2000),
                touch(2, TouchPhase::Move, 30, 45, 2000),
            ]
        );
    }

    #[test]
    fn keys() {
        let rig = Rig::new("keys", 1);
        let mut inp = ErosInput::open_dir(&rig.dir, "").unwrap();
        let mut w = rig.writer(0);
        let mut data = Vec::new();
        for (code, value) in [(104, 1), (104, 2), (104, 0), (109, 1), (402, 1), (403, 0), (115, 1), (114, 1)] {
            data.extend(rec(3, 500_000, EV_KEY, code, value));
        }
        for code in [102, 139, 158, 28, 116, 30, 0x160] {
            data.extend(rec(3, 0, EV_KEY, code, 1));
        }
        w.write_all(&data).unwrap();
        let ev = inp.poll(T).unwrap();
        let k = |key, down, ms| Event::Key { key, down, time_ms: ms };
        assert_eq!(
            ev,
            vec![
                k(Key::PageForward, true, 3500),
                k(Key::PageForward, false, 3500),
                k(Key::PageBack, true, 3500),
                k(Key::PageBack, true, 3500),
                k(Key::PageForward, false, 3500),
                k(Key::PageBack, true, 3500),
                k(Key::Home, true, 3500),
                k(Key::Home, true, 3000),
                k(Key::Menu, true, 3000),
                k(Key::Back, true, 3000),
                k(Key::Enter, true, 3000),
                k(Key::Power, true, 3000),
                k(Key::Other(30), true, 3000),
                k(Key::Other(0x160), true, 3000),
            ]
        );
    }

    #[test]
    fn partial_record_across_writes() {
        let rig = Rig::new("split", 1);
        let mut inp = ErosInput::open_dir(&rig.dir, "").unwrap();
        let mut w = rig.writer(0);
        let data = rec(1, 0, EV_KEY, 28, 1);
        let (a, b) = data.split_at(RAW_SIZE - 5);
        w.write_all(a).unwrap();
        assert!(inp.poll(Some(Duration::from_millis(50))).unwrap().is_empty());
        w.write_all(b).unwrap();
        let ev = inp.poll(T).unwrap();
        assert_eq!(ev, vec![Event::Key { key: Key::Enter, down: true, time_ms: 1000 }]);
    }

    #[test]
    fn timeout_returns_empty() {
        let rig = Rig::new("timeout", 1);
        let mut inp = ErosInput::open_dir(&rig.dir, "").unwrap();
        let _w = rig.writer(0);
        let t0 = Instant::now();
        let ev = inp.poll(Some(Duration::from_millis(100))).unwrap();
        let dt = t0.elapsed();
        assert!(ev.is_empty());
        assert!(dt >= Duration::from_millis(95) && dt < Duration::from_millis(500), "{dt:?}");
    }

    #[test]
    fn adjust_swap_and_mirror() {
        let rig = Rig::new("adjust", 1);
        let mut inp = ErosInput::open_dir(&rig.dir, "swap,mirror_x").unwrap();
        let mut w = rig.writer(0);
        let data = cat(&[
            abs(ABS_MT_TRACKING_ID, 3),
            abs(ABS_MT_POSITION_X, 100),
            abs(ABS_MT_POSITION_Y, 200),
            syn(0, 0),
        ]);
        w.write_all(&data).unwrap();
        // swap: (200, 100); mirror_x: 824 - 200 = 624
        assert_eq!(inp.poll(T).unwrap(), vec![touch(3, TouchPhase::Down, 624, 100, 0)]);

        let a = Adjust::parse("mirror_x, mirror_y");
        assert_eq!(a.apply(0, 0), (824, 1199));
        let a = Adjust::parse("swap,mirror_y");
        assert_eq!(a.apply(10, 20), (20, 1199 - 10));
        assert_eq!(Adjust::parse("").apply(10, 20), (10, 20));
    }

    #[test]
    fn two_devices() {
        let rig = Rig::new("devs", 2);
        let mut inp = ErosInput::open_dir(&rig.dir, "").unwrap();
        let mut w0 = rig.writer(0);
        let mut w1 = rig.writer(1);
        w0.write_all(&rec(1, 0, EV_KEY, 28, 1)).unwrap();
        w1.write_all(&cat(&[abs(ABS_MT_TRACKING_ID, 9), abs(ABS_MT_POSITION_X, 5), abs(ABS_MT_POSITION_Y, 6), syn(2, 0)]))
            .unwrap();
        let ev = inp.poll(T).unwrap();
        assert_eq!(ev.len(), 2);
        assert!(ev.contains(&Event::Key { key: Key::Enter, down: true, time_ms: 1000 }));
        assert!(ev.contains(&touch(9, TouchPhase::Down, 5, 6, 2000)));
    }

    #[test]
    fn hung_up_device_is_dropped() {
        let rig = Rig::new("hup", 2);
        let mut inp = ErosInput::open_dir(&rig.dir, "").unwrap();
        let mut w1 = rig.writer(1);
        {
            let mut w0 = rig.writer(0);
            w0.write_all(&rec(1, 0, EV_KEY, 28, 1)).unwrap();
        }
        let ev = inp.poll(T).unwrap();
        assert_eq!(ev, vec![Event::Key { key: Key::Enter, down: true, time_ms: 1000 }]);
        // Device 0 is gone; device 1 still works and the timeout is honoured.
        let t0 = Instant::now();
        assert!(inp.poll(Some(Duration::from_millis(80))).unwrap().is_empty());
        assert!(t0.elapsed() >= Duration::from_millis(75));
        w1.write_all(&rec(2, 0, EV_KEY, 116, 1)).unwrap();
        assert_eq!(inp.poll(T).unwrap().len(), 1);
        assert_eq!(inp.devices.len(), 2 - 1);
    }

    #[test]
    fn no_devices_left() {
        let rig = Rig::new("none", 1);
        let mut inp = ErosInput::open_dir(&rig.dir, "").unwrap();
        drop(rig.writer(0));
        // A writer that came and went: the fifo reports hang-up and is dropped.
        let _ = inp.poll(Some(Duration::from_millis(20))).unwrap();
        assert!(inp.devices.is_empty());
        // Without the hotplug watch nothing can ever arrive: an unbounded wait is an error.
        inp.notify = None;
        assert!(inp.poll(None).is_err());
        assert!(inp.poll(Some(Duration::from_millis(10))).unwrap().is_empty());
    }

    #[test]
    fn syn_dropped_resyncs() {
        let rig = Rig::new("dropped", 1);
        let mut inp = ErosInput::open_dir(&rig.dir, "").unwrap();
        let mut w = rig.writer(0);
        w.write_all(&cat(&[abs(ABS_MT_TRACKING_ID, 4), abs(ABS_MT_POSITION_X, 1), abs(ABS_MT_POSITION_Y, 2), syn(1, 0)]))
            .unwrap();
        assert_eq!(inp.poll(T).unwrap(), vec![touch(4, TouchPhase::Down, 1, 2, 1000)]);
        w.write_all(&cat(&[rec(2, 0, EV_SYN, SYN_DROPPED, 0), abs(ABS_MT_POSITION_X, 50), syn(2, 0)])).unwrap();
        assert_eq!(inp.poll(T).unwrap(), vec![touch(4, TouchPhase::Up, 1, 2, 2000)]);
    }

    #[test]
    fn empty_dir_is_an_error() {
        let rig = Rig::new("empty", 0);
        assert!(ErosInput::open_dir(&rig.dir, "").is_err());
    }

    #[test]
    fn device_that_appears_later_is_picked_up() {
        let rig = Rig::new("hotplug", 1);
        let mut inp = ErosInput::open_dir(&rig.dir, "").unwrap();
        let _w0 = rig.writer(0);
        assert_eq!(inp.devices.len(), 1);
        // A new node appears (a USB keyboard): the next poll opens it.
        let p = CString::new(rig.dir.join("event7").as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(p.as_ptr(), 0o600) }, 0);
        assert!(inp.poll(Some(Duration::from_millis(100))).unwrap().is_empty());
        assert_eq!(inp.devices.len(), 2);
        let mut w = OpenOptions::new().write(true).open(rig.dir.join("event7")).unwrap();
        w.write_all(&rec(1, 0, EV_KEY, 28, 1)).unwrap();
        assert_eq!(inp.poll(T).unwrap(), vec![Event::Key { key: Key::Enter, down: true, time_ms: 1000 }]);
        // It goes away again: hang-up drops it, the built-in one stays.
        drop(w);
        let _ = inp.poll(Some(Duration::from_millis(50))).unwrap();
        assert_eq!(inp.devices.len(), 1);
        // Plugged in again under the same name.
        std::fs::remove_file(rig.dir.join("event7")).unwrap();
        assert_eq!(unsafe { libc::mkfifo(p.as_ptr(), 0o600) }, 0);
        let _ = inp.poll(Some(Duration::from_millis(100))).unwrap();
        assert_eq!(inp.devices.len(), 2);
    }

    // ---- keyboards and mice ----

    const KBD: Caps = Caps { bus: BUS_USB, ev_key: true, letters: 26, rel_x: false, rel_y: false, btn_left: false };
    const MOUSE: Caps = Caps { bus: BUS_USB, ev_key: true, letters: 0, rel_x: true, rel_y: true, btn_left: true };
    const PEDAL: Caps = Caps { bus: BUS_USB, ev_key: true, letters: 0, rel_x: false, rel_y: false, btn_left: false };

    fn set_caps(rig: &Rig, i: usize, c: Caps) {
        test_caps().lock().unwrap().push((rig.dir.join(format!("event{i}")), c));
    }

    fn key(c: u16, v: i32) -> Vec<u8> {
        rec(1, 0, EV_KEY, c, v)
    }
    fn rel(c: u16, v: i32) -> Vec<u8> {
        rec(1, 0, EV_REL, c, v)
    }

    fn typed(code: u16, down: bool, repeat: bool, ch: Option<char>, mods: crate::Mods) -> Event {
        Event::Typed { code, down, repeat, mods, ch, time_ms: 1000 }
    }

    fn devices(k: u8, p: u8, ev: &[Event]) -> bool {
        ev.iter().any(|e| matches!(e, Event::Devices { keyboards, pointers, .. } if *keyboards == k && *pointers == p))
    }

    /// Everything but the `Devices` announcements.
    fn no_dev(ev: Vec<Event>) -> Vec<Event> {
        ev.into_iter().filter(|e| !matches!(e, Event::Devices { .. })).collect()
    }

    /// An input with a keyboard (event0) and the conf file pointing nowhere (US).
    fn kbd_input(tag: &str, n: usize, caps: &[(usize, Caps)]) -> (Rig, ErosInput) {
        let rig = Rig::new(tag, n);
        for &(i, c) in caps {
            set_caps(&rig, i, c);
        }
        let mut inp = ErosInput::open_dir(&rig.dir, "").unwrap();
        inp.shared.conf = LayoutConf::with_path(rig.dir.join("none.conf"));
        // the announcement made at start
        let first = inp.poll(Some(Duration::from_millis(1))).unwrap();
        assert_eq!(first.len(), caps.iter().filter(|(_, c)| classify(c) == Kind::Keyboard || classify(c) == Kind::Pointer).count().min(1));
        (rig, inp)
    }

    #[test]
    fn classification() {
        let c = |bus, letters, rel: bool, left| Caps { bus, ev_key: true, letters, rel_x: rel, rel_y: rel, btn_left: left };
        assert_eq!(classify(&KBD), Kind::Keyboard);
        assert_eq!(classify(&c(BUS_BLUETOOTH, 26, false, false)), Kind::Keyboard);
        assert_eq!(classify(&c(BUS_USB, 21, false, false)), Kind::Keyboard);
        assert_eq!(classify(&c(BUS_USB, 5, false, false)), Kind::TypedOther);
        assert_eq!(classify(&c(BUS_USB, 0, false, false)), Kind::TypedOther);
        assert_eq!(classify(&c(BUS_USB, 0, true, true)), Kind::Pointer);
        assert_eq!(classify(&c(BUS_USB, 0, true, false)), Kind::TypedOther);
        // built-in buses and non-key devices
        assert_eq!(classify(&c(0x19, 0, false, false)), Kind::Builtin); // gpio-keys (BUS_HOST)
        assert_eq!(classify(&c(0x18, 0, false, false)), Kind::Builtin); // i2c
        assert_eq!(classify(&Caps { bus: BUS_USB, ..Caps::default() }), Kind::Builtin);
        assert_eq!(classify(&Caps::default()), Kind::Builtin);
        assert_eq!(eviocgbit(1, 96), 0x8060_4521);
    }

    #[test]
    fn full_keyboard_types() {
        let (rig, mut inp) = kbd_input("kbd", 1, &[(0, KBD)]);
        let mut w = rig.writer(0);
        let m0 = crate::Mods::default();
        let sh = crate::Mods { shift: true, ..m0 };
        let data = cat(&[
            key(30, 1),
            key(30, 2),
            key(30, 0),
            key(42, 1),
            key(30, 1),
            key(30, 0),
            key(42, 0),
            key(104, 1), // page up is Typed too
            key(1, 1),
            key(0x160, 0),
        ]);
        w.write_all(&data).unwrap();
        let ev = inp.poll(T).unwrap();
        assert_eq!(
            ev,
            vec![
                typed(30, true, false, Some('a'), m0),
                typed(30, true, true, Some('a'), m0),
                typed(30, false, false, None, m0),
                typed(42, true, false, None, sh),
                typed(30, true, false, Some('A'), sh),
                typed(30, false, false, None, sh),
                typed(42, false, false, None, m0),
                typed(104, true, false, None, m0),
                typed(1, true, false, None, m0),
                typed(0x160, false, false, None, m0),
            ]
        );
    }

    #[test]
    fn other_usb_key_devices_type_without_counting() {
        let (rig, mut inp) = kbd_input("pedal", 2, &[(0, PEDAL)]);
        let mut w = rig.writer(0);
        let _w1 = rig.writer(1);
        w.write_all(&cat(&[key(109, 1), key(109, 0)])).unwrap();
        let ev = inp.poll(T).unwrap();
        let m0 = crate::Mods::default();
        assert_eq!(ev, vec![typed(109, true, false, None, m0), typed(109, false, false, None, m0)]);
        // event1 (a fifo: built-in) is unchanged
        _w1.try_clone().unwrap().write_all(&key(109, 1)).unwrap();
        assert_eq!(inp.poll(T).unwrap(), vec![Event::Key { key: Key::PageBack, down: true, time_ms: 1000 }]);
    }

    #[test]
    fn modifiers_span_devices_and_release_on_unplug() {
        let (rig, mut inp) = kbd_input("mods", 2, &[(0, KBD), (1, KBD)]);
        let mut real = rig.writer(0);
        let mut macro_keys = rig.writer(1);
        real.write_all(&key(42, 1)).unwrap();
        let _ = inp.poll(T).unwrap();
        // the other node types with the first one's shift held
        macro_keys.write_all(&key(30, 1)).unwrap();
        let ev = no_dev(inp.poll(T).unwrap());
        let sh = crate::Mods { shift: true, ..Default::default() };
        assert_eq!(ev, vec![typed(30, true, false, Some('A'), sh)]);
        // that node lets go of a shift it never held: nothing changes
        macro_keys.write_all(&key(42, 0)).unwrap();
        let ev = inp.poll(T).unwrap();
        assert_eq!(ev, vec![typed(42, false, false, None, sh)]);
        // the real keyboard goes away with shift down: released, count drops
        drop(real);
        let ev = inp.poll(T).unwrap();
        // (stamped with the current time, not an event time)
        assert!(matches!(ev[0], Event::Typed { code: 42, down: false, ch: None, mods, .. } if mods == crate::Mods::default()), "{ev:?}");
        assert!(devices(1, 0, &ev));
        macro_keys.write_all(&key(30, 1)).unwrap();
        assert_eq!(inp.poll(T).unwrap(), vec![typed(30, true, false, Some('a'), crate::Mods::default())]);
    }

    #[test]
    fn layout_follows_the_conf_file() {
        let (rig, mut inp) = kbd_input("layout", 1, &[(0, KBD)]);
        let mut w = rig.writer(0);
        let conf = rig.dir.join("keyboard.conf");
        std::fs::write(&conf, "layout=fr\n").unwrap();
        inp.shared.conf = LayoutConf::with_path(conf.clone());
        w.write_all(&key(16, 1)).unwrap();
        let ev = no_dev(inp.poll(T).unwrap());
        assert_eq!(ev, vec![typed(16, true, false, Some('a'), Default::default())]);
        // AltGr is altgr there
        w.write_all(&cat(&[key(100, 1), key(18, 1)])).unwrap();
        let ev = inp.poll(T).unwrap();
        let ag = crate::Mods { altgr: true, ..Default::default() };
        assert_eq!(ev, vec![typed(100, true, false, None, ag), typed(18, true, false, Some('\u{20ac}'), ag)]);
        // the file changes: picked up at the next key down
        std::fs::write(&conf, "layout=de\n").unwrap();
        let f = std::fs::File::options().write(true).open(&conf).unwrap();
        f.set_modified(std::time::SystemTime::now() + Duration::from_secs(30)).unwrap();
        w.write_all(&cat(&[key(100, 0), key(21, 1)])).unwrap();
        let ev = inp.poll(T).unwrap();
        assert_eq!(ev[1], typed(21, true, false, Some('z'), Default::default()));
    }

    #[test]
    fn dead_key_then_other_key_gives_two_chars() {
        let (rig, mut inp) = kbd_input("dead", 1, &[(0, KBD)]);
        let conf = rig.dir.join("keyboard.conf");
        std::fs::write(&conf, "layout=de\n").unwrap();
        inp.shared.conf = LayoutConf::with_path(conf);
        let mut w = rig.writer(0);
        w.write_all(&cat(&[key(41, 1), key(41, 0), key(20, 1)])).unwrap();
        let m0 = crate::Mods::default();
        let ev = no_dev(inp.poll(T).unwrap());
        assert_eq!(
            ev,
            vec![
                typed(41, true, false, None, m0),
                typed(41, false, false, None, m0),
                typed(20, true, false, Some('^'), m0),
                typed(0, true, false, Some('t'), m0),
            ]
        );
    }

    #[test]
    fn mouse_moves_buttons_wheel() {
        let (rig, mut inp) = kbd_input("mouse", 1, &[(0, MOUSE)]);
        let mut w = rig.writer(0);
        let p = |ev| Event::Pointer { ev, time_ms: 1000 };
        w.write_all(&cat(&[
            rel(REL_X, 3),
            rel(REL_Y, -2),
            rel(REL_X, 4),
            rec(1, 0, EV_REL, 0x0b, 120), // REL_WHEEL_HI_RES: ignored
            rec(1, 0, EV_REL, 0x0c, 120),
            rec(1, 0, 4, 4, 0x90001), // EV_MSC scan: ignored
            rel(REL_WHEEL, 1),
            rel(REL_HWHEEL, -1),
            syn(1, 0),
            syn(1, 0), // empty report: nothing
            rel(REL_X, 0),
            syn(1, 0),
            key(0x110, 1),
            rel(REL_Y, 5),
            key(0x110, 0),
            key(0x111, 1),
            key(0x112, 1),
            key(0x113, 1),
            key(0x114, 0),
            key(30, 1), // not a button
            syn(1, 0),
        ]))
        .unwrap();
        let ev = no_dev(inp.poll(T).unwrap());
        use PointerButton::*;
        let b = |button, down| p(PointerEv::Button { button, down });
        assert_eq!(
            ev,
            vec![
                p(PointerEv::Move { dx: 7, dy: -2 }),
                p(PointerEv::Wheel { dx: -1, dy: 1 }),
                b(Left, true),
                p(PointerEv::Move { dx: 0, dy: 5 }),
                b(Left, false),
                b(Right, true),
                b(Middle, true),
                b(Other(0x113), true),
                b(Other(0x114), false),
            ]
        );
    }

    #[test]
    fn devices_counts_follow_hotplug() {
        let rig = Rig::new("devcount", 2);
        set_caps(&rig, 0, KBD);
        set_caps(&rig, 1, MOUSE);
        let mut inp = ErosInput::open_dir(&rig.dir, "").unwrap();
        let w0 = rig.writer(0);
        let _w1 = rig.writer(1);
        // announced once at start
        let ev = inp.poll(T).unwrap();
        assert!(matches!(ev.as_slice(), [Event::Devices { keyboards: 1, pointers: 1, .. }]), "{ev:?}");
        // a second keyboard appears
        set_caps(&rig, 5, KBD);
        let p = CString::new(rig.dir.join("event5").as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(p.as_ptr(), 0o600) }, 0);
        let ev = inp.poll(Some(Duration::from_millis(100))).unwrap();
        assert!(matches!(ev.as_slice(), [Event::Devices { keyboards: 2, pointers: 1, .. }]), "{ev:?}");
        let w5 = rig.writer(5);
        // the first goes away
        drop(w0);
        let ev = inp.poll(T).unwrap();
        assert!(matches!(ev.as_slice(), [Event::Devices { keyboards: 1, pointers: 1, .. }]), "{ev:?}");
        drop(w5);
        let ev = inp.poll(T).unwrap();
        assert!(matches!(ev.as_slice(), [Event::Devices { keyboards: 0, pointers: 1, .. }]), "{ev:?}");
    }

    #[test]
    fn no_announcement_without_usb_devices() {
        let rig = Rig::new("nodevs", 1);
        let mut inp = ErosInput::open_dir(&rig.dir, "").unwrap();
        let _w = rig.writer(0);
        assert!(inp.poll(Some(Duration::from_millis(30))).unwrap().is_empty());
    }
}
