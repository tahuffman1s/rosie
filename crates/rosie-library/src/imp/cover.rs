//! Cover thumbnails: decode, grey, fit, save as PNG.

use crate::ThumbSizes;
use image::imageops::FilterType;
use std::path::{Path, PathBuf};

/// `cover.jpg` / `cover.png` in a book's directory (Calibre layout).
pub fn dir_cover(dir: &Path) -> Option<Vec<u8>> {
    for name in ["cover.jpg", "cover.jpeg", "cover.png"] {
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().to_ascii_lowercase() == name {
                    if let Ok(b) = std::fs::read(e.path()) {
                        return Some(b);
                    }
                }
            }
        }
    }
    None
}

pub fn thumb_paths(thumbs_dir: &Path, id: i64) -> (PathBuf, PathBuf) {
    (thumbs_dir.join(format!("{id}-grid.png")), thumbs_dir.join(format!("{id}-hero.png")))
}

/// Writes both thumbnails; `None` when the cover cannot be decoded or saved.
pub fn make_thumbs(bytes: &[u8], thumbs_dir: &Path, id: i64, sizes: ThumbSizes) -> Option<(PathBuf, PathBuf)> {
    let grey = image::load_from_memory(bytes).ok()?.to_luma8();
    let img = image::DynamicImage::ImageLuma8(grey);
    std::fs::create_dir_all(thumbs_dir).ok()?;
    let (grid, hero) = thumb_paths(thumbs_dir, id);
    for (p, (w, h)) in [(&grid, sizes.grid), (&hero, sizes.hero)] {
        let t = img.resize(w.max(1), h.max(1), FilterType::CatmullRom);
        image::DynamicImage::ImageLuma8(t.to_luma8()).save_with_format(p, image::ImageFormat::Png).ok()?;
    }
    Some((grid, hero))
}

pub fn remove_thumbs(thumbs_dir: &Path, id: i64) {
    let (a, b) = thumb_paths(thumbs_dir, id);
    let _ = std::fs::remove_file(a);
    let _ = std::fs::remove_file(b);
}
