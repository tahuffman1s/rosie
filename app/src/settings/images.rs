//! Boot logo and sleep image: pick a file, preview it as the panel will show it, save
//! it to the boot-assets folder (format: docs/boot-assets.md).
use super::parts::*;
use super::{Msg as SMsg, Page, E};
use crate::app::{App, Msg as AppMsg, Screen};
use rosie_platform::{Paths, Platform, Rect};
use rosie_ui::canvas::{Canvas, GreyImage};
use rosie_ui::icons::Icon;
use rosie_ui::refresh::Change;
use rosie_ui::theme::*;
use rosie_ui::widget::*;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// The boot asset size: portrait, like the rest of Rosie.
pub const W: u32 = 825;
pub const H: u32 = 1200;

const PER_PAGE: usize = 7;
const EXTS: [&str; 6] = ["png", "jpg", "jpeg", "gif", "webp", "bmp"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Logo,
    Sleep,
}

impl Kind {
    /// When the change shows, said after "Saved" / "reset". eros copies `logo.gray` into
    /// the misc partition during start-up, so the boot stage sees it one start later.
    pub fn when(self) -> &'static str {
        match self {
            Kind::Logo => " It shows from the second start-up after this one.",
            Kind::Sleep => "",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Kind::Logo => "Boot logo",
            Kind::Sleep => "Sleep image",
        }
    }
    pub fn png(self) -> &'static str {
        match self {
            Kind::Logo => "logo.png",
            Kind::Sleep => "sleep.png",
        }
    }
    pub fn gray(self) -> &'static str {
        match self {
            Kind::Logo => "logo.gray",
            Kind::Sleep => "sleep.gray",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// The whole image, white bars where the shapes differ.
    Fit,
    /// Fill the screen, cropping the overflow.
    Fill,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    /// Entry `i` of the list was chosen: decode it and show the preview.
    Pick(usize),
    /// Delete the custom image.
    Default,
    SetFit(usize),
    /// Show or hide the controls over the preview.
    Controls,
    Save,
}

#[derive(Clone)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    /// The folder it is in, relative to its root ("" at the top).
    pub folder: String,
}

pub struct Model {
    pub paths: Paths,
    pub kind: Kind,
    pub entries: Vec<Entry>,
    thumbs: HashMap<PathBuf, Option<Rc<GreyImage>>>,
    src: Option<Rc<GreyImage>>,
    pub src_name: String,
    pub fit: Fit,
    /// The preview: `W * H` greys, every value a multiple of 17.
    pub preview: Option<Rc<Vec<u8>>>,
    pub controls: bool,
    pub note: Option<String>,
    /// What the power key shows: the sleep image, or `None` for the default screen.
    pub sleep: Option<Rc<Vec<u8>>>,
}

impl Model {
    pub fn new(p: &Platform) -> Model {
        Model {
            paths: {
                let paths = p.system.paths();
                // eros's FAT tools only make 8.3 names: Rosie creates the folder itself.
                let _ = std::fs::create_dir_all(&paths.boot_assets);
                paths
            },
            kind: Kind::Logo,
            entries: vec![],
            thumbs: HashMap::new(),
            src: None,
            src_name: String::new(),
            fit: Fit::Fit,
            preview: None,
            controls: true,
            note: None,
            sleep: None,
        }
    }

    /// Does a custom image of this kind exist?
    pub fn has(&self, kind: Kind) -> bool {
        self.paths.boot_assets.join(kind.png()).exists()
            || self.paths.boot_assets.join(kind.gray()).exists()
    }

    /// Scan the image folders for the list page.
    pub fn open(&mut self, kind: Kind) {
        self.kind = kind;
        self.note = None;
        self.entries = scan(&[self.paths.logos.clone(), self.paths.books.clone()]);
    }
}

fn is_image(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTS.contains(&e.to_ascii_lowercase().as_str()))
}

/// Image files at the top of each root and one level down.
fn scan(roots: &[PathBuf]) -> Vec<Entry> {
    let mut out: Vec<Entry> = vec![];
    for root in roots {
        let mut dirs = vec![];
        let Ok(rd) = std::fs::read_dir(root) else {
            continue;
        };
        let mut top: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        top.sort();
        for p in top {
            let name = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            if name.starts_with('.') {
                continue;
            }
            if p.is_dir() {
                dirs.push(p);
            } else if is_image(&p) {
                out.push(Entry {
                    path: p,
                    name,
                    folder: String::new(),
                });
            }
        }
        for d in dirs {
            let folder = d
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            let Ok(rd) = std::fs::read_dir(&d) else {
                continue;
            };
            let mut files: Vec<_> = rd.flatten().map(|e| e.path()).collect();
            files.sort();
            for p in files {
                let name = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_string();
                if !name.starts_with('.') && p.is_file() && is_image(&p) {
                    out.push(Entry {
                        path: p,
                        name,
                        folder: folder.clone(),
                    });
                }
            }
        }
    }
    out
}

/// Decode any supported image to grey (alpha over white), at most 2400 px on a side.
pub fn load(path: &Path) -> Result<GreyImage, String> {
    let img = image::open(path).map_err(|e| e.to_string())?;
    let img = if img.width().max(img.height()) > 2400 {
        img.thumbnail(2400, 2400)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    Ok(GreyImage::from_rgba(
        rgba.width(),
        rgba.height(),
        rgba.as_raw(),
    ))
}

fn thumbnail(path: &Path) -> Option<Rc<GreyImage>> {
    let img = image::open(path).ok()?.thumbnail(160, 160).to_rgba8();
    Some(Rc::new(GreyImage::from_rgba(
        img.width(),
        img.height(),
        img.as_raw(),
    )))
}

/// Scale `src` to the panel (825 x 1200 portrait) and dither it to the 16 levels with
/// the same code the UI uses for covers; this is what the device will show.
pub fn render(src: &GreyImage, fit: Fit) -> Vec<u8> {
    let mut c = Canvas::new(W, H);
    if src.width > 0 && src.height > 0 {
        let sx = W as f64 / src.width as f64;
        let sy = H as f64 / src.height as f64;
        let s = if fit == Fit::Fit {
            sx.min(sy)
        } else {
            sx.max(sy)
        };
        let dw = ((src.width as f64 * s).round() as u32).max(1);
        let dh = ((src.height as f64 * s).round() as u32).max(1);
        let (dw, dh) = if fit == Fit::Fill {
            (dw.max(W), dh.max(H))
        } else {
            (dw.min(W), dh.min(H))
        };
        c.draw_image(
            src,
            Rect::new(
                (W as i32 - dw as i32) / 2,
                (H as i32 - dh as i32) / 2,
                dw,
                dh,
            ),
        );
    }
    c.pixels
}

fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension(format!(
        "{}.tmp",
        path.extension().and_then(|e| e.to_str()).unwrap_or("")
    ));
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

/// 8-bit greyscale, non-interlaced PNG of `W x H`.
pub fn encode_png(pix: &[u8]) -> io::Result<Vec<u8>> {
    use image::ImageEncoder;
    let mut out = vec![];
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(pix, W, H, image::ExtendedColorType::L8)
        .map_err(io::Error::other)?;
    Ok(out)
}

/// Write `<boot_assets>/{logo,sleep}.png` and the raw `.gray` next to it.
pub fn save(paths: &Paths, kind: Kind, pix: &[u8]) -> io::Result<()> {
    std::fs::create_dir_all(&paths.boot_assets)?;
    let png = encode_png(pix)?;
    write_atomic(&paths.boot_assets.join(kind.gray()), pix)?;
    write_atomic(&paths.boot_assets.join(kind.png()), &png)
}

/// Delete the custom image (the boot stage falls back to its built-in one).
pub fn remove(paths: &Paths, kind: Kind) -> io::Result<()> {
    for f in [kind.png(), kind.gray()] {
        match std::fs::remove_file(paths.boot_assets.join(f)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// The saved sleep image as panel pixels, if there is one.
pub fn load_sleep(paths: &Paths) -> Option<Rc<Vec<u8>>> {
    let png = paths.boot_assets.join(Kind::Sleep.png());
    if let Ok(g) = load(&png) {
        return Some(Rc::new(render(&g, Fit::Fit)));
    }
    let raw = std::fs::read(paths.boot_assets.join(Kind::Sleep.gray())).ok()?;
    (raw.len() == (W * H) as usize).then(|| Rc::new(raw))
}

pub fn update(app: &mut App, p: &mut Platform, msg: Msg) -> io::Result<Change> {
    let _ = &p;
    let m = &mut app.settings.img;
    match msg {
        Msg::Pick(i) => {
            let Some(e) = m.entries.get(i).cloned() else {
                return Ok(Change::Content);
            };
            match load(&e.path) {
                Ok(g) => {
                    m.fit = Fit::Fit;
                    m.preview = Some(Rc::new(render(&g, m.fit)));
                    m.src = Some(Rc::new(g));
                    m.src_name = e.name;
                    m.controls = true;
                    m.note = None;
                    let kind = m.kind;
                    app.push(Screen::Setting(Page::Preview(kind)));
                    Ok(Change::Screen)
                }
                Err(err) => {
                    m.note = Some(format!("Cannot read {}: {err}", e.name));
                    Ok(Change::Content)
                }
            }
        }
        Msg::Default => {
            let kind = m.kind;
            m.note = Some(match remove(&m.paths, kind) {
                Ok(()) => format!("{} reset to the default.{}", kind.title(), kind.when()),
                Err(e) => format!("Could not reset: {e}"),
            });
            Ok(Change::Content)
        }
        Msg::SetFit(i) => {
            m.fit = if i == 0 { Fit::Fit } else { Fit::Fill };
            if let Some(s) = &m.src {
                m.preview = Some(Rc::new(render(s, m.fit)));
            }
            Ok(Change::Content)
        }
        Msg::Controls => {
            m.controls = !m.controls;
            Ok(Change::Content)
        }
        Msg::Save => {
            let kind = m.kind;
            let Some(pix) = m.preview.clone() else {
                return Ok(Change::Content);
            };
            let r = save(&m.paths, kind, &pix);
            let c = app.update(AppMsg::Back);
            let m = &mut app.settings.img;
            m.note = Some(match r {
                Ok(()) => format!("Saved as the {}.{}", kind.title().to_lowercase(), kind.when()),
                Err(e) => format!("Could not save: {e}"),
            });
            Ok(c)
        }
    }
}

// ---------------------------------------------------------------- views

fn im(m: Msg) -> AppMsg {
    set(SMsg::Img(m))
}

pub fn list_view(app: &mut App, kind: Kind) -> E {
    let page = app.page;
    let m = &mut app.settings.img;
    let (range, pages) = page_range(m.entries.len(), PER_PAGE, page);
    let mut col = column(vec![
        header(kind.title()).back(AppMsg::Back).el(),
        gap(S as u32),
    ]);
    let current = if m.has(kind) {
        "A custom image is set"
    } else {
        "Using the built-in image"
    };
    let mut def = list_row("Default")
        .subtitle(current)
        .on_tap(im(Msg::Default));
    if !m.has(kind) {
        def = def.trailing(Trailing::El(icon(Icon::Check).el()));
    }
    col = col.push(def.el());
    if let Some(n) = &m.note {
        col = col.push(note(n.clone(), BODY));
    }
    if m.entries.is_empty() {
        col = col.push(note(
            format!("No images found. Put png, jpg, gif, webp or bmp files in {} or in your books folder.", m.paths.logos.display()),
            BODY.color(INK_2),
        ));
    }
    let last = range.end;
    for i in range {
        let e = m.entries[i].clone();
        let th = m
            .thumbs
            .entry(e.path.clone())
            .or_insert_with(|| thumbnail(&e.path))
            .clone();
        let lead: E = match th {
            Some(g) => sized(Some(60), Some(80), image(g).el()).el(),
            None => sized(Some(60), Some(80), icon(Icon::Book).el()).el(),
        };
        let sub = if e.folder.is_empty() {
            "In the top folder".to_string()
        } else {
            format!("In {}", e.folder)
        };
        let r = list_row(e.name)
            .subtitle(sub)
            .leading(lead)
            .on_tap(im(Msg::Pick(i)));
        col = col.push(if i + 1 == last {
            r.no_divider().el()
        } else {
            r.el()
        });
    }
    app.pages = pages;
    app.page = page.min(pages - 1);
    let mut body = column(vec![]).flex(1, col.el());
    if pages > 1 {
        body = body.push(
            padding(
                (0, MARGIN, S, MARGIN),
                pager(app.page, pages, AppMsg::PagePrev, AppMsg::PageNext).el(),
            )
            .el(),
        );
    }
    crate::screens::frame(app, body.el(), None, false)
}

/// Full screen: the image as the panel will show it, controls over its lower part.
pub fn preview_view(app: &mut App, kind: Kind) -> E {
    let m = &app.settings.img;
    let pix = m
        .preview
        .clone()
        .unwrap_or_else(|| Rc::new(vec![255; (W * H) as usize]));
    let img = tappable(raw(pix, W, H).el(), im(Msg::Controls)).el();
    if !m.controls {
        return img;
    }
    let seg = segmented(
        vec!["Fit".into(), "Fill".into()],
        (m.fit == Fit::Fill) as usize,
        |i| im(Msg::SetFit(i)),
    );
    let btns = row(vec![])
        .gap(M)
        .flex(1, secondary("Cancel", AppMsg::Back).el())
        .flex(1, primary("Save", im(Msg::Save)).el());
    let what = format!("{} \u{b7} {}", kind.title(), m.src_name);
    let panel_body = column(vec![
        label(what, CAPTION.color(INK_2)).lines(1).el(),
        seg.el(),
        btns.el(),
    ])
    .gap(M)
    .padding((L, MARGIN, L, MARGIN));
    let sheet = crate::widgets::panel(panel_body.el(), AppMsg::Swallow).el();
    let col = column(vec![]).flex(1, spacer_el()).push(sheet).el();
    overlay(vec![img, col]).el()
}
