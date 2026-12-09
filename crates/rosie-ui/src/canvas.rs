//! An 8-bit grey drawing surface: rectangles, anti-aliased shapes (tiny-skia), ordered
//! dithering of images to the panel's 16 levels, and coverage-mask compositing for text.

use rosie_platform::{Frame, Rect};
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Stroke, Transform,
};

/// A grey image with continuous tones (not yet dithered).
#[derive(Clone, Debug)]
pub struct GreyImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl GreyImage {
    /// Luma (BT.601) of straight-alpha RGBA, composited over white.
    pub fn from_rgba(w: u32, h: u32, rgba: &[u8]) -> Self {
        let n = (w as usize) * (h as usize);
        let mut pixels = Vec::with_capacity(n);
        for p in rgba.chunks_exact(4).take(n) {
            let luma = (p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) as f32 / 1000.0;
            let a = p[3] as f32 / 255.0;
            pixels.push((luma * a + 255.0 * (1.0 - a)).round().clamp(0.0, 255.0) as u8);
        }
        pixels.resize(n, 255);
        GreyImage { width: w, height: h, pixels }
    }
}

/// Nearest of the panel's 16 levels (multiples of 17).
/// `old` covered by `grey` at coverage `a` (0..=255), rounded; full coverage gives `grey` exactly.
#[inline]
fn mix(old: i32, grey: i32, a: i32) -> u8 {
    ((old * (255 - a) + grey * a + 127) / 255) as u8
}

pub fn quantize16(v: u8) -> u8 {
    ((v as u32 + 8) / 17 * 17) as u8
}

const BAYER8: [[u8; 8]; 8] = [
    [0, 32, 8, 40, 2, 34, 10, 42],
    [48, 16, 56, 24, 50, 18, 58, 26],
    [12, 44, 4, 36, 14, 46, 6, 38],
    [60, 28, 52, 20, 62, 30, 54, 22],
    [3, 35, 11, 43, 1, 33, 9, 41],
    [51, 19, 59, 27, 49, 17, 57, 25],
    [15, 47, 7, 39, 13, 45, 5, 37],
    [63, 31, 55, 23, 61, 29, 53, 21],
];

/// Ordered (Bayer 8x8) dither of `v` to a multiple of 17 at pixel (x, y).
pub fn dither16(v: u8, x: u32, y: u32) -> u8 {
    let t = BAYER8[(y & 7) as usize][(x & 7) as usize] as u32; // 0..63
    // Position within the 17-wide step, 0..16 (scaled to 0..1088 to compare with t).
    let lo = v as u32 / 17;
    let rem = v as u32 % 17; // 0..16
    let up = rem * 64 > t * 17 + 8; // rem/17 > (t+0.5)/64
    ((lo + up as u32).min(15) * 17) as u8
}

pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    clip: Option<Rect>,
}

/// Taps (source index, weight) per destination index for a 1-D resample.
fn taps(src: u32, dst: u32, from: u32, to: u32) -> Vec<Vec<(usize, f32)>> {
    let scale = src as f32 / dst as f32;
    (from..to)
        .map(|d| {
            let a = d as f32 * scale;
            let b = a + scale;
            if scale >= 1.0 {
                let i0 = a.floor() as usize;
                let i1 = (b.ceil() as usize).min(src as usize);
                let mut v = Vec::new();
                let mut tot = 0.0;
                for i in i0..i1.max(i0 + 1) {
                    let w = (b.min(i as f32 + 1.0) - a.max(i as f32)).max(0.0);
                    let i = i.min(src as usize - 1);
                    v.push((i, w));
                    tot += w;
                }
                if tot <= 0.0 {
                    return vec![(i0.min(src as usize - 1), 1.0)];
                }
                v.iter_mut().for_each(|t| t.1 /= tot);
                v
            } else {
                let c = (a + b) * 0.5 - 0.5;
                let i = c.floor();
                let f = c - i;
                let hi = |k: f32| (k.max(0.0) as usize).min(src as usize - 1);
                vec![(hi(i), 1.0 - f), (hi(i + 1.0), f)]
            }
        })
        .collect()
}

fn corner_path(r: Rect, radius: f32) -> Option<Path> {
    let (x, y, w, h) = (r.x as f32, r.y as f32, r.w as f32, r.h as f32);
    rrect_path(x, y, w, h, radius)
}

fn rrect_path(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let r = radius.max(0.0).min(w / 2.0).min(h / 2.0);
    let k = r * (1.0 - 0.552_284_75);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - k, y, x + w, y + k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - k, x + w - k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + k, y + h, x, y + h - k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + k, x + k, y, x + r, y);
    pb.close();
    pb.finish()
}

impl Canvas {
    /// A white canvas.
    pub fn new(w: u32, h: u32) -> Self {
        Canvas { width: w, height: h, pixels: vec![255; (w as usize) * (h as usize)], clip: None }
    }

    pub fn frame(&self) -> Frame<'_> {
        Frame { width: self.width, height: self.height, pixels: &self.pixels }
    }

    /// Restrict all drawing to `r` (and the canvas); `None` removes the restriction.
    pub fn clip(&mut self, r: Option<Rect>) {
        self.clip = r;
    }

    pub fn get_clip(&self) -> Option<Rect> {
        self.clip
    }

    /// The drawable area: the canvas intersected with the clip.
    fn bounds(&self) -> Rect {
        let full = Rect::new(0, 0, self.width, self.height);
        match self.clip {
            Some(c) => full.intersect(&c),
            None => full,
        }
    }

    pub fn fill(&mut self, grey: u8) {
        let b = self.bounds();
        self.fill_rect(b, grey);
    }

    pub fn fill_rect(&mut self, r: Rect, grey: u8) {
        let r = r.intersect(&self.bounds());
        if r.is_empty() {
            return;
        }
        for y in r.y..r.bottom() {
            let o = y as usize * self.width as usize;
            self.pixels[o + r.x as usize..o + r.right() as usize].fill(grey);
        }
    }

    pub fn invert_rect(&mut self, r: Rect) {
        let r = r.intersect(&self.bounds());
        if r.is_empty() {
            return;
        }
        for y in r.y..r.bottom() {
            let o = y as usize * self.width as usize;
            for p in &mut self.pixels[o + r.x as usize..o + r.right() as usize] {
                *p = 255 - *p;
            }
        }
    }

    /// Render shapes into a small pixmap covering `bbox` (clipped), then composite the
    /// coverage with `grey`.
    fn paint(&mut self, bbox: (f32, f32, f32, f32), grey: u8, draw: impl FnOnce(&mut Pixmap, Transform)) {
        let (l, t, r, b) = bbox;
        if !(l.is_finite() && t.is_finite() && r.is_finite() && b.is_finite()) {
            return;
        }
        let lim = 1.0e6;
        let want = Rect::new(
            l.floor().clamp(-lim, lim) as i32 - 1,
            t.floor().clamp(-lim, lim) as i32 - 1,
            (r.ceil().clamp(-lim, lim) - l.floor().clamp(-lim, lim)) as u32 + 2,
            (b.ceil().clamp(-lim, lim) - t.floor().clamp(-lim, lim)) as u32 + 2,
        );
        let area = want.intersect(&self.bounds());
        if area.is_empty() {
            return;
        }
        let Some(mut pm) = Pixmap::new(area.w, area.h) else { return };
        draw(&mut pm, Transform::from_translate(-area.x as f32, -area.y as f32));
        let data = pm.data();
        for yy in 0..area.h as usize {
            let o = (area.y as usize + yy) * self.width as usize + area.x as usize;
            for xx in 0..area.w as usize {
                let a = data[(yy * area.w as usize + xx) * 4 + 3] as i32;
                if a != 0 {
                    let old = self.pixels[o + xx] as i32;
                    self.pixels[o + xx] = mix(old, grey as i32, a);
                }
            }
        }
    }

    fn paint_path(&mut self, path: &Path, grey: u8, stroke: Option<f32>) {
        let st = stroke.map(|w| Stroke { width: w, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() });
        self.paint_path_ex(path, grey, FillRule::Winding, st);
    }

    fn paint_path_ex(&mut self, path: &Path, grey: u8, rule: FillRule, stroke: Option<Stroke>) {
        let bb = path.bounds();
        let pad = stroke.as_ref().map_or(0.0, |s| s.width * s.miter_limit.max(1.0) / 2.0 + 1.0);
        let bbox = (bb.left() - pad, bb.top() - pad, bb.right() + pad, bb.bottom() + pad);
        self.paint(bbox, grey, |pm, ts| {
            let mut paint = Paint::default();
            paint.set_color(Color::BLACK);
            paint.anti_alias = true;
            match &stroke {
                None => pm.fill_path(path, &paint, rule, ts, None),
                Some(st) => pm.stroke_path(path, &paint, st, ts, None),
            }
        });
    }

    pub fn fill_rounded(&mut self, r: Rect, radius: f32, grey: u8) {
        if let Some(p) = corner_path(r, radius) {
            self.paint_path(&p, grey, None);
        }
    }

    /// Stroke drawn inside `r`.
    pub fn stroke_rounded(&mut self, r: Rect, radius: f32, width: f32, grey: u8) {
        let h = width / 2.0;
        let p = rrect_path(r.x as f32 + h, r.y as f32 + h, r.w as f32 - width, r.h as f32 - width, (radius - h).max(0.0));
        if let Some(p) = p {
            self.paint_path(&p, grey, Some(width));
        }
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, rad: f32, grey: u8) {
        if let Some(p) = PathBuilder::from_circle(cx, cy, rad) {
            self.paint_path(&p, grey, None);
        }
    }

    pub fn stroke_circle(&mut self, cx: f32, cy: f32, rad: f32, width: f32, grey: u8) {
        if let Some(p) = PathBuilder::from_circle(cx, cy, rad) {
            self.paint_path(&p, grey, Some(width));
        }
    }

    /// A line with round caps.
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, grey: u8) {
        let mut pb = PathBuilder::new();
        pb.move_to(x0, y0);
        pb.line_to(x1, y1);
        if let Some(p) = pb.finish() {
            self.paint_path(&p, grey, Some(width));
        } else {
            // Zero-length: a dot.
            self.fill_circle(x0, y0, width / 2.0, grey);
        }
    }

    pub fn fill_path(&mut self, path: &Path, grey: u8) {
        self.paint_path(path, grey, None);
    }

    /// Fill with the even-odd rule (`even_odd`) or non-zero winding.
    pub fn fill_path_rule(&mut self, path: &Path, even_odd: bool, grey: u8) {
        self.paint_path_ex(path, grey, if even_odd { FillRule::EvenOdd } else { FillRule::Winding }, None);
    }

    /// Stroke with the given caps and joins.
    pub fn stroke_path_styled(&mut self, path: &Path, width: f32, cap: LineCap, join: LineJoin, grey: u8) {
        let st = Stroke { width, line_cap: cap, line_join: join, ..Stroke::default() };
        self.paint_path_ex(path, grey, FillRule::Winding, Some(st));
    }

    /// Stroke with round caps and joins.
    pub fn stroke_path(&mut self, path: &Path, width: f32, grey: u8) {
        self.paint_path(path, grey, Some(width));
    }

    /// Scale `img` into `dst` (box filter down, bilinear up), dither to 16 levels.
    pub fn draw_image(&mut self, img: &GreyImage, dst: Rect) {
        self.image_impl(img, dst, None);
    }

    /// Like `draw_image`, with the corners rounded: pixels outside the rounded
    /// rectangle are left untouched.
    pub fn draw_image_rounded(&mut self, img: &GreyImage, dst: Rect, radius: f32) {
        self.image_impl(img, dst, Some(radius));
    }

    fn image_impl(&mut self, img: &GreyImage, dst: Rect, radius: Option<f32>) {
        if dst.is_empty() || img.width == 0 || img.height == 0 || img.pixels.len() < (img.width * img.height) as usize {
            return;
        }
        let vis = dst.intersect(&self.bounds());
        if vis.is_empty() {
            return;
        }
        let tx = taps(img.width, dst.w, (vis.x - dst.x) as u32, (vis.right() - dst.x) as u32);
        let ty = taps(img.height, dst.h, (vis.y - dst.y) as u32, (vis.bottom() - dst.y) as u32);
        // Coverage of the rounded corners, if any (pixmap of the visible part only).
        let mask = radius.filter(|r| *r > 0.0).and_then(|r| {
            let p = corner_path(dst, r)?;
            let mut pm = Pixmap::new(vis.w, vis.h)?;
            let mut paint = Paint::default();
            paint.set_color(Color::BLACK);
            paint.anti_alias = true;
            pm.fill_path(&p, &paint, FillRule::Winding, Transform::from_translate(-vis.x as f32, -vis.y as f32), None);
            Some(pm)
        });
        for (j, row) in ty.iter().enumerate() {
            let y = vis.y + j as i32;
            for (i, col) in tx.iter().enumerate() {
                let x = vis.x + i as i32;
                let mut acc = 0.0f32;
                for &(sy, wy) in row {
                    let base = sy * img.width as usize;
                    for &(sx, wx) in col {
                        acc += img.pixels[base + sx] as f32 * wy * wx;
                    }
                }
                let v = dither16(acc.round().clamp(0.0, 255.0) as u8, x as u32, y as u32);
                let idx = y as usize * self.width as usize + x as usize;
                match &mask {
                    None => self.pixels[idx] = v,
                    Some(pm) => {
                        let a = pm.data()[(j * vis.w as usize + i) * 4 + 3] as i32;
                        if a != 0 {
                            let old = self.pixels[idx] as i32;
                            self.pixels[idx] = mix(old, v as i32, a);
                        }
                    }
                }
            }
        }
    }

    /// Composite a coverage mask (`w * h`, 0..255) of colour `grey` with top-left at (x, y).
    pub fn blend_mask(&mut self, x: i32, y: i32, w: u32, h: u32, mask: &[u8], grey: u8) {
        if mask.len() < (w as usize) * (h as usize) {
            return;
        }
        let vis = Rect::new(x, y, w, h).intersect(&self.bounds());
        if vis.is_empty() {
            return;
        }
        for yy in vis.y..vis.bottom() {
            let mo = (yy - y) as usize * w as usize;
            let po = yy as usize * self.width as usize;
            for xx in vis.x..vis.right() {
                let a = mask[mo + (xx - x) as usize] as i32;
                if a != 0 {
                    let old = self.pixels[po + xx as usize] as i32;
                    self.pixels[po + xx as usize] = mix(old, grey as i32, a);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_clip_invert() {
        let mut c = Canvas::new(20, 20);
        c.fill_rect(Rect::new(2, 2, 5, 5), 0);
        assert_eq!(c.pixels[2 * 20 + 2], 0);
        assert_eq!(c.pixels[7 * 20 + 7], 255);
        c.clip(Some(Rect::new(0, 0, 10, 10)));
        c.fill_rect(Rect::new(5, 5, 100, 100), 100);
        assert_eq!(c.pixels[9 * 20 + 9], 100);
        assert_eq!(c.pixels[10 * 20 + 10], 255);
        c.clip(None);
        c.invert_rect(Rect::new(2, 2, 2, 2));
        assert_eq!(c.pixels[2 * 20 + 2], 255);
        c.invert_rect(Rect::new(-5, -5, 100, 100));
        c.fill(7);
        assert!(c.pixels.iter().all(|&p| p == 7));
    }

    #[test]
    fn rounded_area() {
        let mut c = Canvas::new(100, 100);
        c.fill_rounded(Rect::new(10, 10, 80, 60), 12.0, 0);
        let dark: f32 = c.pixels.iter().map(|&p| (255 - p as u32) as f32 / 255.0).sum();
        let expect = 80.0 * 60.0 - (4.0 - std::f32::consts::PI) * 144.0;
        assert!((dark - expect).abs() < 30.0, "{dark} vs {expect}");
        assert_eq!(c.pixels[10 * 100 + 10], 255); // corner outside
        assert!(c.pixels[40 * 100 + 50] < 3);
        c.clip(Some(Rect::new(0, 0, 50, 100)));
        c.fill_circle(60.0, 80.0, 10.0, 0);
        assert_eq!(c.pixels[80 * 100 + 60], 255);
    }

    #[test]
    fn dither_gradient() {
        let (w, h) = (256u32, 16u32);
        let mut img = GreyImage { width: w, height: h, pixels: vec![0; (w * h) as usize] };
        for y in 0..h {
            for x in 0..w {
                img.pixels[(y * w + x) as usize] = x as u8;
            }
        }
        let mut c = Canvas::new(w, h);
        c.draw_image(&img, Rect::new(0, 0, w, h));
        assert!(c.pixels.iter().all(|p| p % 17 == 0));
        let src: f64 = img.pixels.iter().map(|&p| p as f64).sum::<f64>() / img.pixels.len() as f64;
        let out: f64 = c.pixels.iter().map(|&p| p as f64).sum::<f64>() / c.pixels.len() as f64;
        assert!((src - out).abs() < 3.0, "{src} vs {out}");
        assert_eq!(quantize16(130), 136);
    }

    #[test]
    fn image_downscale_and_rounded() {
        let img = GreyImage::from_rgba(100, 100, &[128u8, 128, 128, 255].repeat(100 * 100));
        assert_eq!(img.pixels[0], 128);
        let mut c = Canvas::new(40, 40);
        c.draw_image(&img, Rect::new(5, 5, 20, 20));
        let m: f64 = (5..25).flat_map(|y| (5..25).map(move |x| (x, y))).map(|(x, y)| c.pixels[y * 40 + x] as f64).sum::<f64>() / 400.0;
        assert!((m - 128.0).abs() < 8.0);
        assert_eq!(c.pixels[0], 255);
        let mut c = Canvas::new(40, 40);
        c.draw_image_rounded(&img, Rect::new(5, 5, 30, 30), 10.0);
        assert_eq!(c.pixels[5 * 40 + 5], 255);
        assert!(c.pixels[20 * 40 + 20] < 255);
    }
}
