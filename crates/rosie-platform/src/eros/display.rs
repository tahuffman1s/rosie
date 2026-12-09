//! Screen: /dev/fb0 mmap'ed, portrait -> panel rotation, EROS_IOC_UPDATE. Task "display".

use super::ioctl::{self, EinkIoctl, FdIoctl, UpdateReq};
use crate::{Display, Frame, Rect, Refresh, Waveform};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::io::AsRawFd;
use std::path::Path;
use std::time::Duration;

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
}

/// Portrait rect -> panel rect: (x, y, w, h) -> (y, H - x - w, h, w).
pub fn portrait_to_panel_rect(r: Rect, panel_h: u32) -> Rect {
    Rect::new(r.y, panel_h as i32 - r.x - r.w as i32, r.h, r.w)
}

impl ErosDisplay {
    pub fn open(fb: &Path) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).custom_flags(libc::O_CLOEXEC).open(fb)?;
        let io = Box::new(FdIoctl(file.as_raw_fd()));
        Self::with_ioctl(file, io)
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
    fn copy_rect(&mut self, frame: &Frame, r: Rect) {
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
                        fb[(last_row - x) * self.stride + y] = src[x];
                    }
                }
                tx = tx1;
            }
            ty = ty1;
        }
    }

    fn send(&mut self, mut req: UpdateReq) -> io::Result<()> {
        req.marker = self.next_marker();
        match self.io.update(&req) {
            Err(e) if e.raw_os_error() == Some(libc::EBUSY) => {
                self.io.wait(ioctl::WAIT_ALL, 5000)?;
                self.io.update(&req)
            }
            r => r,
        }
    }
}

impl Drop for ErosDisplay {
    fn drop(&mut self) {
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
        for rf in refresh {
            let r = rf.rect.intersect(&screen);
            if r.is_empty() {
                continue;
            }
            self.copy_rect(frame, r);
            let p = portrait_to_panel_rect(r, self.panel_h);
            let req = UpdateReq {
                x: p.x as u32,
                y: p.y as u32,
                width: p.w,
                height: p.h,
                waveform: waveform_id(rf.waveform),
                flags: if rf.full { ioctl::UPD_FULL } else { 0 },
                marker: 0,
                reserved: 0,
            };
            self.send(req)?;
        }
        Ok(())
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
    }
    impl Drop for Fix {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    fn fix() -> Fix {
        static N: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "rosie-fb-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let f = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&path).unwrap();
        f.set_len((W * H) as u64).unwrap();
        let rec = RecordingIoctl::new();
        let calls = rec.calls.clone();
        let busy = rec.busy.clone();
        let d = ErosDisplay::with_ioctl(f, Box::new(rec)).unwrap();
        Fix { d, path, calls, busy }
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

    #[test]
    fn marker_skips_reserved() {
        let mut f = fix();
        f.d.marker = 0xffff_fffe;
        assert_eq!(f.d.next_marker(), 1);
    }
}
