//! `Paged`: a list or grid that fills its container. At layout time it measures every
//! entry with the real width, packs as many as fit into each page (sections continue
//! across pages, their header repeated), shows the current page and puts the pager at the
//! bottom of the container. The page count is reported through a [`PageSink`].
use super::*;
use crate::theme::{MARGIN, TARGET};
use std::cell::Cell;
use std::rc::Rc;

/// What a `Paged` found at its last layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PageInfo {
    /// The page shown (clamped to `pages - 1`).
    pub page: usize,
    pub pages: usize,
    /// Height available to entries on a page (container minus pager and padding).
    pub avail: u32,
    /// Height the shown page's entries use.
    pub used: u32,
    /// Height of the unit that did not fit and starts the next page (0 on the last page).
    /// On a well-filled page `used + next > avail`.
    pub next: u32,
    /// Tallest single entry (row, grid row or section header + first row).
    pub unit: u32,
    /// Index of the first entry shown (grid: of the first cell) and how many entries are shown.
    pub first: usize,
    pub shown: usize,
    /// Entries per page (virtual lists only; 0 otherwise).
    pub per_page: usize,
}

/// Shared cell a `Paged` writes its [`PageInfo`] into, so the app learns the page count.
pub type PageSink = Rc<Cell<Option<PageInfo>>>;

enum Entry<M> {
    /// A section header; `cont` replaces it at the top of a page that continues the section.
    Head { el: El<M>, cont: Option<El<M>> },
    Item(El<M>),
}

/// One page: entries `start..end`, and the section whose continuation header leads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub cont: Option<usize>,
    pub used: u32,
    /// Height of the unit that opens the next page (0 for the last page).
    pub next: u32,
}

/// Entry kinds and heights for [`paginate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A section header; the value is the height of its continuation header (0: none).
    Head(u32),
    Item,
}

/// Greedy fill: as many entries per page as fit in `avail`. A header is never left at
/// the foot of a page (it moves with its first item); a page that starts inside a section
/// begins with that section's continuation header. An entry taller than a page gets a
/// page to itself.
pub fn paginate(kinds: &[Kind], hs: &[u32], gap: u32, avail: u32) -> Vec<Span> {
    let n = kinds.len();
    let mut spans = vec![];
    let mut i = 0;
    let mut section: Option<usize> = None;
    let unit = |i: usize| -> (usize, u32) {
        match kinds[i] {
            Kind::Head(_) if i + 1 < n && kinds[i + 1] == Kind::Item => (2, hs[i] + gap + hs[i + 1]),
            _ => (1, hs[i]),
        }
    };
    while i < n || spans.is_empty() {
        let cont = match (kinds.get(i), section) {
            (Some(Kind::Item), Some(s)) => match kinds[s] {
                Kind::Head(ch) if ch > 0 => Some(s),
                _ => None,
            },
            _ => None,
        };
        let mut used = cont.map_or(0, |s| match kinds[s] {
            Kind::Head(ch) => ch,
            _ => 0,
        });
        let start = i;
        let mut next = 0;
        while i < n {
            let (k, h) = unit(i);
            let add = if i == start && cont.is_none() { h } else { h + gap };
            if i > start && used + add > avail {
                next = h;
                break;
            }
            if i == start && cont.is_some() && used + add > avail && h <= avail {
                // The continuation header leaves no room: drop it.
                return paginate_inner_fallback(kinds, hs, gap, avail);
            }
            used += add;
            for j in i..i + k {
                if let Kind::Head(_) = kinds[j] {
                    section = Some(j);
                }
            }
            i += k;
        }
        spans.push(Span { start, end: i, cont, used, next });
        if n == 0 {
            break;
        }
    }
    spans
}

/// `paginate` with continuation headers switched off (they did not fit).
fn paginate_inner_fallback(kinds: &[Kind], hs: &[u32], gap: u32, avail: u32) -> Vec<Span> {
    let k: Vec<Kind> = kinds.iter().map(|k| if let Kind::Head(_) = k { Kind::Head(0) } else { Kind::Item }).collect();
    paginate(&k, hs, gap, avail)
}

/// Builds entry `i` of a virtual list (only called for entries on the page shown).
pub type Builder<M> = Box<dyn FnMut(&mut Ctx, usize) -> El<M>>;

/// A virtual list: `total` entries of one height; only the page shown is built.
struct Virtual<M> {
    total: usize,
    unit: u32,
    build: Builder<M>,
    /// The shown entries, `(index, widget)`.
    built: Vec<(usize, El<M>)>,
}

/// Rows of `unit` height (gap `gap`) that fit in `avail`; at least one.
pub fn rows_fit(avail: u32, unit: u32, gap: u32) -> usize {
    (((avail + gap) / (unit + gap).max(1)) as usize).max(1)
}

pub struct Paged<M> {
    entries: Vec<Entry<M>>,
    virt: Option<Virtual<M>>,
    page: usize,
    prev: M,
    next: M,
    sink: Option<PageSink>,
    cols: usize,
    gap_x: i32,
    gap_y: i32,
    pad: Insets,
    always_pager: bool,
    pager_el: Option<Pager<M>>,
    shown: Vec<usize>,
    cont_shown: Option<usize>,
    r: Rect,
}

/// A paged list showing page `page`; `on_prev` / `on_next` are the pager's messages.
pub fn paged<M: Clone>(page: usize, on_prev: M, on_next: M) -> Paged<M> {
    Paged {
        entries: vec![],
        virt: None,
        page,
        prev: on_prev,
        next: on_next,
        sink: None,
        cols: 1,
        gap_x: 0,
        gap_y: 0,
        pad: Insets::default(),
        always_pager: false,
        pager_el: None,
        shown: vec![],
        cont_shown: None,
        r: Rect::new(0, 0, 0, 0),
    }
}

impl<M: Clone> Paged<M> {
    /// A section header. `cont` (e.g. "Reading (continued)") leads a page that continues
    /// the section; without it such a page starts with the section's next row.
    pub fn section(mut self, el: El<M>, cont: Option<El<M>>) -> Self {
        self.entries.push(Entry::Head { el, cont });
        self
    }
    pub fn item(mut self, el: El<M>) -> Self {
        self.entries.push(Entry::Item(el));
        self
    }
    pub fn items(mut self, els: impl IntoIterator<Item = El<M>>) -> Self {
        self.entries.extend(els.into_iter().map(Entry::Item));
        self
    }
    /// A virtual list of `total` entries that all are `unit` px tall (a grid: one cell
    /// row). Only the entries of the page shown are built, by `build(ctx, index)`; the
    /// page size follows from the room (`PageInfo::per_page`). Sections are not supported.
    pub fn uniform(mut self, total: usize, unit: u32, build: impl FnMut(&mut Ctx, usize) -> El<M> + 'static) -> Self {
        self.virt = Some(Virtual { total, unit, build: Box::new(build), built: vec![] });
        self
    }
    /// Lay items out `cols` to a row (sections are not supported in a grid).
    pub fn grid(mut self, cols: usize, gap_x: i32, gap_y: i32) -> Self {
        self.cols = cols.max(1);
        self.gap_x = gap_x;
        self.gap_y = gap_y;
        self
    }
    /// Vertical gap between list entries.
    pub fn gap(mut self, g: i32) -> Self {
        self.gap_y = g;
        self
    }
    /// Padding around the entries (not the pager).
    pub fn padding(mut self, p: impl Into<Insets>) -> Self {
        self.pad = p.into();
        self
    }
    /// Show the pager even when everything fits on one page.
    pub fn always_pager(mut self) -> Self {
        self.always_pager = true;
        self
    }
    pub fn report(mut self, sink: PageSink) -> Self {
        self.sink = Some(sink);
        self
    }
    pub fn len(&self) -> usize {
        self.virt.as_ref().map_or(self.entries.len(), |v| v.total)
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Layout of a virtual list: pick the window of the page, build it, place it.
    fn layout_virtual(&mut self, cx: &mut Ctx, r: Rect) {
        let inner = self.pad.shrink(r);
        let gap = self.gap_y.max(0) as u32;
        let cols = self.cols;
        let cw = sub(inner.w, self.gap_x * (cols as i32 - 1)) / cols as u32;
        let v = self.virt.as_mut().expect("virtual");
        let (total, unit) = (v.total, v.unit);
        let rows = total.div_ceil(cols);
        let mut avail = inner.h;
        let mut fit = rows_fit(avail, unit, gap);
        let with_pager = rows > fit || self.always_pager;
        if with_pager {
            avail = sub(inner.h, TARGET as i32);
            fit = rows_fit(avail, unit, gap);
        }
        let per_page = fit * cols;
        let pages = total.div_ceil(per_page).max(1);
        let page = self.page.min(pages - 1);
        let first = page * per_page;
        let shown = per_page.min(total - first.min(total));
        let shown_rows = shown.div_ceil(cols);
        let used = if shown_rows == 0 { 0 } else { shown_rows as u32 * unit + (shown_rows as u32 - 1) * gap };
        let next = if page + 1 < pages { unit } else { 0 };
        if let Some(s) = &self.sink {
            s.set(Some(PageInfo { page, pages, avail, used, next, unit, first, shown, per_page }));
        }
        v.built.clear();
        for i in first..first + shown {
            let el = (v.build)(cx, i);
            v.built.push((i, el));
        }
        for (k, (_, el)) in v.built.iter_mut().enumerate() {
            let (row, col) = (k / cols, k % cols);
            let x = inner.x + col as i32 * (cw as i32 + self.gap_x);
            let y = inner.y + row as i32 * (unit as i32 + self.gap_y);
            el.layout(cx, Rect::new(x, y, cw, unit));
        }
        self.pager_el = None;
        if with_pager {
            let mut p = pager(page, pages, self.prev.clone(), self.next.clone());
            let pr = Rect::new(r.x + MARGIN, r.bottom() - TARGET as i32, sub(r.w, 2 * MARGIN), TARGET);
            p.layout(cx, pr);
            self.pager_el = Some(p);
        }
    }

    fn el_mut(&mut self, i: usize) -> &mut El<M> {
        match &mut self.entries[i] {
            Entry::Head { el, .. } | Entry::Item(el) => el,
        }
    }
    fn el(&self, i: usize) -> &El<M> {
        match &self.entries[i] {
            Entry::Head { el, .. } | Entry::Item(el) => el,
        }
    }
    fn cont_el(&self, s: usize) -> Option<&El<M>> {
        match &self.entries[s] {
            Entry::Head { cont, .. } => cont.as_ref(),
            _ => None,
        }
    }

    /// Entry kinds and heights at content width `w` (grid: one unit per row of cells).
    fn measure_all(&mut self, cx: &mut Ctx, w: u32, h: u32) -> (Vec<Kind>, Vec<u32>, u32) {
        if self.cols > 1 {
            let cw = sub(w, self.gap_x * (self.cols as i32 - 1)) / self.cols as u32;
            let n = self.entries.len();
            let mut hs = vec![];
            let mut i = 0;
            while i < n {
                let mut rh = 0;
                for j in i..(i + self.cols).min(n) {
                    rh = rh.max(self.el_mut(j).measure(cx, cw, h).1);
                }
                hs.push(rh);
                i += self.cols;
            }
            return (vec![Kind::Item; hs.len()], hs, cw);
        }
        let mut kinds = vec![];
        let mut hs = vec![];
        for e in self.entries.iter_mut() {
            match e {
                Entry::Head { el, cont } => {
                    let ch = cont.as_mut().map_or(0, |c| c.measure(cx, w, h).1.max(1));
                    kinds.push(Kind::Head(ch));
                    hs.push(el.measure(cx, w, h).1);
                }
                Entry::Item(el) => {
                    kinds.push(Kind::Item);
                    hs.push(el.measure(cx, w, h).1);
                }
            }
        }
        (kinds, hs, w)
    }
}

impl<M: Clone> Widget<M> for Paged<M> {
    /// Takes all the room it is given.
    fn measure(&mut self, _: &mut Ctx, max_w: u32, max_h: u32) -> (u32, u32) {
        (max_w, max_h)
    }

    fn layout(&mut self, cx: &mut Ctx, r: Rect) {
        self.r = r;
        if self.virt.is_some() {
            return self.layout_virtual(cx, r);
        }
        let inner = self.pad.shrink(r);
        let (kinds, hs, cw) = self.measure_all(cx, inner.w, inner.h);
        let gap = self.gap_y.max(0) as u32;
        let pager_h = TARGET;
        let mut avail = inner.h;
        let mut spans = paginate(&kinds, &hs, gap, avail);
        let with_pager = spans.len() > 1 || self.always_pager;
        if with_pager {
            avail = sub(inner.h, pager_h as i32);
            spans = paginate(&kinds, &hs, gap, avail);
        }
        let pages = spans.len().max(1);
        let page = self.page.min(pages - 1);
        let sp = spans[page].clone();
        let unit = (0..kinds.len())
            .map(|i| match kinds[i] {
                Kind::Head(_) if i + 1 < kinds.len() && kinds[i + 1] == Kind::Item => hs[i] + gap + hs[i + 1],
                _ => hs[i],
            })
            .max()
            .unwrap_or(0);
        let n_entries = self.entries.len();
        let (first, last) = if self.cols > 1 { (sp.start * self.cols, (sp.end * self.cols).min(n_entries)) } else { (sp.start, sp.end) };
        if let Some(s) = &self.sink {
            s.set(Some(PageInfo { page, pages, avail, used: sp.used, next: sp.next, unit, first, shown: last.saturating_sub(first), per_page: 0 }));
        }
        // Lay out the shown page top-down.
        self.shown.clear();
        self.cont_shown = None;
        let mut y = inner.y;
        if let Some(s) = sp.cont {
            if let Some(Entry::Head { cont: Some(c), .. }) = self.entries.get_mut(s) {
                let h = c.measure(cx, inner.w, avail).1;
                c.layout(cx, Rect::new(inner.x, y, inner.w, h));
                y += h as i32;
                self.cont_shown = Some(s);
            }
        }
        if self.cols > 1 {
            let n = self.entries.len();
            for (k, row) in (sp.start..sp.end).enumerate() {
                if k > 0 || sp.cont.is_some() {
                    y += self.gap_y;
                }
                for c in 0..self.cols {
                    let i = row * self.cols + c;
                    if i >= n {
                        break;
                    }
                    let x = inner.x + c as i32 * (cw as i32 + self.gap_x);
                    self.el_mut(i).layout(cx, Rect::new(x, y, cw, hs[row]));
                    self.shown.push(i);
                }
                y += hs[row] as i32;
            }
        } else {
            for i in sp.start..sp.end {
                if i > sp.start || sp.cont.is_some() {
                    y += self.gap_y;
                }
                self.el_mut(i).layout(cx, Rect::new(inner.x, y, inner.w, hs[i]));
                self.shown.push(i);
                y += hs[i] as i32;
            }
        }
        self.pager_el = None;
        if with_pager {
            let mut p = pager(page, pages, self.prev.clone(), self.next.clone());
            let pr = Rect::new(r.x + MARGIN, r.bottom() - pager_h as i32, sub(r.w, 2 * MARGIN), pager_h);
            p.layout(cx, pr);
            self.pager_el = Some(p);
        }
    }

    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        if let Some(v) = &self.virt {
            for (_, e) in &v.built {
                e.draw(cx, c);
            }
            if let Some(p) = &self.pager_el {
                p.draw(cx, c);
            }
            return;
        }
        if let Some(e) = self.cont_shown.and_then(|s| self.cont_el(s)) {
            e.draw(cx, c);
        }
        for &i in &self.shown {
            self.el(i).draw(cx, c);
        }
        if let Some(p) = &self.pager_el {
            p.draw(cx, c);
        }
    }
    rect_fn!();
    fn tap(&self, x: i32, y: i32) -> Option<(M, Rect)> {
        if let Some(t) = self.pager_el.as_ref().and_then(|p| p.tap(x, y)) {
            return Some(t);
        }
        if let Some(v) = &self.virt {
            return v.built.iter().rev().find_map(|(_, e)| e.tap(x, y));
        }
        if let Some(t) = self.cont_shown.and_then(|s| self.cont_el(s)).and_then(|e| e.tap(x, y)) {
            return Some(t);
        }
        self.shown.iter().rev().find_map(|&i| self.el(i).tap(x, y))
    }
    fn long_press(&self, x: i32, y: i32) -> Option<M> {
        if let Some(v) = &self.virt {
            return v.built.iter().rev().find_map(|(_, e)| e.long_press(x, y));
        }
        self.shown.iter().rev().find_map(|&i| self.el(i).long_press(x, y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(kinds: &[Kind], hs: &[u32], gap: u32, avail: u32) -> Vec<Span> {
        let sp = paginate(kinds, hs, gap, avail);
        // Every entry on exactly one page, in order.
        let mut at = 0;
        for s in &sp {
            assert_eq!(s.start, at);
            at = s.end;
            assert!(s.used <= avail || s.end - s.start <= 2, "{s:?}");
        }
        assert_eq!(at, kinds.len());
        // Non-last pages are full: the next unit would not have fitted.
        for s in &sp[..sp.len() - 1] {
            assert!(s.used + gap + s.next > avail, "{s:?} avail {avail}");
        }
        sp
    }

    #[test]
    fn flat_list_fills_each_page() {
        let k = vec![Kind::Item; 25];
        let h = vec![72; 25];
        let sp = check(&k, &h, 0, 800); // 11 per page
        assert_eq!(sp.len(), 3);
        assert_eq!(sp[0].end, 11);
        assert_eq!(sp[1].end, 22);
    }

    #[test]
    fn sections_continue_with_their_header() {
        // Head(continued 40) 60, then 9 rows of 72, then another section.
        let mut k = vec![Kind::Head(40)];
        let mut h = vec![60];
        k.extend([Kind::Item; 9]);
        h.extend([72; 9]);
        k.push(Kind::Head(40));
        h.push(60);
        k.extend([Kind::Item; 3]);
        h.extend([72; 3]);
        let sp = check(&k, &h, 0, 500); // 60 + 6*72 = 492
        assert_eq!(sp[0].end, 7);
        assert_eq!(sp[1].cont, Some(0));
        assert_eq!(sp[1].start, 7);
    }

    #[test]
    fn header_never_ends_a_page() {
        let k = vec![Kind::Item, Kind::Item, Kind::Head(0), Kind::Item];
        let h = vec![100, 100, 50, 100];
        let sp = check(&k, &h, 0, 260);
        assert_eq!(sp[0].end, 2);
        assert_eq!(sp[1].start, 2);
    }

    #[test]
    fn empty_and_oversized() {
        assert_eq!(paginate(&[], &[], 0, 100).len(), 1);
        let sp = paginate(&[Kind::Item, Kind::Item], &[300, 50], 0, 100);
        assert_eq!(sp.len(), 2);
    }

    #[test]
    fn minimal_pages() {
        // n uniform rows need exactly ceil(n / fit) pages.
        for n in 1..60 {
            let sp = check(&vec![Kind::Item; n], &vec![70; n], 8, 700);
            let fit = (700 + 8) / 78;
            assert_eq!(sp.len(), n.div_ceil(fit as usize));
        }
    }
}
