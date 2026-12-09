//! Touch and keys from /dev/input/event*.
//!
//! Every `event*` node in the input directory is opened non-blocking and polled together.
//! Multitouch (protocol B) frames are turned into [`Event::Touch`] on `SYN_REPORT`; key
//! presses into [`Event::Key`]. See the module docs of `eros` for the key map.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::raw::c_ulong;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::io::AsRawFd;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::{Event, Key, TouchPhase};

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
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
    buf: Vec<u8>,
    slots: [Slot; MAX_SLOTS],
    cur: Option<usize>,
    dropped: bool,
}

impl Device {
    fn new(file: File) -> Device {
        Device { file, buf: Vec::new(), slots: [Slot::EMPTY; MAX_SLOTS], cur: Some(0), dropped: false }
    }

    /// Read everything available. Returns false when the device is gone (EOF or error).
    fn drain(&mut self, adjust: &Adjust, out: &mut VecDeque<Event>) -> bool {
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
            self.handle(raw, adjust, out);
        }
        alive
    }

    fn handle(&mut self, raw: RawEvent, adjust: &Adjust, out: &mut VecDeque<Event>) {
        let time_ms = (raw.sec as u64).wrapping_mul(1000).wrapping_add(raw.usec as u64 / 1000);
        match raw.type_ {
            EV_SYN => match raw.code {
                SYN_REPORT => self.flush(time_ms, adjust, out),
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
            EV_KEY => {
                if raw.value != 0 && raw.value != 1 {
                    return;
                }
                let code = raw.code;
                if (0x100..=0x15f).contains(&code) {
                    return;
                }
                out.push_back(Event::Key { key: map_key(code), down: raw.value == 1, time_ms });
            }
            EV_ABS if !self.dropped => self.abs(raw.code, raw.value),
            _ => {}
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

fn map_key(code: u16) -> Key {
    KEY_TABLE.iter().find(|(c, _)| *c == code).map(|(_, k)| *k).unwrap_or(Key::Other(code))
}

pub struct ErosInput {
    devices: Vec<Device>,
    adjust: Adjust,
    pending: VecDeque<Event>,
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
                nodes.push((n, entry.path()));
            }
        }
        nodes.sort();
        let mut files = Vec::new();
        for (_, path) in nodes {
            let opened = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
                .open(&path);
            if let Ok(f) = opened {
                let clock: libc::c_int = libc::CLOCK_MONOTONIC;
                // Best effort; fails harmlessly on anything that is not an event device.
                unsafe { libc::ioctl(f.as_raw_fd(), EVIOCSCLOCKID as _, &clock as *const libc::c_int) };
                files.push(f);
            }
        }
        if files.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("no input devices in {}", dir.display()),
            ));
        }
        Ok(Self::from_files(files, touch_adjust))
    }

    /// For tests and callers that opened the devices themselves (non-blocking).
    pub fn from_files(files: Vec<File>, touch_adjust: &str) -> Self {
        ErosInput {
            devices: files.into_iter().map(Device::new).collect(),
            adjust: Adjust::parse(touch_adjust),
            pending: VecDeque::new(),
        }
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
    fn poll(&mut self, timeout: Option<Duration>) -> io::Result<Vec<Event>> {
        let start = Instant::now();
        loop {
            if !self.pending.is_empty() {
                return Ok(self.pending.drain(..).collect());
            }
            let remaining = timeout.map(|t| t.saturating_sub(start.elapsed()));
            if self.devices.is_empty() {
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
            for (i, pfd) in fds.iter().enumerate() {
                if pfd.revents == 0 {
                    continue;
                }
                let readable = pfd.revents & libc::POLLIN != 0;
                let dead = pfd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0;
                let mut alive = true;
                if readable || dead {
                    alive = self.devices[i].drain(&self.adjust, &mut self.pending);
                }
                if dead || !alive {
                    gone.push(i);
                }
            }
            for i in gone.into_iter().rev() {
                self.devices.remove(i);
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
}
