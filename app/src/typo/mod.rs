//! Font and reading-typography settings (reader font, size, weight, spacing, margins,
//! justification, hyphenation; UI text size).
//!
//! Seam contract (called from app.rs / settings / main.rs; keep these signatures):
//! `State::new`, `Page`, `Msg`, `view`, `update`, `wants_tick`, `tick`,
//! `settings_rows`, `sim_shots`. Saved values go through `app.prefs` (crate::prefs).
//!
//! Messages other modules may send (`AppMsg::Typo(typo::Msg::..)`):
//! - `Msg::Size(step)`: text size, one step = 1 pt, clamped; saved; an open book is laid out
//!   again with its place kept (the reader menu and the quick settings use this).
//! - `Msg::Open(Page::Main)`: the Reading settings page (`Page::Fonts` and `Page::Layout`
//!   are its sub-pages).
//!
//! Prefs keys: `reader.font_family` (bundled name or `user:<name>`), `reader.font_pt`,
//! `reader.weight` (normal | medium | bold), `reader.line_spacing`, `reader.margin_h`,
//! `reader.margin_v` (pt), `reader.justify`, `reader.hyphenate`, `ui.text_size`
//! (small | normal | large).
//!
//! The reader fonts are bundled (the SDK's assets/fonts); user fonts are every .ttf/.otf in
//! `<books>/fonts` (eros: /mnt/ext1/fonts), grouped into families by file name.
//! Hyphenation is English-only (Liang patterns in the reader crate's shim).
use crate::app::{App, Msg as AppMsg, Screen};
use crate::prefs::Prefs;
use rosie_platform::sim::SimHandle;
use rosie_platform::Platform;
use rosie_ui::canvas::GreyImage;
use rosie_ui::icons::Icon;
use rosie_ui::refresh::Change;
use rosie_ui::theme::*;
use rosie_ui::widget::*;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

mod fonts;
#[cfg(test)]
mod tests;

pub use fonts::Family;
use fonts::{path_of, Src};

type E = El<AppMsg>;

/// Choices for the steps of the settings (label, value).
pub const SPACING: [(&str, f32); 4] = [("Tight", 1.2), ("Normal", 1.4), ("Loose", 1.6), ("Wide", 1.8)];
pub const MARGINS: [(&str, f32); 4] = [("Narrow", 8.0), ("Normal", 18.0), ("Wide", 30.0), ("Extra", 44.0)];
const DEFAULT_SPACING: f32 = 1.4;
const DEFAULT_MARGIN: f32 = 18.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weight {
    Normal,
    Medium,
    Bold,
}

impl Weight {
    fn key(self) -> &'static str {
        match self {
            Weight::Normal => "normal",
            Weight::Medium => "medium",
            Weight::Bold => "bold",
        }
    }
    fn parse(s: &str) -> Weight {
        match s {
            "medium" => Weight::Medium,
            "bold" => Weight::Bold,
            _ => Weight::Normal,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Weight::Normal => "Normal",
            Weight::Medium => "Medium",
            Weight::Bold => "Bold",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiSize {
    Small,
    Normal,
    Large,
}

impl UiSize {
    const ALL: [UiSize; 3] = [UiSize::Small, UiSize::Normal, UiSize::Large];
    pub fn scale(self) -> f32 {
        match self {
            UiSize::Small => 0.9,
            UiSize::Normal => 1.0,
            UiSize::Large => 1.15,
        }
    }
    fn key(self) -> &'static str {
        match self {
            UiSize::Small => "small",
            UiSize::Normal => "normal",
            UiSize::Large => "large",
        }
    }
    fn parse(s: &str) -> UiSize {
        match s {
            "small" => UiSize::Small,
            "large" => UiSize::Large,
            _ => UiSize::Normal,
        }
    }
    fn label(self) -> &'static str {
        match self {
            UiSize::Small => "Small",
            UiSize::Normal => "Normal",
            UiSize::Large => "Large",
        }
    }
}

/// This feature's state, kept in `App`.
pub struct State {
    pub families: Vec<Family>,
    /// Id of the chosen family (see `Family::id`).
    pub family: String,
    pub weight: Weight,
    pub spacing: f32,
    pub margin_h: f32,
    pub margin_v: f32,
    pub justify: bool,
    pub hyphenate: bool,
    pub ui: UiSize,
    fonts_dir: PathBuf,
    /// The family names drawn in their own font, by family id.
    names: HashMap<String, Rc<GreyImage>>,
    /// The sample paragraph for the settings pages and the layout it was drawn with.
    sample: Option<(rosie_reader::Reflow, Rc<GreyImage>)>,
}

impl State {
    pub fn new(p: &Platform, prefs: &Prefs) -> State {
        let fonts_dir = p.system.paths().books.join("fonts");
        let mut s = State {
            families: vec![],
            family: prefs.str("reader.font_family").unwrap_or(fonts::DEFAULT).to_string(),
            weight: Weight::parse(prefs.str("reader.weight").unwrap_or("")),
            spacing: prefs.get_or("reader.line_spacing", DEFAULT_SPACING).clamp(1.0, 2.5),
            margin_h: prefs.get_or("reader.margin_h", DEFAULT_MARGIN).clamp(0.0, 80.0),
            margin_v: prefs.get_or("reader.margin_v", DEFAULT_MARGIN).clamp(0.0, 80.0),
            justify: prefs.bool("reader.justify", true),
            hyphenate: prefs.bool("reader.hyphenate", false),
            ui: UiSize::parse(prefs.str("ui.text_size").unwrap_or("")),
            fonts_dir,
            names: HashMap::new(),
            sample: None,
        };
        s.rescan();
        s
    }

    /// Looks at the fonts folder again.
    pub fn rescan(&mut self) {
        let mut f = fonts::bundled();
        f.extend(fonts::scan_user(&self.fonts_dir));
        self.families = f;
        self.names.clear();
        if !self.families.iter().any(|f| f.id == self.family) {
            // A user font that went away: back to the default (the saved choice stays).
            self.family = fonts::DEFAULT.to_string();
        }
    }

    /// After an app ran (the Fonts app adds and removes files in the fonts folder): list the
    /// folder again. True if the family in use went away (the reader then uses the default).
    pub fn rescan_changed_family(&mut self) -> bool {
        let before = self.family.clone();
        self.rescan();
        self.family != before
    }

    pub fn current(&self) -> &Family {
        self.families.iter().find(|f| f.id == self.family).unwrap_or(&self.families[0])
    }

    /// The weights the current family offers.
    fn weights(&self) -> Vec<Weight> {
        let mut w = vec![Weight::Normal];
        if self.current().medium.is_some() {
            w.push(Weight::Medium);
        }
        w.push(Weight::Bold);
        w
    }

    /// The weight in effect (Medium falls back to Normal in a family without it).
    fn weight_in_effect(&self) -> Weight {
        if self.weights().contains(&self.weight) { self.weight } else { Weight::Normal }
    }

    pub fn ui_scale(&self) -> f32 {
        self.ui.scale()
    }

    pub fn fonts_dir(&self) -> &Path {
        &self.fonts_dir
    }
}

/// The UI text scale saved in `prefs` (for `App::new`, before the state exists).
pub fn saved_ui_scale(prefs: &Prefs) -> f32 {
    UiSize::parse(prefs.str("ui.text_size").unwrap_or("")).scale()
}

/// Full screens of this feature (`Screen::Typo(Page)`).
#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    Main,
    /// The font list.
    Fonts,
    /// Margins, alignment, hyphenation and the UI text size.
    Layout,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Open(Page),
    /// Text size by this many points (see the module docs).
    Size(i32),
    /// Choose a family by id.
    Family(String),
    Weight(Weight),
    /// Index into `SPACING`, `MARGINS`.
    Spacing(usize),
    MarginH(usize),
    MarginV(usize),
    Justify(bool),
    ToggleHyphens,
    Ui(UiSize),
}

pub fn update(app: &mut App, _p: &mut Platform, msg: Msg) -> io::Result<Change> {
    match msg {
        Msg::Open(pg) => {
            if pg == Page::Fonts {
                app.typo.rescan();
                app.page = 0;
            }
            if app.screen != Screen::Typo(pg.clone()) {
                app.push(Screen::Typo(pg));
                return Ok(Change::Screen);
            }
            Ok(Change::Content)
        }
        Msg::Size(d) => {
            let pt = (app.font_pt + d as f32).clamp(crate::screens::reader::MIN_PT, crate::screens::reader::MAX_PT);
            if pt != app.font_pt {
                app.font_pt = pt;
                font_pt_changed(app);
                crate::screens::reader::relayout(app);
            }
            Ok(Change::Content)
        }
        Msg::Family(id) => {
            app.typo.family = id.clone();
            app.prefs.set("reader.font_family", id);
            changed(app);
            Ok(Change::Content)
        }
        Msg::Weight(w) => {
            app.typo.weight = w;
            app.prefs.set("reader.weight", w.key());
            changed(app);
            Ok(Change::Content)
        }
        Msg::Spacing(i) => {
            let v = SPACING[i.min(SPACING.len() - 1)].1;
            app.typo.spacing = v;
            app.prefs.set("reader.line_spacing", v);
            changed(app);
            Ok(Change::Content)
        }
        Msg::MarginH(i) => {
            let v = MARGINS[i.min(MARGINS.len() - 1)].1;
            app.typo.margin_h = v;
            app.prefs.set("reader.margin_h", v);
            changed(app);
            Ok(Change::Content)
        }
        Msg::MarginV(i) => {
            let v = MARGINS[i.min(MARGINS.len() - 1)].1;
            app.typo.margin_v = v;
            app.prefs.set("reader.margin_v", v);
            changed(app);
            Ok(Change::Content)
        }
        Msg::Justify(on) => {
            app.typo.justify = on;
            app.prefs.set("reader.justify", on);
            changed(app);
            Ok(Change::Content)
        }
        Msg::ToggleHyphens => {
            app.typo.hyphenate = !app.typo.hyphenate;
            let on = app.typo.hyphenate;
            app.prefs.set("reader.hyphenate", on);
            changed(app);
            Ok(Change::Content)
        }
        Msg::Ui(u) => {
            app.typo.ui = u;
            app.prefs.set("ui.text_size", u.key());
            app.text.set_scale(u.scale());
            // Everything that was measured at the old size is stale.
            app.changed();
            Ok(Change::Screen)
        }
    }
}

/// A reading setting changed: an open book is laid out again, the place stays.
fn changed(app: &mut App) {
    crate::screens::reader::relayout(app);
}

/// An app may have added or removed fonts in the fonts folder: list them again, and if the
/// family in use was removed, lay an open book out again in the default family.
pub fn fonts_folder_changed(app: &mut App) {
    if app.typo.rescan_changed_family() {
        changed(app);
    }
}

/// True while this feature needs `tick` about once a second (background work).
pub fn wants_tick(_app: &App) -> bool {
    false
}

/// Called about once a second while `wants_tick`, and after each input batch.
/// `Some(change)`: redraw.
pub fn tick(_app: &mut App, _p: &mut Platform) -> io::Result<Option<Change>> {
    Ok(None)
}

// ---------------------------------------------------------------- layout for the reader

/// The faces the reader gets: (regular, bold, italic, bold italic, set everything bold).
type Faces = (Option<PathBuf>, Option<PathBuf>, Option<PathBuf>, Option<PathBuf>, bool);

fn faces(f: &Family, weight: Weight, data: &Path) -> Faces {
    let dir = data.join("fonts");
    let p = |s: &Option<Src>| s.as_ref().and_then(|s| path_of(s, &dir));
    let regular = path_of(&f.regular, &dir);
    match weight {
        Weight::Normal => (regular, p(&f.bold), p(&f.italic), p(&f.bold_italic), false),
        Weight::Medium => (p(&f.medium).or(regular), p(&f.bold), p(&f.italic), p(&f.bold_italic), false),
        Weight::Bold => {
            let bold = p(&f.bold);
            let bi = p(&f.bold_italic);
            (bold.clone().or(regular), bold, bi.clone().or_else(|| p(&f.italic)), bi, true)
        }
    }
}

/// The reader's layout for a `w` x `h` page from the saved typography settings.
/// Called by `screens::reader` on opening a book and by `reader::relayout`.
pub fn reflow(app: &App, w: u32, h: u32) -> rosie_reader::Reflow {
    let t = &app.typo;
    let (font, font_bold, font_italic, font_bold_italic, bold) = faces(t.current(), t.weight_in_effect(), &app.data_dir);
    rosie_reader::Reflow {
        width: w,
        height: h,
        dpi: 150,
        font_size: app.font_pt,
        margin: t.margin_h,
        margin_v: Some(t.margin_v),
        line_spacing: t.spacing,
        font,
        font_bold,
        font_italic,
        font_bold_italic,
        bold,
        justify: t.justify,
        hyphenate: t.hyphenate,
    }
}

/// `app.font_pt` changed (reader menu or quick settings): save it.
pub fn font_pt_changed(app: &mut App) {
    let pt = app.font_pt;
    app.prefs.set("reader.font_pt", pt);
}

// ---------------------------------------------------------------- previews

const SAMPLE: &str = "The old keeper climbed the spiral stairs every evening, <i>extraordinarily</i> careful with the \
    unconventional lantern. <b>Responsibilities</b> were communicated internationally, notwithstanding \
    the straightforwardness of the recommendations.";

fn render_html(dir: &Path, body: &str, r: &rosie_reader::Reflow) -> Option<GreyImage> {
    std::fs::create_dir_all(dir).ok()?;
    let path = dir.join("preview.html");
    std::fs::write(&path, format!("<html lang=\"en\"><body><p>{body}</p></body></html>")).ok()?;
    let doc = rosie_reader::Document::open(&path, r).ok()?;
    let g = doc.render(0, r.width, r.height).ok()?;
    Some(GreyImage { width: g.width, height: g.height, pixels: g.pixels })
}

/// The sample paragraph in the current settings, `w` x `h` px (margins of its own).
fn sample(app: &mut App, w: u32, h: u32) -> Option<Rc<GreyImage>> {
    let mut r = reflow(app, w, h);
    r.margin = 8.0;
    r.margin_v = Some(6.0);
    if let Some((k, img)) = &app.typo.sample {
        if *k == r {
            return Some(img.clone());
        }
    }
    let img = Rc::new(render_html(&app.data_dir.join("typo"), SAMPLE, &r)?);
    app.typo.sample = Some((r, img.clone()));
    Some(img)
}

/// The inked part of `img`, pasted at the left edge, centred vertically, on a white
/// `w` x `h` image (so it is drawn 1:1).
fn tight(img: &GreyImage, w: u32, h: u32) -> GreyImage {
    let (iw, ih) = (img.width as usize, img.height as usize);
    let ink = |x: usize, y: usize| img.pixels[y * iw + x] < 200;
    let rows: Vec<usize> = (0..ih).filter(|&y| (0..iw).any(|x| ink(x, y))).collect();
    let cols: Vec<usize> = (0..iw).filter(|&x| (0..ih).any(|y| ink(x, y))).collect();
    let mut out = GreyImage { width: w, height: h, pixels: vec![255; (w * h) as usize] };
    let (Some(&y0), Some(&y1), Some(&x0), Some(&x1)) = (rows.first(), rows.last(), cols.first(), cols.last()) else { return out };
    let oy = (h as i32 - (y1 - y0 + 1) as i32) / 2;
    for y in y0..=y1 {
        let ty = oy + (y - y0) as i32;
        if ty < 0 || ty >= h as i32 {
            continue;
        }
        for x in x0..=x1.min(x0 + w as usize - 1) {
            out.pixels[ty as usize * w as usize + (x - x0)] = img.pixels[y * iw + x];
        }
    }
    out
}

/// A family's name in its own regular face.
fn name_image(app: &mut App, f: &Family, w: u32) -> Option<Rc<GreyImage>> {
    if let Some(i) = app.typo.names.get(&f.id) {
        return Some(i.clone());
    }
    let (font, bold, italic, bi, _) = faces(f, Weight::Normal, &app.data_dir);
    let r = rosie_reader::Reflow {
        width: w,
        height: 200,
        font_size: 15.0,
        margin: 2.0,
        margin_v: Some(6.0),
        line_spacing: 1.2,
        font,
        font_bold: bold,
        font_italic: italic,
        font_bold_italic: bi,
        justify: false,
        ..Default::default()
    };
    let esc = f.name.replace('&', "&amp;").replace('<', "&lt;");
    let big = render_html(&app.data_dir.join("typo"), &esc, &r)?;
    let img = Rc::new(tight(&big, w, 60));
    app.typo.names.insert(f.id.clone(), img.clone());
    Some(img)
}

// ---------------------------------------------------------------- views

const SAMPLE_H: u32 = 250;

fn preview(app: &mut App, h: u32) -> E {
    let w = app.size().0 - 2 * MARGIN as u32;
    match sample(app, w, h) {
        Some(img) => padding((S, MARGIN, S, MARGIN), image(img).radius(RADIUS).el()).el(),
        None => spacer_el(),
    }
}

fn block(name: &str, control: E) -> E {
    column(vec![label(name, BODY.color(INK_2)).el(), control]).gap(S).padding((M, MARGIN, S, MARGIN)).el()
}

fn pick(labels: &[&str], selected: usize, mk: fn(usize) -> Msg) -> E {
    segmented(labels.iter().map(|s| s.to_string()).collect(), selected, move |i| AppMsg::Typo(mk(i))).el()
}

fn nearest(table: &[(&str, f32); 4], v: f32) -> usize {
    (0..table.len()).min_by(|&a, &b| (table[a].1 - v).abs().total_cmp(&(table[b].1 - v).abs())).unwrap_or(0)
}

fn nav(title: &str, value: String, to: Page, last: bool) -> E {
    crate::settings::parts::nav_row(title, Some(value), AppMsg::Typo(Msg::Open(to)), last)
}

pub fn view(app: &mut App, page: Page) -> E {
    let body = match page {
        Page::Main => main_view(app),
        Page::Fonts => fonts_view(app),
        Page::Layout => layout_view(app),
    };
    crate::screens::frame(app, body, None, false)
}

fn main_view(app: &mut App) -> E {
    let t = &app.typo;
    let pt = format!("{} pt", app.font_pt);
    let weights = t.weights();
    let wl: Vec<&str> = weights.iter().map(|w| w.label()).collect();
    let wsel = weights.iter().position(|w| *w == t.weight_in_effect()).unwrap_or(0);
    let weights2 = weights.clone();
    let spacing = SPACING.iter().map(|s| s.0).collect::<Vec<_>>();
    let size_ctl = row(vec![
        icon_button(Icon::Minus, AppMsg::Typo(Msg::Size(-1))).el(),
        sized(Some(120), None, label(pt, BODY).center().el()).el(),
        icon_button(Icon::Plus, AppMsg::Typo(Msg::Size(1))).el(),
    ])
    .cross(Cross::Center);
    let layout_summary = format!("{} margins", MARGINS[nearest(&MARGINS, t.margin_h)].0);
    let name = t.current().name.clone();
    let seg_spacing = pick(&spacing, nearest(&SPACING, t.spacing), Msg::Spacing);
    let seg_weight = segmented(wl.iter().map(|s| s.to_string()).collect(), wsel, move |i| {
        AppMsg::Typo(Msg::Weight(weights2[i.min(weights2.len() - 1)]))
    })
    .el();
    let prev = preview(app, SAMPLE_H);
    column(vec![
        header("Reading").back(AppMsg::Back).el(),
        prev,
        nav("Font", name, Page::Fonts, false),
        list_row("Text size").trailing(Trailing::El(size_ctl.el())).el(),
        block("Weight", seg_weight),
        block("Line spacing", seg_spacing),
        nav("Page layout", layout_summary, Page::Layout, true),
    ])
    .el()
}

fn layout_view(app: &mut App) -> E {
    let t = &app.typo;
    let margins = MARGINS.iter().map(|s| s.0).collect::<Vec<_>>();
    let ui: Vec<&str> = UiSize::ALL.iter().map(|u| u.label()).collect();
    let ui_sel = UiSize::ALL.iter().position(|u| *u == t.ui).unwrap_or(1);
    let items = vec![
        block("Side margins", pick(&margins, nearest(&MARGINS, t.margin_h), Msg::MarginH)),
        block("Top and bottom margins", pick(&margins, nearest(&MARGINS, t.margin_v), Msg::MarginV)),
        block(
            "Alignment",
            segmented(vec!["Left".into(), "Justified".into()], if t.justify { 1 } else { 0 }, |i| AppMsg::Typo(Msg::Justify(i == 1))).el(),
        ),
        list_row("Hyphenation")
            .subtitle("English")
            .trailing(Trailing::Toggle(t.hyphenate))
            .on_tap(AppMsg::Typo(Msg::ToggleHyphens))
            .el(),
        crate::settings::parts::section("Interface"),
        block("Text size of menus and lists", segmented(ui.iter().map(|s| s.to_string()).collect(), ui_sel, |i| AppMsg::Typo(Msg::Ui(UiSize::ALL[i.min(2)]))).el()),
    ];
    let prev = preview(app, 190);
    let mut col = vec![header("Page layout").back(AppMsg::Back).el(), prev];
    col.extend(items);
    column(col).el()
}

fn fonts_view(app: &mut App) -> E {
    let w = 560;
    let mut list: Vec<E> = vec![];
    let fams: Vec<Family> = app.typo.families.to_vec();
    let user_any = app.typo.families.iter().any(|f| f.user);
    for (i, f) in fams.iter().enumerate() {
        let on = f.id == app.typo.family;
        let img = name_image(app, f, w);
        let name: E = match img {
            Some(img) => sized(Some(w), Some(60), image(img).radius(0.0).outline(false).el()).el(),
            None => label(f.name.clone(), BODY).el(),
        };
        let mut items = vec![name];
        if f.user {
            items.push(label("yours", CAPTION).el());
        }
        let mut r = row(items).gap(M).cross(Cross::Center);
        r = r.spacer();
        if on {
            r = r.push(icon(Icon::Check).size(32).el());
        }
        let mut cell = column(vec![tappable(padding((XS, MARGIN, XS, MARGIN), r.el()).el(), AppMsg::Typo(Msg::Family(f.id.clone()))).el()]);
        if i + 1 < fams.len() {
            cell = cell.push(divider().inset(MARGIN).el());
        }
        list.push(cell.el());
    }
    if !user_any {
        let dir = app.typo.fonts_dir().display().to_string();
        list.push(crate::settings::parts::note(format!("To add fonts, copy .ttf or .otf files to {dir}"), CAPTION));
    }
    column(vec![header("Font").back(AppMsg::Back).el()]).flex(1, crate::screens::paged_list(app).items(list).el()).el()
}

/// Rows this feature adds to the Settings tab (a section title and nav rows).
pub fn settings_rows(app: &App) -> Vec<E> {
    let t = &app.typo;
    let value = format!("{} {} pt", t.current().name, app.font_pt);
    vec![
        crate::settings::parts::nav_row("Font and layout", Some(value), AppMsg::Typo(Msg::Open(Page::Main)), false),
    ]
}

// ---------------------------------------------------------------- sim pictures

/// PNGs of this feature's screens for `rosie --sim`.
pub fn sim_shots(app: &mut App, p: &mut Platform, state: &SimHandle, out: &Path) -> io::Result<()> {
    let mut shot = |app: &mut App, p: &mut Platform, name: &str| -> io::Result<()> {
        app.redraw(p, Change::Screen)?;
        let path = out.join(format!("typo-{name}.png"));
        state.borrow().save_png(&path)?;
        println!("{}", path.display());
        Ok(())
    };
    let saved = (app.typo.family.clone(), app.typo.weight, app.typo.justify, app.typo.hyphenate, app.typo.ui, app.font_pt);
    app.show(Screen::Typo(Page::Main));
    shot(app, p, "main")?;
    app.show(Screen::Typo(Page::Fonts));
    shot(app, p, "fonts")?;
    app.show(Screen::Typo(Page::Layout));
    shot(app, p, "layout")?;
    // A book page in each bundled family, then justified+hyphenated against not.
    if let Some(b) = app.current().map(|b| b.id).or_else(|| app.all(rosie_library::Sort::Recent).first().map(|b| b.id)) {
        for id in ["Literata", "Bitter", "Noto Serif", "Atkinson Hyperlegible"] {
            app.typo.family = id.to_string();
            app.show(Screen::Reader(b));
            shot(app, p, &format!("book-{}", id.to_lowercase().replace(' ', "-")))?;
        }
        app.typo.family = "Literata".to_string();
        app.typo.justify = false;
        app.typo.hyphenate = false;
        app.show(Screen::Reader(b));
        shot(app, p, "book-ragged")?;
        app.typo.justify = true;
        app.typo.hyphenate = true;
        app.show(Screen::Reader(b));
        shot(app, p, "book-justified-hyphenated")?;
    }
    app.typo.ui = UiSize::Large;
    app.text.set_scale(UiSize::Large.scale());
    app.changed();
    app.show(Screen::Root(crate::app::Tab::Settings));
    shot(app, p, "ui-large-settings")?;
    app.show(Screen::Typo(Page::Layout));
    shot(app, p, "ui-large-layout")?;
    // Back to the saved look.
    (app.typo.family, app.typo.weight, app.typo.justify, app.typo.hyphenate, app.typo.ui, app.font_pt) = saved;
    app.text.set_scale(app.typo.ui.scale());
    app.changed();
    app.show(Screen::Root(crate::app::Tab::Home));
    app.redraw(p, Change::Screen)?;
    Ok(())
}
