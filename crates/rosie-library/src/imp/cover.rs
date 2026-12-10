//! Cover thumbnails: decode, grey, fit, save as PNG.

use super::cio;
use crate::ThumbSizes;
use image::imageops::FilterType;
use image::GrayImage;
use std::path::{Path, PathBuf};

/// `cover.jpg` / `cover.png` in a book's directory (Calibre layout).
pub fn dir_cover(dir: &Path) -> Option<Vec<u8>> {
    // One pass over the folder for all three names, in this order of preference.
    let mut found: [Option<PathBuf>; 3] = [None, None, None];
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let n = e.file_name().to_string_lossy().to_ascii_lowercase();
        if let Some(i) = ["cover.jpg", "cover.jpeg", "cover.png"].iter().position(|k| *k == n) {
            found[i].get_or_insert_with(|| e.path());
        }
    }
    found.into_iter().flatten().find_map(|p| cio::read(&p).ok())
}

/// A cover image saved next to the book under the book's file name (`Title.epub` with
/// `Title.jpg`), as the eros Calibre plugin does when Calibre sends a book over USB.
pub fn sidecar_cover(book: &Path) -> Option<Vec<u8>> {
    ["jpg", "jpeg", "png"].iter().find_map(|ext| cio::read(&book.with_extension(ext)).ok())
}

/// The cover the wireless Calibre connection stored for a book: `<root>/.covers/<lpath>.jpg`.
pub fn wireless_cover(root: &Path, book: &Path) -> Option<Vec<u8>> {
    let rel = book.strip_prefix(root).ok()?;
    let mut name = root.join(".covers").join(rel).into_os_string();
    name.push(".jpg");
    cio::read(Path::new(&name)).ok()
}

pub fn thumb_paths(thumbs_dir: &Path, id: i64) -> (PathBuf, PathBuf) {
    (thumbs_dir.join(format!("{id}-grid.png")), thumbs_dir.join(format!("{id}-hero.png")))
}

/// Covers with more pixels than this are not decoded (the book gets a placeholder):
/// a 50 MP page would need 50 MB of memory on a 512 MB device.
const MAX_PIXELS: u64 = 50_000_000;

/// Decodes a cover straight to 8-bit grey. JPEG goes through zune-jpeg asking for luma
/// only (no colour conversion), the rest through `image`; both refuse huge images
/// before allocating.
pub fn decode_grey(bytes: &[u8]) -> Option<GrayImage> {
    if bytes.starts_with(&[0xFF, 0xD8]) {
        use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
        let opts = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::Luma);
        let mut d = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), opts);
        if d.decode_headers().is_ok() {
            let (w, h) = d.dimensions()?;
            if (w as u64) * (h as u64) > MAX_PIXELS {
                return None;
            }
            if let Ok(px) = d.decode() {
                if px.len() == w * h {
                    return GrayImage::from_raw(w as u32, h as u32, px);
                }
            }
        }
    }
    let reader = || image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok();
    let (w, h) = reader()?.into_dimensions().ok()?;
    if (w as u64) * (h as u64) > MAX_PIXELS {
        return None;
    }
    Some(reader()?.decode().ok()?.to_luma8())
}

/// The size `image`'s `resize` picks to fit (w, h) inside (nw, nh), keeping the aspect.
fn fit(w: u32, h: u32, nw: u32, nh: u32) -> (u32, u32) {
    let ratio = f64::min(nw as f64 / w as f64, nh as f64 / h as f64);
    let d = |x: u32| ((x as f64 * ratio).round() as u32).max(1);
    (d(w), d(h))
}

/// Area-averaging when shrinking (fast at any factor), a triangle filter when growing.
fn scale(img: &GrayImage, nw: u32, nh: u32) -> GrayImage {
    if (nw, nh) == img.dimensions() {
        img.clone()
    } else if nw <= img.width() && nh <= img.height() {
        image::imageops::thumbnail(img, nw, nh)
    } else {
        image::imageops::resize(img, nw, nh, FilterType::Triangle)
    }
}

fn save_png(img: &GrayImage, path: &Path) -> Option<()> {
    use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
    use image::ImageEncoder;
    let f = std::io::BufWriter::new(std::fs::File::create(path).ok()?);
    PngEncoder::new_with_quality(f, CompressionType::Fast, PngFilter::Adaptive)
        .write_image(img.as_raw(), img.width(), img.height(), image::ExtendedColorType::L8)
        .ok()
}

/// Writes both thumbnails; `None` when the cover cannot be decoded or saved.
pub fn make_thumbs(bytes: &[u8], thumbs_dir: &Path, id: i64, sizes: ThumbSizes) -> Option<(PathBuf, PathBuf)> {
    let grey = decode_grey(bytes)?;
    std::fs::create_dir_all(thumbs_dir).ok()?;
    let (grid, hero) = thumb_paths(thumbs_dir, id);
    let (w, h) = grey.dimensions();
    let (hw, hh) = fit(w, h, sizes.hero.0.max(1), sizes.hero.1.max(1));
    let (gw, gh) = fit(w, h, sizes.grid.0.max(1), sizes.grid.1.max(1));
    let big = scale(&grey, hw, hh);
    save_png(&big, &hero)?;
    // The grid one from the hero one when that is at least as big (much less to read), else
    // from the same decode (the cover is decoded once either way).
    let small = if hw >= gw && hh >= gh { scale(&big, gw, gh) } else { scale(&grey, gw, gh) };
    save_png(&small, &grid)?;
    Some((grid, hero))
}

pub fn remove_thumbs(thumbs_dir: &Path, id: i64) {
    let (a, b) = thumb_paths(thumbs_dir, id);
    let _ = std::fs::remove_file(a);
    let _ = std::fs::remove_file(b);
}
