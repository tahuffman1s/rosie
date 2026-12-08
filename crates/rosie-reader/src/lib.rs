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
    /// Margins in points.
    pub margin: f32,
    /// Line height as a multiple of the font size (e.g. 1.4).
    pub line_spacing: f32,
    /// A TTF/OTF file for body text; `None` for MuPDF's built-in serif.
    pub font: Option<PathBuf>,
}

impl Default for Reflow {
    fn default() -> Self {
        Reflow {
            width: 825,
            height: 1200,
            dpi: 150,
            font_size: 11.0,
            margin: 18.0,
            line_spacing: 1.4,
            font: None,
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

/// An open book. Not `Send`: keep it on the thread that opened it.
pub struct Document {
    inner: imp::Inner,
}

impl Document {
    /// Opens EPUB, PDF, CBZ, FB2, MOBI (by content and extension) and lays it out
    /// with `reflow`.
    pub fn open(path: &Path, reflow: &Reflow) -> Result<Document> {
        Ok(Document { inner: imp::Inner::open(path, reflow)? })
    }

    /// True for EPUB, FB2, MOBI.
    pub fn is_reflowable(&self) -> bool {
        self.inner.is_reflowable()
    }

    /// Lays the book out again with new settings. Pages change; Locations don't.
    pub fn relayout(&mut self, reflow: &Reflow) -> Result<()> {
        self.inner.relayout(reflow)
    }

    pub fn page_count(&self) -> usize {
        self.inner.page_count()
    }

    /// Renders a page fit inside `width` x `height` (aspect kept, centered on white).
    /// Reflowable pages are laid out at exactly that size, so pass the Reflow size.
    pub fn render(&self, page: usize, width: u32, height: u32) -> Result<GreyImage> {
        self.inner.render(page, width, height)
    }

    pub fn toc(&self) -> Result<Vec<TocEntry>> {
        self.inner.toc()
    }

    /// The location of the start of `page`.
    pub fn location(&self, page: usize) -> Result<Location> {
        self.inner.location(page)
    }

    /// The page that contains `location` in the current layout.
    pub fn page_of(&self, location: &Location) -> Result<usize> {
        self.inner.page_of(location)
    }

    /// Case-insensitive text search from `from_page` onwards, up to `max_hits` pages.
    /// Rects are in pixels for a render at `width` x `height`.
    pub fn search(&self, query: &str, from_page: usize, max_hits: usize, width: u32, height: u32) -> Result<Vec<SearchHit>> {
        self.inner.search(query, from_page, max_hits, width, height)
    }

    /// Title and authors from the document's own metadata, if any.
    pub fn metadata(&self) -> (Option<String>, Option<String>) {
        self.inner.metadata()
    }
}

mod imp;
