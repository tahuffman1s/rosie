//! The eros e-ink driver's calls (driver/kernel/eros_eink_uapi.h), behind a trait so
//! tests can record them. Owned by henchman task "display".

use std::cell::{Cell, RefCell};
use std::io;
use std::os::unix::io::RawFd;
use std::rc::Rc;

pub const WF_INIT: u32 = 0;
pub const WF_DU: u32 = 1;
pub const WF_GC16: u32 = 2;
pub const WF_GL16: u32 = 3;
pub const WF_A2: u32 = 6;
pub const WF_DU4: u32 = 7;
/// Fast two-level mode (threshold at 128); `Info::frames[8] > 0` when available.
pub const WF_FAST: u32 = 8;
/// Direct two-level mode; `Info::frames[9] > 0` when available (else played as Fast).
pub const WF_DIRECT: u32 = 9;
pub const WF_AUTO: u32 = 0xff;

pub const UPD_FULL: u32 = 0x01;
pub const UPD_AUTO_FAST: u32 = 0x02;
/// Turn pixels in flight around rather than wait for them (kernels before it: EINVAL).
pub const UPD_TURN: u32 = 0x04;

pub const WAIT_ALL: u32 = 0xffff_ffff;

/// `struct eros_update_req`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UpdateReq {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub waveform: u32,
    pub flags: u32,
    pub marker: u32,
    pub reserved: u32,
}

/// `struct eros_wait`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Wait {
    pub marker: u32,
    pub timeout_ms: u32,
}

/// `struct eros_info`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    pub width: u32,
    pub height: u32,
    pub frame_rate: u32,
    pub temperature: i32,
    pub state: u32,
    pub faults: u32,
    pub frames: [u32; 16],
    pub waveform_name: [u8; 64],
}

impl Default for Info {
    fn default() -> Self {
        Info {
            width: 0,
            height: 0,
            frame_rate: 0,
            temperature: 0,
            state: 0,
            faults: 0,
            frames: [0; 16],
            waveform_name: [0; 64],
        }
    }
}

const IOC_WRITE: u32 = 1;
const IOC_READ: u32 = 2;

const fn ioc(dir: u32, ty: u8, nr: u8, size: usize) -> u32 {
    (dir << 30) | ((size as u32) << 16) | ((ty as u32) << 8) | nr as u32
}

pub const EROS_IOC_UPDATE: u32 = ioc(IOC_WRITE, b'F', 0xe0, std::mem::size_of::<UpdateReq>());
pub const EROS_IOC_WAIT: u32 = ioc(IOC_WRITE, b'F', 0xe1, std::mem::size_of::<Wait>());
pub const EROS_IOC_INFO: u32 = ioc(IOC_READ, b'F', 0xe2, std::mem::size_of::<Info>());
pub const FBIOGET_FSCREENINFO: u32 = 0x4602;

pub trait EinkIoctl {
    fn update(&mut self, req: &UpdateReq) -> io::Result<()>;
    fn wait(&mut self, marker: u32, timeout_ms: u32) -> io::Result<()>;
    fn info(&mut self) -> io::Result<Info>;
    /// Bytes per framebuffer row (FBIOGET_FSCREENINFO line_length).
    fn line_length(&mut self) -> io::Result<u32>;
}

/// `struct fb_fix_screeninfo` (linux/fb.h).
#[repr(C)]
struct FbFixScreeninfo {
    id: [u8; 16],
    smem_start: libc::c_ulong,
    smem_len: u32,
    type_: u32,
    type_aux: u32,
    visual: u32,
    xpanstep: u16,
    ypanstep: u16,
    ywrapstep: u16,
    line_length: u32,
    mmio_start: libc::c_ulong,
    mmio_len: u32,
    accel: u32,
    capabilities: u16,
    reserved: [u16; 2],
}

/// The real thing: ioctls on an open framebuffer descriptor (not owned here).
pub struct FdIoctl(pub RawFd);

impl FdIoctl {
    fn call<T>(&self, req: u32, arg: *mut T) -> io::Result<()> {
        loop {
            // SAFETY: `arg` points to a live, correctly sized struct for `req`.
            let r = unsafe { libc::ioctl(self.0, req as _, arg) };
            if r >= 0 {
                return Ok(());
            }
            let e = io::Error::last_os_error();
            if e.raw_os_error() == Some(libc::EINTR) && req != EROS_IOC_WAIT {
                continue;
            }
            return Err(e);
        }
    }
}

impl EinkIoctl for FdIoctl {
    fn update(&mut self, req: &UpdateReq) -> io::Result<()> {
        let mut r = *req;
        self.call(EROS_IOC_UPDATE, &mut r)
    }
    fn wait(&mut self, marker: u32, timeout_ms: u32) -> io::Result<()> {
        let mut w = Wait { marker, timeout_ms };
        self.call(EROS_IOC_WAIT, &mut w)
    }
    fn info(&mut self) -> io::Result<Info> {
        let mut i = Info::default();
        self.call(EROS_IOC_INFO, &mut i)?;
        Ok(i)
    }
    fn line_length(&mut self) -> io::Result<u32> {
        // SAFETY: all-zero is a valid bit pattern for this plain C struct.
        let mut f: FbFixScreeninfo = unsafe { std::mem::zeroed() };
        self.call(FBIOGET_FSCREENINFO, &mut f)?;
        Ok(f.line_length)
    }
}

/// One recorded call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Call {
    Update(UpdateReq),
    Wait { marker: u32, timeout_ms: u32 },
    Info,
    LineLength,
}

/// A fake for tests: records every call, reports a 1200x825 panel, and can fail the
/// next N updates with EBUSY (a failed update is recorded too).
pub struct RecordingIoctl {
    pub calls: Rc<RefCell<Vec<Call>>>,
    pub busy: Rc<Cell<u32>>,
    /// Updates with waveform 8 fail with EINVAL while set (an old kernel).
    pub reject_fast: Rc<Cell<bool>>,
    /// Updates with `UPD_TURN` fail with EINVAL while set (a kernel before the flag).
    pub reject_turn: Rc<Cell<bool>>,
    /// What `info` reports as `frames[8]`.
    pub fast_frames: Rc<Cell<u32>>,
    /// What `info` reports as `frames[9]`.
    pub direct_frames: Rc<Cell<u32>>,
    /// Updates with waveform 9 fail with EINVAL while set (a kernel before the mode).
    pub reject_direct: Rc<Cell<bool>>,
    /// What `info` reports as `temperature`.
    pub temperature: Rc<Cell<i32>>,
}

impl RecordingIoctl {
    pub fn new() -> Self {
        RecordingIoctl {
            calls: Rc::new(RefCell::new(Vec::new())),
            busy: Rc::new(Cell::new(0)),
            reject_fast: Rc::new(Cell::new(false)),
            reject_turn: Rc::new(Cell::new(false)),
            fast_frames: Rc::new(Cell::new(0)),
            direct_frames: Rc::new(Cell::new(0)),
            reject_direct: Rc::new(Cell::new(false)),
            temperature: Rc::new(Cell::new(22)),
        }
    }
    /// The next `n` updates fail with EBUSY.
    pub fn busy_for(&mut self, n: u32) {
        self.busy.set(n);
    }
}

impl Default for RecordingIoctl {
    fn default() -> Self {
        Self::new()
    }
}

impl EinkIoctl for RecordingIoctl {
    fn update(&mut self, req: &UpdateReq) -> io::Result<()> {
        self.calls.borrow_mut().push(Call::Update(*req));
        let n = self.busy.get();
        if n > 0 {
            self.busy.set(n - 1);
            return Err(io::Error::from_raw_os_error(libc::EBUSY));
        }
        if req.flags & UPD_TURN != 0 && self.reject_turn.get() {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }
        if req.waveform == WF_FAST && self.reject_fast.get() {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }
        if req.waveform == WF_DIRECT && self.reject_direct.get() {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }
        Ok(())
    }
    fn wait(&mut self, marker: u32, timeout_ms: u32) -> io::Result<()> {
        self.calls.borrow_mut().push(Call::Wait { marker, timeout_ms });
        Ok(())
    }
    fn info(&mut self) -> io::Result<Info> {
        self.calls.borrow_mut().push(Call::Info);
        let mut i = Info { width: 1200, height: 825, temperature: self.temperature.get(), ..Info::default() };
        i.frames[8] = self.fast_frames.get();
        i.frames[9] = self.direct_frames.get();
        Ok(i)
    }
    fn line_length(&mut self) -> io::Result<u32> {
        self.calls.borrow_mut().push(Call::LineLength);
        Ok(1200)
    }
}
