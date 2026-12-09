//! DjVu reader over djvulibre (statically linked, see `build.rs`).
//!
//! Synchronous: every call drives djvulibre's message queue until its job is done.
//! [`Djvu`] is neither `Send` nor `Sync` (djvulibre contexts are single-threaded from the
//! caller's point of view).

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::fmt;
use std::marker::PhantomData;
use std::path::Path;

#[cfg(feature = "testing")]
#[doc(hidden)]
pub mod fixture;

#[repr(C)]
struct RjDoc {
    _p: [u8; 0],
}

type OutlineCb = extern "C" fn(ctx: *mut c_void, level: c_int, title: *const c_char, dest: *const c_char);

extern "C" {
    fn rj_open(path: *const c_char, err: *mut c_char, errlen: usize) -> *mut RjDoc;
    fn rj_close(d: *mut RjDoc);
    fn rj_last_error(d: *mut RjDoc) -> *const c_char;
    fn rj_page_count(d: *mut RjDoc) -> c_int;
    fn rj_page_info(d: *mut RjDoc, page: c_int, w: *mut c_int, h: *mut c_int, dpi: *mut c_int) -> c_int;
    fn rj_render(d: *mut RjDoc, page: c_int, max_w: c_int, max_h: c_int, ow: *mut c_int, oh: *mut c_int) -> *mut u8;
    fn rj_outline(d: *mut RjDoc, cb: OutlineCb, ctx: *mut c_void);
    fn rj_page_from_dest(d: *mut RjDoc, dest: *const c_char) -> c_int;
    fn rj_metadata(d: *mut RjDoc, key: *const c_char) -> *mut c_char;
    fn rj_page_text(d: *mut RjDoc, page: c_int) -> *mut c_char;
    fn free(p: *mut c_void);
}

#[derive(Debug)]
pub enum Error {
    /// The file could not be opened or is not a DjVu document.
    Open(String),
    /// Page index out of range.
    NoSuchPage(usize),
    /// Decoding or rendering a page failed.
    Page(String),
    /// Bad argument (e.g. a zero-sized box).
    Invalid(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Open(m) => write!(f, "cannot open DjVu document: {m}"),
            Error::NoSuchPage(p) => write!(f, "no such page: {p}"),
            Error::Page(m) => write!(f, "DjVu page error: {m}"),
            Error::Invalid(m) => write!(f, "invalid argument: {m}"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// An 8-bit grey image, row-major, top row first, 255 = white.
#[derive(Clone, Debug)]
pub struct GreyPage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutlineEntry {
    /// Nesting depth, 0 for top-level entries.
    pub level: u32,
    pub title: String,
    /// Zero-based page index, when the destination is a page of this document.
    pub page: Option<usize>,
}

pub struct Djvu {
    raw: *mut RjDoc,
    pages: usize,
    // Raw pointer already makes this !Send + !Sync; keep it explicit.
    _not_send: PhantomData<*mut ()>,
}

impl Djvu {
    pub fn open(path: &Path) -> Result<Djvu> {
        let c = CString::new(path.to_string_lossy().as_bytes())
            .map_err(|_| Error::Open("path contains NUL".into()))?;
        let mut err = [0 as c_char; 256];
        let raw = unsafe { rj_open(c.as_ptr(), err.as_mut_ptr(), err.len()) };
        if raw.is_null() {
            let m = unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy().into_owned();
            return Err(Error::Open(if m.is_empty() { "out of memory".into() } else { m }));
        }
        let pages = unsafe { rj_page_count(raw) }.max(0) as usize;
        Ok(Djvu { raw, pages, _not_send: PhantomData })
    }

    pub fn page_count(&self) -> usize {
        self.pages
    }

    fn last_error(&self, fallback: &str) -> String {
        let p = unsafe { rj_last_error(self.raw) };
        let s = if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() };
        if s.is_empty() {
            fallback.to_string()
        } else {
            s
        }
    }

    fn check(&self, page: usize) -> Result<c_int> {
        if page < self.pages {
            Ok(page as c_int)
        } else {
            Err(Error::NoSuchPage(page))
        }
    }

    /// `(width, height, dpi)` of a page in its natural size.
    pub fn page_size(&self, page: usize) -> Result<(u32, u32, u32)> {
        let p = self.check(page)?;
        let (mut w, mut h, mut dpi) = (0, 0, 0);
        if unsafe { rj_page_info(self.raw, p, &mut w, &mut h, &mut dpi) } != 0 {
            return Err(Error::Page(self.last_error("cannot read page info")));
        }
        Ok((w.max(0) as u32, h.max(0) as u32, dpi.max(0) as u32))
    }

    /// Renders a page as 8-bit grey, scaled to fit inside `max_w` x `max_h` (aspect kept;
    /// it may be scaled up as well as down).
    pub fn render(&self, page: usize, max_w: u32, max_h: u32) -> Result<GreyPage> {
        let p = self.check(page)?;
        if max_w == 0 || max_h == 0 || max_w > i32::MAX as u32 || max_h > i32::MAX as u32 {
            return Err(Error::Invalid("render box must be non-empty"));
        }
        let (mut w, mut h) = (0, 0);
        let buf = unsafe { rj_render(self.raw, p, max_w as c_int, max_h as c_int, &mut w, &mut h) };
        if buf.is_null() {
            return Err(Error::Page(self.last_error("render failed")));
        }
        let n = w as usize * h as usize;
        let pixels = unsafe { std::slice::from_raw_parts(buf, n) }.to_vec();
        unsafe { free(buf as *mut c_void) };
        Ok(GreyPage { width: w as u32, height: h as u32, pixels })
    }

    /// The document outline (bookmarks), flattened in reading order. Empty when there is none.
    pub fn outline(&self) -> Vec<OutlineEntry> {
        struct Ctx<'a> {
            doc: &'a Djvu,
            out: Vec<OutlineEntry>,
        }
        extern "C" fn cb(ctx: *mut c_void, level: c_int, title: *const c_char, dest: *const c_char) {
            let ctx = unsafe { &mut *(ctx as *mut Ctx) };
            let title = unsafe { CStr::from_ptr(title) }.to_string_lossy().into_owned();
            let page = match unsafe { rj_page_from_dest(ctx.doc.raw, dest) } {
                n if n >= 0 && (n as usize) < ctx.doc.pages => Some(n as usize),
                _ => None,
            };
            ctx.out.push(OutlineEntry { level: level.max(0) as u32, title, page });
        }
        let mut ctx = Ctx { doc: self, out: Vec::new() };
        unsafe { rj_outline(self.raw, cb, &mut ctx as *mut Ctx as *mut c_void) };
        ctx.out
    }

    fn meta(&self, key: &str) -> Option<String> {
        let k = CString::new(key).ok()?;
        let p = unsafe { rj_metadata(self.raw, k.as_ptr()) };
        if p.is_null() {
            return None;
        }
        let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
        unsafe { free(p as *mut c_void) };
        Some(s).filter(|s| !s.trim().is_empty())
    }

    /// `(title, author)` from the document metadata annotations, when present.
    pub fn metadata(&self) -> (Option<String>, Option<String>) {
        (self.meta("title"), self.meta("author"))
    }

    /// The hidden text layer of a page (UTF-8), if the page has one.
    pub fn page_text(&self, page: usize) -> Option<String> {
        let p = self.check(page).ok()?;
        let t = unsafe { rj_page_text(self.raw, p) };
        if t.is_null() {
            return None;
        }
        let s = unsafe { CStr::from_ptr(t) }.to_string_lossy().into_owned();
        unsafe { free(t as *mut c_void) };
        Some(s)
    }
}

impl Drop for Djvu {
    fn drop(&mut self) {
        unsafe { rj_close(self.raw) };
    }
}
