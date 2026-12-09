//! Reader controls on the document engine: word boxes and selection, links and footnote
//! text, auto-crop, zoom/fit/columns/landscape views with gamma and contrast, and PDF text
//! reflow. The C side is the "Reader controls" section at the end of csrc/shim.c; DjVu
//! (rosie-djvu) only gets the gamma/contrast/landscape part of `render_view`.

use crate::{imp, Backend, Document, Error, GreyImage, Reflow, Result};
use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
use std::path::Path;

/// A word on a page. `rect` is (x, y, w, h) in pixels of a plain render at the asked w x h.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    pub rect: (i32, i32, u32, u32),
}

#[derive(Clone, Debug, PartialEq)]
pub enum LinkTarget {
    /// Another page of this document (current layout).
    Page(usize),
    /// An external address, or an internal one that could not be resolved.
    Uri(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    /// Hot zone in pixels of a plain render at the asked w x h.
    pub rect: (i32, i32, u32, u32),
    pub target: LinkTarget,
    /// For `Page` targets: where on the target page the destination is, as a fraction
    /// (0 = top, 1 = bottom) of the page height, when the link says (footnotes do).
    pub target_y: Option<f32>,
}

/// How a fixed-layout page is scaled to the screen before `zoom`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    Page,
    Width,
    Height,
}

/// Which part of the page is shown. Fractions are of the page, measured from the top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Crop {
    None,
    /// The bounding box of the page's ink (`Document::content_bbox`).
    Auto,
    Manual { left: f32, top: f32, right: f32, bottom: f32 },
}

/// A view of a fixed-layout page for `Document::render_view`.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub fit: Fit,
    /// Multiplies the fit scale (1.0 = as fitted).
    pub zoom: f32,
    /// Where the screen window sits when the zoomed page is larger than the screen, as a
    /// fraction of the scrollable distance in x and y: (0, 0) = top left, (1, 1) = bottom
    /// right. Ignored in a direction where the page fits.
    pub pan: (f32, f32),
    pub crop: Crop,
    /// 1, or 2 to show the (cropped) page as two halves, one per screen, zoomed to width
    /// (`fit` is ignored).
    pub columns: u8,
    /// Which half when `columns == 2` (0 left, 1 right).
    pub column: u8,
    /// Output tone curve: v' = v^(1/gamma); above 1 brightens the mid greys.
    pub gamma: f32,
    /// Output contrast about mid grey: v' = (v - 0.5) * contrast + 0.5.
    pub contrast: f32,
    /// Render for a screen turned sideways (the page is laid out for h x w and the image
    /// rotated 90 degrees clockwise into w x h).
    pub landscape: bool,
}

impl Default for View {
    fn default() -> Self {
        View { fit: Fit::Page, zoom: 1.0, pan: (0.0, 0.0), crop: Crop::None, columns: 1, column: 0, gamma: 1.0, contrast: 1.0, landscape: false }
    }
}

type WordCb = unsafe extern "C" fn(*mut c_void, *const c_char, c_int, c_int, c_int, c_int);
type LinkCb = unsafe extern "C" fn(*mut c_void, c_int, c_int, c_int, c_int, *const c_char, c_int, f32);
type LineCb = unsafe extern "C" fn(*mut c_void, c_int, c_int, f32, f32, f32, f32, f32, c_int, *const c_char, f32, f32);

extern "C" {
    fn rr_words(d: *mut c_void, page: c_int, w: c_uint, h: c_uint, cb: WordCb, user: *mut c_void) -> c_int;
    fn rr_links(d: *mut c_void, page: c_int, w: c_uint, h: c_uint, cb: LinkCb, user: *mut c_void) -> c_int;
    fn rr_text_from(d: *mut c_void, page: c_int, y: f32, max_chars: c_int, buf: *mut c_char, size: usize) -> c_int;
    fn rr_page_bounds(d: *mut c_void, page: c_int, out: *mut f32) -> c_int;
    fn rr_content_bbox(d: *mut c_void, page: c_int, out: *mut f32) -> c_int;
    #[allow(clippy::too_many_arguments)]
    fn rr_render_region(d: *mut c_void, page: c_int, x0: f32, y0: f32, x1: f32, y1: f32, scale: f32, px: f32, py: f32, w: c_uint, h: c_uint, out: *mut u8) -> c_int;
    fn rr_pdf_lines(d: *mut c_void, cb: LineCb, user: *mut c_void) -> c_int;
}

fn rect_u(r: (i32, i32, i32, i32)) -> (i32, i32, u32, u32) {
    (r.0, r.1, r.2.max(0) as u32, r.3.max(0) as u32)
}

fn union(a: (i32, i32, u32, u32), b: (i32, i32, u32, u32)) -> (i32, i32, u32, u32) {
    let x0 = a.0.min(b.0);
    let y0 = a.1.min(b.1);
    let x1 = (a.0 + a.2 as i32).max(b.0 + b.2 as i32);
    let y1 = (a.1 + a.3 as i32).max(b.1 + b.3 as i32);
    (x0, y0, (x1 - x0) as u32, (y1 - y0) as u32)
}

/// Distance from a point to a rect (0 inside); vertical distance weighted so a point between
/// lines picks the nearer line first.
fn dist(p: (i32, i32), r: (i32, i32, u32, u32)) -> i64 {
    let dx = (r.0 - p.0).max(0).max(p.0 - (r.0 + r.2 as i32)) as i64;
    let dy = (r.1 - p.1).max(0).max(p.1 - (r.1 + r.3 as i32)) as i64;
    dx * dx + dy * dy * 4
}

impl Document {
    fn mupdf(&self) -> Option<&imp::Inner> {
        match &self.inner {
            Backend::Mupdf(b) => Some(b),
            Backend::Djvu(_) => None,
        }
    }

    fn mu_page(&self, page: usize) -> Result<&imp::Inner> {
        let b = self.mupdf().ok_or_else(|| Error::Render("not supported for this format".into()))?;
        if page >= b.page_count() {
            return Err(Error::PageOutOfRange(page));
        }
        Ok(b)
    }

    /// True for pages that are a fixed picture (PDF, CBZ, DjVu); false for reflowable books.
    pub fn is_fixed_layout(&self) -> bool {
        !self.is_reflowable()
    }

    /// Every word of `page` with its box, in reading order, in pixels of a plain render at
    /// `w` x `h`. Empty for formats without a text layer (comics, DjVu).
    pub fn words(&self, page: usize, w: u32, h: u32) -> Result<Vec<Word>> {
        if self.mupdf().is_none() {
            return Ok(Vec::new());
        }
        let b = self.mu_page(page)?;
        unsafe extern "C" fn cb(user: *mut c_void, text: *const c_char, x: c_int, y: c_int, w: c_int, h: c_int) {
            let v = &mut *(user as *mut Vec<Word>);
            v.push(Word { text: CStr::from_ptr(text).to_string_lossy().into_owned(), rect: rect_u((x, y, w, h)) });
        }
        let mut v: Vec<Word> = Vec::new();
        // SAFETY: the callback only pushes to the Vec passed as user data.
        let rc = unsafe { rr_words(b.raw(), page as c_int, w, h, cb, &mut v as *mut _ as *mut c_void) };
        if rc != 0 {
            return Err(Error::Render(b.last_error()));
        }
        Ok(v)
    }

    /// The word under (or, failing that, nothing near) the pixel (x, y).
    pub fn word_at(&self, page: usize, w: u32, h: u32, x: i32, y: i32) -> Result<Option<Word>> {
        Ok(self.words(page, w, h)?.into_iter().find(|wd| {
            let (rx, ry, rw, rh) = wd.rect;
            x >= rx && y >= ry && x < rx + rw as i32 && y < ry + rh as i32
        }))
    }

    /// The text between two touch points (from the word nearest `from` to the word nearest
    /// `to`, in reading order; either order of the points), and highlight boxes: one per text
    /// line.
    pub fn text_in(&self, page: usize, w: u32, h: u32, from: (i32, i32), to: (i32, i32)) -> Result<(String, Vec<(i32, i32, u32, u32)>)> {
        let words = self.words(page, w, h)?;
        if words.is_empty() {
            return Ok((String::new(), Vec::new()));
        }
        let nearest = |p: (i32, i32)| (0..words.len()).min_by_key(|&i| (dist(p, words[i].rect), i)).unwrap();
        let (mut a, mut b) = (nearest(from), nearest(to));
        if a > b {
            std::mem::swap(&mut a, &mut b);
        }
        let mut text = String::new();
        let mut rects: Vec<(i32, i32, u32, u32)> = Vec::new();
        let mut last: Option<(i32, i32, u32, u32)> = None;
        for wd in &words[a..=b] {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(&wd.text);
            // Same line when the vertical centres are within half a box height.
            let same = last.map_or(false, |l| {
                let c1 = l.1 + l.3 as i32 / 2;
                let c2 = wd.rect.1 + wd.rect.3 as i32 / 2;
                (c1 - c2).abs() * 2 < l.3.max(wd.rect.3) as i32
            });
            if same {
                let r = rects.last_mut().unwrap();
                *r = union(*r, wd.rect);
            } else {
                rects.push(wd.rect);
            }
            last = Some(wd.rect);
        }
        Ok((text, rects))
    }

    /// The links on `page`, rects in pixels of a plain render at `w` x `h`.
    pub fn links(&self, page: usize, w: u32, h: u32) -> Result<Vec<Link>> {
        if self.mupdf().is_none() {
            return Ok(Vec::new());
        }
        let b = self.mu_page(page)?;
        unsafe extern "C" fn cb(user: *mut c_void, x: c_int, y: c_int, w: c_int, h: c_int, uri: *const c_char, page: c_int, ty: f32) {
            let v = &mut *(user as *mut Vec<Link>);
            let target = if page >= 0 { LinkTarget::Page(page as usize) } else { LinkTarget::Uri(CStr::from_ptr(uri).to_string_lossy().into_owned()) };
            v.push(Link { rect: rect_u((x, y, w, h)), target, target_y: if page >= 0 && ty >= 0.0 { Some(ty) } else { None } });
        }
        let mut v: Vec<Link> = Vec::new();
        // SAFETY: the callback only pushes to the Vec passed as user data.
        let rc = unsafe { rr_links(b.raw(), page as c_int, w, h, cb, &mut v as *mut _ as *mut c_void) };
        if rc != 0 {
            return Err(Error::Render(b.last_error()));
        }
        Ok(v)
    }

    /// The text at the target of an internal link (a footnote body for a note reference),
    /// up to `max_chars` characters; empty for external links.
    pub fn link_text(&self, link: &Link, max_chars: usize) -> Result<String> {
        let LinkTarget::Page(page) = link.target else { return Ok(String::new()) };
        let b = self.mu_page(page)?;
        let mut buf = vec![0 as c_char; max_chars.min(8192) * 4 + 8];
        // SAFETY: buf is as long as it says.
        let n = unsafe { rr_text_from(b.raw(), page as c_int, link.target_y.unwrap_or(0.0), max_chars.min(8192) as c_int, buf.as_mut_ptr(), buf.len()) };
        if n < 0 {
            return Err(Error::Render(b.last_error()));
        }
        Ok(unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().into_owned())
    }

    /// Where the page has ink, as fractions of the page (left, top, right, bottom), measured
    /// on a small render with a little padding. A blank page, or DjVu, gives (0, 0, 1, 1).
    pub fn content_bbox(&self, page: usize) -> Result<(f32, f32, f32, f32)> {
        if self.mupdf().is_none() {
            return Ok((0.0, 0.0, 1.0, 1.0));
        }
        let b = self.mu_page(page)?;
        let mut o = [0f32; 4];
        // SAFETY: o holds four floats.
        if unsafe { rr_content_bbox(b.raw(), page as c_int, o.as_mut_ptr()) } != 0 {
            return Err(Error::Render(b.last_error()));
        }
        let pad = 0.006;
        Ok(((o[0] - pad).max(0.0), (o[1] - pad).max(0.0), (o[2] + pad).min(1.0), (o[3] + pad).min(1.0)))
    }

    /// Renders a page into exactly `w` x `h` with crop, zoom, fit, columns, tone curve and
    /// orientation from `view`. With `View::default()` it equals `render`.
    pub fn render_view(&self, page: usize, w: u32, h: u32, view: &View) -> Result<GreyImage> {
        let (rw, rh) = if view.landscape { (h, w) } else { (w, h) };
        let mut img = match self.mupdf() {
            Some(b) if page < b.page_count() && !(rw == 0 || rh == 0) => self.render_region_view(b, page, rw, rh, view)?,
            _ => self.render(page, rw, rh)?,
        };
        if view.gamma != 1.0 || view.contrast != 1.0 {
            apply_tone(&mut img.pixels, view.gamma, view.contrast);
        }
        if view.landscape {
            img = rotate_cw(&img);
        }
        Ok(img)
    }

    fn render_region_view(&self, b: &imp::Inner, page: usize, rw: u32, rh: u32, view: &View) -> Result<GreyImage> {
        let mut pb = [0f32; 4];
        // SAFETY: pb holds four floats.
        if unsafe { rr_page_bounds(b.raw(), page as c_int, pb.as_mut_ptr()) } != 0 {
            return Err(Error::Render(b.last_error()));
        }
        let (pw, ph) = ((pb[2] - pb[0]).max(1.0), (pb[3] - pb[1]).max(1.0));
        let (l, t, r, bt) = match view.crop {
            Crop::None => (0.0, 0.0, 1.0, 1.0),
            Crop::Auto => self.content_bbox(page)?,
            Crop::Manual { left, top, right, bottom } => (left, top, right, bottom),
        };
        let (l, t) = (l.clamp(0.0, 0.95), t.clamp(0.0, 0.95));
        let (r, bt) = (r.clamp(l + 0.05, 1.0), bt.clamp(t + 0.05, 1.0));
        let (mut x0, y0, mut x1, y1) = (pb[0] + l * pw, pb[1] + t * ph, pb[0] + r * pw, pb[1] + bt * ph);
        let mut fit = view.fit;
        if view.columns == 2 {
            let mid = (x0 + x1) / 2.0;
            if view.column == 0 {
                x1 = mid;
            } else {
                x0 = mid;
            }
            fit = Fit::Width;
        }
        let (sw, sh) = (x1 - x0, y1 - y0);
        let base = match fit {
            Fit::Page => (rw as f32 / sw).min(rh as f32 / sh),
            Fit::Width => rw as f32 / sw,
            Fit::Height => rh as f32 / sh,
        };
        let s = base * view.zoom.clamp(0.1, 32.0);
        let (zw, zh) = (sw * s, sh * s);
        let place = |size: f32, view_px: u32, pan: f32| -> f32 {
            let vp = view_px as f32;
            if size <= vp {
                ((vp - size) / 2.0).round()
            } else {
                (-pan.clamp(0.0, 1.0) * (size - vp)).round()
            }
        };
        let (px, py) = (place(zw, rw, view.pan.0), place(zh, rh, view.pan.1));
        let mut pixels = vec![255u8; rw as usize * rh as usize];
        // SAFETY: pixels holds rw*rh bytes, which the shim fills.
        let rc = unsafe { rr_render_region(b.raw(), page as c_int, x0, y0, x1, y1, s, px, py, rw, rh, pixels.as_mut_ptr()) };
        if rc != 0 {
            return Err(Error::Render(b.last_error()));
        }
        Ok(GreyImage { width: rw, height: rh, pixels })
    }
}

fn apply_tone(pixels: &mut [u8], gamma: f32, contrast: f32) {
    let mut lut = [0u8; 256];
    let inv = 1.0 / gamma.max(0.05);
    for (i, o) in lut.iter_mut().enumerate() {
        let v = ((i as f32 / 255.0 - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
        *o = (v.powf(inv) * 255.0 + 0.5) as u8;
    }
    for p in pixels {
        *p = lut[*p as usize];
    }
}

/// Rotates 90 degrees clockwise: the top of the source ends up on the right.
fn rotate_cw(src: &GreyImage) -> GreyImage {
    let (sw, sh) = (src.width as usize, src.height as usize);
    let mut out = vec![255u8; sw * sh];
    for y in 0..sh {
        for x in 0..sw {
            out[x * sh + (sh - 1 - y)] = src.pixels[y * sw + x];
        }
    }
    GreyImage { width: sh as u32, height: sw as u32, pixels: out }
}

// ---- PDF text reflow ----

struct Line {
    page: i32,
    block: i32,
    x0: f32,
    y0: f32,
    y1: f32,
    size: f32,
    bold: bool,
    text: String,
    ph: f32,
}

fn html_escape(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
}

fn is_page_number(t: &str) -> bool {
    let t = t.trim();
    t.len() <= 6 && !t.is_empty() && (t.chars().all(|c| c.is_ascii_digit()) || t.chars().all(|c| "ivxlcdmIVXLCDM".contains(c)))
}

fn terminal(t: &str) -> bool {
    matches!(t.trim_end().chars().last(), Some('.' | '?' | '!' | ':' | ';' | '"' | '\u{201d}' | '\u{2019}' | ')' | '\u{2026}'))
}

/// Simple XHTML from PDF text lines: paragraphs, headings by font size, running heads and
/// page numbers dropped. Images are not carried over.
fn build_html(lines: &[Line], title: &str) -> String {
    let pages = lines.iter().map(|l| l.page).max().map_or(0, |p| p + 1) as usize;
    // Body size: the font size most text is set in.
    let mut hist: std::collections::BTreeMap<i32, usize> = Default::default();
    for l in lines {
        *hist.entry((l.size * 2.0).round() as i32).or_default() += l.text.chars().count();
    }
    let body = hist.iter().max_by_key(|(_, n)| **n).map_or(10.0, |(k, _)| *k as f32 / 2.0).max(1.0);
    // Running heads and feet: text in the top/bottom band repeated on many pages.
    let band = |l: &Line| l.y1 < l.ph * 0.07 || l.y0 > l.ph * 0.93;
    let key = |l: &Line| l.text.chars().filter(|c| !c.is_ascii_digit()).collect::<String>().trim().to_string();
    let mut seen: std::collections::HashMap<String, std::collections::HashSet<i32>> = Default::default();
    for l in lines.iter().filter(|l| band(l)) {
        seen.entry(key(l)).or_default().insert(l.page);
    }
    let skip = |l: &Line| band(l) && (is_page_number(&l.text) || (pages >= 4 && seen.get(&key(l)).map_or(0, |s| s.len()) * 3 >= pages));
    // Left edge of each block, to spot indented first lines.
    let mut left: std::collections::HashMap<(i32, i32), f32> = Default::default();
    for l in lines {
        let e = left.entry((l.page, l.block)).or_insert(l.x0);
        *e = e.min(l.x0);
    }
    let level = |l: &Line| -> u8 {
        let n = l.text.chars().count();
        if l.size >= body * 1.5 {
            1
        } else if l.size >= body * 1.25 {
            2
        } else if l.size >= body * 1.1 && n < 90 || (l.bold && n < 50 && l.size >= body * 0.95) {
            3
        } else {
            0
        }
    };
    struct Para {
        level: u8,
        text: String,
    }
    let mut paras: Vec<Para> = Vec::new();
    let mut prev: Option<&Line> = None;
    for l in lines.iter().filter(|l| !skip(l)) {
        let lv = level(l);
        let text = l.text.trim();
        if text.is_empty() {
            continue;
        }
        let mut new_para = true;
        if let (Some(p), Some(cur)) = (prev, paras.last()) {
            let same_block = p.page == l.page && p.block == l.block;
            if lv == cur.level {
                if same_block {
                    let gap = l.y0 - p.y1;
                    let indent = l.x0 - left[&(l.page, l.block)];
                    new_para = lv == 0 && (gap > p.size * 0.6 || (indent > l.size * 0.8 && p.x0 - left[&(p.page, p.block)] <= l.size * 0.8));
                    if lv != 0 {
                        new_para = false;
                    }
                } else if lv == 0 {
                    // A block or page break inside a sentence continues the paragraph.
                    let starts_lower = text.chars().next().map_or(false, |c| c.is_lowercase());
                    new_para = !(starts_lower && !terminal(&cur.text));
                }
            }
        }
        if new_para {
            paras.push(Para { level: lv, text: text.to_string() });
        } else {
            let cur = paras.last_mut().unwrap();
            let hyph = cur.text.ends_with('-')
                && cur.text.chars().rev().nth(1).map_or(false, |c| c.is_alphabetic())
                && text.chars().next().map_or(false, |c| c.is_lowercase());
            if hyph {
                cur.text.pop();
            } else {
                cur.text.push(' ');
            }
            cur.text.push_str(text);
        }
        prev = Some(l);
    }
    let mut out = String::from("<!DOCTYPE html><html><head><meta charset=\"utf-8\"/><title>");
    html_escape(title, &mut out);
    out.push_str("</title></head><body>");
    for p in &paras {
        let tag = match p.level {
            1 => "h1",
            2 => "h2",
            3 => "h3",
            _ => "p",
        };
        out.push_str(&format!("<{tag}>"));
        html_escape(&p.text, &mut out);
        out.push_str(&format!("</{tag}>\n"));
    }
    out.push_str("</body></html>");
    out
}

impl Document {
    /// Opens a PDF as a reflowable book: its text is extracted (paragraphs rebuilt, headings
    /// by font size, running heads and page numbers dropped, hyphenated words joined; images
    /// are not kept) and laid out by MuPDF's HTML engine with `reflow`. Locations, relayout,
    /// TOC and search work as for an EPUB. Fails for files without a text layer.
    pub fn open_pdf_reflowed(path: &Path, reflow: &Reflow) -> Result<Document> {
        let src = imp::Inner::open(path, reflow)?;
        if src.is_reflowable() {
            return Err(Error::Open("not a fixed-layout document".into()));
        }
        unsafe extern "C" fn cb(user: *mut c_void, page: c_int, block: c_int, x0: f32, y0: f32, _x1: f32, y1: f32, size: f32, bold: c_int, text: *const c_char, _pw: f32, ph: f32) {
            let v = &mut *(user as *mut Vec<Line>);
            v.push(Line { page, block, x0, y0, y1, size, bold: bold != 0, text: CStr::from_ptr(text).to_string_lossy().into_owned(), ph });
        }
        let mut lines: Vec<Line> = Vec::new();
        // SAFETY: the callback only pushes to the Vec passed as user data.
        if unsafe { rr_pdf_lines(src.raw(), cb, &mut lines as *mut _ as *mut c_void) } != 0 {
            return Err(Error::Open(src.last_error()));
        }
        if lines.iter().map(|l| l.text.len()).sum::<usize>() < 20 {
            return Err(Error::Open("no text layer to reflow".into()));
        }
        let meta = src.meta();
        let title = meta.title.clone().unwrap_or_default();
        let html = build_html(&lines, &title);
        drop(src);
        let mut inner = imp::Inner::from_mem(html.as_bytes(), "html", meta)?;
        inner.relayout(reflow)?;
        Ok(Document { inner: Backend::Mupdf(inner) })
    }
}
