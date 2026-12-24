//! Screen: /dev/fb0 mmap'ed, portrait -> panel rotation, EROS_IOC_UPDATE. Task "display".

use super::ioctl::{self, EinkIoctl, FdIoctl, UpdateReq};
use crate::{Display, DisplayCaps, Frame, Rect, Refresh, Waveform};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const TILE: usize = 32;

pub struct ErosDisplay {
    _file: File,
    map: *mut u8,
    map_len: usize,
    stride: usize,
    io: Box<dyn EinkIoctl>,
    panel_w: u32,
    panel_h: u32,
    marker: u32,
    first: bool,
    /// The kernel refused waveform 8 (EINVAL): no Fast for the rest of the process.
    no_fast: bool,
    /// `Waveform::Gl16` goes out as the panel's own GL16 ([`Display::quick_greys`]).
    gl16: bool,
    /// The kernel refused waveform 9 (EINVAL): no Direct for the rest of the process.
    no_direct: bool,
    /// The last INFO answer and when it was read.
    info: Option<(ioctl::Info, Instant)>,
    /// [`Display::game_mode`] is on.
    game: bool,
    /// The kernel refused `UPD_TURN` (EINVAL): not asked for again.
    no_turn: bool,
    /// The driver's settings (sysfs), when the frame buffer has them.
    sysfs: Option<PathBuf>,
    /// `keep_warm_ms` as it was before game mode raised it.
    warm_was: Option<String>,
    /// While someone is using the interface the panel is kept powered longer after an
    /// update, so that the next tap's feedback does not wait for it to power up: the last
    /// two-level update (what taps, typing and new screens are shown with), and
    /// `keep_warm_ms` as it was before it was raised for that.
    touched: Option<Instant>,
    touch_warm_was: Option<String>,
}

/// How long the panel stays powered after an update in game mode (ms; the driver's most).
const GAME_WARM_MS: &str = "10000";
/// The same while the interface is being used, and how long after the last two-level
/// update that lasts (a page turned while reading puts the driver's own time back).
const TOUCH_WARM_MS: &str = "4000";
const TOUCH_WARM_FOR: Duration = Duration::from_secs(5);
/// The driver's own `keep_warm_ms`, put back when a game left its value behind.
const DEFAULT_WARM_MS: &str = "1000";

/// How long an INFO answer is reused.
const INFO_MAX_AGE: Duration = Duration::from_secs(10);

/// Portrait rect -> panel rect: (x, y, w, h) -> (y, H - x - w, h, w).
pub fn portrait_to_panel_rect(r: Rect, panel_h: u32) -> Rect {
    Rect::new(r.y, panel_h as i32 - r.x - r.w as i32, r.h, r.w)
}

impl ErosDisplay {
    pub fn open(fb: &Path) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).custom_flags(libc::O_CLOEXEC).open(fb)?;
        let io = Box::new(FdIoctl(file.as_raw_fd()));
        let mut d = Self::with_ioctl(file, io)?;
        // /dev/fb0 -> /sys/class/graphics/fb0/device, the driver's platform device.
        d.sysfs = fb.file_name().map(|n| Path::new("/sys/class/graphics").join(n).join("device")).filter(|p| p.join("keep_warm_ms").exists());
        Ok(d)
    }

    /// Tests: where the driver's settings are.
    pub fn set_sysfs(&mut self, dir: Option<PathBuf>) {
        self.sysfs = dir;
    }

    pub fn with_ioctl(file: File, mut io: Box<dyn EinkIoctl>) -> io::Result<Self> {
        let info = io.info()?;
        let line = io.line_length()? as usize;
        let (panel_w, panel_h) = (info.width, info.height);
        if panel_w == 0 || panel_h == 0 || line < panel_w as usize {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "bad panel geometry"));
        }
        let map_len = line * panel_h as usize;
        // SAFETY: a fresh shared mapping of an open file; the result is checked.
        let map = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                map_len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        if map == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        Ok(ErosDisplay {
            _file: file,
            map: map as *mut u8,
            map_len,
            stride: line,
            io,
            panel_w,
            panel_h,
            marker: 0,
            first: true,
            no_fast: false,
            gl16: false,
            no_direct: false,
            info: Some((info, Instant::now())),
            game: false,
            no_turn: false,
            sysfs: None,
            warm_was: None,
            touched: None,
            touch_warm_was: None,
        })
    }

    fn next_marker(&mut self) -> u32 {
        self.marker = self.marker.wrapping_add(1);
        if self.marker == 0 || self.marker == ioctl::WAIT_ALL {
            self.marker = 1;
        }
        self.marker
    }

    /// Copy a (clipped, non-empty) portrait rect of `frame` into the mapping, rotated.
    /// Returns whether every pixel of the rect is 0 or 255.
    fn copy_rect(&mut self, frame: &Frame, r: Rect) -> bool {
        let mut bilevel = true;
        // SAFETY: the mapping is map_len bytes, exclusively ours.
        let fb = unsafe { std::slice::from_raw_parts_mut(self.map, self.map_len) };
        let fw = frame.width as usize;
        let last_row = self.panel_h as usize - 1;
        let (x0, y0, x1, y1) = (r.x as usize, r.y as usize, r.right() as usize, r.bottom() as usize);
        let mut ty = y0;
        while ty < y1 {
            let ty1 = (ty + TILE).min(y1);
            let mut tx = x0;
            while tx < x1 {
                let tx1 = (tx + TILE).min(x1);
                for y in ty..ty1 {
                    let src = &frame.pixels[y * fw..y * fw + fw];
                    for x in tx..tx1 {
                        let v = src[x];
                        bilevel &= v == 0 || v == 255;
                        fb[(last_row - x) * self.stride + y] = v;
                    }
                }
                tx = tx1;
            }
            ty = ty1;
        }
        bilevel
    }

    /// The inverse of [`copy_rect`](Self::copy_rect): what the framebuffer holds in `r`.
    fn read_back(&self, r: Rect, out: &mut [u8]) {
        // SAFETY: the mapping is map_len bytes; reading only.
        let fb = unsafe { std::slice::from_raw_parts(self.map, self.map_len) };
        let last_row = self.panel_h as usize - 1;
        let w = r.w as usize;
        for (i, y) in (r.y as usize..r.bottom() as usize).enumerate() {
            for (j, x) in (r.x as usize..r.right() as usize).enumerate() {
                out[i * w + j] = fb[(last_row - x) * self.stride + y];
            }
        }
    }

    /// INFO, at most every 10 s unless `force`.
    fn read_info(&mut self, force: bool) -> Option<ioctl::Info> {
        if !force {
            if let Some((i, at)) = &self.info {
                if at.elapsed() < INFO_MAX_AGE {
                    return Some(*i);
                }
            }
        }
        match self.io.info() {
            Ok(i) => {
                self.info = Some((i, Instant::now()));
                Some(i)
            }
            Err(_) => self.info.map(|(i, _)| i),
        }
    }

    fn fast_ok(&self) -> bool {
        !self.no_fast && self.info.is_some_and(|(i, _)| i.frames[8] > 0)
    }

    fn direct_ok(&self) -> bool {
        !self.no_direct && self.fast_ok() && self.info.is_some_and(|(i, _)| i.frames[9] > 0)
    }

    /// A Direct request: waveform 9 when the panel has it now, else the same as Fast. An
    /// EINVAL (a kernel before the mode) turns Direct off for good and the same rect is
    /// resent as Fast.
    fn send_direct(&mut self, mut req: UpdateReq, bilevel: bool) -> io::Result<()> {
        self.read_info(false);
        if self.direct_ok() {
            match self.send(req) {
                Err(e) if e.raw_os_error() == Some(libc::EINVAL) => {
                    self.no_direct = true;
                    self.read_info(true);
                }
                r => return r,
            }
        }
        req.waveform = ioctl::WF_FAST;
        self.send_fast(req, bilevel)
    }

    /// A Fast request: waveform 8 when the panel has it, else DU (all pixels black or
    /// white) or partial GC16. An EINVAL (old kernel) turns Fast off for good and the same
    /// rect is resent with the fallback.
    fn send_fast(&mut self, mut req: UpdateReq, bilevel: bool) -> io::Result<()> {
        self.read_info(false);
        let fallback = if bilevel { ioctl::WF_DU } else { ioctl::WF_GC16 };
        if !self.fast_ok() {
            req.waveform = fallback;
            return self.send(req);
        }
        match self.send(req) {
            Err(e) if e.raw_os_error() == Some(libc::EINVAL) => {
                self.no_fast = true;
                self.read_info(true);
                req.waveform = fallback;
                self.send(req)
            }
            r => r,
        }
    }

    fn send(&mut self, mut req: UpdateReq) -> io::Result<()> {
        req.marker = self.next_marker();
        // A game's picture changes its mind all the time, and so does what the two-level
        // modes show outside one (a pressed button let go, the next page asked for before
        // this one has arrived): those pixels turn round instead of making the update wait.
        let two_level = req.waveform == ioctl::WF_FAST || req.waveform == ioctl::WF_DIRECT;
        if (self.game || two_level) && !self.no_turn {
            req.flags |= ioctl::UPD_TURN;
        }
        match self.io.update(&req) {
            // A kernel before the flag: the same update without it, from now on.
            Err(e) if e.raw_os_error() == Some(libc::EINVAL) && req.flags & ioctl::UPD_TURN != 0 => {
                req.flags &= !ioctl::UPD_TURN;
                let r = self.send_plain(req);
                // Taken without the flag: it was the flag the kernel does not know. Refused
                // again: it was something else (the waveform), and the flag is tried again.
                if !matches!(&r, Err(e) if e.raw_os_error() == Some(libc::EINVAL)) {
                    self.no_turn = true;
                }
                r
            }
            r => self.busy(r, req),
        }
    }

    fn send_plain(&mut self, req: UpdateReq) -> io::Result<()> {
        let r = self.io.update(&req);
        self.busy(r, req)
    }

    /// The driver has its 64 updates in flight. A game shows the picture a moment later
    /// (`WouldBlock`); everything else waits for the panel and sends it again.
    fn busy(&mut self, r: io::Result<()>, req: UpdateReq) -> io::Result<()> {
        match r {
            Err(e) if e.raw_os_error() == Some(libc::EBUSY) => {
                if self.game {
                    return Err(io::Error::new(io::ErrorKind::WouldBlock, "the panel has too many updates in flight"));
                }
                self.io.wait(ioctl::WAIT_ALL, 5000)?;
                self.io.update(&req)
            }
            r => r,
        }
    }

    fn warm_file(&self) -> Option<PathBuf> {
        self.sysfs.as_ref().map(|d| d.join("keep_warm_ms"))
    }

    /// After a `present` outside game mode: `two_level` says whether it had an update of
    /// the kind the interface answers a touch with.
    fn touch_warm(&mut self, two_level: bool, now: Instant) {
        let Some(file) = self.warm_file() else { return };
        if two_level {
            if self.touch_warm_was.is_none() {
                let was = std::fs::read_to_string(&file).ok().map(|s| s.trim().to_string());
                // A value left behind by a process that died is not one to go back to.
                self.touch_warm_was = was.filter(|v| v != GAME_WARM_MS && v != TOUCH_WARM_MS).or(Some(DEFAULT_WARM_MS.into()));
                let _ = std::fs::write(&file, TOUCH_WARM_MS);
            }
            self.touched = Some(now);
        } else if self.touched.is_some_and(|t| now.duration_since(t) >= TOUCH_WARM_FOR) {
            self.touched = None;
            if let Some(v) = self.touch_warm_was.take() {
                let _ = std::fs::write(&file, v);
            }
        }
    }
}

impl Drop for ErosDisplay {
    fn drop(&mut self) {
        if self.game {
            Display::game_mode(self, false);
        }
        // SAFETY: unmapping the mapping made in with_ioctl, once.
        unsafe {
            libc::munmap(self.map as *mut libc::c_void, self.map_len);
        }
    }
}

fn waveform_id(w: Waveform) -> u32 {
    match w {
        Waveform::Init => ioctl::WF_INIT,
        Waveform::Du => ioctl::WF_DU,
        Waveform::Gc16 => ioctl::WF_GC16,
        // The stock driver's partial text refresh is GC16 (its id 14: changed pixels only,
        // docs/re/update-logic.md 1.2). Our non-full GC16 drives only changed pixels too.
        // GL16 (file mode 3) leaves visible ghosts, so it is not asked for.
        Waveform::Gl16 => ioctl::WF_GC16,
        Waveform::A2 => ioctl::WF_A2,
        Waveform::Du4 => ioctl::WF_DU4,
        Waveform::Fast => ioctl::WF_FAST,
        Waveform::Direct => ioctl::WF_DIRECT,
    }
}

impl Display for ErosDisplay {
    fn size(&self) -> (u32, u32) {
        (self.panel_h, self.panel_w)
    }
    fn dpi(&self) -> u32 {
        150
    }
    fn present(&mut self, frame: &Frame, refresh: &[Refresh]) -> io::Result<()> {
        let (sw, sh) = self.size();
        if frame.width != sw || frame.height != sh || frame.pixels.len() < (sw * sh) as usize {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "frame does not match the screen"));
        }
        let screen = Rect::new(0, 0, sw, sh);
        if self.first {
            // The panel still shows whatever the boot left (logo, old page) while the
            // driver assumes white: flash it white first (INIT, from any state) so the
            // first picture does not carry a ghost of it.
            // SAFETY: the mapping is map_len bytes, exclusively ours.
            unsafe { std::ptr::write_bytes(self.map, 0xff, self.map_len) };
            let init = UpdateReq {
                x: 0,
                y: 0,
                width: self.panel_w,
                height: self.panel_h,
                waveform: ioctl::WF_INIT,
                flags: ioctl::UPD_FULL,
                marker: 0,
                reserved: 0,
            };
            self.send(init)?;
            let _ = self.io.wait(ioctl::WAIT_ALL, 10_000);
            self.copy_rect(frame, screen);
            let req = UpdateReq {
                x: 0,
                y: 0,
                width: self.panel_w,
                height: self.panel_h,
                waveform: ioctl::WF_GC16,
                flags: ioctl::UPD_FULL,
                marker: 0,
                reserved: 0,
            };
            self.send(req)?;
            self.first = false;
            return Ok(());
        }
        if !self.game && !refresh.is_empty() {
            let two_level = refresh.iter().any(|rf| matches!(rf.waveform, Waveform::Fast | Waveform::Direct | Waveform::A2));
            self.touch_warm(two_level, Instant::now());
        }
        for rf in refresh {
            let r = rf.rect.intersect(&screen);
            if r.is_empty() {
                continue;
            }
            let bilevel = self.copy_rect(frame, r);
            let p = portrait_to_panel_rect(r, self.panel_h);
            let req = UpdateReq {
                x: p.x as u32,
                y: p.y as u32,
                width: p.w,
                height: p.h,
                waveform: if rf.waveform == Waveform::Gl16 && self.gl16 { ioctl::WF_GL16 } else { waveform_id(rf.waveform) },
                flags: if rf.full { ioctl::UPD_FULL } else { 0 },
                marker: 0,
                reserved: 0,
            };
            if rf.waveform == Waveform::Fast {
                self.send_fast(req, bilevel)?;
            } else if rf.waveform == Waveform::Direct {
                self.send_direct(req, bilevel)?;
            } else {
                self.send(req)?;
            }
        }
        Ok(())
    }
    fn caps(&mut self) -> DisplayCaps {
        let info = self.read_info(false);
        DisplayCaps {
            fast: self.fast_ok(),
            direct: self.direct_ok(),
            temperature: info.map(|i| i.temperature),
        }
    }
    fn quick_greys(&mut self, on: bool) {
        self.gl16 = on;
    }
    fn game_mode(&mut self, on: bool) {
        let Some(file) = self.warm_file() else {
            self.game = on;
            return;
        };
        // What the interface raised for itself goes back first: the game's time counts from the driver's.
        if let Some(v) = self.touch_warm_was.take() {
            let _ = std::fs::write(&file, v);
        }
        self.touched = None;
        let now = std::fs::read_to_string(&file).ok().map(|s| s.trim().to_string());
        if on && !self.game {
            // A value a game left behind (it was killed) is not one to go back to.
            self.warm_was = now.filter(|v| v != GAME_WARM_MS).or(Some(DEFAULT_WARM_MS.into()));
            let _ = std::fs::write(&file, GAME_WARM_MS);
        } else if !on {
            // Also when this process never switched it on: Rosie calls this after an app,
            // which may have died with the mode on.
            let back = self.warm_was.take().or((now.as_deref() == Some(GAME_WARM_MS)).then(|| DEFAULT_WARM_MS.to_string()));
            if let Some(v) = back {
                let _ = std::fs::write(&file, v);
            }
        }
        self.game = on;
    }
    fn read_rect(&mut self, r: Rect, out: &mut [u8]) -> io::Result<bool> {
        let (sw, sh) = self.size();
        if r.intersect(&Rect::new(0, 0, sw, sh)) != r || out.len() < (r.w * r.h) as usize {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "area outside the screen"));
        }
        self.read_back(r, out);
        Ok(true)
    }
    fn wait_idle(&mut self, timeout: Duration) -> io::Result<()> {
        let ms = timeout.as_millis().min(60000) as u32;
        match self.io.wait(ioctl::WAIT_ALL, ms) {
            Err(e) if e.raw_os_error() == Some(libc::ETIMEDOUT) => {
                Err(io::Error::new(io::ErrorKind::TimedOut, "panel still busy"))
            }
            r => r,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eros::ioctl::{Call, RecordingIoctl};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::atomic::{AtomicU32, Ordering};

    const W: usize = 1200;
    const H: usize = 825;

    struct Fix {
        d: ErosDisplay,
        path: std::path::PathBuf,
        calls: Rc<RefCell<Vec<Call>>>,
        busy: Rc<Cell<u32>>,
        turn: Rc<Cell<bool>>,
        reject_direct: Rc<Cell<bool>>,
    }
    impl Drop for Fix {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    fn fix() -> Fix {
        fix_with(0, false)
    }

    fn fix_with(fast_frames: u32, reject_fast: bool) -> Fix {
        fix_direct(fast_frames, reject_fast, 0)
    }

    fn fix_direct(fast_frames: u32, reject_fast: bool, direct_frames: u32) -> Fix {
        static N: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "rosie-fb-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let f = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&path).unwrap();
        f.set_len((W * H) as u64).unwrap();
        let rec = RecordingIoctl::new();
        rec.fast_frames.set(fast_frames);
        rec.reject_fast.set(reject_fast);
        rec.direct_frames.set(direct_frames);
        let reject_direct = rec.reject_direct.clone();
        let calls = rec.calls.clone();
        let busy = rec.busy.clone();
        let turn = rec.reject_turn.clone();
        let d = ErosDisplay::with_ioctl(f, Box::new(rec)).unwrap();
        Fix { d, path, calls, busy, turn, reject_direct }
    }

    fn pattern() -> Vec<u8> {
        (0..W * H).map(|i| ((i * 7 + i / 825) % 251) as u8 + 1).collect()
    }
    fn frame(p: &[u8]) -> Frame<'_> {
        Frame { width: 825, height: 1200, pixels: p }
    }
    fn updates(f: &Fix) -> Vec<UpdateReq> {
        f.calls
            .borrow()
            .iter()
            .filter_map(|c| if let Call::Update(u) = c { Some(*u) } else { None })
            .collect()
    }
    fn rf(rect: Rect, waveform: Waveform, full: bool) -> Refresh {
        Refresh { rect, waveform, full }
    }

    #[test]
    fn ioctl_numbers() {
        assert_eq!(ioctl::EROS_IOC_UPDATE, 1075857120);
        assert_eq!(ioctl::EROS_IOC_WAIT, 1074284257);
        assert_eq!(ioctl::EROS_IOC_INFO, 2157463266);
        assert_eq!(std::mem::size_of::<UpdateReq>(), 32);
        assert_eq!(std::mem::size_of::<ioctl::Info>(), 152);
    }

    #[test]
    fn read_rect_returns_what_was_presented() {
        let mut f = fix();
        f.d.first = false;
        let p = pattern();
        let r = Rect::new(37, 101, 18, 29);
        f.d.present(&frame(&p), &[Refresh { rect: r, waveform: Waveform::Gc16, full: false }]).unwrap();
        let mut out = vec![0u8; 18 * 29];
        assert!(f.d.read_rect(r, &mut out).unwrap());
        for y in 0..29 {
            for x in 0..18 {
                assert_eq!(out[y * 18 + x], p[(101 + y) * 825 + 37 + x]);
            }
        }
        assert!(f.d.read_rect(Rect::new(820, 0, 18, 29), &mut out).is_err(), "off screen");
    }

    #[test]
    fn size_and_dpi() {
        let f = fix();
        assert_eq!(f.d.size(), (825, 1200));
        assert_eq!(f.d.dpi(), 150);
    }

    #[test]
    fn rect_mapping() {
        let m = |x, y, w, h| portrait_to_panel_rect(Rect::new(x, y, w, h), 825);
        assert_eq!(m(0, 0, 825, 1200), Rect::new(0, 0, 1200, 825));
        assert_eq!(m(0, 0, 1, 1), Rect::new(0, 824, 1, 1));
        assert_eq!(m(824, 0, 1, 1), Rect::new(0, 0, 1, 1));
        assert_eq!(m(10, 20, 100, 50), Rect::new(20, 715, 50, 100));
        assert_eq!(m(0, 1199, 1, 1), Rect::new(1199, 824, 1, 1));
    }

    #[test]
    fn corner_pixels_rotate() {
        let mut f = fix();
        let mut p = vec![0u8; W * H];
        p[0] = 11; // (0,0)
        p[824] = 22; // (824,0)
        p[1199 * 825] = 33; // (0,1199)
        f.d.present(&frame(&p), &[]).unwrap();
        let fb = std::fs::read(&f.path).unwrap();
        assert_eq!(fb[824 * W], 11);
        assert_eq!(fb[0], 22);
        assert_eq!(fb[824 * W + 1199], 33);
    }

    #[test]
    fn first_present_is_full_gc16() {
        let mut f = fix();
        let p = pattern();
        f.d.present(&frame(&p), &[rf(Rect::new(5, 5, 10, 10), Waveform::A2, false)]).unwrap();
        let u = updates(&f);
        assert_eq!(u.len(), 2);
        assert_eq!(
            u[0],
            UpdateReq { x: 0, y: 0, width: 1200, height: 825, waveform: 0, flags: 1, marker: 1, reserved: 0 }
        );
        assert_eq!(
            u[1],
            UpdateReq { x: 0, y: 0, width: 1200, height: 825, waveform: 2, flags: 1, marker: 2, reserved: 0 }
        );
        let fb = std::fs::read(&f.path).unwrap();
        for (x, y) in [(0usize, 0usize), (824, 1199), (300, 700), (17, 33)] {
            assert_eq!(fb[(H - 1 - x) * W + y], p[y * 825 + x]);
        }
        // later ones map exactly
        f.d.present(
            &frame(&p),
            &[
                rf(Rect::new(10, 20, 100, 50), Waveform::Du, true),
                rf(Rect::new(0, 0, 825, 1200), Waveform::Gl16, false),
                rf(Rect::new(-50, -50, 60, 60), Waveform::Du4, false),
                rf(Rect::new(900, 0, 10, 10), Waveform::Gc16, false),
                rf(Rect::new(0, 0, 0, 5), Waveform::Gc16, false),
                rf(Rect::new(0, 0, 4, 4), Waveform::Init, false),
            ],
        )
        .unwrap();
        let u = updates(&f);
        assert_eq!(u.len(), 6);
        let u = &u[2..];
        let mk = |x, y, w, h, wf, fl, m| UpdateReq { x, y, width: w, height: h, waveform: wf, flags: fl, marker: m, reserved: 0 };
        assert_eq!(u[0], mk(20, 715, 50, 100, 1, 1, 3));
        assert_eq!(u[1], mk(0, 0, 1200, 825, 2, 0, 4));
        assert_eq!(u[2], mk(0, 815, 10, 10, 7, 0, 5));
        assert_eq!(u[3], mk(0, 821, 4, 4, 0, 0, 6));
    }

    #[test]
    fn content_inside_only() {
        let mut f = fix();
        let blank = vec![0xAAu8; W * H];
        f.d.present(&frame(&blank), &[]).unwrap();
        let p = pattern();
        let r = Rect::new(100, 200, 70, 45);
        f.d.present(&frame(&p), &[rf(r, Waveform::Gl16, false)]).unwrap();
        let fb = std::fs::read(&f.path).unwrap();
        for x in 0..825usize {
            for y in 0..1200usize {
                let got = fb[(H - 1 - x) * W + y];
                let want = if r.contains(x as i32, y as i32) { p[y * 825 + x] } else { 0xAA };
                assert_eq!(got, want, "portrait ({x},{y})");
            }
        }
    }

    #[test]
    fn busy_waits_then_retries() {
        let mut f = fix();
        let p = pattern();
        f.d.present(&frame(&p), &[]).unwrap();
        f.calls.borrow_mut().clear();
        f.busy.set(1);
        f.d.present(&frame(&p), &[rf(Rect::new(0, 0, 8, 8), Waveform::Du, false)]).unwrap();
        let c = f.calls.borrow().clone();
        assert_eq!(c.len(), 3);
        assert!(matches!(c[0], Call::Update(_)));
        assert_eq!(c[1], Call::Wait { marker: ioctl::WAIT_ALL, timeout_ms: 5000 });
        assert_eq!(c[2], c[0]);
        // twice busy: the second failure is returned
        f.busy.set(2);
        let e = f.d.present(&frame(&p), &[rf(Rect::new(0, 0, 8, 8), Waveform::Du, false)]).unwrap_err();
        assert_eq!(e.raw_os_error(), Some(libc::EBUSY));
    }

    #[test]
    fn wait_idle_clamps_and_waits_all() {
        let mut f = fix();
        f.calls.borrow_mut().clear();
        f.d.wait_idle(Duration::from_secs(3600)).unwrap();
        f.d.wait_idle(Duration::from_millis(250)).unwrap();
        let c = f.calls.borrow().clone();
        assert_eq!(c[0], Call::Wait { marker: 0xffff_ffff, timeout_ms: 60000 });
        assert_eq!(c[1], Call::Wait { marker: 0xffff_ffff, timeout_ms: 250 });
    }

    fn fast_req(f: &mut Fix, p: &[u8]) {
        f.d.present(&frame(p), &[rf(Rect::new(0, 0, 8, 8), Waveform::Fast, false)]).unwrap();
    }

    #[test]
    fn direct_sends_waveform_9_where_the_panel_has_it_and_fast_where_not() {
        let r = Rect::new(0, 0, 8, 8);
        let p = vec![0u8; 825 * 1200];
        // No Direct in the panel (frames[9] 0): sent as Fast, and caps say so.
        let mut f = fix_with(42, false);
        f.d.present(&frame(&p), &[]).unwrap();
        assert!(!f.d.caps().direct);
        f.d.present(&frame(&p), &[rf(r, Waveform::Direct, false)]).unwrap();
        assert_eq!(updates(&f).last().unwrap().waveform, ioctl::WF_FAST);
        // The panel has it: waveform 9.
        let mut f = fix_direct(42, false, 21);
        f.d.present(&frame(&p), &[]).unwrap();
        assert!(f.d.caps().direct && f.d.caps().fast);
        f.d.present(&frame(&p), &[rf(r, Waveform::Direct, false)]).unwrap();
        assert_eq!(updates(&f).last().unwrap().waveform, ioctl::WF_DIRECT);
        // A kernel that reports the frames but refuses the mode: the same rect as Fast,
        // and Direct is not asked for again.
        f.reject_direct.set(true);
        let before = updates(&f).len();
        f.d.present(&frame(&p), &[rf(r, Waveform::Direct, false)]).unwrap();
        let u = updates(&f);
        // With the turn flag, without it, then as Fast.
        assert_eq!((u[before].waveform, u[before + 1].waveform, u[before + 2].waveform), (ioctl::WF_DIRECT, ioctl::WF_DIRECT, ioctl::WF_FAST));
        assert_eq!((u[before].x, u[before].width), (u[before + 2].x, u[before + 2].width));
        assert_eq!(u[before + 2].flags, ioctl::UPD_TURN, "the flag itself was not what was refused");
        assert!(!f.d.caps().direct);
        f.d.present(&frame(&p), &[rf(r, Waveform::Direct, false)]).unwrap();
        assert_eq!(updates(&f).len(), before + 4);
        assert_eq!(updates(&f).last().unwrap().waveform, ioctl::WF_FAST);
        // Without Fast there is no Direct either: the Fast fallback.
        let mut f = fix_direct(0, false, 21);
        f.d.present(&frame(&p), &[]).unwrap();
        assert!(!f.d.caps().direct);
        f.d.present(&frame(&p), &[rf(r, Waveform::Direct, false)]).unwrap();
        assert_eq!(updates(&f).last().unwrap().waveform, ioctl::WF_DU);
    }

    #[test]
    fn two_level_updates_turn_pixels_round_and_greys_are_as_asked() {
        let mut f = fix_direct(42, false, 21);
        let p = vec![0u8; 825 * 1200];
        let r = Rect::new(0, 0, 8, 8);
        f.d.present(&frame(&p), &[]).unwrap();
        f.d.present(&frame(&p), &[rf(r, Waveform::Fast, false), rf(r, Waveform::Direct, false), rf(r, Waveform::Gl16, false), rf(r, Waveform::Du, false)]).unwrap();
        let u = updates(&f);
        let n = u.len();
        assert_eq!([u[n - 4].flags, u[n - 3].flags, u[n - 2].flags, u[n - 1].flags], [ioctl::UPD_TURN, ioctl::UPD_TURN, 0, 0]);
        // Gl16 is the flashing mode's partial update, until quick greys are asked for.
        assert_eq!(u[n - 2].waveform, ioctl::WF_GC16);
        f.d.quick_greys(true);
        f.d.present(&frame(&p), &[rf(r, Waveform::Gl16, false), rf(r, Waveform::Gc16, false)]).unwrap();
        let u = updates(&f);
        assert_eq!((u[u.len() - 2].waveform, u[u.len() - 1].waveform), (ioctl::WF_GL16, ioctl::WF_GC16));
    }

    #[test]
    fn the_panel_is_kept_warm_while_the_interface_is_used() {
        let mut f = fix_with(42, false);
        let p = vec![0u8; 825 * 1200];
        let r = Rect::new(0, 0, 8, 8);
        f.d.present(&frame(&p), &[]).unwrap();
        let dir = std::env::temp_dir().join(format!("rosie-fb-touch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("keep_warm_ms"), "1500\n").unwrap();
        f.d.set_sysfs(Some(dir.clone()));
        let warm = || std::fs::read_to_string(dir.join("keep_warm_ms")).unwrap();
        // A page turned while reading: the driver's own time.
        f.d.present(&frame(&p), &[rf(r, Waveform::Gl16, false)]).unwrap();
        assert_eq!(warm(), "1500\n");
        // A tap's feedback: kept warm, also through the clean-up that follows at once.
        f.d.present(&frame(&p), &[rf(r, Waveform::Fast, false)]).unwrap();
        assert_eq!(warm(), "4000");
        f.d.present(&frame(&p), &[rf(r, Waveform::Gl16, false)]).unwrap();
        assert_eq!(warm(), "4000");
        // Five seconds after the last of them, the next page turn puts the time back.
        let t = Instant::now();
        f.d.touch_warm(false, t + Duration::from_secs(4));
        assert_eq!(warm(), "4000");
        f.d.touch_warm(false, t + Duration::from_secs(6));
        assert_eq!(warm(), "1500");
        // A game takes over from the driver's time, not from the raised one, and gives it back.
        f.d.present(&frame(&p), &[rf(r, Waveform::Fast, false)]).unwrap();
        f.d.game_mode(true);
        assert_eq!(warm(), "10000");
        f.d.game_mode(false);
        assert_eq!(warm(), "1500");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fast_sends_waveform_8() {
        let mut f = fix_with(5, false);
        let p = pattern();
        f.d.present(&frame(&p), &[]).unwrap();
        fast_req(&mut f, &p);
        let u = updates(&f);
        assert_eq!(u.last().unwrap().waveform, 8);
        assert_eq!(u.len(), 3);
    }

    #[test]
    fn fast_einval_resends_fallback_and_sticks() {
        let mut f = fix_with(5, true);
        let p = pattern(); // many greys
        f.d.present(&frame(&p), &[]).unwrap();
        fast_req(&mut f, &p);
        let u = updates(&f);
        // Asked with the turn flag, then without it (it might have been the flag), then the fallback.
        assert_eq!(u.len(), 5);
        assert_eq!((u[2].waveform, u[2].flags, u[3].waveform, u[3].flags), (8, ioctl::UPD_TURN, 8, 0));
        assert_eq!(u[4].waveform, ioctl::WF_GC16);
        assert_eq!((u[2].x, u[2].y, u[2].width, u[2].height), (u[4].x, u[4].y, u[4].width, u[4].height));
        assert_eq!(u[4].flags, 0);
        assert!(!f.d.caps().fast);
        // later Fast goes straight to the fallback
        fast_req(&mut f, &p);
        let u = updates(&f);
        assert_eq!(u.len(), 6);
        assert_eq!(u[5].waveform, ioctl::WF_GC16);
        // a black-and-white rect falls back to DU
        let bw: Vec<u8> = (0..W * H).map(|i| if i % 3 == 0 { 0 } else { 255 }).collect();
        fast_req(&mut f, &bw);
        assert_eq!(updates(&f).last().unwrap().waveform, ioctl::WF_DU);
    }

    #[test]
    fn fast_unsupported_uses_fallback_without_trying() {
        let mut f = fix_with(0, false);
        let p = pattern();
        f.d.present(&frame(&p), &[]).unwrap();
        fast_req(&mut f, &p);
        let u = updates(&f);
        assert_eq!(u.len(), 3);
        assert_eq!(u[2].waveform, ioctl::WF_GC16);
    }

    #[test]
    fn caps_reports_frames_and_temperature() {
        let mut f = fix_with(0, false);
        assert_eq!(f.d.caps(), DisplayCaps { fast: false, direct: false, temperature: Some(22) });
        let mut g = fix_with(3, false);
        assert_eq!(g.d.caps(), DisplayCaps { fast: true, direct: false, temperature: Some(22) });
        // INFO is cached: no further call within 10 s
        let n = g.calls.borrow().iter().filter(|c| **c == Call::Info).count();
        g.d.caps();
        assert_eq!(g.calls.borrow().iter().filter(|c| **c == Call::Info).count(), n);
    }

    #[test]
    fn game_mode_turns_pixels_around_and_keeps_the_panel_warm() {
        let mut f = fix();
        let p = pattern();
        f.d.present(&frame(&p), &[]).unwrap();
        let dir = std::env::temp_dir().join(format!("rosie-fb-sysfs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("keep_warm_ms"), "1500\n").unwrap();
        f.d.set_sysfs(Some(dir.clone()));
        let warm = || std::fs::read_to_string(dir.join("keep_warm_ms")).unwrap();
        f.d.present(&frame(&p), &[rf(Rect::new(0, 0, 8, 8), Waveform::A2, false)]).unwrap();
        assert_eq!(updates(&f).last().unwrap().flags, 0, "not in game mode: no flag");
        f.d.game_mode(true);
        assert_eq!(warm(), "10000");
        f.d.present(&frame(&p), &[rf(Rect::new(0, 0, 8, 8), Waveform::A2, false), rf(Rect::new(8, 8, 8, 8), Waveform::Gc16, true)]).unwrap();
        let u = updates(&f);
        assert_eq!(u[u.len() - 2].flags, ioctl::UPD_TURN);
        assert_eq!(u[u.len() - 1].flags, ioctl::UPD_TURN | ioctl::UPD_FULL);
        // The panel is full: the game hears so at once and nothing waits.
        f.busy.set(1);
        f.calls.borrow_mut().clear();
        let e = f.d.present(&frame(&p), &[rf(Rect::new(0, 0, 8, 8), Waveform::A2, false)]).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(f.calls.borrow().len(), 1, "no wait, no second try");
        f.d.game_mode(false);
        assert_eq!(warm(), "1500", "as it was");
        f.d.present(&frame(&p), &[rf(Rect::new(0, 0, 8, 8), Waveform::A2, false)]).unwrap();
        assert_eq!(updates(&f).last().unwrap().flags, 0);
        // A game that died left its value: switching off without having switched on
        // (Rosie, after an app) puts the driver's own back.
        std::fs::write(dir.join("keep_warm_ms"), "10000\n").unwrap();
        f.d.game_mode(false);
        assert_eq!(warm(), "1500", "what this process had before it raised the time for its own use");
        // The same in a process that had raised nothing: the driver's own.
        std::fs::write(dir.join("keep_warm_ms"), "10000\n").unwrap();
        f.d.game_mode(false);
        assert_eq!(warm(), "1000");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_kernel_without_the_turn_flag_gets_the_update_without_it() {
        let mut f = fix();
        let p = pattern();
        f.d.present(&frame(&p), &[]).unwrap();
        f.d.game_mode(true);
        f.turn.set(true);
        f.calls.borrow_mut().clear();
        f.d.present(&frame(&p), &[rf(Rect::new(0, 0, 8, 8), Waveform::A2, false)]).unwrap();
        let u = updates(&f);
        assert_eq!((u.len(), u[0].flags, u[1].flags), (2, ioctl::UPD_TURN, 0));
        assert_eq!((u[0].x, u[0].width, u[0].waveform), (u[1].x, u[1].width, u[1].waveform));
        // Not asked for again.
        f.d.present(&frame(&p), &[rf(Rect::new(0, 0, 8, 8), Waveform::A2, false)]).unwrap();
        let u = updates(&f);
        assert_eq!((u.len(), u[2].flags), (3, 0));
    }

    #[test]
    fn marker_skips_reserved() {
        let mut f = fix();
        f.d.marker = 0xffff_fffe;
        assert_eq!(f.d.next_marker(), 1);
    }
}
