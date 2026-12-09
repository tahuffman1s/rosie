//! DjVu backend: glue between `rosie_djvu` and the `Document` API. Fixed layout, so a
//! Location is chapter 0 with the page index as offset, as for PDF.

use crate::{Error, GreyImage, Location, Meta, Result, SearchHit, TocEntry};
use rosie_djvu::Djvu;
use std::path::Path;

pub struct Inner {
    doc: Djvu,
}

impl Inner {
    pub fn open(path: &Path) -> Result<Inner> {
        let doc = Djvu::open(path).map_err(|e| Error::Open(e.to_string()))?;
        Ok(Inner { doc })
    }

    pub fn is_reflowable(&self) -> bool {
        false
    }

    pub fn page_count(&self) -> usize {
        self.doc.page_count()
    }

    fn check(&self, page: usize) -> Result<()> {
        if page < self.page_count() {
            Ok(())
        } else {
            Err(Error::PageOutOfRange(page))
        }
    }

    /// Fit inside `width` x `height`, centered on white, exactly that size.
    pub fn render(&self, page: usize, width: u32, height: u32) -> Result<GreyImage> {
        self.check(page)?;
        let mut pixels = vec![255u8; width as usize * height as usize];
        if width == 0 || height == 0 {
            return Ok(GreyImage { width, height, pixels });
        }
        let g = self.doc.render(page, width, height).map_err(|e| Error::Render(e.to_string()))?;
        let (gw, gh) = (g.width as usize, g.height as usize);
        let (ox, oy) = ((width as usize - gw) / 2, (height as usize - gh) / 2);
        for y in 0..gh {
            let dst = (oy + y) * width as usize + ox;
            pixels[dst..dst + gw].copy_from_slice(&g.pixels[y * gw..(y + 1) * gw]);
        }
        Ok(GreyImage { width, height, pixels })
    }

    /// Outline entries that do not point at a page of this document are dropped.
    pub fn toc(&self) -> Result<Vec<TocEntry>> {
        Ok(self
            .doc
            .outline()
            .into_iter()
            .filter(|e| e.page.is_some())
            .map(|e| TocEntry { title: e.title.trim().to_string(), level: e.level, page: e.page })
            .collect())
    }

    pub fn location(&self, page: usize) -> Result<Location> {
        self.check(page)?;
        Ok(Location { chapter: 0, offset: page as f64 })
    }

    pub fn page_of(&self, loc: &Location) -> Result<usize> {
        let n = self.page_count();
        if n == 0 {
            return Err(Error::PageOutOfRange(0));
        }
        Ok((loc.offset.max(0.0) as usize).min(n - 1))
    }

    /// Case-insensitive substring search over the pages' text layers. Hits carry no boxes.
    pub fn search(&self, query: &str, from_page: usize, max_hits: usize, _width: u32, _height: u32) -> Result<Vec<SearchHit>> {
        let mut hits = Vec::new();
        if query.is_empty() {
            return Ok(hits);
        }
        let q = query.to_lowercase();
        for page in from_page..self.page_count() {
            if hits.len() >= max_hits {
                break;
            }
            if self.doc.page_text(page).is_some_and(|t| t.to_lowercase().contains(&q)) {
                hits.push(SearchHit { page, rects: Vec::new() });
            }
        }
        Ok(hits)
    }

    pub fn metadata(&self) -> (Option<String>, Option<String>) {
        self.doc.metadata()
    }

    pub fn meta(&self) -> Meta {
        let (title, author) = self.doc.metadata();
        let authors = author
            .map(|a| a.split(|c| c == ';' || c == '\n').flat_map(|p| p.split(" & ")).map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect())
            .unwrap_or_default();
        Meta { title, authors, ..Meta::default() }
    }
}

/// True for `.djvu`/`.djv` files and for files starting with "AT&TFORM".
pub fn is_djvu(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase());
    if matches!(ext.as_deref(), Some("djvu" | "djv")) {
        return true;
    }
    let mut head = [0u8; 8];
    std::fs::File::open(path).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head)).is_ok() && &head == b"AT&TFORM"
}
