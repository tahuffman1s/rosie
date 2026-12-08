//! Text layout and drawing with cosmic-text, using only the bundled fonts.

use crate::canvas::Canvas;
use crate::theme::{Family, TextStyle};
use cosmic_text::{
    fontdb, Attrs, Buffer, Family as CFamily, FontSystem, Metrics, Shaping, Style, SwashCache,
    SwashContent, Weight, Wrap,
};
use rosie_platform::Rect;
use std::sync::Arc;

macro_rules! font {
    ($n:literal) => {
        include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/fonts/", $n))
    };
}

const FONTS: [&[u8]; 8] = [
    font!("Inter-Regular.ttf"),
    font!("Inter-Medium.ttf"),
    font!("Inter-SemiBold.ttf"),
    font!("Inter-Bold.ttf"),
    font!("Literata-Regular.ttf"),
    font!("Literata-Italic.ttf"),
    font!("Literata-SemiBold.ttf"),
    font!("Literata-Bold.ttf"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

pub struct Text {
    fs: FontSystem,
    cache: SwashCache,
    buf: Buffer,
}

fn attrs(style: &TextStyle) -> Attrs<'static> {
    let name = match style.family {
        Family::Sans => "Inter",
        Family::Serif => "Literata",
    };
    Attrs::new()
        .family(CFamily::Name(name))
        .weight(Weight(style.weight))
        .style(if style.italic { Style::Italic } else { Style::Normal })
}

impl Default for Text {
    fn default() -> Self {
        Self::new()
    }
}

impl Text {
    pub fn new() -> Self {
        let sources = FONTS.iter().map(|b| fontdb::Source::Binary(Arc::new(*b)));
        let mut fs = FontSystem::new_with_fonts(sources);
        let buf = Buffer::new(&mut fs, Metrics::new(16.0, 20.0));
        Text { fs, cache: SwashCache::new(), buf }
    }

    /// Shape `s` with the given width; returns (lines, widest line, per-line end byte).
    fn shape(&mut self, s: &str, style: &TextStyle, max_width: Option<u32>) {
        let px = style.px();
        self.buf.set_metrics(Metrics::new(px, (px * style.line_height).max(1.0)));
        self.buf.set_wrap(if max_width.is_some() { Wrap::WordOrGlyph } else { Wrap::None });
        self.buf.set_size(max_width.map(|w| w as f32), None);
        self.buf.set_text(s, &attrs(style), Shaping::Advanced, None);
        self.buf.shape_until_scroll(&mut self.fs, false);
    }

    fn line_count(&self) -> usize {
        self.buf.layout_runs().count()
    }

    fn widest(&self) -> f32 {
        self.buf.layout_runs().map(|r| r.line_w).fold(0.0, f32::max)
    }

    /// Shape `s`, truncating with an ellipsis when it exceeds `max_lines`. Leaves the
    /// shaped result in the buffer.
    fn prepare(&mut self, s: &str, style: &TextStyle, max_width: Option<u32>, max_lines: Option<usize>) {
        self.shape(s, style, max_width);
        let Some(max) = max_lines.map(|m| m.max(1)) else { return };
        if self.line_count() <= max {
            return;
        }
        // Keep the text up to the end of the last allowed line, then trim by chars.
        let starts: Vec<usize> = std::iter::once(0).chain(s.match_indices('\n').map(|(i, _)| i + 1)).collect();
        let mut end = 0;
        for (n, run) in self.buf.layout_runs().enumerate() {
            if n >= max {
                break;
            }
            let base = starts.get(run.line_i).copied().unwrap_or(0);
            if let Some(e) = run.glyphs.iter().map(|g| g.end).max() {
                end = end.max(base + e);
            }
        }
        let kept: Vec<(usize, char)> = s[..end.min(s.len())].char_indices().collect();
        let build = |n: usize| -> String {
            let cut = kept.get(n).map_or(end.min(s.len()), |c| c.0);
            let mut t = s[..cut].trim_end().to_string();
            t.push('…');
            t
        };
        let (mut lo, mut hi) = (0usize, kept.len());
        // Largest n (chars kept) that still fits in `max` lines; n = 0 always accepted.
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            let t = build(mid);
            self.shape(&t, style, max_width);
            if self.line_count() <= max {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        let t = build(lo);
        self.shape(&t, style, max_width);
    }

    /// Size in px (ceil) of `s` laid out in `style`, wrapped to `max_width` (None: one
    /// line), at most `max_lines` lines; a cut text ends with an ellipsis.
    pub fn measure(&mut self, s: &str, style: &TextStyle, max_width: Option<u32>, max_lines: Option<usize>) -> (u32, u32) {
        self.prepare(s, style, max_width, max_lines);
        let lines = self.line_count().max(1);
        let h = (lines as f32 * style.px() * style.line_height).ceil() as u32;
        (self.widest().ceil() as u32, h)
    }

    /// Draw into `rect` (vertically from the top, horizontally per `align`), clipped to
    /// it. Returns the height used.
    pub fn draw(&mut self, c: &mut Canvas, s: &str, style: &TextStyle, rect: Rect, align: Align, max_lines: Option<usize>) -> u32 {
        if rect.is_empty() {
            return 0;
        }
        self.prepare(s, style, Some(rect.w), max_lines);
        let saved = c.get_clip();
        let clip = saved.map_or(rect, |o| o.intersect(&rect));
        c.clip(Some(clip));
        let mut lines = 0;
        let grey = style.color;
        let runs: Vec<_> = self.buf.layout_runs().map(|r| (r.line_y, r.line_w, r.glyphs.iter().map(|g| g.physical((0.0, 0.0), 1.0)).collect::<Vec<_>>())).collect();
        for (line_y, line_w, glyphs) in runs {
            lines += 1;
            let ox = match align {
                Align::Left => 0.0,
                Align::Center => ((rect.w as f32 - line_w) / 2.0).max(0.0),
                Align::Right => (rect.w as f32 - line_w).max(0.0),
            };
            let ox = ox.round() as i32;
            let oy = line_y.round() as i32;
            for g in glyphs {
                let Some(img) = self.cache.get_image(&mut self.fs, g.cache_key).as_ref() else { continue };
                let (w, h) = (img.placement.width, img.placement.height);
                if w == 0 || h == 0 {
                    continue;
                }
                let x = rect.x + ox + g.x + img.placement.left;
                let y = rect.y + oy + g.y - img.placement.top;
                match img.content {
                    SwashContent::Mask => c.blend_mask(x, y, w, h, &img.data, grey),
                    SwashContent::SubpixelMask => {
                        let m: Vec<u8> = img.data.chunks_exact(3).map(|p| ((p[0] as u32 + p[1] as u32 + p[2] as u32) / 3) as u8).collect();
                        c.blend_mask(x, y, w, h, &m, grey);
                    }
                    SwashContent::Color => {
                        // Coverage from luma-darkness and alpha of the colour glyph.
                        let m: Vec<u8> = img.data.chunks_exact(4).map(|p| {
                            let luma = (p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000;
                            ((255 - luma) * p[3] as u32 / 255) as u8
                        }).collect();
                        c.blend_mask(x, y, w, h, &m, grey);
                    }
                }
            }
        }
        c.clip(saved);
        (lines.max(1) as f32 * style.px() * style.line_height).ceil() as u32
    }

    /// Width of `s` on one line.
    pub fn width(&mut self, s: &str, style: &TextStyle) -> u32 {
        self.measure(s, style, None, None).0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::GreyImage;
    use crate::theme::*;

    const LONG: &str = "The quick brown fox jumps over the lazy dog while the curious reader turns another page of a very long book";

    #[test]
    fn measure_grows_and_wraps() {
        let mut t = Text::new();
        let a = t.width("Hello", &BODY);
        let b = t.width("Hello, world and more", &BODY);
        assert!(a > 20 && b > a);
        let (_, h1) = t.measure(LONG, &BODY, None, None);
        let (w2, h2) = t.measure(LONG, &BODY, Some(300), None);
        assert!(h2 > h1 && w2 <= 300, "{h1} {h2} {w2}");
        assert_ne!(t.width("Hello world", &BODY), t.width("Hello world", &BODY_SERIF));
    }

    #[test]
    fn max_lines_ellipsis() {
        let mut t = Text::new();
        let (_, h) = t.measure(LONG, &BODY, Some(300), Some(2));
        assert_eq!(h, (2.0f32 * BODY.px() * BODY.line_height).ceil() as u32);
        t.prepare(LONG, &BODY, Some(300), Some(2));
        assert_eq!(t.line_count(), 2);
        let last = t.buf.layout_runs().last().unwrap().text.to_string();
        assert!(last.ends_with('…'), "{last}");
        let (w, _) = t.measure(LONG, &BODY, Some(300), Some(1));
        assert!(w <= 300);
    }

    #[test]
    fn draw_inside_rect() {
        let mut t = Text::new();
        let mut c = Canvas::new(300, 200);
        let r = Rect::new(50, 40, 150, 60);
        let used = t.draw(&mut c, LONG, &BODY, r, Align::Left, None);
        assert!(used > 0);
        let mut dark = 0;
        for y in 0..200i32 {
            for x in 0..300i32 {
                if c.pixels[(y * 300 + x) as usize] < 200 {
                    dark += 1;
                    assert!(r.contains(x, y), "dark pixel outside at {x},{y}");
                }
            }
        }
        assert!(dark > 100);
    }

    #[test]
    fn write_sample_png() {
        let mut t = Text::new();
        let mut c = Canvas::new(825, 1200);
        c.fill(PAPER);
        let mut y = 30;
        let roles: [(&str, &TextStyle); 8] = [
            ("DISPLAY  Reading now", &DISPLAY),
            ("HEADLINE  The Left Hand of Darkness", &HEADLINE),
            ("TITLE  Library settings", &TITLE),
            ("BOOK_TITLE  A Wizard of Earthsea", &BOOK_TITLE),
            ("BODY  Interface text in Inter, regular weight.", &BODY),
            ("BODY_SERIF  Literata for descriptions and reading, set a little looser.", &BODY_SERIF),
            ("LABEL  Sync now", &LABEL),
            ("CAPTION  12 books, last synced today", &CAPTION),
        ];
        for (s, st) in roles {
            let h = t.draw(&mut c, s, st, Rect::new(40, y, 745, 80), Align::Left, Some(2));
            y += h as i32 + 14;
        }
        let h = t.draw(&mut c, LONG, &BODY_SERIF, Rect::new(40, y, 360, 200), Align::Left, Some(3));
        t.draw(&mut c, "Centered", &TITLE, Rect::new(420, y, 365, 40), Align::Center, None);
        t.draw(&mut c, "Right aligned", &TITLE, Rect::new(420, y + 50, 365, 40), Align::Right, None);
        y += h as i32 + 30;
        c.fill_rounded(Rect::new(40, y, 240, 64), RADIUS, INK);
        t.draw(&mut c, "Primary", &LABEL.color(PAPER), Rect::new(40, y + 20, 240, 30), Align::Center, None);
        c.fill_rounded(Rect::new(300, y, 240, 64), RADIUS, FILL);
        c.stroke_rounded(Rect::new(560, y, 225, 64), RADIUS, 2.0, INK);
        c.fill_circle(100.0, y as f32 + 140.0, 30.0, INK_2);
        c.stroke_circle(200.0, y as f32 + 140.0, 30.0, 3.0, INK);
        c.line(260.0, y as f32 + 110.0, 420.0, y as f32 + 170.0, 4.0, INK_3);
        c.line(260.0, y as f32 + 170.0, 420.0, y as f32 + 110.0, 1.0, INK);
        y += 200;
        let (w, h) = (256u32, 64u32);
        let mut img = GreyImage { width: w, height: h, pixels: vec![0; (w * h) as usize] };
        for yy in 0..h {
            for xx in 0..w {
                img.pixels[(yy * w + xx) as usize] = xx as u8;
            }
        }
        c.draw_image(&img, Rect::new(40, y, 512, 128));
        c.draw_image_rounded(&img, Rect::new(580, y, 205, 128), COVER_RADIUS * 3.0);
        c.line(40.0, 1190.0, 785.0, 1190.0, 1.0, LINE);

        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/B");
        std::fs::create_dir_all(&dir).unwrap();
        let f = std::fs::File::create(dir.join("ui-sample.png")).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(f), c.width, c.height);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&c.pixels).unwrap();
    }
}
