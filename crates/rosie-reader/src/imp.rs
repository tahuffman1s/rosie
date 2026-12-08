//! The MuPDF-backed implementation behind `Document`. All unsafe lives here; the C
//! shim (csrc/shim.c) does the fz_try/fz_catch so no longjmp crosses Rust frames.

use crate::{Error, GreyImage, Location, Reflow, Result, SearchHit, TocEntry};
use std::ffi::{c_char, c_double, c_float, c_int, c_uint, c_void, CStr, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

#[repr(C)]
struct RrDoc {
    _private: [u8; 0],
}

type TocCb = unsafe extern "C" fn(*mut c_void, *const c_char, c_int, c_int);

extern "C" {
    fn rr_open(path: *const c_char, err: *mut c_char, errlen: usize) -> *mut RrDoc;
    fn rr_close(d: *mut RrDoc);
    fn rr_error(d: *const RrDoc) -> *const c_char;
    fn rr_is_reflowable(d: *mut RrDoc) -> c_int;
    fn rr_layout(
        d: *mut RrDoc,
        w: c_uint,
        h: c_uint,
        dpi: c_uint,
        font_pt: c_float,
        margin_pt: c_float,
        line_spacing: c_float,
        font_path: *const c_char,
    ) -> c_int;
    fn rr_page_count(d: *mut RrDoc) -> c_int;
    fn rr_render(d: *mut RrDoc, page: c_int, w: c_uint, h: c_uint, out: *mut u8) -> c_int;
    fn rr_toc(d: *mut RrDoc, cb: TocCb, user: *mut c_void) -> c_int;
    fn rr_location(d: *mut RrDoc, page: c_int, chapter: *mut c_int, page_in: *mut c_int, chapter_pages: *mut c_int) -> c_int;
    fn rr_page_of(d: *mut RrDoc, chapter: c_int, offset: c_double) -> c_int;
    fn rr_search(d: *mut RrDoc, page: c_int, needle: *const c_char, w: c_uint, h: c_uint, rects: *mut c_int, max: c_int) -> c_int;
    fn rr_metadata(d: *mut RrDoc, key: *const c_char, buf: *mut c_char, size: usize) -> c_int;
}

pub struct Inner {
    // A raw pointer keeps this `!Send` and `!Sync`, as the contract wants.
    d: *mut RrDoc,
    pages: usize,
    reflowable: bool,
}

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap()
}

impl Inner {
    pub fn open(path: &Path, reflow: &Reflow) -> Result<Inner> {
        let p = CString::new(path.as_os_str().as_bytes()).map_err(|_| Error::Open("path contains NUL".into()))?;
        let mut err = [0 as c_char; 512];
        // SAFETY: valid NUL-terminated path, err buffer of the stated size.
        let d = unsafe { rr_open(p.as_ptr(), err.as_mut_ptr(), err.len()) };
        if d.is_null() {
            let m = unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy().into_owned();
            return Err(Error::Open(m));
        }
        let mut inner = Inner { d, pages: 0, reflowable: unsafe { rr_is_reflowable(d) } != 0 };
        inner.relayout(reflow).map_err(|e| match e {
            Error::Render(m) => Error::Open(m),
            e => e,
        })?;
        Ok(inner)
    }

    fn last_error(&self) -> String {
        unsafe { CStr::from_ptr(rr_error(self.d)) }.to_string_lossy().into_owned()
    }

    pub fn is_reflowable(&self) -> bool {
        self.reflowable
    }

    pub fn relayout(&mut self, r: &Reflow) -> Result<()> {
        let font = r.font.as_ref().map(|f| CString::new(f.as_os_str().as_bytes()).unwrap_or_default());
        let fp = font.as_ref().map_or(std::ptr::null(), |c| c.as_ptr());
        // SAFETY: d is live; font pointer is null or NUL-terminated and outlives the call.
        let rc = unsafe { rr_layout(self.d, r.width, r.height, r.dpi, r.font_size, r.margin, r.line_spacing, fp) };
        if rc != 0 {
            return Err(Error::Render(self.last_error()));
        }
        self.pages = unsafe { rr_page_count(self.d) }.max(0) as usize;
        Ok(())
    }

    pub fn page_count(&self) -> usize {
        self.pages
    }

    fn check(&self, page: usize) -> Result<()> {
        if page < self.pages {
            Ok(())
        } else {
            Err(Error::PageOutOfRange(page))
        }
    }

    pub fn render(&self, page: usize, width: u32, height: u32) -> Result<GreyImage> {
        self.check(page)?;
        let mut pixels = vec![255u8; width as usize * height as usize];
        if width == 0 || height == 0 {
            return Ok(GreyImage { width, height, pixels });
        }
        // SAFETY: pixels holds width*height bytes, which the shim fills.
        let rc = unsafe { rr_render(self.d, page as c_int, width, height, pixels.as_mut_ptr()) };
        if rc != 0 {
            return Err(Error::Render(self.last_error()));
        }
        Ok(GreyImage { width, height, pixels })
    }

    pub fn toc(&self) -> Result<Vec<TocEntry>> {
        unsafe extern "C" fn cb(user: *mut c_void, title: *const c_char, level: c_int, page: c_int) {
            let v = &mut *(user as *mut Vec<TocEntry>);
            v.push(TocEntry {
                title: CStr::from_ptr(title).to_string_lossy().trim().to_string(),
                level: level.max(0) as u32,
                page: if page >= 0 { Some(page as usize) } else { None },
            });
        }
        let mut v: Vec<TocEntry> = Vec::new();
        // SAFETY: the callback only touches the Vec passed as user data.
        let rc = unsafe { rr_toc(self.d, cb, &mut v as *mut _ as *mut c_void) };
        if rc != 0 {
            return Err(Error::Render(self.last_error()));
        }
        Ok(v)
    }

    pub fn location(&self, page: usize) -> Result<Location> {
        self.check(page)?;
        if !self.reflowable {
            return Ok(Location { chapter: 0, offset: page as f64 });
        }
        let (mut c, mut p, mut n) = (0, 0, 0);
        let rc = unsafe { rr_location(self.d, page as c_int, &mut c, &mut p, &mut n) };
        if rc != 0 {
            return Err(Error::Render(self.last_error()));
        }
        let offset = if n > 0 { p as f64 / n as f64 } else { 0.0 };
        Ok(Location { chapter: c.max(0) as u32, offset })
    }

    pub fn page_of(&self, loc: &Location) -> Result<usize> {
        if self.pages == 0 {
            return Err(Error::PageOutOfRange(0));
        }
        if !self.reflowable {
            let p = loc.offset.max(0.0) as usize;
            return Ok(p.min(self.pages - 1));
        }
        let p = unsafe { rr_page_of(self.d, loc.chapter.min(i32::MAX as u32) as c_int, loc.offset.clamp(0.0, 1.0)) };
        if p < 0 {
            return Err(Error::Render(self.last_error()));
        }
        Ok((p as usize).min(self.pages - 1))
    }

    pub fn search(&self, query: &str, from_page: usize, max_hits: usize, width: u32, height: u32) -> Result<Vec<SearchHit>> {
        let mut hits = Vec::new();
        if query.is_empty() {
            return Ok(hits);
        }
        let q = cstr(query);
        let mut buf = [0 as c_int; 4 * 128];
        for page in from_page..self.pages {
            if hits.len() >= max_hits {
                break;
            }
            // SAFETY: buf holds room for 128 rects of 4 ints.
            let n = unsafe { rr_search(self.d, page as c_int, q.as_ptr(), width, height, buf.as_mut_ptr(), 128) };
            if n < 0 {
                return Err(Error::Render(self.last_error()));
            }
            if n > 0 {
                let rects = buf[..4 * n as usize]
                    .chunks(4)
                    .map(|r| (r[0], r[1], r[2].max(0) as u32, r[3].max(0) as u32))
                    .collect();
                hits.push(SearchHit { page, rects });
            }
        }
        Ok(hits)
    }

    pub fn metadata(&self) -> (Option<String>, Option<String>) {
        let get = |key: &str| {
            let k = cstr(key);
            let mut buf = [0 as c_char; 1024];
            let n = unsafe { rr_metadata(self.d, k.as_ptr(), buf.as_mut_ptr(), buf.len()) };
            if n <= 0 {
                return None;
            }
            let s = unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().trim().to_string();
            if s.is_empty() { None } else { Some(s) }
        };
        (get("info:Title"), get("info:Author"))
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        // SAFETY: d came from rr_open and is closed exactly once.
        unsafe { rr_close(self.d) }
    }
}
