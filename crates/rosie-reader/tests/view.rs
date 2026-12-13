//! Reader controls: words, links, crop, views, PDF reflow. Fixtures are built here.
use rosie_reader::{Crop, Document, Fit, GreyImage, LinkTarget, Reflow, View};
use std::path::PathBuf;

const PW: u32 = 612;
const PH: u32 = 792;

struct PageSpec {
    content: String,
    annots: String,
}

/// A PDF whose pages are the given content streams (Helvetica as /F1); `annots` is the body of
/// the page's /Annots array. Page i is object 4 + 2*i, its contents 5 + 2*i.
fn make_pdf(pages: &[PageSpec]) -> Vec<u8> {
    let n = pages.len();
    let mut objs: Vec<String> = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        format!("<< /Type /Pages /Kids [{}] /Count {n} >>", (0..n).map(|i| format!("{} 0 R", 4 + 2 * i)).collect::<Vec<_>>().join(" ")),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
    ];
    for (i, p) in pages.iter().enumerate() {
        objs.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {PW} {PH}] /Contents {} 0 R /Resources << /Font << /F1 3 0 R >> >> /Annots [{}] >>",
            5 + 2 * i,
            p.annots
        ));
        objs.push(format!("<< /Length {} >>\nstream\n{}\nendstream", p.content.len(), p.content));
    }
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n", i + 1, o).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for off in offsets {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n", objs.len() + 1, xref).as_bytes());
    out
}

fn text_at(size: u32, x: u32, y: u32, t: &str) -> String {
    format!("BT /F1 {size} Tf {x} {y} Td ({t}) Tj ET\n")
}

/// Page 0: three words and a link to page 1 (destination 300 pt from the bottom);
/// page 1: two columns; page 2: big text in the middle of wide margins.
fn fixture() -> Vec<u8> {
    let p0 = PageSpec {
        content: text_at(24, 200, 400, "Hello Rosie world"),
        annots: "<< /Type /Annot /Subtype /Link /Rect [190 390 420 430] /Border [0 0 0] /Dest [6 0 R /XYZ 0 300 0] >>".into(),
    };
    let mut c1 = String::new();
    for i in 0..30u32 {
        c1.push_str(&text_at(12, 60, 740 - 20 * i, &format!("left column line {i}")));
        c1.push_str(&text_at(12, 330, 740 - 20 * i, &format!("right column line {i}")));
    }
    let p1 = PageSpec { content: c1, annots: String::new() };
    let p2 = PageSpec { content: text_at(36, 250, 400, "Margin"), annots: String::new() };
    make_pdf(&[p0, p1, p2])
}

fn write(name: &str, data: &[u8]) -> PathBuf {
    // A folder per call: the tests run at the same time and several use the same name.
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("rosie-view-test-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, data).unwrap();
    p
}

fn open(name: &str, data: &[u8]) -> Document {
    Document::open(&write(name, data), &Reflow::default()).unwrap()
}

fn dark_bbox(img: &GreyImage, below: u8) -> Option<(u32, u32, u32, u32)> {
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    let mut any = false;
    for y in 0..img.height {
        for x in 0..img.width {
            if img.pixels[(y * img.width + x) as usize] < below {
                any = true;
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    any.then_some((x0, y0, x1, y1))
}

/// Writes a PNG when ROSIE_SCREENS names a directory.
fn save(img: &GreyImage, name: &str) {
    let Ok(dir) = std::env::var("ROSIE_SCREENS") else { return };
    std::fs::create_dir_all(&dir).unwrap();
    let f = std::fs::File::create(format!("{dir}/{name}.png")).unwrap();
    let mut e = png::Encoder::new(std::io::BufWriter::new(f), img.width, img.height);
    e.set_color(png::ColorType::Grayscale);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(&img.pixels).unwrap();
}

#[test]
fn words_and_selection() {
    let doc = open("f.pdf", &fixture());
    assert!(doc.is_fixed_layout());
    let (w, h) = (PW, PH); // 1:1 render
    let words = doc.words(0, w, h).unwrap();
    let texts: Vec<_> = words.iter().map(|x| x.text.as_str()).collect();
    assert_eq!(texts, ["Hello", "Rosie", "world"]);
    // Baseline y=400 from the bottom = 392 from the top; the 24 pt box straddles it.
    for wd in &words {
        let (x, y, bw, bh) = wd.rect;
        assert!(y < 392 && y + bh as i32 > 390, "{wd:?}");
        assert!(bh > 15 && bh < 40 && bw > 20, "{wd:?}");
        assert!(x >= 195, "{wd:?}");
    }
    assert!(words[0].rect.0 < words[1].rect.0 && words[1].rect.0 < words[2].rect.0);
    let half = doc.words(0, w / 2, h / 2).unwrap();
    assert!((half[1].rect.0 * 2 - words[1].rect.0).abs() <= 3);
    let r = words[1].rect;
    let hit = doc.word_at(0, w, h, r.0 + r.2 as i32 / 2, r.1 + r.3 as i32 / 2).unwrap().unwrap();
    assert_eq!(hit.text, "Rosie");
    assert!(doc.word_at(0, w, h, 5, 5).unwrap().is_none());
    let a = (words[0].rect.0 + 3, words[0].rect.1 + 5);
    let b = (words[1].rect.0 + 3, words[1].rect.1 + 5);
    let (t, rects) = doc.text_in(0, w, h, a, b).unwrap();
    assert_eq!(t, "Hello Rosie");
    assert_eq!(rects.len(), 1);
    assert!(rects[0].2 > words[0].rect.2 + words[1].rect.2);
    assert_eq!(doc.text_in(0, w, h, b, a).unwrap().0, "Hello Rosie");
    // Across lines on the two-column page: one rect per line.
    let wp = doc.words(1, w, h).unwrap();
    let l0 = wp.iter().find(|x| x.text == "0").unwrap().rect;
    let l2 = wp.iter().find(|x| x.text == "2").unwrap().rect;
    let (t, rects) = doc.text_in(1, w, h, (l0.0, l0.1), (l2.0, l2.1)).unwrap();
    assert!(t.contains("column line 1"), "{t}");
    assert!(rects.len() >= 3, "{rects:?}");
}

#[test]
fn links_and_footnote_text() {
    let doc = open("f.pdf", &fixture());
    let links = doc.links(0, PW, PH).unwrap();
    assert_eq!(links.len(), 1);
    let l = &links[0];
    assert_eq!(l.target, LinkTarget::Page(1));
    // Rect [190 390 420 430] -> top-left (190, 362), 230 x 40.
    assert!((l.rect.0 - 190).abs() <= 1 && (l.rect.1 - 362).abs() <= 1 && (l.rect.2 as i32 - 230).abs() <= 2 && (l.rect.3 as i32 - 40).abs() <= 2, "{:?}", l.rect);
    // 300 pt from the bottom = 492 from the top = 0.621 of the page.
    let ty = l.target_y.expect("target y");
    assert!((ty - 492.0 / 792.0).abs() < 0.01, "{ty}");
    let t = doc.link_text(l, 200).unwrap();
    assert!(t.contains("column line"), "{t}");
    let short = doc.link_text(l, 10).unwrap();
    assert!(short.chars().count() <= 10, "{short}");
}

#[test]
fn auto_crop_bbox() {
    let doc = open("f.pdf", &fixture());
    let (l, t, r, b) = doc.content_bbox(2).unwrap();
    // "Margin" at x=250.., baseline 392 from the top, 36 pt: ink well inside the page.
    assert!(l > 0.35 && l < 0.42, "{l}");
    assert!(r > 0.55 && r < 0.68, "{r}");
    assert!(t > 0.4 && t < 0.5 && b > 0.49 && b < 0.58, "{t} {b}");
    let (l, _, r, _) = doc.content_bbox(1).unwrap();
    assert!(l < 0.12 && r > 0.65, "{l} {r}");
    let plain = doc.render_view(2, 600, 800, &View::default()).unwrap();
    let cropped = doc.render_view(2, 600, 800, &View { crop: Crop::Auto, ..View::default() }).unwrap();
    let pb = dark_bbox(&plain, 128).unwrap();
    let cb = dark_bbox(&cropped, 128).unwrap();
    assert!(pb.0 > 150, "{pb:?}");
    assert!(cb.2 - cb.0 > 540 && cb.0 < 40, "{cb:?}");
    save(&cropped, "view-cropped");
    let manual = doc.render_view(2, 600, 800, &View { crop: Crop::Manual { left: 0.3, top: 0.4, right: 0.7, bottom: 0.6 }, ..View::default() }).unwrap();
    let mb = dark_bbox(&manual, 128).unwrap();
    assert!(mb.2 - mb.0 > 200 && mb.2 - mb.0 < 300, "{mb:?}");
}

#[test]
fn default_view_equals_render() {
    let doc = open("f.pdf", &fixture());
    let a = doc.render(0, 400, 600).unwrap();
    let b = doc.render_view(0, 400, 600, &View::default()).unwrap();
    assert_eq!((a.width, a.height), (b.width, b.height));
    let diff = a.pixels.iter().zip(&b.pixels).filter(|(x, y)| (**x as i32 - **y as i32).abs() > 64).count();
    assert!(diff < 40, "{diff} pixels differ");
}

#[test]
fn two_columns_zoom_pan_landscape_gamma() {
    let doc = open("f.pdf", &fixture());
    let v = |column| View { columns: 2, column, ..View::default() };
    let c0 = doc.render_view(1, 600, 800, &v(0)).unwrap();
    let c1 = doc.render_view(1, 600, 800, &v(1)).unwrap();
    save(&c0, "view-column0");
    save(&c1, "view-column1");
    assert_eq!((c0.width, c0.height), (600, 800));
    assert!(dark_bbox(&c0, 128).unwrap().2 > 300);
    assert_ne!(c0.pixels, c1.pixels);
    let z = |pan| View { zoom: 2.0, fit: Fit::Width, pan, ..View::default() };
    let tl = doc.render_view(1, 600, 800, &z((0.0, 0.0))).unwrap();
    let br = doc.render_view(1, 600, 800, &z((1.0, 1.0))).unwrap();
    assert_ne!(tl.pixels, br.pixels);
    assert!(dark_bbox(&tl, 128).is_some() && dark_bbox(&br, 128).is_some());
    // Landscape: output is still w x h, the page text now runs along the long side.
    let land = doc.render_view(0, 600, 800, &View { landscape: true, ..View::default() }).unwrap();
    assert_eq!((land.width, land.height), (600, 800));
    save(&land, "view-landscape");
    let lb = dark_bbox(&land, 128).unwrap();
    assert!(lb.3 - lb.1 > lb.2 - lb.0, "text should run vertically: {lb:?}");
    let plain = doc.render_view(0, 600, 800, &View::default()).unwrap();
    let bright = doc.render_view(0, 600, 800, &View { gamma: 2.0, ..View::default() }).unwrap();
    save(&bright, "view-gamma2");
    let sum = |i: &GreyImage| i.pixels.iter().map(|&p| p as u64).sum::<u64>();
    assert!(sum(&bright) > sum(&plain));
    let flat = doc.render_view(0, 600, 800, &View { contrast: 0.0, ..View::default() }).unwrap();
    assert!(flat.pixels.iter().all(|&p| (p as i32 - 128).abs() <= 1));
}

fn book_pdf() -> Vec<u8> {
    let words = "the quiet shore and the grey water while gulls wheeled over hidden coves and Rosie counted waves";
    let ws: Vec<&str> = words.split(' ').collect();
    let mut pages = Vec::new();
    let mut k = 0usize;
    for pg in 0..3 {
        let mut c = String::new();
        let mut y = 740u32;
        if pg == 0 {
            c.push_str(&text_at(28, 72, y, "Chapter One"));
            y -= 50;
        }
        c.push_str(&text_at(9, 300, 30, &format!("{}", pg + 1)));
        while y > 80 {
            let line: Vec<&str> = (0..9).map(|i| ws[(k + i) % ws.len()]).collect();
            k += 9;
            c.push_str(&text_at(12, 72, y, &line.join(" ")));
            y -= 16;
        }
        pages.push(PageSpec { content: c, annots: String::new() });
    }
    make_pdf(&pages)
}

#[test]
fn pdf_reflowed() {
    let path = write("book.pdf", &book_pdf());
    let small = Reflow { width: 400, height: 600, ..Reflow::default() };
    let mut doc = Document::open_pdf_reflowed(&path, &small).unwrap();
    assert!(doc.is_reflowable() && !doc.is_fixed_layout());
    let n = doc.page_count();
    assert!(n > 0);
    assert_eq!(doc.search("Chapter One", 0, 5, 400, 600).unwrap().len(), 1);
    assert!(!doc.search("grey water", 0, 5, 400, 600).unwrap().is_empty());
    assert!(doc.search("Chapter One 1", 0, 5, 400, 600).unwrap().is_empty());
    let first = doc.render(0, 400, 600).unwrap();
    save(&first, "view-reflowed");
    assert!(dark_bbox(&first, 128).is_some());
    let big = Reflow { font_size: 20.0, ..small.clone() };
    doc.relayout(&big).unwrap();
    assert!(doc.page_count() > n);
    assert!(doc.words(0, 400, 600).unwrap().iter().any(|w| w.text == "Chapter"));
    let blank = write("blank.pdf", &make_pdf(&[PageSpec { content: "0.5 g 100 100 200 200 re f".into(), annots: String::new() }]));
    assert!(Document::open_pdf_reflowed(&blank, &small).is_err());
}
