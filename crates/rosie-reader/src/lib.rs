//! Opening and rendering books with MuPDF. See docs/DESIGN.md section 6. Owned by
//! workstream C. The public items below are the contract the UI uses.

use std::path::{Path, PathBuf};

/// Layout settings for reflowable formats (EPUB, FB2, MOBI). Ignored for PDF and CBZ.
#[derive(Clone, Debug, PartialEq)]
pub struct Reflow {
    /// Page size in pixels (the screen area the page is drawn into).
    pub width: u32,
    pub height: u32,
    /// Screen density, used to turn points into pixels (the device: 150).
    pub dpi: u32,
    /// Body font size in points.
    pub font_size: f32,
    /// Left and right margins in points (also top and bottom unless `margin_v` is set).
    pub margin: f32,
    /// Top and bottom margins in points; `None`: same as `margin`.
    pub margin_v: Option<f32>,
    /// Line height as a multiple of the font size (e.g. 1.4).
    pub line_spacing: f32,
    /// A TTF/OTF file for body text; `None` for MuPDF's built-in serif.
    pub font: Option<PathBuf>,
    /// Bold, italic and bold-italic files of the same family; `None`: MuPDF picks or
    /// synthesizes the style from the built-in fonts.
    pub font_bold: Option<PathBuf>,
    pub font_italic: Option<PathBuf>,
    pub font_bold_italic: Option<PathBuf>,
    /// Sets everything in the bold face (heavier reading text).
    pub bold: bool,
    /// Justified text (MuPDF's default) or ragged right.
    pub justify: bool,
    /// Soft hyphens inside long words (English patterns; MuPDF has no `hyphens: auto`).
    pub hyphenate: bool,
}

impl Default for Reflow {
    fn default() -> Self {
        Reflow {
            width: 825,
            height: 1200,
            dpi: 150,
            font_size: 11.0,
            margin: 18.0,
            margin_v: None,
            line_spacing: 1.4,
            font: None,
            font_bold: None,
            font_italic: None,
            font_bold_italic: None,
            bold: false,
            justify: true,
            hyphenate: false,
        }
    }
}

/// A position in a book that survives relayout (font size, margins changes).
/// Serialize with `to_string`, parse with `str::parse`.
#[derive(Clone, Debug, PartialEq)]
pub struct Location {
    /// Chapter (EPUB spine item / MuPDF chapter); 0 for fixed-layout formats.
    pub chapter: u32,
    /// For reflowable: fraction 0..1 through the chapter. For fixed layout: page index.
    pub offset: f64,
}

impl std::fmt::Display for Location {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.chapter, self.offset)
    }
}

impl std::str::FromStr for Location {
    type Err = Error;
    fn from_str(s: &str) -> Result<Location> {
        let (c, o) = s.split_once(':').ok_or_else(|| Error::Parse(s.to_string()))?;
        Ok(Location {
            chapter: c.parse().map_err(|_| Error::Parse(s.to_string()))?,
            offset: o.parse().map_err(|_| Error::Parse(s.to_string()))?,
        })
    }
}

/// An 8-bit grey image, row-major, `stride == width`.
#[derive(Clone, Debug)]
pub struct GreyImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TocEntry {
    pub title: String,
    /// Nesting level, 0 for top.
    pub level: u32,
    /// Page in the current layout, if it resolves.
    pub page: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SearchHit {
    pub page: usize,
    /// Hit boxes in page pixels (x, y, w, h) at the current render size.
    pub rects: Vec<(i32, i32, u32, u32)>,
}

#[derive(Debug)]
pub enum Error {
    Open(String),
    Render(String),
    Parse(String),
    PageOutOfRange(usize),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Open(e) => write!(f, "open: {e}"),
            Error::Render(e) => write!(f, "render: {e}"),
            Error::Parse(e) => write!(f, "bad location: {e}"),
            Error::PageOutOfRange(p) => write!(f, "no page {p}"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// Book metadata from the file itself. Every field is optional or empty when absent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meta {
    pub title: Option<String>,
    pub authors: Vec<String>,
    /// BCP 47 / ISO 639 code as stored in the file (MOBI, FB2-less formats may lack it).
    pub language: Option<String>,
    pub publisher: Option<String>,
    pub description: Option<String>,
}

/// File extensions (lowercase, no dot) `Document::open` accepts. Content sniffing
/// covers misnamed files as well.
pub fn supported_extensions() -> &'static [&'static str] {
    &[
        "epub", "pdf", "cbz", "cbr", "mobi", "azw", "azw3", "prc", "fb2", "fbz", "txt", "html", "htm", "xhtml", "docx", "odt", "rtf", "djvu", "djv",
    ]
}

/// The engine behind a `Document`. A second backend (DjVu, from the `rosie-djvu` crate)
/// slots in here: add a variant, then one arm per method in `impl Document` below.
/// Everything the UI sees stays in `Document`.
enum Backend {
    Mupdf(imp::Inner),
    Djvu(djvu::Inner),
}

/// An open book. Not `Send`: keep it on the thread that opened it.
pub struct Document {
    inner: Backend,
}

macro_rules! backend {
    ($self:expr, $b:ident => $e:expr) => {
        match &$self.inner {
            Backend::Mupdf($b) => $e,
            Backend::Djvu($b) => $e,
        }
    };
}

impl Document {
    /// Opens EPUB, PDF, CBZ, CBR, MOBI/AZW/AZW3, FB2/FBZ, TXT, HTML/XHTML, DOCX and RTF
    /// and lays it out with `reflow`. The handler is chosen by extension, then by
    /// sniffing the content.
    pub fn open(path: &Path, reflow: &Reflow) -> Result<Document> {
        if djvu::is_djvu(path) {
            return Ok(Document { inner: Backend::Djvu(djvu::Inner::open(path)?) });
        }
        Ok(Document { inner: Backend::Mupdf(imp::Inner::open(path, reflow)?) })
    }

    /// The first page drawn to fit `width` x `height` (`cover` of a fully opened book), for
    /// thumbnails, reading no more of the book than that page needs: a reflowable book lays
    /// out its first chapter only (`open` counts every chapter, which reads the whole file).
    /// A blank first page (FB2 starts with one) takes the general path.
    pub fn first_page(path: &Path, reflow: &Reflow, width: u32, height: u32) -> Result<GreyImage> {
        if !djvu::is_djvu(path) {
            let mut inner = imp::Inner::open_lazy(path, reflow)?;
            if !inner.is_reflowable() {
                return Document { inner: Backend::Mupdf(inner) }.cover(width, height);
            }
            inner.first_page_only();
            let p = inner.focus(&Location { chapter: 0, offset: 0.0 })?;
            let doc = Document { inner: Backend::Mupdf(inner) };
            if doc.page_count() > 0 {
                let img = doc.render(p, width, height)?;
                if img.pixels.iter().any(|&p| p < 250) {
                    return Ok(img);
                }
            }
        }
        Document::open(path, reflow)?.cover(width, height)
    }

    /// True for everything except PDF and comics (EPUB, FB2, MOBI, TXT, HTML, DOCX, RTF).
    pub fn is_reflowable(&self) -> bool {
        backend!(self, b => b.is_reflowable())
    }

    /// Lays the book out again with new settings, every page counted now. Pages change;
    /// Locations don't.
    pub fn relayout(&mut self, reflow: &Reflow) -> Result<()> {
        match &mut self.inner {
            Backend::Mupdf(b) => b.relayout(reflow),
            Backend::Djvu(_) => Ok(()),
        }
    }

    /// Opens a book for reading at `at` (None: the start) and returns it with the page to show.
    /// Unlike `open`, only the chapter at `at` is laid out: the other chapters' page counts are
    /// estimated (or come from the page-count cache) and counted on a background thread; call
    /// `refine` until `pending` is false. Use `settle` before showing a page.
    pub fn open_at(path: &Path, reflow: &Reflow, at: Option<&Location>) -> Result<(Document, usize)> {
        if djvu::is_djvu(path) {
            let d = Document { inner: Backend::Djvu(djvu::Inner::open(path)?) };
            let p = at.and_then(|l| d.page_of(l).ok()).unwrap_or(0);
            return Ok((d, p));
        }
        let mut inner = imp::Inner::open_lazy(path, reflow)?;
        let p = inner.focus(at.unwrap_or(&Location { chapter: 0, offset: 0.0 }))?;
        Ok((Document { inner: Backend::Mupdf(inner) }, p))
    }

    /// Lays the book out again with new settings and returns the page that holds `at`. Like
    /// `open_at`, only that chapter is laid out now.
    pub fn relayout_at(&mut self, reflow: &Reflow, at: &Location) -> Result<usize> {
        match &mut self.inner {
            Backend::Mupdf(b) => {
                b.layout(reflow)?;
                b.focus(at)
            }
            Backend::Djvu(b) => b.page_of(at),
        }
    }

    /// The page to show for `page`: lays its chapter out and clamps the number into it (a
    /// chapter's page count may have been an estimate). `jump`: not a page turn but a jump
    /// (contents, link, search); the pages around it then keep their numbers.
    pub fn settle(&mut self, page: usize, jump: bool) -> usize {
        match &mut self.inner {
            Backend::Mupdf(b) => b.settle(page, jump),
            Backend::Djvu(b) => page.min(b.page_count().saturating_sub(1)),
        }
    }

    /// True while page counts are still being worked out in the background (`open_at`,
    /// `relayout_at`).
    pub fn pending(&self) -> bool {
        match &self.inner {
            Backend::Mupdf(b) => b.pending(),
            Backend::Djvu(_) => false,
        }
    }

    /// Takes in the background page counts once all are done. `Some(new)`: the page numbers
    /// changed, and `page` (in the old numbering) is page `new` now. Also refresh `toc`.
    pub fn refine(&mut self, page: usize) -> Option<usize> {
        match &mut self.inner {
            Backend::Mupdf(b) => b.refine(page),
            Backend::Djvu(_) => None,
        }
    }

    pub fn page_count(&self) -> usize {
        backend!(self, b => b.page_count())
    }

    /// Changes whenever the page numbers change (a relayout, background counts taken in, a
    /// renumbering in `settle`): page numbers kept from before, a page rendered ahead or the
    /// contents' pages, are stale then.
    pub fn numbering(&self) -> u32 {
        match &self.inner {
            Backend::Mupdf(b) => b.numbering(),
            Backend::Djvu(_) => 0,
        }
    }

    /// Renders a page fit inside `width` x `height` (aspect kept, centered on white).
    /// Reflowable pages are laid out at exactly that size, so pass the Reflow size.
    pub fn render(&self, page: usize, width: u32, height: u32) -> Result<GreyImage> {
        backend!(self, b => b.render(page, width, height))
    }

    /// The cover: the first page rendered to fit inside `width` x `height`. If that page
    /// is blank (FB2 starts with an empty page), the first of the next two with ink.
    pub fn cover(&self, width: u32, height: u32) -> Result<GreyImage> {
        let first = self.render(0, width, height)?;
        if first.pixels.iter().any(|&p| p < 250) {
            return Ok(first);
        }
        for page in 1..self.page_count().min(3) {
            let img = self.render(page, width, height)?;
            if img.pixels.iter().any(|&p| p < 250) {
                return Ok(img);
            }
        }
        Ok(first)
    }

    pub fn toc(&self) -> Result<Vec<TocEntry>> {
        backend!(self, b => b.toc())
    }

    /// The location of the start of `page`.
    pub fn location(&self, page: usize) -> Result<Location> {
        backend!(self, b => b.location(page))
    }

    /// The page that contains `location` in the current layout.
    pub fn page_of(&self, location: &Location) -> Result<usize> {
        backend!(self, b => b.page_of(location))
    }

    /// Case-insensitive text search from `from_page` onwards, up to `max_hits` pages.
    /// Rects are in pixels for a render at `width` x `height`.
    pub fn search(&self, query: &str, from_page: usize, max_hits: usize, width: u32, height: u32) -> Result<Vec<SearchHit>> {
        backend!(self, b => b.search(query, from_page, max_hits, width, height))
    }

    /// Title and authors from the document's own metadata, if any.
    pub fn metadata(&self) -> (Option<String>, Option<String>) {
        backend!(self, b => b.metadata())
    }

    /// All the metadata the file carries.
    pub fn meta(&self) -> Meta {
        backend!(self, b => b.meta())
    }
}

mod css;
mod pagecache;
pub use pagecache::set_page_cache_dir;
mod djvu;
mod imp;
mod view;
pub use view::{Crop, Fit, Link, LinkTarget, View, Word};
mod kf8;
mod odt;
mod zipw;
mod mobi;
mod rtf;
