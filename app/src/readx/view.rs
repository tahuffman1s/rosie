//! The fixed-layout view (PDF, comics, DjVu): saving it per book, the step sizes for
//! zoom and the reading-order "advance" that pans before it turns the page.
use rosie_reader::{Crop, Fit, View};

pub const ZOOMS: [f32; 8] = [1.0, 1.25, 1.5, 2.0, 2.5, 3.0, 4.0, 6.0];
/// The aspect (height / width) assumed for a page when working out how far a zoomed page
/// can be panned. The renderer clamps, so a wrong guess only costs a spare tap.
const PAGE_AR: f32 = 1.414;
/// How much of the screen a pan step moves.
const STEP: f32 = 0.85;

pub fn encode(v: &View) -> String {
    let fit = match v.fit {
        Fit::Page => "page",
        Fit::Width => "width",
        Fit::Height => "height",
    };
    let crop = match v.crop {
        Crop::None => "none".to_string(),
        Crop::Auto => "auto".to_string(),
        Crop::Manual { left, top, right, bottom } => format!("{left:.3},{top:.3},{right:.3},{bottom:.3}"),
    };
    format!("fit={fit};zoom={:.2};crop={crop};cols={};gamma={:.2};contrast={:.2};land={}", v.zoom, v.columns, v.gamma, v.contrast, v.landscape as u8)
}

pub fn decode(s: &str) -> View {
    let mut v = View::default();
    for kv in s.split(';') {
        let Some((k, val)) = kv.split_once('=') else { continue };
        match k {
            "fit" => {
                v.fit = match val {
                    "width" => Fit::Width,
                    "height" => Fit::Height,
                    _ => Fit::Page,
                }
            }
            "zoom" => v.zoom = val.parse().unwrap_or(1.0f32).clamp(1.0, 8.0),
            "crop" => {
                v.crop = match val {
                    "auto" => Crop::Auto,
                    "none" => Crop::None,
                    m => {
                        let n: Vec<f32> = m.split(',').filter_map(|x| x.parse().ok()).collect();
                        if n.len() == 4 { Crop::Manual { left: n[0], top: n[1], right: n[2], bottom: n[3] } } else { Crop::None }
                    }
                }
            }
            "cols" => v.columns = if val == "2" { 2 } else { 1 },
            "gamma" => v.gamma = val.parse().unwrap_or(1.0f32).clamp(0.5, 2.5),
            "contrast" => v.contrast = val.parse().unwrap_or(1.0f32).clamp(0.5, 2.5),
            "land" => v.landscape = val == "1",
            _ => {}
        }
    }
    v
}

/// The zoom one step up or down the ladder.
pub fn zoom_step(z: f32, dir: i32) -> f32 {
    let i = ZOOMS.iter().position(|&x| x >= z - 0.01).unwrap_or(0) as i32;
    let next = if (ZOOMS[i as usize] - z).abs() < 0.01 { i + dir } else if dir > 0 { i } else { i - 1 };
    ZOOMS[next.clamp(0, ZOOMS.len() as i32 - 1) as usize]
}

/// Margin sides of a manual crop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Top,
    Right,
    Bottom,
}

impl Side {
    pub const ALL: [Side; 4] = [Side::Left, Side::Top, Side::Right, Side::Bottom];
    pub fn name(self) -> &'static str {
        match self {
            Side::Left => "Left",
            Side::Top => "Top",
            Side::Right => "Right",
            Side::Bottom => "Bottom",
        }
    }
}

/// Margins as percentages (cut from each side) of a crop.
pub fn margins(c: &Crop) -> [u32; 4] {
    match *c {
        Crop::Manual { left, top, right, bottom } => [(left * 100.0).round() as u32, (top * 100.0).round() as u32, ((1.0 - right) * 100.0).round() as u32, ((1.0 - bottom) * 100.0).round() as u32],
        _ => [0; 4],
    }
}

pub fn manual(m: [u32; 4]) -> Crop {
    let f = |v: u32| v as f32 / 100.0;
    Crop::Manual { left: f(m[0]), top: f(m[1]), right: 1.0 - f(m[2]), bottom: 1.0 - f(m[3]) }
}

/// How far the page can be panned on a screen of `w` x `h`, in pixels (x, y; 0 = fits).
/// `bbox` is the content box of the page when the crop is automatic.
pub fn scroll_range(v: &View, w: u32, h: u32, bbox: (f32, f32, f32, f32)) -> (f32, f32) {
    let (l, t, r, b) = match v.crop {
        Crop::None => (0.0, 0.0, 1.0, 1.0),
        Crop::Auto => bbox,
        Crop::Manual { left, top, right, bottom } => (left, top, right, bottom),
    };
    let (mut sw, sh) = ((r - l).max(0.05) * (1.0 / PAGE_AR), (b - t).max(0.05));
    let mut fit = v.fit;
    if v.columns == 2 {
        sw /= 2.0;
        fit = Fit::Width;
    }
    let (w, h) = if v.landscape { (h as f32, w as f32) } else { (w as f32, h as f32) };
    let base = match fit {
        Fit::Page => (w / sw).min(h / sh),
        Fit::Width => w / sw,
        Fit::Height => h / sh,
    };
    let s = base * v.zoom;
    (((sw * s) - w).max(0.0), ((sh * s) - h).max(0.0))
}

/// What a page key does in a fixed-layout book.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The view panned (or changed column): same page.
    Panned,
    /// Turn to the next or previous page; the view starts at its first or last part.
    Page(i32),
}

/// Moves the view one step in reading order (columns, then left to right, then top to
/// bottom). Updates `v`.
pub fn advance(v: &mut View, dir: i32, w: u32, h: u32, bbox: (f32, f32, f32, f32)) -> Step {
    let (sx, sy) = scroll_range(v, w, h, bbox);
    let (vw, vh) = if v.landscape { (h as f32, w as f32) } else { (w as f32, h as f32) };
    let step = |range: f32, vp: f32| if range > 1.0 { (STEP * vp / range).min(1.0) } else { 1.0 };
    let (dx, dy) = (step(sx, vw), step(sy, vh));
    const EPS: f32 = 0.001;
    if dir > 0 {
        if sx > 1.0 && v.pan.0 < 1.0 - EPS {
            v.pan.0 = (v.pan.0 + dx).min(1.0);
            return Step::Panned;
        }
        if sy > 1.0 && v.pan.1 < 1.0 - EPS {
            v.pan = (0.0, (v.pan.1 + dy).min(1.0));
            return Step::Panned;
        }
        if v.columns == 2 && v.column == 0 {
            v.column = 1;
            v.pan = (0.0, 0.0);
            return Step::Panned;
        }
        v.pan = (0.0, 0.0);
        v.column = 0;
        Step::Page(1)
    } else {
        if sx > 1.0 && v.pan.0 > EPS {
            v.pan.0 = (v.pan.0 - dx).max(0.0);
            return Step::Panned;
        }
        if sy > 1.0 && v.pan.1 > EPS {
            v.pan = (if sx > 1.0 { 1.0 } else { 0.0 }, (v.pan.1 - dy).max(0.0));
            return Step::Panned;
        }
        if v.columns == 2 && v.column == 1 {
            v.column = 0;
            v.pan = (if sx > 1.0 { 1.0 } else { 0.0 }, if sy > 1.0 { 1.0 } else { 0.0 });
            return Step::Panned;
        }
        // The end of the previous page.
        v.pan = (1.0, 1.0);
        v.column = if v.columns == 2 { 1 } else { 0 };
        Step::Page(-1)
    }
}

/// A vertical (or horizontal) swipe pans without leaving the page. `false` at the edge or
/// when the page fits.
pub fn pan_by(v: &mut View, dx: i32, dy: i32, w: u32, h: u32, bbox: (f32, f32, f32, f32)) -> bool {
    let (sx, sy) = scroll_range(v, w, h, bbox);
    let (vw, vh) = if v.landscape { (h as f32, w as f32) } else { (w as f32, h as f32) };
    let before = v.pan;
    if sx > 1.0 && dx != 0 {
        v.pan.0 = (v.pan.0 + dx as f32 * STEP * vw / sx).clamp(0.0, 1.0);
    }
    if sy > 1.0 && dy != 0 {
        v.pan.1 = (v.pan.1 + dy as f32 * STEP * vh / sy).clamp(0.0, 1.0);
    }
    v.pan != before
}

/// True when the view differs from the plain page (so word boxes from a plain render do
/// not line up with the picture).
pub fn is_plain(v: &View) -> bool {
    v.zoom == 1.0 && v.crop == Crop::None && v.columns == 1 && !v.landscape && v.fit == Fit::Page
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_and_loaded() {
        let v = View { fit: Fit::Width, zoom: 2.0, crop: Crop::Manual { left: 0.1, top: 0.05, right: 0.9, bottom: 0.95 }, columns: 2, gamma: 1.2, contrast: 1.4, landscape: true, ..View::default() };
        let w = decode(&encode(&v));
        assert_eq!(w.fit, Fit::Width);
        assert_eq!(w.columns, 2);
        assert!(w.landscape);
        assert_eq!(margins(&w.crop), [10, 5, 10, 5]);
        assert_eq!(decode("garbage"), View::default());
        assert_eq!(manual([10, 5, 10, 5]), v.crop);
    }

    #[test]
    fn zoom_ladder() {
        assert_eq!(zoom_step(1.0, 1), 1.25);
        assert_eq!(zoom_step(1.0, -1), 1.0);
        assert_eq!(zoom_step(2.0, -1), 1.5);
        assert_eq!(zoom_step(6.0, 1), 6.0);
        assert_eq!(zoom_step(1.1, 1), 1.25);
        assert_eq!(zoom_step(1.1, -1), 1.0);
    }

    #[test]
    fn advance_pans_then_turns() {
        let bb = (0.0, 0.0, 1.0, 1.0);
        let mut v = View::default();
        // Fits: straight to the next page.
        assert_eq!(advance(&mut v, 1, 825, 1200, bb), Step::Page(1));
        v.zoom = 2.0;
        let mut n = 0;
        while advance(&mut v, 1, 825, 1200, bb) == Step::Panned {
            n += 1;
            assert!(n < 30);
        }
        assert!(n >= 3, "{n} pan steps at 2x");
        assert_eq!(v.pan, (0.0, 0.0), "the next page starts at the top left");
        // Backwards from the start of a page lands on the end of the previous one.
        assert_eq!(advance(&mut v, -1, 825, 1200, bb), Step::Page(-1));
        assert_eq!(v.pan, (1.0, 1.0));
        assert_eq!(advance(&mut v, -1, 825, 1200, bb), Step::Panned);
    }

    #[test]
    fn two_columns_go_left_then_right() {
        let bb = (0.0, 0.0, 1.0, 1.0);
        let mut v = View { columns: 2, ..View::default() };
        let mut seen = vec![];
        loop {
            let s = advance(&mut v, 1, 825, 1200, bb);
            if s != Step::Panned {
                break;
            }
            seen.push(v.column);
        }
        assert!(seen.contains(&0) && seen.contains(&1));
        let first1 = seen.iter().position(|&c| c == 1).unwrap();
        assert!(seen[..first1].iter().all(|&c| c == 0), "the whole left column comes first: {seen:?}");
        assert!(pan_by(&mut View { columns: 2, ..View::default() }, 0, 1, 825, 1200, bb));
    }
}
