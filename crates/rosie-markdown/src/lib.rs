//! Markdown rendered with rosie-ui: parsed once into blocks, laid out (word-wrapped) for a
//! width, paged for a height. Lines are never cut by a page break.
//!
//! ```ignore
//! let mut md = MarkdownView::new("# Notes\n\nSome *text*.");
//! md.layout(&mut text, 745);
//! let pages = md.page_count(1000);
//! md.draw(&mut text, &mut canvas, Rect::new(40, 40, 745, 1000), md.page());
//! // page keys: `md.next_page(1000)` / `md.prev_page()`
//! ```

mod parse;

use parse::{parse, Block, Inline, Span};
use rosie_ui::canvas::Canvas;
use rosie_ui::text::{Align, Text};
use rosie_ui::theme::{self, Family, TextStyle};
use rosie_ui::Rect;

pub use parse::{Block as MdBlock, Inline as MdInline, Span as MdSpan};

/// Fonts and sizes. Headings are the body style scaled and bold.
#[derive(Clone, Copy, Debug)]
pub struct MarkdownStyle {
    pub body: TextStyle,
    /// Size factor of h1, h2, h3 (h4 and below use 1.0, still bold).
    pub heading_scale: [f32; 3],
}

impl Default for MarkdownStyle {
    fn default() -> Self {
        MarkdownStyle { body: theme::BODY_SERIF, heading_scale: [1.6, 1.35, 1.15] }
    }
}

/// One drawn piece of text (a word, a word glued to punctuation in another style, or a
/// run of code). Spaces inside inline code are pieces with empty text.
#[derive(Clone, Debug)]
struct Piece {
    x: i32,
    w: u32,
    /// Offset from the top of the line box.
    dy: u32,
    text: String,
    style: TextStyle,
    underline: bool,
    code_bg: bool,
}

#[derive(Clone, Debug, Default)]
struct Line {
    /// Top of the space before this line (block gap), then the line box of height `h`.
    y: i32,
    pad: u32,
    h: u32,
    pieces: Vec<Piece>,
    /// Quote bars: x and whether the quote starts at this line.
    bars: Vec<(i32, bool)>,
    /// Code block background (x0, x1) with borders flags (top, bottom).
    code_bg: Option<(i32, i32, bool, bool)>,
    rule: Option<(i32, i32)>,
    /// Keep this line on the same page as the next (headings).
    keep_next: bool,
}

impl Line {
    fn top(&self) -> i32 {
        self.y + self.pad as i32
    }
    fn bottom(&self) -> i32 {
        self.top() + self.h as i32
    }
}

struct Laid {
    width: u32,
    scale: f32,
    lines: Vec<Line>,
}

pub struct MarkdownView {
    blocks: Vec<Block>,
    style: MarkdownStyle,
    laid: Option<Laid>,
    /// Page ranges (line index ranges) for the height they were made for.
    pages: Option<(u32, Vec<std::ops::Range<usize>>)>,
    page: usize,
}

const GAP: u32 = 14;
const HEADING_GAP: u32 = 26;
const ITEM_GAP: u32 = 6;
const QUOTE_INDENT: i32 = 28;
const CODE_PAD: i32 = 10;

#[derive(Clone, Copy)]
struct Ctx {
    x: i32,
    w: i32,
}

struct Builder<'a> {
    text: &'a mut Text,
    style: MarkdownStyle,
    lines: Vec<Line>,
    bars: Vec<i32>,
    /// Bars that start at the next emitted line.
    new_bars: usize,
    marker: Option<(String, i32)>,
    gap: u32,
}

impl MarkdownView {
    pub fn new(md: &str) -> Self {
        MarkdownView { blocks: parse(md), style: MarkdownStyle::default(), laid: None, pages: None, page: 0 }
    }

    pub fn with_style(mut self, style: MarkdownStyle) -> Self {
        self.style = style;
        self.laid = None;
        self.pages = None;
        self
    }

    /// The parsed blocks.
    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    /// Lay out for `width` px (cached for the same width and text scale).
    pub fn layout(&mut self, text: &mut Text, width: u32) {
        if self.laid.as_ref().is_some_and(|l| l.width == width && l.scale == text.scale()) {
            return;
        }
        let mut b = Builder {
            text,
            style: self.style,
            lines: Vec::new(),
            bars: Vec::new(),
            new_bars: 0,
            marker: None,
            gap: 0,
        };
        b.blocks(&self.blocks, Ctx { x: 0, w: width as i32 }, 0);
        let scale = b.text.scale();
        let lines = b.lines;
        self.laid = Some(Laid { width, scale, lines });
        self.pages = None;
        self.page = 0;
    }

    /// Height in px of the whole document at the laid-out width (0 before `layout`).
    pub fn content_height(&self) -> u32 {
        self.laid.as_ref().and_then(|l| l.lines.last()).map_or(0, |l| l.bottom().max(0) as u32)
    }

    /// Number of laid-out lines.
    pub fn line_count(&self) -> usize {
        self.laid.as_ref().map_or(0, |l| l.lines.len())
    }

    /// Plain text of each laid-out line (for tests and search).
    pub fn plain_lines(&self) -> Vec<String> {
        let Some(l) = &self.laid else { return Vec::new() };
        l.lines
            .iter()
            .map(|ln| {
                let mut s = String::new();
                let mut end = i32::MIN;
                for p in &ln.pieces {
                    if !s.is_empty() && p.x > end + 1 && !p.text.is_empty() {
                        s.push(' ');
                    }
                    s.push_str(&p.text);
                    end = p.x + p.w as i32;
                }
                s
            })
            .collect()
    }

    fn pages_for(&mut self, height: u32) -> &[std::ops::Range<usize>] {
        if self.pages.as_ref().map(|p| p.0) != Some(height) {
            let lines = self.laid.as_ref().map_or(&[][..], |l| &l.lines[..]);
            self.pages = Some((height, paginate(lines, height)));
        }
        &self.pages.as_ref().unwrap().1
    }

    /// Pages of `height` px (at least 1). Needs `layout` first.
    pub fn page_count(&mut self, height: u32) -> usize {
        self.pages_for(height).len().max(1)
    }

    /// The line range shown on `page` (clamped), for tests and callers that want it.
    pub fn page_lines(&mut self, height: u32, page: usize) -> std::ops::Range<usize> {
        let p = self.pages_for(height);
        p.get(page.min(p.len().saturating_sub(1))).cloned().unwrap_or(0..0)
    }

    /// The current page (see `next_page`, `prev_page`).
    pub fn page(&self) -> usize {
        self.page
    }

    pub fn set_page(&mut self, page: usize) {
        self.page = page;
    }

    /// Go to the next page for a viewport `height` px tall; false at the last page.
    pub fn next_page(&mut self, height: u32) -> bool {
        let n = self.page_count(height);
        if self.page + 1 < n {
            self.page += 1;
            true
        } else {
            false
        }
    }

    /// Go to the previous page; false at the first page.
    pub fn prev_page(&mut self) -> bool {
        if self.page > 0 {
            self.page -= 1;
            true
        } else {
            false
        }
    }

    /// Draw `page` into `rect` (pages are made for `rect.h`). Lays out for `rect.w` first
    /// if needed.
    pub fn draw(&mut self, text: &mut Text, c: &mut Canvas, rect: Rect, page: usize) {
        self.layout(text, rect.w);
        let range = self.page_lines(rect.h, page);
        let Some(laid) = &self.laid else { return };
        if range.is_empty() {
            return;
        }
        let saved = c.get_clip();
        c.clip(Some(saved.map_or(rect, |o| o.intersect(&rect))));
        let first = &laid.lines[range.start];
        let dy = rect.y - first.top();
        for ln in &laid.lines[range.clone()] {
            draw_line(text, c, ln, rect.x, dy, rect.w);
        }
        c.clip(saved);
    }
}

fn paginate(lines: &[Line], height: u32) -> Vec<std::ops::Range<usize>> {
    let mut pages = Vec::new();
    let mut start = 0;
    while start < lines.len() {
        let top = lines[start].top();
        let mut end = start + 1;
        while end < lines.len() && (lines[end].bottom() - top) as i64 <= height as i64 {
            end += 1;
        }
        // Do not strand a heading at the bottom of the page.
        if end < lines.len() {
            let mut e = end;
            while e - 1 > start && lines[e - 1].keep_next {
                e -= 1;
            }
            if e > start {
                end = e;
            }
        }
        pages.push(start..end);
        start = end;
    }
    pages
}

fn draw_line(text: &mut Text, c: &mut Canvas, ln: &Line, x0: i32, dy: i32, _w: u32) {
    let top = ln.top() + dy;
    for &(bx, starts) in &ln.bars {
        let y0 = if starts { top } else { ln.y + dy };
        c.fill_rect(Rect::new(x0 + bx, y0, 4, (top + ln.h as i32 - y0).max(0) as u32), theme::INK_3);
    }
    if let Some((a, b, t, bt)) = ln.code_bg {
        let r = Rect::new(x0 + a, top, (b - a).max(0) as u32, ln.h);
        c.fill_rect(r, theme::FILL);
        c.fill_rect(Rect::new(r.x, r.y, 2, r.h), theme::INK_3);
        c.fill_rect(Rect::new(r.right() - 2, r.y, 2, r.h), theme::INK_3);
        if t {
            c.fill_rect(Rect::new(r.x, r.y, r.w, 2), theme::INK_3);
        }
        if bt {
            c.fill_rect(Rect::new(r.x, r.bottom() - 2, r.w, 2), theme::INK_3);
        }
    }
    if let Some((a, b)) = ln.rule {
        c.fill_rect(Rect::new(x0 + a, top + ln.h as i32 / 2 - 1, (b - a).max(0) as u32, 2), theme::INK_3);
    }
    for p in &ln.pieces {
        let px = x0 + p.x;
        let ph = (p.style.px() * text.scale() * p.style.line_height).ceil() as u32;
        let py = top + p.dy as i32;
        if p.code_bg {
            c.fill_rect(Rect::new(px - 2, py, p.w + 4, ph), theme::FILL);
        }
        if !p.text.is_empty() {
            text.draw(c, &p.text, &p.style, Rect::new(px, py, p.w + 24, ph), Align::Left, None);
        }
        if p.underline {
            c.fill_rect(Rect::new(px, py + ph as i32 - (0.2 * p.style.px() * text.scale()) as i32 - 2, p.w, 2), theme::INK);
        }
    }
}

/// A word of one style within a chunk (chunks are separated by breakable spaces).
struct Part {
    text: String,
    style: TextStyle,
    underline: bool,
    code: bool,
}

enum Tok {
    Chunk(Vec<Part>),
    Space(Option<TextStyle>),
    Break,
}

impl Builder<'_> {
    fn scale(&self) -> f32 {
        self.text.scale()
    }

    fn lh(&self, s: &TextStyle) -> u32 {
        (s.px() * self.scale() * s.line_height).ceil() as u32
    }

    fn span_style(&self, sp: &Span, base: TextStyle) -> TextStyle {
        let mut s = base;
        if sp.code {
            s.family = Family::Mono;
            s.size_pt = base.size_pt * 0.88;
            s.line_height = 1.25;
        }
        if sp.bold {
            s.weight = 700;
        }
        if sp.italic && !sp.code {
            s.italic = true;
        }
        s
    }

    fn blocks(&mut self, blocks: &[Block], cx: Ctx, first_gap: u32) {
        for (i, b) in blocks.iter().enumerate() {
            let g = if i == 0 {
                first_gap
            } else if matches!(b, Block::List { .. }) && first_gap == ITEM_GAP {
                ITEM_GAP
            } else {
                GAP
            };
            self.block(b, cx, g);
        }
    }

    fn block(&mut self, b: &Block, cx: Ctx, gap: u32) {
        let first_block = self.lines.is_empty();
        let gap = if first_block { 0 } else { gap };
        self.gap = gap;
        match b {
            Block::Paragraph(inl) => self.paragraph(inl, cx, self.style.body, false),
            Block::Heading(l, inl) => {
                let mut st = self.style.body;
                let f = self.style.heading_scale.get((*l as usize).saturating_sub(1)).copied().unwrap_or(1.0);
                st.size_pt *= f;
                st.weight = 700;
                st.line_height = 1.2;
                if !first_block {
                    self.gap = gap.max(HEADING_GAP);
                }
                self.paragraph(inl, cx, st, true);
            }
            Block::Code(s) => self.code(s, cx),
            Block::Rule => {
                let mut ln = self.new_line(cx, 16);
                ln.rule = Some((cx.x, cx.x + cx.w));
                self.push(ln);
            }
            Block::Quote(inner) => {
                self.bars.push(cx.x + 6);
                self.new_bars += 1;
                let nx = cx.x + QUOTE_INDENT;
                self.blocks(inner, Ctx { x: nx, w: cx.w - QUOTE_INDENT }, gap);
                self.bars.pop();
                self.new_bars = self.new_bars.saturating_sub(1);
            }
            Block::List { start, items } => {
                let labels: Vec<String> = items
                    .iter()
                    .enumerate()
                    .map(|(i, _)| match start {
                        Some(n) => format!("{}.", n + i as u64),
                        None => "\u{2022}".to_string(),
                    })
                    .collect();
                let body = self.style.body;
                let mw = labels.iter().map(|l| self.text.width(l, &body) as i32).max().unwrap_or(0);
                let indent = (mw + 14).max(26);
                for (i, item) in items.iter().enumerate() {
                    self.marker = Some((labels[i].clone(), cx.x));
                    let fg = if i == 0 { gap } else { ITEM_GAP };
                    if item.is_empty() {
                        let ln = self.new_line(cx, body_h(self));
                        self.push(ln);
                    } else {
                        self.blocks(item, Ctx { x: cx.x + indent, w: cx.w - indent }, fg);
                    }
                    self.marker = None;
                }
            }
        }
    }

    fn new_line(&mut self, _cx: Ctx, h: u32) -> Line {
        let bars: Vec<(i32, bool)> = self
            .bars
            .iter()
            .enumerate()
            .map(|(i, &x)| (x, i >= self.bars.len() - self.new_bars.min(self.bars.len())))
            .collect();
        Line { pad: self.gap, h, bars, ..Default::default() }
    }

    fn push(&mut self, mut ln: Line) {
        ln.y = self.lines.last().map_or(0, |l| l.bottom());
        // After the first line of a block the gap is gone and quote bars carry on.
        self.gap = 0;
        self.new_bars = 0;
        // A list marker sits on the first line of its item.
        if let Some((label, x)) = self.marker.take() {
            let st = self.style.body;
            let w = self.text.width(&label, &st);
            let dy = ln.pieces.first().map_or(0, |p| p.dy);
            ln.pieces.insert(0, Piece { x, w, dy, text: label, style: st, underline: false, code_bg: false });
        }
        self.lines.push(ln);
    }

    fn paragraph(&mut self, inl: &[Inline], cx: Ctx, base: TextStyle, heading: bool) {
        let toks = self.tokens(inl, base);
        self.wrap(toks, cx, base);
        if heading {
            if let Some(l) = self.lines.last_mut() {
                l.keep_next = true;
            }
        }
    }

    fn tokens(&mut self, inl: &[Inline], base: TextStyle) -> Vec<Tok> {
        let mut toks: Vec<Tok> = Vec::new();
        let mut cur: Vec<Part> = Vec::new();
        for i in inl {
            match i {
                Inline::Break => {
                    if !cur.is_empty() {
                        toks.push(Tok::Chunk(std::mem::take(&mut cur)));
                    }
                    toks.push(Tok::Break);
                }
                Inline::Span(sp) => {
                    let st = self.span_style(sp, base);
                    if sp.code {
                        // Inline code keeps its spaces (inside the grey box), never wraps in a word.
                        let mut first = true;
                        for w in sp.text.split(' ') {
                            if !first {
                                cur.push(Part { text: String::new(), style: st, underline: false, code: true });
                                toks.push(Tok::Chunk(std::mem::take(&mut cur)));
                                toks.push(Tok::Space(Some(st)));
                            }
                            first = false;
                            if !w.is_empty() {
                                cur.push(Part { text: w.to_string(), style: st, underline: sp.link, code: true });
                            }
                        }
                        continue;
                    }
                    let t = &sp.text;
                    let mut rest = t.as_str();
                    while !rest.is_empty() {
                        let ws = rest.starts_with(char::is_whitespace);
                        let end = rest.find(|c: char| c.is_whitespace() != ws).unwrap_or(rest.len());
                        let (tok, r) = rest.split_at(end);
                        rest = r;
                        if ws {
                            if !cur.is_empty() {
                                toks.push(Tok::Chunk(std::mem::take(&mut cur)));
                            }
                            if !matches!(toks.last(), Some(Tok::Space(_)) | None) {
                                toks.push(Tok::Space(Some(st)));
                            }
                        } else {
                            cur.push(Part { text: tok.to_string(), style: st, underline: sp.link, code: false });
                        }
                    }
                }
            }
        }
        if !cur.is_empty() {
            toks.push(Tok::Chunk(cur));
        }
        toks
    }

    fn wrap(&mut self, toks: Vec<Tok>, cx: Ctx, base: TextStyle) {
        let base_h = self.lh(&base);
        let mut st = WrapState { pieces: Vec::new(), x: 0, space: None };
        let mut emitted = false;
        let avail = cx.w.max(20);
        for tok in toks {
            match tok {
                Tok::Break => {
                    self.finish(&mut st, cx, base_h);
                }
                Tok::Space(s) => {
                    if st.x > 0 {
                        st.space = s;
                    }
                }
                Tok::Chunk(parts) => {
                    // Measure the pieces of the chunk.
                    let mut ws: Vec<(Part, i32)> = Vec::new();
                    for p in parts {
                        let w = self.text.width(&p.text, &p.style) as i32;
                        ws.push((p, w));
                    }
                    let total: i32 = ws.iter().map(|p| p.1).sum();
                    let sp = st.space.take().map_or(0, |s| self.space_w(&s));
                    if st.x > 0 && st.x + sp + total > avail {
                        self.finish(&mut st, cx, base_h);
                    }
                    let sp = if st.x > 0 { sp } else { 0 };
                    // A space between two code chunks is part of the box.
                    let code_gap = sp > 0 && st.pieces.last().is_some_and(|p| p.code_bg) && ws.first().is_some_and(|p| p.0.code);
                    if code_gap {
                        let s = st.pieces.last().unwrap().style;
                        st.pieces.push(Piece { x: st.x, w: sp as u32, dy: 0, text: String::new(), style: s, underline: false, code_bg: true });
                    }
                    st.x += sp;
                    for (p, w) in ws {
                        self.place(&mut st, cx, base_h, p, w, avail);
                    }
                    emitted = true;
                }
            }
        }
        if !st.pieces.is_empty() || !emitted {
            self.finish(&mut st, cx, base_h);
        }
    }

    fn space_w(&mut self, s: &TextStyle) -> i32 {
        let a = self.text.width("a a", s) as i32;
        let b = self.text.width("aa", s) as i32;
        (a - b).max((s.px() * self.scale() * 0.25) as i32)
    }

    /// Place a part on the current line, splitting it by characters when it is wider than
    /// the whole line.
    fn place(&mut self, st: &mut WrapState, cx: Ctx, base_h: u32, p: Part, w: i32, avail: i32) {
        if st.x + w <= avail || p.text.is_empty() && w == 0 {
            st.push(p, w);
            return;
        }
        let chars: Vec<char> = p.text.chars().collect();
        let mut from = 0;
        while from < chars.len() {
            let room = avail - st.x;
            let (mut lo, mut hi) = (1usize, chars.len() - from);
            // Largest count of chars that fits (at least 1).
            while lo < hi {
                let mid = (lo + hi).div_ceil(2);
                let s: String = chars[from..from + mid].iter().collect();
                if self.text.width(&s, &p.style) as i32 <= room {
                    lo = mid;
                } else {
                    hi = mid - 1;
                }
            }
            let s: String = chars[from..from + lo].iter().collect();
            let sw = self.text.width(&s, &p.style) as i32;
            if sw > room && st.x > 0 {
                self.finish(st, cx, base_h);
                continue;
            }
            st.push(Part { text: s, style: p.style, underline: p.underline, code: p.code }, sw);
            from += lo;
            if from < chars.len() {
                self.finish(st, cx, base_h);
            }
        }
    }

    fn finish(&mut self, st: &mut WrapState, cx: Ctx, base_h: u32) {
        let pieces = std::mem::take(&mut st.pieces);
        st.x = 0;
        st.space = None;
        let h = pieces.iter().map(|p| self.lh(&p.style)).max().unwrap_or(base_h).max(if pieces.is_empty() { base_h } else { 0 });
        let mut ln = self.new_line(cx, h);
        ln.pieces = pieces
            .into_iter()
            .map(|mut p| {
                p.x += cx.x;
                p.dy = h - self.lh(&p.style);
                p
            })
            .collect();
        self.push(ln);
    }

    fn code(&mut self, s: &str, cx: Ctx) {
        let st = self.style.body.family(Family::Mono);
        let mut st = st;
        st.size_pt = self.style.body.size_pt * 0.85;
        st.line_height = 1.3;
        let cell = self.text.width("MMMMMMMMMM", &st).max(10) as i32 / 10;
        let cols = (((cx.w - 2 * CODE_PAD - 4) / cell.max(1)).max(4)) as usize;
        let src = s.trim_end_matches('\n').replace('\t', "    ");
        let mut rows: Vec<String> = Vec::new();
        for l in src.split('\n') {
            let l = l.trim_end_matches('\r');
            let ch: Vec<char> = l.chars().collect();
            if ch.is_empty() {
                rows.push(String::new());
            }
            for c in ch.chunks(cols) {
                rows.push(c.iter().collect());
            }
        }
        let lh = self.lh(&st);
        let n = rows.len();
        for (i, row) in rows.into_iter().enumerate() {
            let top = i == 0;
            let bot = i + 1 == n;
            let h = lh + if top { CODE_PAD as u32 / 2 } else { 0 } + if bot { CODE_PAD as u32 / 2 } else { 0 };
            let mut ln = self.new_line(cx, h);
            ln.code_bg = Some((cx.x, cx.x + cx.w, top, bot));
            if !row.is_empty() {
                let w = row.chars().count() as i32 * cell;
                ln.pieces.push(Piece {
                    x: cx.x + CODE_PAD,
                    w: w as u32,
                    dy: if top { CODE_PAD as u32 / 2 } else { 0 },
                    text: row,
                    style: st,
                    underline: false,
                    code_bg: false,
                });
            }
            self.push(ln);
        }
    }
}

fn body_h(b: &Builder) -> u32 {
    b.lh(&b.style.body)
}

struct WrapState {
    pieces: Vec<Piece>,
    x: i32,
    space: Option<TextStyle>,
}

impl WrapState {
    fn push(&mut self, p: Part, w: i32) {
        self.pieces.push(Piece { x: self.x, w: w as u32, dy: 0, text: p.text, style: p.style, underline: p.underline, code_bg: p.code });
        self.x += w;
    }
}

#[cfg(test)]
mod tests;
