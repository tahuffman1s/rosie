//! The MuPDF-backed implementation behind `Document`. All unsafe lives here; the C
//! shim (csrc/shim.c) does the fz_try/fz_catch so no longjmp crosses Rust frames.

use crate::{kf8, mobi, odt, rtf, Error, GreyImage, Location, Meta, Reflow, Result, SearchHit, TocEntry};
use std::ffi::{c_char, c_double, c_float, c_int, c_uint, c_void, CStr, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

#[repr(C)]
struct RrDoc {
    _private: [u8; 0],
}

type TocCb = unsafe extern "C" fn(*mut c_void, *const c_char, c_int, c_int);

extern "C" {
    fn rr_open(path: *const c_char, magic: *const c_char, err: *mut c_char, errlen: usize) -> *mut RrDoc;
    fn rr_open_mem(data: *const u8, len: usize, magic: *const c_char, err: *mut c_char, errlen: usize) -> *mut RrDoc;
    fn rr_open_zip_entry(path: *const c_char, suffix: *const c_char, magic: *const c_char, err: *mut c_char, errlen: usize) -> *mut RrDoc;
    fn rr_close(d: *mut RrDoc);
    fn rr_error(d: *const RrDoc) -> *const c_char;
    fn rr_is_reflowable(d: *mut RrDoc) -> c_int;
    fn rr_layout(
        d: *mut RrDoc,
        w: c_uint,
        h: c_uint,
        dpi: c_uint,
        font_pt: c_float,
        user_css: *const c_char,
        hyphenate: c_int,
        preset: *const c_int,
        npreset: c_int,
    ) -> c_int;
    fn rr_focus(d: *mut RrDoc, chapter: c_int, page_in: c_int, offset: c_double) -> c_int;
    fn rr_settle(d: *mut RrDoc, page: c_int, jump: c_int) -> c_int;
    fn rr_count_all(d: *mut RrDoc) -> c_int;
    fn rr_no_counter(d: *mut RrDoc);
    fn rr_pending(d: *mut RrDoc) -> c_int;
    fn rr_refine(d: *mut RrDoc) -> c_int;
    fn rr_chapter_counts(d: *mut RrDoc, out: *mut c_int, max: c_int) -> c_int;
    fn rr_page_count(d: *mut RrDoc) -> c_int;
    fn rr_numbering(d: *mut RrDoc) -> std::ffi::c_uint;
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
    reflowable: bool,
    /// The book file, for the page-count cache (None: opened from memory only).
    source: Option<std::path::PathBuf>,
    /// The page-count cache entry for the current layout, and whether it is written.
    cache: Option<std::path::PathBuf>,
    cached: bool,
    /// Metadata MuPDF does not provide (MOBI EXTH, RTF info); wins over MuPDF's.
    extra: Meta,
}

/// One way to open a file.
enum Plan {
    /// MuPDF's own choice by extension and content; or `Some(ext)` to force a handler.
    Path(Option<&'static str>),
    ZipEntry(&'static str, &'static str),
    Rtf,
    Odt,
}

fn plans(path: &Path, head: &[u8]) -> Vec<Plan> {
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mut v = Vec::new();
    let rtf_magic = head.starts_with(b"{\\rtf");
    let zip_magic = head.starts_with(b"PK");
    match ext.as_str() {
        "rtf" => v.push(Plan::Rtf),
        "odt" => v.push(Plan::Odt),
        "fbz" => v.push(Plan::ZipEntry(".fb2", "fb2")),
        "zip" if name.ends_with(".fb2.zip") => v.push(Plan::ZipEntry(".fb2", "fb2")),
        // MuPDF knows "mobi", "prc", "pdb" but not the Kindle names; same container.
        "azw" | "azw3" | "azw4" if mobi::is_mobi(head) => v.push(Plan::Path(Some("mobi"))),
        "cbr" => v.push(Plan::Path(Some("cbz"))),
        _ => {}
    }
    if zip_magic && odt::zip_entry(path, "mimetype").map_or(false, |m| m.starts_with(b"application/vnd.oasis.opendocument.text")) {
        v.push(Plan::Odt);
    }
    v.push(Plan::Path(None));
    if rtf_magic {
        v.push(Plan::Rtf);
    }
    if zip_magic {
        v.push(Plan::ZipEntry(".fb2", "fb2"));
    }
    v
}

fn open_err(e: Error) -> Error {
    match e {
        Error::Render(m) => Error::Open(m),
        e => e,
    }
}

fn err_string(err: &[c_char]) -> String {
    unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy().into_owned()
}

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap()
}

impl Inner {
    pub fn open(path: &Path, reflow: &Reflow) -> Result<Inner> {
        Inner::open_with(path, reflow, false)
    }

    fn open_with(path: &Path, reflow: &Reflow, lazy: bool) -> Result<Inner> {
        let p = CString::new(path.as_os_str().as_bytes()).map_err(|_| Error::Open("path contains NUL".into()))?;
        let mut head = [0u8; 70];
        let n = std::fs::File::open(path).and_then(|mut f| std::io::Read::read(&mut f, &mut head)).map_err(|e| Error::Open(e.to_string()))?;
        let head = &head[..n];
        if mobi::is_mobi(head) {
            // KF8 (AZW3, or the KF8 half of a combined file) is rebuilt as an EPUB. A pure
            // KF8 file has nothing else to fall back on, so its errors (DRM, HUFF) are final;
            // a combined file falls back to its MOBI6 half.
            if let Ok(data) = std::fs::read(path) {
                let probe = kf8::probe(&data);
                if probe != kf8::Probe::No {
                    match kf8::to_epub(&data) {
                        Ok(book) => {
                            let mut inner = Inner::from_mem(&book.epub, "epub", book.meta)?;
                            inner.source = Some(path.to_path_buf());
                            inner.first_layout(reflow, lazy).map_err(open_err)?;
                            return Ok(inner);
                        }
                        Err(e) if probe == kf8::Probe::Only => return Err(e),
                        Err(_) => {}
                    }
                }
            }
        }
        let mut first_err = None;
        for plan in plans(path, head) {
            match Inner::try_open(&p, path, plan) {
                Ok(mut inner) => {
                    if inner.extra.title.is_none() && inner.extra.authors.is_empty() {
                        if let Some(m) = mobi::read_meta(path) {
                            inner.extra = m;
                        }
                    }
                    inner.source = Some(path.to_path_buf());
                    inner.first_layout(reflow, lazy).map_err(open_err)?;
                    return Ok(inner);
                }
                Err(e) => {
                    first_err.get_or_insert(e);
                }
            }
        }
        Err(first_err.unwrap_or_else(|| Error::Open("unsupported format".into())))
    }

    /// Like `open`, but nothing is laid out yet: call `focus`.
    pub fn open_lazy(path: &Path, reflow: &Reflow) -> Result<Inner> {
        Inner::open_with(path, reflow, true)
    }

    /// `relayout`, or with `lazy` only `layout` (the caller then calls `focus`).
    fn first_layout(&mut self, r: &Reflow, lazy: bool) -> Result<()> {
        if lazy { self.layout(r) } else { self.relayout(r) }
    }

    pub(crate) fn from_mem(data: &[u8], magic: &str, extra: Meta) -> Result<Inner> {
        let mut err = [0 as c_char; 512];
        let m = CString::new(magic).unwrap();
        // SAFETY: data is valid for len bytes; the shim copies it.
        let d = unsafe { rr_open_mem(data.as_ptr(), data.len(), m.as_ptr(), err.as_mut_ptr(), err.len()) };
        if d.is_null() {
            return Err(Error::Open(err_string(&err)));
        }
        Ok(Inner { d, reflowable: unsafe { rr_is_reflowable(d) } != 0, source: None, cache: None, cached: false, extra })
    }

    fn try_open(p: &CString, path: &Path, plan: Plan) -> Result<Inner> {
        let mut err = [0 as c_char; 512];
        let mut extra = Meta::default();
        // SAFETY (all arms): valid NUL-terminated strings, err buffer of the stated size.
        let d = match plan {
            Plan::Path(magic) => {
                let m = magic.map(|m| CString::new(m).unwrap());
                let mp = m.as_ref().map_or(std::ptr::null(), |c| c.as_ptr());
                unsafe { rr_open(p.as_ptr(), mp, err.as_mut_ptr(), err.len()) }
            }
            Plan::ZipEntry(suffix, magic) => {
                let (s, m) = (CString::new(suffix).unwrap(), CString::new(magic).unwrap());
                unsafe { rr_open_zip_entry(p.as_ptr(), s.as_ptr(), m.as_ptr(), err.as_mut_ptr(), err.len()) }
            }
            Plan::Odt => {
                let o = odt::to_html(path).ok_or_else(|| Error::Open("not an ODT file".into()))?;
                return Inner::from_mem(o.html.as_bytes(), "html", o.meta);
            }
            Plan::Rtf => {
                let data = std::fs::read(path).map_err(|e| Error::Open(e.to_string()))?;
                let r = rtf::to_html(&data);
                extra.title = r.title;
                extra.authors = r.author.into_iter().collect();
                let m = CString::new("html").unwrap();
                unsafe { rr_open_mem(r.html.as_ptr(), r.html.len(), m.as_ptr(), err.as_mut_ptr(), err.len()) }
            }
        };
        if d.is_null() {
            return Err(Error::Open(err_string(&err)));
        }
        Ok(Inner { d, reflowable: unsafe { rr_is_reflowable(d) } != 0, source: None, cache: None, cached: false, extra })
    }

    /// The shim handle, for the reader-controls code in view.rs (same crate).
    pub(crate) fn raw(&self) -> *mut c_void {
        self.d as *mut c_void
    }

    pub(crate) fn last_error(&self) -> String {
        unsafe { CStr::from_ptr(rr_error(self.d)) }.to_string_lossy().into_owned()
    }

    pub fn is_reflowable(&self) -> bool {
        self.reflowable
    }

    /// Lays the book out with `r`, every chapter counted now (exact page numbers at once).
    pub fn relayout(&mut self, r: &Reflow) -> Result<()> {
        self.layout(r)?;
        if unsafe { rr_count_all(self.d) } != 0 {
            return Err(Error::Render(self.last_error()));
        }
        self.store_counts();
        Ok(())
    }

    /// For a book opened only to draw its first page: no background counting of the other
    /// chapters (they would be read for nothing) and no page-count cache written.
    pub fn first_page_only(&mut self) {
        // SAFETY: d is live.
        unsafe { rr_no_counter(self.d) };
        self.cache = None;
    }

    /// Sets the layout without laying anything out (see `focus`). Page counts saved for these
    /// settings and this file make every page number exact at once.
    pub fn layout(&mut self, r: &Reflow) -> Result<()> {
        let css = cstr(&crate::css::user_css(r));
        self.cache = self.source.as_deref().and_then(|p| crate::pagecache::entry(p, r));
        self.cached = false;
        let preset = self.cache.as_deref().and_then(crate::pagecache::read).unwrap_or_default();
        // SAFETY: d is live; css is NUL-terminated and outlives the call; preset holds its length.
        let rc = unsafe {
            rr_layout(self.d, r.width, r.height, r.dpi, r.font_size, css.as_ptr(), r.hyphenate as c_int, preset.as_ptr(), preset.len() as c_int)
        };
        if rc != 0 {
            return Err(Error::Render(self.last_error()));
        }
        self.cached = !preset.is_empty() && unsafe { rr_chapter_counts(self.d, std::ptr::null_mut(), 0) } as usize == preset.len();
        Ok(())
    }

    /// The reading place after `layout` or a jump: lays only its chapter out and returns its
    /// page; the other chapters' pages are estimated and counted on a background thread.
    pub fn focus(&mut self, loc: &Location) -> Result<usize> {
        if !self.reflowable {
            return self.page_of(loc);
        }
        let p = unsafe { rr_focus(self.d, loc.chapter.min(i32::MAX as u32) as c_int, -1, loc.offset.clamp(0.0, 1.0)) };
        if p < 0 {
            return Err(Error::Render(self.last_error()));
        }
        self.store_counts();
        Ok(p as usize)
    }

    /// The page to show for `page` (after a page turn, or a jump when `jump`): its chapter is
    /// laid out and the number clamped into it.
    pub fn settle(&mut self, page: usize, jump: bool) -> usize {
        let p = unsafe { rr_settle(self.d, page.min(i32::MAX as usize) as c_int, jump as c_int) };
        if p < 0 { page.min(self.page_count().saturating_sub(1)) } else { p as usize }
    }

    /// True while chapters are still being counted in the background.
    pub fn pending(&self) -> bool {
        (unsafe { rr_pending(self.d) }) != 0
    }

    /// Takes in the background counts once they are complete. `Some(page)`: page numbers
    /// changed, and `page` (in the old numbering) is now that page.
    pub fn refine(&mut self, page: usize) -> Option<usize> {
        if !self.pending() {
            return None;
        }
        let loc = self.location(page).ok();
        let changed = unsafe { rr_refine(self.d) } != 0;
        if self.pending() {
            return None;
        }
        self.store_counts();
        if !changed {
            return None;
        }
        let p = loc.and_then(|l| self.page_of(&l).ok()).unwrap_or(0);
        Some(p)
    }

    /// Saves the exact page counts of this layout once they are all known.
    fn store_counts(&mut self) {
        if self.cached {
            return;
        }
        let Some(path) = self.cache.clone() else { return };
        let n = unsafe { rr_chapter_counts(self.d, std::ptr::null_mut(), 0) };
        if n <= 0 {
            return;
        }
        let mut v = vec![0 as c_int; n as usize];
        if unsafe { rr_chapter_counts(self.d, v.as_mut_ptr(), n) } == n {
            crate::pagecache::write(&path, &v);
            self.cached = true;
        }
    }

    pub fn page_count(&self) -> usize {
        unsafe { rr_page_count(self.d) }.max(0) as usize
    }

    pub fn numbering(&self) -> u32 {
        unsafe { rr_numbering(self.d) }
    }

    fn check(&self, page: usize) -> Result<()> {
        if page < self.page_count() {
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
        let pages = self.page_count();
        if pages == 0 {
            return Err(Error::PageOutOfRange(0));
        }
        if !self.reflowable {
            let p = loc.offset.max(0.0) as usize;
            return Ok(p.min(pages - 1));
        }
        let p = unsafe { rr_page_of(self.d, loc.chapter.min(i32::MAX as u32) as c_int, loc.offset.clamp(0.0, 1.0)) };
        if p < 0 {
            return Err(Error::Render(self.last_error()));
        }
        Ok((p as usize).min(pages - 1))
    }

    pub fn search(&self, query: &str, from_page: usize, max_hits: usize, width: u32, height: u32) -> Result<Vec<SearchHit>> {
        let mut hits = Vec::new();
        if query.is_empty() {
            return Ok(hits);
        }
        let q = cstr(query);
        let mut buf = [0 as c_int; 4 * 128];
        for page in from_page..self.page_count() {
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

    fn get(&self, key: &str) -> Option<String> {
        let k = cstr(key);
        let mut buf = [0 as c_char; 1024];
        let n = unsafe { rr_metadata(self.d, k.as_ptr(), buf.as_mut_ptr(), buf.len()) };
        if n <= 0 {
            return None;
        }
        let s = unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().trim().to_string();
        if s.is_empty() { None } else { Some(s) }
    }

    pub fn meta(&self) -> Meta {
        let x = &self.extra;
        let authors = if !x.authors.is_empty() {
            x.authors.clone()
        } else {
            self.get("info:Author")
                .map(|a| a.split(|c| c == ';' || c == '\n').flat_map(|p| p.split(" & ")).map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect())
                .unwrap_or_default()
        };
        Meta {
            title: x.title.clone().or_else(|| self.get("info:Title")),
            authors,
            language: x.language.clone(),
            publisher: x.publisher.clone(),
            description: x.description.clone().or_else(|| self.get("info:Subject")),
        }
    }

    pub fn metadata(&self) -> (Option<String>, Option<String>) {
        let a = if self.extra.authors.is_empty() { self.get("info:Author") } else { Some(self.extra.authors.join(" & ")) };
        (self.extra.title.clone().or_else(|| self.get("info:Title")), a)
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        // SAFETY: d came from rr_open and is closed exactly once.
        unsafe { rr_close(self.d) }
    }
}
