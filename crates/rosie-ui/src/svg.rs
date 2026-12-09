//! Runtime SVG rasterisation for app icons (resvg, no text, no fonts, no raster images).
//! Built-in UI icons do not use this; they are converted at build time (`icons`).

use crate::canvas::GreyImage;
use resvg::{tiny_skia, usvg};

/// Render `svg` (fit to a `px` x `px` square, centred, aspect kept) over white and reduce it
/// to 8-bit luminance. `None` for invalid SVG, `px == 0` or `px > 2048`.
pub fn render_grey(svg: &[u8], px: u32) -> Option<GreyImage> {
    if px == 0 || px > 2048 {
        return None;
    }
    let tree = usvg::Tree::from_data(svg, &usvg::Options::default()).ok()?;
    let sz = tree.size();
    if !(sz.width() > 0.0 && sz.height() > 0.0) {
        return None;
    }
    let s = px as f32 / sz.width().max(sz.height());
    let (ox, oy) = ((px as f32 - sz.width() * s) / 2.0, (px as f32 - sz.height() * s) / 2.0);
    let mut pm = tiny_skia::Pixmap::new(px, px)?;
    resvg::render(&tree, tiny_skia::Transform::from_row(s, 0.0, 0.0, s, ox, oy), &mut pm.as_mut());
    // Premultiplied RGBA -> demultiply, then over white.
    let mut rgba = pm.take();
    for p in rgba.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a > 0 && a < 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    Some(GreyImage::from_rgba(px, px, &rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(svg: &[u8]) {
        for px in [72u32, 144] {
            let g = render_grey(svg, px).expect("renders");
            assert_eq!((g.width, g.height, g.pixels.len()), (px, px, (px * px) as usize));
            assert!(g.pixels.iter().any(|&p| p < 80), "has dark pixels");
            assert!(g.pixels.iter().any(|&p| p > 200), "has light pixels");
        }
    }

    #[test]
    fn brand_svgs_render() {
        check(include_bytes!("../../../assets/icons/brand/rosie.svg"));
        check(include_bytes!("../../../assets/icons/brand/app-placeholder.svg"));
    }

    #[test]
    fn bad_input_is_none() {
        assert!(render_grey(b"not svg", 64).is_none());
        assert!(render_grey(include_bytes!("../../../assets/icons/brand/rosie.svg"), 0).is_none());
    }
}
