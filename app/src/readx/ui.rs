//! Pages, the reader menu and the cards of the reader controls.
use super::view::Side;
use super::zones::{Action, Diagram, Zone};
use super::*;
use crate::screens::{frame, gap, pager_row};
use crate::widgets::panel;
use rosie_reader::Fit;
use rosie_ui::canvas::Canvas;
use rosie_ui::icons::{self, Icon};
use rosie_ui::theme::*;
use rosie_ui::Rect;

const ZERO: Rect = Rect::new(0, 0, 0, 0);
const PER_PAGE: usize = 6;
/// The grey of a highlight, and of a selection that is still open (multiples of 17).
const HIGHLIGHT: u8 = 187;
const PENDING: u8 = 136;

// ---------------------------------------------------------------- page marks

/// What is drawn over the page image.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageMarks {
    pub highlights: Vec<Rect>,
    pub pending: Vec<Rect>,
    pub dogear: bool,
}

impl PageMarks {
    /// Darkens the page under the highlights (text stays black) and folds the corner.
    pub fn draw(&self, c: &mut Canvas) {
        let shade = |c: &mut Canvas, r: Rect, grey: u8| {
            let (x0, y0) = (r.x.max(0) as u32, r.y.max(0) as u32);
            let (x1, y1) = ((r.right().max(0) as u32).min(c.width), (r.bottom().max(0) as u32).min(c.height));
            for y in y0..y1 {
                for x in x0..x1 {
                    let p = &mut c.pixels[(y * c.width + x) as usize];
                    *p = (*p).min(grey);
                }
            }
        };
        for r in &self.highlights {
            shade(c, *r, HIGHLIGHT);
            c.fill_rect(Rect::new(r.x, r.bottom() - 2, r.w, 2), INK_2);
        }
        for r in &self.pending {
            shade(c, *r, PENDING);
        }
        if self.dogear {
            let w = c.width as f32;
            let s = 72.0;
            for i in 0..(s as i32) {
                c.fill_rect(Rect::new(w as i32 - (72 - i), i, (72 - i) as u32, 1), INK);
            }
            c.line(w - s, 0.0, w, s, 3.0, INK);
        }
    }
}

/// Where the words of `text` sit among the words of a page: all of them, or the part
/// that starts on this page and runs on, or the tail of a passage that began before it.
pub fn locate(words: &[String], text: &str, hint: usize) -> Option<std::ops::Range<usize>> {
    let t: Vec<&str> = text.split_whitespace().collect();
    let n = t.len();
    if n == 0 {
        return None;
    }
    let eq = |a: &str, b: &str| a == b;
    let full = (0..words.len()).filter(|&i| words.len() - i >= n && (0..n).all(|k| eq(&words[i + k], t[k])));
    if let Some(i) = full.min_by_key(|&i| i.abs_diff(hint)) {
        return Some(i..i + n);
    }
    let min = n.min(2);
    for i in 0..words.len() {
        let m = (0..n.min(words.len() - i)).take_while(|&k| eq(&words[i + k], t[k])).count();
        if i + m == words.len() && m >= min {
            return Some(i..words.len());
        }
    }
    for m in (min..n).rev() {
        if m <= words.len() && (0..m).all(|k| eq(&words[k], t[n - m + k])) {
            return Some(0..m);
        }
    }
    None
}

/// One rectangle per line from word boxes, a little padded.
fn line_rects(ws: &[rosie_reader::Word]) -> Vec<Rect> {
    let mut out: Vec<Rect> = Vec::new();
    for w in ws {
        let (x, y, ww, hh) = w.rect;
        let r = Rect::new(x - 2, y - 1, ww + 4, hh + 2);
        match out.last_mut() {
            Some(l) if (r.y - l.y).abs() < (l.h as i32) / 2 && r.x <= l.right() + 24 => {
                let (x1, y1) = (l.right().max(r.right()), l.bottom().max(r.bottom()));
                l.y = l.y.min(r.y);
                l.w = (x1 - l.x) as u32;
                l.h = (y1 - l.y) as u32;
            }
            _ => out.push(r),
        }
    }
    out
}

fn to_rect(r: (i32, i32, u32, u32)) -> Rect {
    Rect::new(r.0 - 2, r.1 - 1, r.2 + 4, r.3 + 2)
}

pub fn page_marks(app: &mut App) -> PageMarks {
    let mut m = PageMarks::default();
    let Some(r) = &app.reader else { return m };
    m.dogear = super::is_bookmarked(app);
    if let Some(p) = &app.readx.ui.popup {
        let sel = match p {
            Popup::Define { sel, .. } | Popup::Selected(sel) | Popup::Picking { sel, .. } => Some(sel),
            _ => None,
        };
        if let Some(s) = sel.filter(|s| s.page == r.page) {
            m.pending = s.rects.iter().map(|r| to_rect(*r)).collect();
        }
    }
    m.highlights = highlights(app);
    m
}

fn highlights(app: &mut App) -> Vec<Rect> {
    let (w, h) = app.size();
    let Some((page, _)) = super::plain_page(app) else { return vec![] };
    let pages = app.reader.as_ref().map_or(0, |r| r.pages);
    let n = app.readx.book.as_ref().map_or(0, |b| b.ann.marks.len());
    let key = (page, pages, n, app.font_pt.to_bits());
    if let Some((k, v)) = &app.readx.ui.marks_cache {
        if *k == key {
            return v.iter().map(|r| to_rect(*r)).collect();
        }
    }
    let Some(b) = &app.readx.book else { return vec![] };
    let Some(doc) = app.reader.as_ref().and_then(|r| r.doc()) else { return vec![] };
    let wanted: Vec<&Mark> = b.ann.marks.iter().filter(|m| m.kind != Kind::Bookmark).collect();
    let mut rects: Vec<(i32, i32, u32, u32)> = Vec::new();
    if !wanted.is_empty() {
        let words = doc.words(page, w, h).unwrap_or_default();
        let texts: Vec<String> = words.iter().map(|w| w.text.trim().to_string()).collect();
        for m in wanted {
            let Some(p0) = m.loc.parse::<rosie_reader::Location>().ok().and_then(|l| doc.page_of(&l).ok()) else { continue };
            if page + 1 < p0 || page > p0 + 3 {
                continue;
            }
            if let Some(range) = locate(&texts, &m.text, m.hint) {
                for r in line_rects(&words[range]) {
                    rects.push((r.x + 2, r.y + 1, r.w - 4, r.h - 2));
                }
            }
        }
    }
    let out = rects.iter().map(|r| to_rect(*r)).collect();
    app.readx.ui.marks_cache = Some((key, rects));
    out
}

// ---------------------------------------------------------------- widgets

enum Glyph {
    Icon(Icon),
    Text(&'static str),
    Bars,
}

/// A menu tile: a glyph over a label, black when `on`.
struct Tile {
    glyph: Glyph,
    label: &'static str,
    msg: AppMsg,
    on: bool,
    r: Rect,
}

fn tile(glyph: Glyph, label: &'static str, msg: AppMsg, on: bool) -> E {
    Tile { glyph, label, msg, on, r: ZERO }.el()
}

impl Widget<AppMsg> for Tile {
    fn measure(&mut self, _: &mut Ctx, max_w: u32, _: u32) -> (u32, u32) {
        (max_w, 100)
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = r;
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        let r = self.r;
        let fg = if self.on { PAPER } else { INK };
        if self.on {
            c.fill_rounded(r, RADIUS, INK);
        }
        let g = Rect::new(r.x + (r.w as i32 - 40) / 2, r.y + 10, 40, 40);
        match &self.glyph {
            Glyph::Icon(i) => icons::draw_style(c, *i, if self.on { icons::Style::Solid } else { icons::Style::Outline }, g, fg),
            Glyph::Text(t) => {
                let st = TITLE.color(fg);
                let tw = cx.text.width(t, &st);
                cx.text.draw(c, t, &st, Rect::new(r.x + (r.w as i32 - tw as i32) / 2, g.y + 2, tw + 4, 40), rosie_ui::text::Align::Left, Some(1));
            }
            Glyph::Bars => {
                for (k, hh) in [16, 30, 22, 38].into_iter().enumerate() {
                    c.fill_rect(Rect::new(g.x + 2 + k as i32 * 10, g.bottom() - hh, 7, hh as u32), fg);
                }
            }
        }
        let st = LABEL.color(fg);
        let tw = cx.text.width(self.label, &st).min(r.w);
        cx.text.draw(c, self.label, &st, Rect::new(r.x + (r.w as i32 - tw as i32) / 2, r.y + 58, tw + 4, 36), rosie_ui::text::Align::Left, Some(1));
    }
    fn rect(&self) -> Rect {
        self.r
    }
    fn tap(&self, x: i32, y: i32) -> Option<(AppMsg, Rect)> {
        self.r.contains(x, y).then(|| (self.msg.clone(), self.r))
    }
}

/// Bars for the last days: height by minutes, the minutes above, the weekday below.
struct Bars {
    data: Vec<(String, u64)>,
    r: Rect,
}

const BARS_H: u32 = 240;

impl Widget<AppMsg> for Bars {
    fn measure(&mut self, _: &mut Ctx, max_w: u32, _: u32) -> (u32, u32) {
        (max_w, BARS_H)
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = r;
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        let r = self.r;
        let n = self.data.len().max(1) as i32;
        let slot = r.w as i32 / n;
        let max = self.data.iter().map(|d| d.1).max().unwrap_or(0).max(600) as f32;
        let area = (BARS_H - 80) as f32;
        let base = r.bottom() - 40;
        c.fill_rect(Rect::new(r.x, base, r.w, 2), LINE);
        for (i, (name, secs)) in self.data.iter().enumerate() {
            let x = r.x + slot * i as i32;
            let bh = ((*secs as f32 / max) * area).round() as i32;
            let bw = slot - 2 * S - 8;
            let last = i + 1 == self.data.len();
            if bh > 0 {
                c.fill_rounded(Rect::new(x + S + 4, base - bh, bw as u32, bh as u32), 4.0, if last { INK } else { INK_2 });
            }
            let mins = format!("{}", (secs + 30) / 60);
            let st = CAPTION;
            let tw = cx.text.width(&mins, &st);
            cx.text.draw(c, &mins, &st, Rect::new(x + (slot - tw as i32) / 2, base - bh - 28, tw + 4, 28), rosie_ui::text::Align::Left, Some(1));
            let nw = cx.text.width(name, &st);
            cx.text.draw(c, name, &st, Rect::new(x + (slot - nw as i32) / 2, base + 8, nw + 4, 28), rosie_ui::text::Align::Left, Some(1));
        }
    }
    fn rect(&self) -> Rect {
        self.r
    }
}

// ---------------------------------------------------------------- small helpers

fn section(title: &str) -> E {
    padding((L, MARGIN, S, MARGIN), label(title, TITLE).el()).el()
}

fn note(text: impl Into<String>) -> E {
    padding((S, MARGIN, S, MARGIN), label(text, BODY.color(INK_2)).lines(4).el()).el()
}

/// "Name  [-] value [+]" in one 72 px row.
fn stepper(name: &str, value: String, minus: AppMsg, plus: AppMsg, can_minus: bool, can_plus: bool) -> E {
    let r = row(vec![sized(Some(200), None, label(name, BODY).el()).el()])
        .spacer()
        .push(icon_button(Icon::Minus, minus).enabled(can_minus).el())
        .push(sized(Some(150), None, label(value, BODY).center().el()).el())
        .push(icon_button(Icon::Plus, plus).enabled(can_plus).el())
        .cross(Cross::Center);
    sized(None, Some(ROW_H), padding((0, MARGIN, 0, MARGIN), r.el()).el()).el()
}

/// "Name  [segmented]" in one row.
fn seg_row(name: &str, labels: &[&str], selected: usize, f: impl Fn(usize) -> AppMsg + 'static) -> E {
    let seg = segmented(labels.iter().map(|s| s.to_string()).collect(), selected, f);
    let r = row(vec![sized(Some(170), None, label(name, BODY).el()).el()]).flex(1, seg.el()).cross(Cross::Center);
    sized(None, Some(ROW_H), padding((0, MARGIN, 0, MARGIN), r.el()).el()).el()
}

fn toggle_row(name: &str, on: bool, m: AppMsg) -> E {
    list_row(name).trailing(Trailing::Toggle(on)).on_tap(m).el()
}

// ---------------------------------------------------------------- the reader menu

/// The bottom sheet of the reader: place, progress, two rows of tiles, text size or zoom.
pub fn menu_panel(app: &App) -> E {
    let Some(r) = &app.reader else { return spacer_el() };
    let frac = (r.page + 1) as f32 / r.pages.max(1) as f32;
    let info = row(vec![label(format!("Page {} of {}", r.page + 1, r.pages), LABEL).el()])
        .spacer()
        .push(label(crate::screens::percent(frac), LABEL.color(INK_2)).el());
    let fixed = r.doc().is_some_and(|d| d.is_fixed_layout());
    let marked = super::is_bookmarked(app);
    let t1 = grid(
        4,
        S,
        S,
        vec![
            tile(Glyph::Icon(Icon::List), "Contents", AppMsg::OpenToc, false),
            tile(Glyph::Icon(Icon::Bookmark), "Notes", msg(Msg::Open(Page::Annots)), false),
            tile(Glyph::Icon(Icon::Hero("hashtag")), "Go to", msg(Msg::Open(Page::GoTo)), false),
            tile(Glyph::Text("Aa"), "Font", AppMsg::Typo(crate::typo::Msg::Open(crate::typo::Page::Main)), false),
        ],
    );
    let t2 = grid(
        4,
        S,
        S,
        vec![
            tile(Glyph::Icon(Icon::Grid), "View", msg(Msg::Open(Page::View)), false),
            tile(Glyph::Bars, "Statistics", msg(Msg::Open(Page::Stats)), false),
            tile(Glyph::Icon(Icon::Search), "Dictionary", msg(Msg::Open(Page::Dict)), false),
            tile(Glyph::Icon(Icon::Bookmark), if marked { "Unmark" } else { "Bookmark" }, msg(Msg::ToggleBookmark), marked),
        ],
    );
    let size = if fixed {
        let z = r.view.zoom;
        row(vec![label("Zoom", BODY.color(INK_2)).el()])
            .spacer()
            .push(icon_button(Icon::Minus, msg(Msg::View(ViewMsg::Zoom(-1)))).enabled(z > view::ZOOMS[0]).el())
            .push(sized(Some(96), None, label(format!("{} %", (z * 100.0).round() as u32), LABEL).center().el()).el())
            .push(icon_button(Icon::Plus, msg(Msg::View(ViewMsg::Zoom(1)))).enabled(z < view::ZOOMS[view::ZOOMS.len() - 1]).el())
    } else {
        row(vec![label("Text size", BODY.color(INK_2)).el()])
            .spacer()
            .push(icon_button(Icon::Minus, AppMsg::TextSize(-1)).enabled(app.font_pt > reader::MIN_PT).el())
            .push(sized(Some(96), None, label(format!("{} pt", app.font_pt), LABEL).center().el()).el())
            .push(icon_button(Icon::Plus, AppMsg::TextSize(1)).enabled(app.font_pt < reader::MAX_PT).el())
    }
    .gap(S)
    .cross(Cross::Center);
    let body = column(vec![info.el(), gap(S as u32), progress(frac).el(), gap(M as u32), t1.el(), gap(S as u32), t2.el(), gap(S as u32), size.el()]).padding((L, MARGIN, XL, MARGIN));
    panel(body.el(), AppMsg::Swallow).el()
}

// ---------------------------------------------------------------- cards

fn card_buttons(items: Vec<(&str, AppMsg, bool)>) -> E {
    let mut r = row(vec![]).gap(S);
    for (name, m, primary_) in items {
        let b: E = if primary_ { primary(name, m).el() } else { secondary(name, m).el() };
        r = r.flex(1, b);
    }
    r.el()
}

fn close_msg() -> AppMsg {
    msg(Msg::Close)
}

/// The card over the page for the open popup, if any.
pub fn overlay_cards(app: &App) -> Option<E> {
    let p = app.readx.ui.popup.as_ref()?;
    let head = |title: &str, sub: Option<String>| -> E {
        let mut c = column(vec![label(title, TITLE).lines(1).el()]);
        if let Some(s) = sub {
            c = c.push(label(s, CAPTION).lines(1).el());
        }
        row(vec![]).flex(1, c.el()).push(icon_button(Icon::Close, close_msg()).el()).cross(Cross::Center).el()
    };
    let body: Vec<E> = match p {
        Popup::Define { sel, dict, pages, at, found } => {
            let mut v = vec![head(sel.text.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '-'), (!dict.is_empty()).then(|| dict.clone())), gap(S as u32)];
            v.push(label(pages.get(*at).cloned().unwrap_or_default(), BODY_SERIF).lines(9).el());
            if pages.len() > 1 {
                v.push(
                    row(vec![icon_button(Icon::Back, msg(Msg::DefPage(-1))).enabled(*at > 0).el()])
                        .spacer()
                        .push(label(format!("{} / {}", at + 1, pages.len()), CAPTION).el())
                        .spacer()
                        .push(icon_button(Icon::Forward, msg(Msg::DefPage(1))).enabled(*at + 1 < pages.len()).el())
                        .cross(Cross::Center)
                        .el(),
                );
            }
            v.push(gap(S as u32));
            let _ = found;
            v.push(card_buttons(vec![("Highlight", msg(Msg::Highlight), false), ("Note", msg(Msg::NoteStart), false), ("Select", msg(Msg::Pick), false)]));
            v
        }
        Popup::Selected(sel) => vec![
            head("Selection", None),
            gap(S as u32),
            label(&sel.text, BODY_SERIF).lines(6).el(),
            gap(M as u32),
            card_buttons(vec![("Highlight", msg(Msg::Highlight), true), ("Note", msg(Msg::NoteStart), false), ("Close", close_msg(), false)]),
        ],
        Popup::Picking { sel, .. } => vec![
            head("Select text", Some(format!("From \u{201c}{}\u{201d}", sel.text.trim()))),
            gap(S as u32),
            label("Tap the last word of the passage.", BODY).lines(2).el(),
            gap(M as u32),
            card_buttons(vec![("Highlight word", msg(Msg::Highlight), false), ("Cancel", close_msg(), false)]),
        ],
        Popup::Foot { text, .. } => vec![head("Note", None), gap(S as u32), label(text, BODY_SERIF).lines(9).el(), gap(M as u32), card_buttons(vec![("Go to", msg(Msg::FootGo), true), ("Close", close_msg(), false)])],
    };
    let card = panel(column(body).padding((S, MARGIN, XL, MARGIN)).el(), AppMsg::Swallow);
    Some(column(vec![]).spacer().push(card.el()).el())
}

// ---------------------------------------------------------------- pages

pub fn view(app: &mut App, page: Page) -> E {
    match page {
        Page::Main => hub_view(app),
        Page::Zones => zones_view(app),
        Page::Dict => dict_view(app),
        Page::Stats => stats_view(app),
        Page::GoTo => goto_view(app),
        Page::Annots => annots_view(app),
        Page::Note => note_view(app),
        Page::View => view_view(app),
    }
}

fn hub_view(app: &mut App) -> E {
    let body = column(vec![header("Reading controls").back(AppMsg::Back).el()].into_iter().chain(settings_rows(app).into_iter().skip(1)).collect());
    frame(app, body.el(), None, false)
}

fn nav(title: &str, value: Option<String>, to: Page, last: bool) -> E {
    let mut items: Vec<E> = vec![];
    if let Some(v) = value {
        items.push(label(v, BODY.color(INK_2)).lines(1).el());
    }
    items.push(icon(Icon::ChevronRight).size(32).grey(INK_2).el());
    let mut r = list_row(title).trailing(Trailing::El(row(items).gap(S).el())).on_tap(msg(Msg::Open(to)));
    if last {
        r = r.no_divider();
    }
    r.el()
}

pub fn settings_rows(app: &App) -> Vec<E> {
    let dict = app.prefs.str("readx.dict").and_then(|p| app.readx.dicts.iter().find(|d| d.ifo.to_string_lossy() == p)).map(|d| d.name.clone());
    vec![
        section("Reading"),
        nav("Tap zones", None, Page::Zones, false),
        nav("Dictionary", dict, Page::Dict, false),
        nav("Reading statistics", None, Page::Stats, true),
    ]
}

fn zones_view(app: &mut App) -> E {
    let z = app.readx.zones.clone();
    let mut rows: Vec<E> = vec![header("Tap zones").back(AppMsg::Back).el()];
    rows.push(note("Tap a zone's action to change it. The page is drawn here as it is at the reader."));
    rows.push(center(Diagram::new(z.clone()).el()).el());
    rows.push(gap(M as u32));
    for zone in Zone::ALL {
        let size = z.size(zone);
        let sub = if size == 0 && matches!(zone, Zone::Top | Zone::Bottom) { "off".to_string() } else { format!("{} {} %", zone.size_name(), size) };
        let r = row(vec![])
            .flex(1, column(vec![label(zone.name(), BODY).el(), label(sub, CAPTION).el()]).el())
            .push(icon_button(Icon::Minus, msg(Msg::ZoneStep(zone, -1))).el())
            .push(icon_button(Icon::Plus, msg(Msg::ZoneStep(zone, 1))).el())
            .push(sized(Some(196), None, secondary(z.action(zone).name(), msg(Msg::ZoneAction(zone))).el()).el())
            .gap(S)
            .cross(Cross::Center);
        rows.push(sized(None, Some(ROW_H), padding((0, MARGIN, 0, MARGIN), r.el()).el()).el());
    }
    rows.push(toggle_row("Swap the page keys", z.swap_keys, msg(Msg::SwapKeys)));
    rows.push(padding((S, MARGIN, 0, MARGIN), quiet("Reset the zones", msg(Msg::ZonesReset)).el()).el());
    frame(app, column(rows).el(), None, false)
}

fn dict_view(app: &mut App) -> E {
    let dir = app.readx.dict_dir();
    let chosen = app.prefs.str("readx.dict").unwrap_or("").to_string();
    let infos = app.readx.dicts.clone();
    let any = chosen.is_empty() || infos.iter().any(|d| d.ifo.to_string_lossy() == chosen);
    let mut rows: Vec<E> = vec![header("Dictionary").back(AppMsg::Back).el(), gap(S as u32)];
    if infos.is_empty() {
        rows.push(note("No dictionary found."));
    }
    for (i, d) in infos.iter().enumerate() {
        let on = d.ifo.to_string_lossy() == chosen || (chosen.is_empty() || !any) && i == 0;
        let r = list_row(&d.name)
            .subtitle(d.ifo.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default())
            .trailing(if on { Trailing::El(icon(Icon::Check).size(32).el()) } else { Trailing::None })
            .on_tap(msg(Msg::PickDict(Some(i))));
        rows.push(r.el());
    }
    rows.push(gap(L as u32));
    rows.push(note(format!("Hold a word in the book to look it up. Put StarDict dictionaries (name.ifo, name.idx, name.dict or name.dict.dz) in {}.", dir.display())));
    frame(app, column(rows).el(), None, false)
}

fn stats_view(app: &mut App) -> E {
    let st = &app.readx.stats;
    let today = stats::day_of(app.now, app.readx.utc_off);
    let mut rows: Vec<E> = vec![header("Statistics").back(AppMsg::Back).el()];
    let kv = |name: &str, value: String| -> E {
        let r = row(vec![label(name, BODY.color(INK_2)).el()]).spacer().push(label(value, BODY).el());
        column(vec![padding((M, MARGIN, M, MARGIN), r.el()).el(), divider().inset(MARGIN).el()]).el()
    };
    if let (Some(r), Some(b)) = (&app.reader, &app.readx.book) {
        let t = st.books.get(&b.bid).cloned().unwrap_or_default();
        let spp = st.secs_per_page(&b.bid);
        let end = r.chapter_end(r.page);
        let left = |pages: usize| -> String {
            match spp {
                Some(s) => format!("about {}", stats::duration((pages as f32 * s) as u64)),
                None => "not enough reading yet".to_string(),
            }
        };
        rows.push(section("This book"));
        rows.push(kv("Time read", stats::duration(t.tally.secs)));
        rows.push(kv("Pages turned", t.tally.pages.to_string()));
        rows.push(kv("Left in this chapter", format!("{} pages, {}", end.saturating_sub(r.page + 1), left(end.saturating_sub(r.page + 1)))));
        rows.push(kv("Left in the book", format!("{} pages, {}", r.pages.saturating_sub(r.page + 1), left(r.pages.saturating_sub(r.page + 1)))));
    }
    let d = st.day(today);
    rows.push(section("Today"));
    rows.push(kv("Time read", stats::duration(d.secs)));
    rows.push(kv("Pages turned", d.pages.to_string()));
    rows.push(section("Last 7 days"));
    let names = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let data: Vec<(String, u64)> = st.last_days(today, 7).into_iter().map(|(day, t)| (names[(day + 3).rem_euclid(7) as usize].to_string(), t.secs)).collect();
    rows.push(padding((0, MARGIN, 0, MARGIN), Bars { data, r: ZERO }.el()).el());
    let top = st.top_books(3);
    if !top.is_empty() {
        rows.push(section("Most read"));
        for (_, b) in top {
            let t = if b.title.is_empty() { "Untitled".to_string() } else { b.title.clone() };
            rows.push(list_row(t).title_style(BOOK_TITLE).trailing(Trailing::Text(stats::duration(b.tally.secs))).el());
        }
    }
    frame(app, column(rows).el(), None, false)
}

fn goto_view(app: &mut App) -> E {
    let (cur, max) = super::go_value(app);
    let pct = app.readx.ui.go_percent;
    let typed = !app.readx.ui.go_digits.is_empty();
    let big = TextStyle::new(Family::Serif, 40.0, 600, 1.1);
    let value = row(vec![icon_button(Icon::Minus, msg(Msg::GoStep(-1))).el()])
        .spacer()
        .push(label(if typed { app.readx.ui.go_digits.clone() } else { cur.to_string() }, if typed { big } else { big.color(INK_3) }).center().el())
        .push(label(if pct { " %" } else { "" }, big).el())
        .spacer()
        .push(icon_button(Icon::Plus, msg(Msg::GoStep(1))).el())
        .cross(Cross::Center);
    let of = if pct { "of the book".to_string() } else { format!("of {max}") };
    let keys: Vec<E> = (1..=9u8)
        .map(|d| secondary(d.to_string(), msg(Msg::GoDigit(d))).el())
        .chain([secondary("", msg(Msg::GoBack)).icon(Icon::Backspace).el(), secondary("0", msg(Msg::GoDigit(0))).el(), primary("Go", msg(Msg::GoApply)).el()])
        .collect();
    let body = column(vec![
        header("Go to").back(AppMsg::Back).el(),
        gap(M as u32),
        padding((0, MARGIN, 0, MARGIN), segmented(vec!["Page".into(), "Percent".into()], pct as usize, |i| msg(Msg::GoPercent(i == 1))).el()).el(),
        gap(XL as u32),
        padding((0, MARGIN, 0, MARGIN), value.el()).el(),
        center(label(of, BODY.color(INK_2)).el()).el(),
        gap(XL as u32),
        padding((0, MARGIN, 0, MARGIN), grid(3, M, M, keys).el()).el(),
    ]);
    frame(app, body.el(), None, false)
}

fn place_of(app: &App, m: &Mark) -> Option<usize> {
    let doc = app.reader.as_ref()?.doc()?;
    doc.page_of(&m.loc.parse::<rosie_reader::Location>().ok()?).ok()
}

fn annots_view(app: &mut App) -> E {
    let tab = app.readx.ui.tab;
    let marks: Vec<(usize, Mark)> = app.readx.book.as_ref().map(|b| b.ann.of_kind(tab.kind()).into_iter().map(|i| (i, b.ann.marks[i].clone())).collect()).unwrap_or_default();
    let mut sorted: Vec<(usize, Mark, Option<usize>)> = marks.into_iter().map(|(i, m)| {
        let p = place_of(app, &m);
        (i, m, p)
    }).collect();
    sorted.sort_by_key(|(_, m, p)| (p.unwrap_or(usize::MAX), m.at));
    let (range, pages) = page_range(sorted.len(), PER_PAGE, app.page);
    app.pages = pages;
    app.page = app.page.min(pages - 1);
    let mut list = column(vec![]);
    let n = range.len();
    for (k, (i, m, p)) in sorted[range].iter().enumerate() {
        let at = p.map(|p| format!("page {}", p + 1)).unwrap_or_default();
        let place = [m.chapter.clone(), at].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" \u{b7} ");
        let (title, sub) = match tab {
            Tab::Bookmarks => (if m.text.is_empty() { place.clone() } else { m.text.clone() }, place),
            Tab::Highlights => (m.text.clone(), place),
            Tab::Notes => (m.note.clone(), format!("\u{201c}{}\u{201d} \u{b7} {}", m.text, place)),
        };
        let mut r = list_row(title).subtitle(sub).trailing(Trailing::El(icon_button(Icon::Close, msg(Msg::Delete(*i))).el())).on_tap(msg(Msg::Jump(*i)));
        if k + 1 == n {
            r = r.no_divider();
        }
        list = list.push(r.el());
    }
    let empty = match tab {
        Tab::Bookmarks => "No bookmarks yet. Bookmark a page from the reader menu.",
        Tab::Highlights => "No highlights yet. Hold a word and choose Highlight.",
        Tab::Notes => "No notes yet. Hold a word and choose Note.",
    };
    let content: E = if n == 0 { center(padding((0, XXL, 0, XXL), label(empty, BODY.color(INK_2)).center().lines(3).el()).el()).el() } else { list.el() };
    let seg = segmented(Tab::ALL.iter().map(|t| t.name().to_string()).collect(), Tab::ALL.iter().position(|t| *t == tab).unwrap_or(0), |i| msg(Msg::Tab(Tab::ALL[i.min(2)])));
    let mut foot = column(vec![]).gap(S).padding((S, MARGIN, M, MARGIN));
    if let Some(e) = &app.readx.ui.exported {
        foot = foot.push(label(e, CAPTION).lines(2).el());
    }
    foot = foot.push(primary("Export to Markdown", msg(Msg::Export)).el());
    let body = column(vec![header("Notes").back(AppMsg::Back).el(), padding((0, MARGIN, S, MARGIN), seg.el()).el()]).flex(1, content).push(pager_row(app, pages)).push(foot.el());
    frame(app, body.el(), None, false)
}

fn note_view(app: &mut App) -> E {
    let ui = &app.readx.ui;
    let quote = ui.note_sel.as_ref().map(|s| s.text.clone()).unwrap_or_default();
    let body = column(vec![
        header("Note").back(AppMsg::Back).el(),
        padding((S, MARGIN, S, MARGIN), label(format!("\u{201c}{quote}\u{201d}"), BODY_SERIF.color(INK_2)).lines(3).el()).el(),
        padding((S, MARGIN, S, MARGIN), text_field(&ui.note, "Write a note").focused(true).el()).el(),
    ])
    .flex(1, spacer_el())
    .push(keyboard(ui.note_kb, |k| msg(Msg::Key(k))).enter_label("Save").el());
    frame(app, body.el(), None, false)
}

fn view_view(app: &mut App) -> E {
    let Some(r) = &app.reader else { return frame(app, column(vec![header("View").back(AppMsg::Back).el()]).el(), None, false) };
    let fixed = r.doc().is_some_and(|d| d.is_fixed_layout());
    let is_pdf = r.path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
    let v = r.view.clone();
    let refresh = app.readx.book.as_ref().and_then(|b| b.ann.setting("refresh")).and_then(|s| s.parse::<u32>().ok());
    let vm = |m: ViewMsg| msg(Msg::View(m));
    let mut rows: Vec<E> = vec![header("View").back(AppMsg::Back).el(), gap(S as u32)];
    let opts: [(&str, Option<u32>); 5] = [("Auto", None), ("4", Some(4)), ("8", Some(8)), ("16", Some(16)), ("Never", Some(0))];
    let sel = opts.iter().position(|(_, o)| *o == refresh).unwrap_or(0);
    rows.push(seg_row("Full refresh", &opts.map(|o| o.0), sel, move |i| msg(Msg::Refresh(opts[i.min(4)].1))));
    rows.push(note("Pages between full refreshes. Auto follows the setting in Settings, Display."));
    if fixed {
        rows.push(seg_row("Fit", &["Page", "Width", "Height"], v.fit as usize, move |i| msg(Msg::View(ViewMsg::Fit([Fit::Page, Fit::Width, Fit::Height][i.min(2)])))));
        rows.push(stepper("Zoom", format!("{} %", (v.zoom * 100.0).round() as u32), vm(ViewMsg::Zoom(-1)), vm(ViewMsg::Zoom(1)), v.zoom > view::ZOOMS[0], v.zoom < view::ZOOMS[view::ZOOMS.len() - 1]));
        let cm = match v.crop {
            Crop::None => 0,
            Crop::Auto => 1,
            Crop::Manual { .. } => 2,
        };
        rows.push(seg_row("Crop margins", &["None", "Auto", "Manual"], cm, |i| msg(Msg::View(ViewMsg::CropMode(i as u8)))));
        if cm == 2 {
            let mg = view::margins(&v.crop);
            for pair in Side::ALL.chunks(2) {
                let mut rw = row(vec![]).gap(L).cross(Cross::Center);
                for s in pair {
                    let i = Side::ALL.iter().position(|x| x == s).unwrap_or(0);
                    let cell = row(vec![sized(Some(90), None, label(s.name(), CAPTION.color(INK)).el()).el()])
                        .push(icon_button(Icon::Minus, vm(ViewMsg::CropStep(*s, -1))).el())
                        .push(sized(Some(64), None, label(format!("{} %", mg[i]), LABEL).center().el()).el())
                        .push(icon_button(Icon::Plus, vm(ViewMsg::CropStep(*s, 1))).el());
                    rw = rw.flex(1, cell.el());
                }
                rows.push(sized(None, Some(64), padding((0, MARGIN, 0, MARGIN), rw.el()).el()).el());
            }
        }
        rows.push(seg_row("Columns", &["One", "Two"], (v.columns == 2) as usize, |i| msg(Msg::View(ViewMsg::Columns(i as u8 + 1)))));
        rows.push(stepper("Contrast", format!("{:.1}", v.contrast), vm(ViewMsg::Contrast(-1)), vm(ViewMsg::Contrast(1)), v.contrast > 0.5, v.contrast < 2.5));
        rows.push(stepper("Gamma", format!("{:.1}", v.gamma), vm(ViewMsg::Gamma(-1)), vm(ViewMsg::Gamma(1)), v.gamma > 0.5, v.gamma < 2.5));
        rows.push(toggle_row("Landscape", v.landscape, vm(ViewMsg::Landscape(!v.landscape))));
    }
    if is_pdf {
        let on = !fixed;
        rows.push(toggle_row("Reflow the text", on, vm(ViewMsg::Reflow(!on))));
    }
    if fixed {
        rows.push(padding((S, MARGIN, 0, MARGIN), quiet("Reset the view", vm(ViewMsg::Reset)).el()).el());
        rows.push(note("Swipe up or down to pan a zoomed page; page keys pan before they turn the page. Holding a word works on the whole page view only."));
    } else if !is_pdf {
        rows.push(note("Fit, zoom, crop and columns are for PDF, comics and DjVu. Text size and fonts are under Font."));
    }
    frame(app, column(rows).el(), None, false)
}

// ---------------------------------------------------------------- sim pictures

pub fn sim_shots(app: &mut App, p: &mut Platform, state: &SimHandle, out: &Path) -> io::Result<()> {
    super::fixtures::sim_shots(app, p, state, out)
}

#[allow(dead_code)]
fn _unused(_: Action) {}
