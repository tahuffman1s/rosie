use super::*;
use crate::canvas::GreyImage;
use crate::icons::Icon;
use crate::theme::*;
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq)]
enum Msg {
    A,
    B,
    Long,
    Val(u8),
    Sel(usize),
    Prev,
    Next,
    Tab(usize),
    Back,
    Search,
}

fn ctx(t: &mut Text) -> Ctx<'_> {
    Ctx { text: t }
}
fn block(w: u32, h: u32) -> El<Msg> {
    sized(Some(w), Some(h), spacer_el()).el()
}

fn rects(children: Vec<(Size, El<Msg>)>, f: impl FnOnce(Flex<Msg>) -> Flex<Msg>, vertical: bool) -> Vec<Rect> {
    let mut t = Text::new();
    let mut cx = ctx(&mut t);
    // Wrap each child in a Tappable so its rect is observable through tap().
    let n = children.len();
    let kids: Vec<(Size, El<Msg>)> = children.into_iter().enumerate().map(|(i, (z, c))| (z, tappable(c, Msg::Tab(i)).el())).collect();
    let mut fl = f(if vertical { column(vec![]) } else { row(vec![]) });
    for (z, k) in kids {
        fl = fl.item(z, k);
    }
    fl.layout(&mut cx, Rect::new(100, 200, 300, 400));
    let mut out = vec![Rect::new(0, 0, 0, 0); n];
    for y in 200..600 {
        for x in 100..400 {
            if let Some((Msg::Tab(i), r)) = Widget::<Msg>::tap(&fl, x, y) {
                out[i] = r;
            }
        }
    }
    out
}

#[test]
fn column_layout_math() {
    let rs = rects(
        vec![(Size::Auto, block(10, 30)), (Size::Fixed(50), block(10, 5)), (Size::Flex(1), block(10, 1)), (Size::Flex(3), block(10, 1))],
        |c| c.gap(10).padding((5, 7, 5, 7)),
        true,
    );
    // inner 286 x 390; fixed/auto used 30+50+30 gaps = 110; leftover 280.
    assert_eq!(rs[0], Rect::new(107, 205, 286, 30));
    assert_eq!(rs[1], Rect::new(107, 245, 286, 50));
    assert_eq!(rs[2], Rect::new(107, 305, 286, 70));
    assert_eq!(rs[3], Rect::new(107, 385, 286, 210));
}

#[test]
fn row_layout_cross_and_justify() {
    let rs = rects(vec![(Size::Auto, block(40, 20)), (Size::Auto, block(60, 80))], |r| r.gap(8).cross(Cross::Start), false);
    assert_eq!(rs[0], Rect::new(100, 200, 40, 20));
    assert_eq!(rs[1], Rect::new(148, 200, 60, 80));
    let rs = rects(vec![(Size::Auto, block(40, 20)), (Size::Auto, block(60, 80))], |r| r.gap(8), false);
    assert_eq!(rs[0], Rect::new(100, 200 + 190, 40, 20));
    let rs = rects(vec![(Size::Auto, block(40, 20)), (Size::Auto, block(60, 80))], |r| r.justify(Justify::SpaceBetween), false);
    assert_eq!((rs[0].x, rs[1].right()), (100, 400));
    let rs = rects(vec![(Size::Auto, block(40, 20))], |r| r.justify(Justify::End).cross(Cross::End), false);
    assert_eq!(rs[0], Rect::new(360, 380 + 200, 40, 20));
    let rs = rects(vec![(Size::Auto, block(40, 20))], |r| r.justify(Justify::Center).cross(Cross::Stretch), false);
    assert_eq!(rs[0], Rect::new(230, 200, 40, 400));
}

#[test]
fn grid_cells() {
    let mut t = Text::new();
    let mut cx = ctx(&mut t);
    let kids: Vec<El<Msg>> = (0..5).map(|i| tappable(block(10, 20 + (i % 3) * 10), Msg::Tab(i as usize)).el()).collect();
    let mut g: El<Msg> = grid(2, 20, 10, kids).el();
    assert_eq!(g.measure(&mut cx, 300, 1000), (300, 30 + 10 + 40 + 10 + 30));
    g.layout(&mut cx, Rect::new(0, 0, 300, 500));
    assert_eq!(g.tap(1, 1), Some((Msg::Tab(0), Rect::new(0, 0, 140, 30))));
    assert_eq!(g.tap(200, 1), Some((Msg::Tab(1), Rect::new(160, 0, 140, 30))));
    assert_eq!(g.tap(1, 45), Some((Msg::Tab(2), Rect::new(0, 40, 140, 40))));
    assert_eq!(g.tap(1, 95), Some((Msg::Tab(4), Rect::new(0, 90, 140, 30))));
    assert_eq!(g.tap(150, 5), None);
}

#[test]
fn hit_testing_nested_button() {
    let mut t = Text::new();
    let mut cx = ctx(&mut t);
    let inner = column(vec![label("Title", TITLE).el(), primary("Go", Msg::A).el()]).gap(16).padding(20);
    let mut root: El<Msg> = column(vec![label("Top", BODY).el(), inner.el()]).el();
    root.layout(&mut cx, Rect::new(0, 0, 400, 600));
    // Locate the button: below title.
    let hit = (0..600).find_map(|y| root.tap(200, y)).expect("button found");
    assert_eq!(hit.0, Msg::A);
    assert_eq!(hit.1.h, BUTTON_H);
    assert_eq!(hit.1.w, 360); // stretched
    assert!(root.tap(200, hit.1.y - 3).is_none());
    assert!(root.tap(hit.1.x - 1, hit.1.y + 10).is_none());
    assert!(root.tap(399, 599).is_none());
}

#[test]
fn slider_taps() {
    let mut t = Text::new();
    let mut cx = ctx(&mut t);
    let mut s: El<Msg> = slider(50, 5, Msg::Val).el();
    s.layout(&mut cx, Rect::new(40, 100, 745, 56));
    let mid = 40 + 56 + 8 + (745 - 2 * 64) / 2;
    match s.tap(mid, 128) {
        Some((Msg::Val(v), _)) => assert!((49..=51).contains(&v), "{v}"),
        o => panic!("{o:?}"),
    }
    assert_eq!(s.tap(60, 128).map(|x| x.0), Some(Msg::Val(45)));
    assert_eq!(s.tap(770, 128).map(|x| x.0), Some(Msg::Val(55)));
    assert_eq!(s.tap(40 + 56 + 8 + 1, 128).map(|x| x.0), Some(Msg::Val(0)));
    assert!(s.tap(60, 90).is_none());
}

#[test]
fn segmented_tabbar_pager_header_taps() {
    let mut t = Text::new();
    let mut cx = ctx(&mut t);
    let mut s: El<Msg> = segmented(vec!["Grid".into(), "List".into(), "Authors".into()], 0, Msg::Sel).el();
    s.layout(&mut cx, Rect::new(0, 0, 300, 56));
    assert_eq!(s.tap(150, 20).map(|x| x.0), Some(Msg::Sel(1)));
    assert_eq!(s.tap(290, 20).map(|x| x.0), Some(Msg::Sel(2)));

    let mut tb: El<Msg> = tab_bar(vec![(Icon::Home, "Home".into()), (Icon::Library, "Library".into())], 0, Msg::Tab).el();
    tb.layout(&mut cx, Rect::new(0, 1104, 825, 96));
    assert_eq!(tb.tap(600, 1150).map(|x| x.0), Some(Msg::Tab(1)));

    let mut p: El<Msg> = pager(0, 3, Msg::Prev, Msg::Next).el();
    p.layout(&mut cx, Rect::new(40, 0, 745, 56));
    assert!(p.tap(60, 28).is_none());
    assert_eq!(p.tap(770, 28).map(|x| x.0), Some(Msg::Next));
    let mut p: El<Msg> = pager(2, 3, Msg::Prev, Msg::Next).el();
    p.layout(&mut cx, Rect::new(40, 0, 745, 56));
    assert!(p.tap(770, 28).is_none());
    assert_eq!(p.tap(60, 28).map(|x| x.0), Some(Msg::Prev));

    let mut h: El<Msg> = header("Settings").back(Msg::Back).action(Icon::Search, Msg::Search).el();
    h.layout(&mut cx, Rect::new(0, 40, 825, 72));
    assert_eq!(h.tap(40, 76).map(|x| x.0), Some(Msg::Back));
    assert_eq!(h.tap(790, 76).map(|x| x.0), Some(Msg::Search));
    assert!(h.tap(400, 76).is_none());
}

#[test]
fn tappable_long_press_and_list_row() {
    let mut t = Text::new();
    let mut cx = ctx(&mut t);
    let mut tp: El<Msg> = tappable(block(100, 100), Msg::A).on_long(Msg::Long).el();
    tp.layout(&mut cx, Rect::new(10, 10, 100, 100));
    assert_eq!(tp.long_press(50, 50), Some(Msg::Long));
    assert_eq!(tp.long_press(5, 5), None);
    assert_eq!(tp.tap(50, 50), Some((Msg::A, Rect::new(10, 10, 100, 100))));

    let mut r: El<Msg> = list_row("Wi-Fi").subtitle("Home").trailing(Trailing::Toggle(true)).on_tap(Msg::B).el();
    let (_, h) = r.measure(&mut cx, 825, 1000);
    assert!(h >= ROW_H);
    r.layout(&mut cx, Rect::new(0, 0, 825, h));
    assert_eq!(r.tap(400, 10).map(|x| x.0), Some(Msg::B));
}

#[test]
fn page_range_clamps() {
    assert_eq!(page_range(23, 10, 0), (0..10, 3));
    assert_eq!(page_range(23, 10, 2), (20..23, 3));
    assert_eq!(page_range(23, 10, 9), (20..23, 3));
    assert_eq!(page_range(0, 10, 1), (0..0, 1));
    assert_eq!(page_range(20, 10, 1), (10..20, 2));
}

fn gradient(w: u32, h: u32) -> Rc<GreyImage> {
    let mut pixels = vec![0u8; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            pixels[(y * w + x) as usize] = (60 + (x * 120 / w) + (y * 60 / h)) as u8;
        }
    }
    Rc::new(GreyImage { width: w, height: h, pixels })
}

#[test]
fn render_demo_png() {
    let mut text = Text::new();
    let rows = vec![
        ("Wi-Fi", Some("Connected to Home"), Trailing::Toggle(true)),
        ("Frontlight", None, Trailing::Toggle(false)),
        ("Language", None, Trailing::Text("English".to_string())),
        ("About", Some("Rosie 0.1"), Trailing::Chevron),
    ];
    let mut items: Vec<El<Msg>> = vec![];
    for (t, s, tr) in rows {
        let mut r = list_row::<Msg>(t).trailing(tr).on_tap(Msg::A);
        if let Some(s) = s {
            r = r.subtitle(s);
        }
        items.push(r.el());
    }
    let cover = sized(Some(80), Some(120), image(gradient(200, 200)).el()).el();
    items.push(list_row::<Msg>("The Left Hand of Darkness").title_style(BOOK_TITLE).subtitle("Ursula K. Le Guin").leading(cover).trailing(Trailing::Chevron).no_divider().el());

    let p = |e: El<Msg>| padding((0, MARGIN, 0, MARGIN), e).el();
    let body = column(vec![
        p(segmented(vec!["Grid".into(), "List".into(), "Authors".into(), "Series".into()], 1, Msg::Sel).el()),
        column(items).el(),
        p(slider(60, 5, Msg::Val).icons(Icon::Sun, Icon::Sun).el()),
        p(slider(30, 5, Msg::Val).el()),
        p(row(vec![]).gap(16).flex(1, primary("Open", Msg::A).icon(Icon::Book).el()).flex(1, secondary("Details", Msg::B).el()).push(quiet("Cancel", Msg::B).el()).el()),
        p(progress(0.42).label("42 %").el()),
        p(pager(1, 7, Msg::Prev, Msg::Next).el()),
    ])
    .gap(24)
    .padding((8, 0, 0, 0));
    // list rows already carry the margin themselves: pull them out to full width.
    let mut root: El<Msg> = column(vec![
        status_bar("9:41").wifi(true).battery(76, true).el(),
        header("Settings").action(Icon::Search, Msg::Search).action(Icon::More, Msg::B).el(),
    ])
    .flex(1, body.el())
    .push(tab_bar(vec![(Icon::Home, "Home".into()), (Icon::Library, "Library".into()), (Icon::Settings, "Settings".into())], 2, Msg::Tab).el())
    .el();
    let mut c = Canvas::new(825, 1200);
    render(&mut root, &mut text, &mut c);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/B");
    std::fs::create_dir_all(&dir).unwrap();
    let f = std::fs::File::create(dir.join("widgets.png")).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), c.width, c.height);
    enc.set_color(png::ColorType::Grayscale);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&c.pixels).unwrap();
}

// ---------------------------------------------------------------- keyboard

#[test]
fn keyboard_state_apply() {
    let mut st = KeyboardState::default();
    let mut s = String::new();
    st.apply(KeyPress::Char('a'), &mut s);
    st.apply(KeyPress::Shift, &mut s);
    st.apply(KeyPress::Char('b'), &mut s);
    st.apply(KeyPress::Char('c'), &mut s);
    assert_eq!(s, "aBc");
    assert!(!st.shift);
    st.apply(KeyPress::Shift, &mut s);
    st.apply(KeyPress::Shift, &mut s);
    assert!(st.caps);
    st.apply(KeyPress::Char('d'), &mut s);
    st.apply(KeyPress::Char('e'), &mut s);
    assert_eq!(s, "aBcDE");
    st.apply(KeyPress::Shift, &mut s);
    assert!(!st.caps && !st.shift);
    st.apply(KeyPress::Space, &mut s);
    st.apply(KeyPress::Backspace, &mut s);
    st.apply(KeyPress::Backspace, &mut s);
    assert_eq!(s, "aBcD");
    st.apply(KeyPress::Symbols, &mut s);
    assert!(st.symbols);
    st.apply(KeyPress::Letters, &mut s);
    assert!(!st.symbols);
    assert_eq!(st.apply(KeyPress::Enter, &mut s), Some(KeyPress::Enter));
    assert_eq!(st.apply(KeyPress::Hide, &mut s), Some(KeyPress::Hide));
    assert_eq!(s, "aBcD");
    let mut e = String::new();
    st.apply(KeyPress::Backspace, &mut e);
    assert_eq!(e, "");
}

fn kb_taps(state: KeyboardState) -> (Vec<(KeyPress, Rect)>, Vec<KeyPress>) {
    let mut t = Text::new();
    let mut cx = ctx(&mut t);
    let mut kb = keyboard::<KeyPress>(state, |k| k);
    let (_, h) = Widget::<KeyPress>::measure(&mut kb, &mut cx, 825, 1200);
    assert!((380..=420).contains(&h), "height {h}");
    kb.layout(&mut cx, Rect::new(0, 700, 825, h));
    let mut seen: Vec<(KeyPress, Rect)> = vec![];
    for y in 700..(700 + h as i32) {
        for x in 0..825 {
            if let Some((k, r)) = Widget::<KeyPress>::tap(&kb, x, y) {
                if !seen.iter().any(|(_, q)| *q == r) {
                    seen.push((k, r));
                }
            }
        }
    }
    let all = seen.iter().map(|s| s.0).collect();
    (seen, all)
}

#[test]
fn keyboard_hit_testing() {
    let (seen, all) = kb_taps(KeyboardState::default());
    for (k, r) in &seen {
        assert!(r.h >= 72 && r.w >= 56, "{k:?} {r:?}");
    }
    for c in "1234567890qwertyuiopasdfghjklzxcvbnm,.".chars() {
        assert!(all.contains(&KeyPress::Char(c)), "missing {c}");
    }
    for k in [KeyPress::Shift, KeyPress::Symbols, KeyPress::Space, KeyPress::Backspace, KeyPress::Enter, KeyPress::Hide] {
        assert!(all.contains(&k), "missing {k:?}");
    }
    // Key centres return their own key.
    let mut t = Text::new();
    let mut cx = ctx(&mut t);
    let mut kb = keyboard::<KeyPress>(KeyboardState::default(), |k| k);
    kb.layout(&mut cx, Rect::new(0, 700, 825, 408));
    for (k, r) in &seen {
        let (cxp, cyp) = (r.x + r.w as i32 / 2, r.y + r.h as i32 / 2);
        assert_eq!(Widget::<KeyPress>::tap(&kb, cxp, cyp), Some((*k, *r)));
    }
    assert!(Widget::<KeyPress>::tap(&kb, 10, 600).is_none());
    // Shifted and symbol pages.
    let (_, up) = kb_taps(KeyboardState { shift: true, ..Default::default() });
    assert!(up.contains(&KeyPress::Char('Q')) && !up.contains(&KeyPress::Char('q')));
    let (_, sym) = kb_taps(KeyboardState { symbols: true, ..Default::default() });
    for c in "@-_/:;!?#$%&*()'\"+=,.".chars() {
        assert!(sym.contains(&KeyPress::Char(c)), "symbols missing {c}");
    }
    assert!(sym.contains(&KeyPress::Letters));
}

#[test]
fn text_field_taps() {
    let mut t = Text::new();
    let mut cx = ctx(&mut t);
    let mut f = text_field::<Msg>("hi", "x").on_tap(Msg::A).trailing_icon(Icon::Eye, Msg::B);
    f.layout(&mut cx, Rect::new(40, 100, 745, 64));
    assert_eq!(Widget::<Msg>::tap(&f, 100, 130).map(|m| m.0), Some(Msg::A));
    assert_eq!(Widget::<Msg>::tap(&f, 760, 130).map(|m| m.0), Some(Msg::B));
    assert!(Widget::<Msg>::tap(&f, 10, 130).is_none());
}

#[test]
fn render_keyboard_png() {
    let mut text = Text::new();
    let mut c = Canvas::new(825, 1600);
    c.fill(PAPER);
    let long = "a very long line of text that must scroll so that the end shows";
    let fields = column::<Msg>(vec![
        text_field::<Msg>("", "Network name").on_tap(Msg::A).el(),
        text_field::<Msg>("home-wifi", "Network name").on_tap(Msg::A).focused(true).trailing_icon(Icon::Close, Msg::B).el(),
        text_field::<Msg>("hunter2", "Password").masked(true).trailing_icon(Icon::EyeOff, Msg::B).el(),
        text_field::<Msg>(long, "Search").focused(true).el(),
    ])
    .gap(12);
    let mut y = 0;
    let place = |e: El<Msg>, h: u32, y0: &mut i32, text: &mut Text, c: &mut Canvas| {
        let mut e = e;
        let mut cx = Ctx { text };
        e.layout(&mut cx, Rect::new(0, *y0, 825, h));
        e.draw(&mut cx, c);
        *y0 += h as i32 + 10;
    };
    let pad = |e: El<Msg>| padding((0, MARGIN, 0, MARGIN), e).el();
    place(pad(fields.el()), 64 * 4 + 36, &mut y, &mut text, &mut c);
    let ent = |s: KeyboardState, label: Option<&str>| {
        let mut k = keyboard::<Msg>(s, |_| Msg::A);
        if let Some(l) = label {
            k = k.enter_label(l);
        }
        k.el()
    };
    place(ent(KeyboardState::default(), None), 408, &mut y, &mut text, &mut c);
    place(ent(KeyboardState { shift: true, ..Default::default() }, None), 408, &mut y, &mut text, &mut c);
    place(ent(KeyboardState { symbols: true, ..Default::default() }, Some("Connect")), 408, &mut y, &mut text, &mut c);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/B2/k");
    std::fs::create_dir_all(&dir).unwrap();
    let f = std::fs::File::create(dir.join("keyboard.png")).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), c.width, c.height);
    enc.set_color(png::ColorType::Grayscale);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&c.pixels).unwrap();
}

/// Virtual lists build only the entries of the page shown.
#[test]
fn virtual_list_builds_one_page() {
    use std::cell::RefCell;
    let built = Rc::new(RefCell::new(Vec::<usize>::new()));
    let sink: PageSink = Default::default();
    let mut t = Text::new();
    let mut run = |page: usize, cols: usize, total: usize| {
        built.borrow_mut().clear();
        let b = built.clone();
        let mut p = paged(page, Msg::Prev, Msg::Next)
            .report(sink.clone())
            .grid(cols, 10, 16)
            .uniform(total, 100, move |_, i| {
                b.borrow_mut().push(i);
                tappable(block(10, 10), Msg::Sel(i)).on_long(Msg::Long).el()
            });
        let mut cx = ctx(&mut t);
        p.layout(&mut cx, Rect::new(0, 0, 400, 1000));
        (p, sink.get().unwrap())
    };
    // 1000 px: pager 56 -> 944; rows of 100 + 16 gap -> 8 rows; 3 columns -> 24 per page.
    let (p, i) = run(0, 3, 5000);
    assert_eq!((i.per_page, i.pages, i.first, i.shown), (24, 209, 0, 24));
    assert_eq!(built.borrow().len(), 24);
    assert!(i.used <= i.avail && i.used + 16 + i.next > i.avail, "{i:?}");
    // The shown cells answer taps; the pager is at the bottom.
    assert!(matches!(p.tap(10, 10), Some((Msg::Sel(0), _))));
    assert_eq!(p.long_press(10, 10), Some(Msg::Long));
    assert!(matches!(p.tap(335, 990), Some((Msg::Next, _))));
    // A later page builds its own window only; the last page is short; past the end clamps.
    let (_, i) = run(3, 3, 5000);
    assert_eq!((i.first, i.shown), (72, 24));
    assert_eq!(*built.borrow().first().unwrap(), 72);
    let (_, i) = run(208, 3, 5000);
    assert_eq!((i.first, i.shown), (4992, 8));
    let (_, i) = run(999, 3, 5000);
    assert_eq!((i.page, i.pages), (208, 209));
    // A list that fits has no pager and one page.
    let (p, i) = run(0, 1, 5);
    assert_eq!((i.pages, i.shown, i.per_page), (1, 5, 8));
    assert!(p.tap(335, 990).is_none());
    // Empty.
    let (_, i) = run(0, 1, 0);
    assert_eq!((i.pages, i.shown), (1, 0));
    assert!(built.borrow().is_empty());
}

#[test]
fn list_row_long_press() {
    let mut t = Text::new();
    let mut cx = ctx(&mut t);
    let mut r = list_row::<Msg>("Title").on_tap(Msg::A).on_long(Msg::Long);
    r.layout(&mut cx, Rect::new(0, 0, 400, 80));
    assert_eq!(r.long_press(100, 40), Some(Msg::Long));
    assert!(matches!(r.tap(100, 40), Some((Msg::A, _))));
    assert_eq!(r.long_press(100, 200), None);
    let mut plain = list_row::<Msg>("Title").on_tap(Msg::A);
    plain.layout(&mut cx, Rect::new(0, 0, 400, 80));
    assert_eq!(plain.long_press(100, 40), None);
}
