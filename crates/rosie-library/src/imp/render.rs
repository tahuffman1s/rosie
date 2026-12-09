//! First-page covers through rosie-reader, for books without an embedded cover.

use crate::Format;
use rosie_reader::{Document, Reflow};
use std::path::Path;

/// The first page as PNG bytes. `None` for formats the UI draws a placeholder for
/// (TXT, HTML, RTF) and when the reader cannot open the file.
pub fn first_page(path: &Path, format: Format) -> Option<Vec<u8>> {
    if matches!(format, Format::Txt | Format::Html | Format::Rtf) {
        return None;
    }
    let reflow = Reflow::default();
    let doc = Document::open(path, &reflow).ok()?;
    if doc.page_count() == 0 {
        return None;
    }
    let img = doc.cover(reflow.width, reflow.height).ok()?;
    let grey = image::GrayImage::from_raw(img.width, img.height, img.pixels)?;
    let mut out = std::io::Cursor::new(Vec::new());
    grey.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}
