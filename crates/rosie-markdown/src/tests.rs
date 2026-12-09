use super::*;
use rosie_ui::theme::PAPER;

fn view(md: &str, w: u32) -> (MarkdownView, Text) {
    let mut t = Text::new();
    let mut v = MarkdownView::new(md);
    v.layout(&mut t, w);
    (v, t)
}

#[test]
fn parses_each_element() {
    let md = "# H1\n\npara **b** *i* ***bi*** `c` [t](http://x)\n\n- a\n  - b\n\n1. one\n2. two\n\n> q\n\n---\n\n```\ncode\n```\n";
    let v = MarkdownView::new(md);
    let b = v.blocks();
    assert!(matches!(b[0], Block::Heading(1, _)));
    let Block::Paragraph(p) = &b[1] else { panic!() };
    let spans: Vec<&Span> = p.iter().filter_map(|i| if let Inline::Span(s) = i { Some(s) } else { None }).collect();
    assert!(spans.iter().any(|s| s.text == "b" && s.bold && !s.italic));
    assert!(spans.iter().any(|s| s.text == "i" && s.italic && !s.bold));
    assert!(spans.iter().any(|s| s.text == "bi" && s.italic && s.bold));
    assert!(spans.iter().any(|s| s.text == "c" && s.code));
    assert!(spans.iter().any(|s| s.text == "t" && s.link));
    let Block::List { start: None, items } = &b[2] else { panic!("{:?}", b[2]) };
    assert!(matches!(items[0][1], Block::List { .. }));
    assert!(matches!(&b[3], Block::List { start: Some(1), items } if items.len() == 2));
    assert!(matches!(b[4], Block::Quote(_)));
    assert!(matches!(b[5], Block::Rule));
    assert!(matches!(&b[6], Block::Code(s) if s == "code\n"));
}

#[test]
fn link_url_only_when_text_empty() {
    let (v, _) = view("[text](http://example.com) and [](http://e.org)", 700);
    let s = v.plain_lines().join(" ");
    assert!(s.contains("text") && !s.contains("example.com") && s.contains("http://e.org"), "{s}");
}

#[test]
fn unknown_elements_degrade_to_text() {
    let (v, _) = view("| a | b |\n|---|---|\n| 1 | 2 |\n\n![alt text](x.png)\n\n<div>hi</div>", 700);
    let s = v.plain_lines().join("\n");
    assert!(s.contains("alt text") && s.contains("hi") && s.contains('1'), "{s}");
}

#[test]
fn wrapping_respects_width() {
    let long = "The quick brown fox jumps over the lazy dog ".repeat(20);
    let md = format!("{long}\n\n- {long}\n\n> {long}\n\n```\n{}\n```\n\n{}", "x".repeat(300), "a".repeat(400));
    for w in [200u32, 345, 745] {
        let (v, _) = view(&md, w);
        let laid = v.laid.as_ref().unwrap();
        assert!(laid.lines.len() > 10);
        for ln in &laid.lines {
            for p in &ln.pieces {
                assert!(p.x >= 0 && p.x + p.w as i32 <= w as i32, "w={w} piece {:?} x={} w={}", p.text, p.x, p.w);
            }
        }
    }
}

#[test]
fn heading_bigger_and_bold() {
    let (v, _) = view("# Big\n\nsmall\n\n### three\n\n#### four", 700);
    let l = &v.laid.as_ref().unwrap().lines;
    let (h1, body, h3, h4) = (&l[0].pieces[0].style, &l[1].pieces[0].style, &l[2].pieces[0].style, &l[3].pieces[0].style);
    assert!(h1.size_pt > h3.size_pt && h3.size_pt > body.size_pt && h4.size_pt == body.size_pt);
    assert!(h1.weight >= 700 && h4.weight >= 700 && body.weight < 700);
}

#[test]
fn lists_hang_and_nest() {
    let (v, _) = view("- first item that is long enough to wrap onto a second line for sure yes\n  - nested\n1. one", 260);
    let l = &v.laid.as_ref().unwrap().lines;
    // Marker, then continuation lines start at the same x as the first text.
    assert_eq!(l[0].pieces[0].text, "\u{2022}");
    let text_x = l[0].pieces[1].x;
    assert!(l[1].pieces[0].x == text_x && text_x > 0);
    let nested = l.iter().find(|ln| ln.pieces.iter().any(|p| p.text == "nested")).unwrap();
    assert!(nested.pieces[0].x > text_x - 1);
    assert!(l.iter().any(|ln| ln.pieces.first().is_some_and(|p| p.text == "1.")));
}

#[test]
fn code_block_is_not_reflowed_and_hard_wrapped() {
    let (v, _) = view("```\nfn  main() {\n    x\n}\n\n```", 700);
    let l = v.plain_lines();
    assert_eq!(l[0], "fn  main() {");
    assert!(l[1].starts_with("    x"));
    let (v, _) = view(&format!("```\n{}\n```", "y".repeat(500)), 300);
    let rows = v.plain_lines();
    assert!(rows.len() > 2 && rows.iter().all(|r| r.len() < 60) && rows.concat().len() == 500);
    assert!(v.laid.as_ref().unwrap().lines.iter().all(|l| l.code_bg.is_some()));
}

#[test]
fn quote_has_bars_and_rule_exists() {
    let (v, _) = view("> quoted\n>\n> two\n\n---", 400);
    let l = &v.laid.as_ref().unwrap().lines;
    assert!(l[0].bars.len() == 1 && l[0].bars[0].1 && !l[1].bars.is_empty() && !l[1].bars[0].1);
    assert!(l.last().unwrap().rule.is_some());
}

#[test]
fn hard_break_and_soft_break() {
    let (v, _) = view("one\ntwo  \nthree", 700);
    assert_eq!(v.plain_lines(), vec!["one two", "three"]);
}

#[test]
fn mixed_styles_share_a_line_without_stray_space() {
    let (v, _) = view("a **bold**, and `code` end", 700);
    assert_eq!(v.plain_lines(), vec!["a bold, and code end"]);
}

#[test]
fn pages_cover_every_line_once() {
    let md = (0..60).map(|i| format!("## Part {i}\n\nText {i} {}\n", "word ".repeat(40))).collect::<String>();
    let (mut v, _) = view(&md, 500);
    for h in [150u32, 400, 1000] {
        let n = v.page_count(h);
        assert!(n > 1);
        let mut next = 0;
        for p in 0..n {
            let r = v.page_lines(h, p);
            assert_eq!(r.start, next, "h={h} page {p}");
            assert!(!r.is_empty());
            let l = &v.laid.as_ref().unwrap().lines;
            let top = l[r.start].top();
            let tall = r.len() == 1;
            assert!(tall || l[r.end - 1].bottom() - top <= h as i32);
            next = r.end;
        }
        assert_eq!(next, v.line_count());
    }
    // No heading is the last line of a page that has more.
    let n = v.page_count(400);
    for p in 0..n - 1 {
        let r = v.page_lines(400, p);
        assert!(!v.laid.as_ref().unwrap().lines[r.end - 1].keep_next);
    }
}

#[test]
fn page_helpers_and_cache() {
    let md = "word ".repeat(2000);
    let (mut v, mut t) = view(&md, 400);
    let n = v.page_count(300);
    assert!(n > 2 && v.page() == 0 && !v.prev_page());
    while v.next_page(300) {}
    assert_eq!(v.page(), n - 1);
    assert!(v.prev_page());
    v.layout(&mut t, 400);
    assert_eq!(v.page(), n - 2, "same width keeps the page");
    v.layout(&mut t, 300);
    assert_eq!(v.page(), 0);
}

#[test]
fn empty_document() {
    let (mut v, _) = view("", 400);
    assert_eq!(v.page_count(300), 1);
    assert_eq!(v.line_count(), 0);
}

const NOTES: &str = "# Rosie 0.4 release notes\n\nA **quick tour** of what is new in this release. Thanks to everyone who *tested* the betas on real devices.\n\n## Highlights\n\n- Faster page turns: the reader now uses `partial` refresh for body text and a full refresh every 12 pages.\n- A new **Markdown** viewer for release notes, with:\n  - headings, lists and quotes\n  - [links](https://example.com) shown as their text\n  - ***bold italic*** and inline `code`\n- Dictionary lookups work offline.\n\n### Upgrade steps\n\n1. Copy `rosie.bin` to the device.\n2. Reboot while holding the page key.\n3. Wait for the progress bar to finish.\n\n> Back up your library before upgrading. Reading progress is kept, but custom fonts are not.\n\n---\n\n## Known issues\n\n```\n$ rosie --sim\nerror: no framebuffer at /dev/fb0 (this line is deliberately very long so that it must be wrapped hard)\n```\n\nLine one of a poem  \nline two after a hard break.\n\n#### Small heading\n\nThat is all for now.\n";

#[test]
fn sim_render_png() {
    let mut t = Text::new();
    let mut v = MarkdownView::new(NOTES);
    let (w, h) = (825u32, 1200u32);
    let area = Rect::new(40, 40, w - 80, h - 120);
    v.layout(&mut t, area.w);
    let pages = v.page_count(area.h);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/N/shots");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = std::env::var("CARGO_TARGET_DIR").map(|d| root.join(d).join("shots")).unwrap_or(dir);
    std::fs::create_dir_all(&dir).unwrap();
    for page in 0..pages {
        let mut c = Canvas::new(w, h);
        c.fill(PAPER);
        v.draw(&mut t, &mut c, area, page);
        assert!(c.pixels.iter().filter(|&&p| p < 100).count() > 500);
        let name = if page == 0 { "markdown.png".to_string() } else { format!("markdown-{}.png", page + 1) };
        let f = std::fs::File::create(dir.join(name)).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w, h);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&c.pixels).unwrap();
    }
}
