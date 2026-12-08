use rosie_reader::{Document, Location, Reflow};
use std::io::Write;
use std::path::PathBuf;

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rosie-reader-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

fn small() -> Reflow {
    Reflow { width: 400, height: 600, ..Reflow::default() }
}

fn make_pdf() -> Vec<u8> {
    let content = |t: &str| format!("BT /F1 24 Tf 72 700 Td ({t}) Tj ET");
    let c1 = content("Hello Rosie");
    let c2 = content("second page");
    let objs = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 7 0 R >> >> >>".to_string(),
        format!("<< /Length {} >>\nstream\n{}\nendstream", c1.len(), c1),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 6 0 R /Resources << /Font << /F1 7 0 R >> >> >>".to_string(),
        format!("<< /Length {} >>\nstream\n{}\nendstream", c2.len(), c2),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
    ];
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
    out.extend_from_slice(
        format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n", objs.len() + 1, xref).as_bytes(),
    );
    out
}

fn chapter(n: usize) -> String {
    let mut s = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>Chapter {n}</title></head><body><h1>Chapter {n}</h1>"
    );
    for p in 0..30 {
        s.push_str(&format!(
            "<p>Paragraph {p} of chapter {n}. Rosie walked along the quiet shore while the tide came in, \
             and the gulls wheeled overhead, calling to one another across the grey water. She counted the \
             waves, one after another, until the light began to fade.</p>"
        ));
    }
    s.push_str("</body></html>");
    s
}

fn make_epub() -> Vec<u8> {
    use zip::write::SimpleFileOptions;
    use zip::CompressionMethod;
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let defl = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let mut add = |name: &str, data: &str, o: SimpleFileOptions| {
        z.start_file(name, o).unwrap();
        z.write_all(data.as_bytes()).unwrap();
    };
    add("mimetype", "application/epub+zip", stored);
    add(
        "META-INF/container.xml",
        r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
        defl,
    );
    add(
        "OEBPS/content.opf",
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">rosie-test</dc:identifier><dc:title>Shore Notes</dc:title><dc:creator>A. Writer</dc:creator><dc:language>en</dc:language></metadata><manifest><item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/><item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/><item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/><item id="c2" href="ch2.xhtml" media-type="application/xhtml+xml"/><item id="c3" href="ch3.xhtml" media-type="application/xhtml+xml"/></manifest><spine toc="ncx"><itemref idref="c1"/><itemref idref="c2"/><itemref idref="c3"/></spine></package>"#,
        defl,
    );
    add(
        "OEBPS/nav.xhtml",
        r#"<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><head><title>Contents</title></head><body><nav epub:type="toc"><ol><li><a href="ch1.xhtml">Chapter 1</a></li><li><a href="ch2.xhtml">Chapter 2</a></li><li><a href="ch3.xhtml">Chapter 3</a></li></ol></nav></body></html>"#,
        defl,
    );
    add(
        "OEBPS/toc.ncx",
        r#"<?xml version="1.0"?><ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1"><head><meta name="dtb:uid" content="rosie-test"/></head><docTitle><text>Shore Notes</text></docTitle><navMap><navPoint id="n1" playOrder="1"><navLabel><text>Chapter 1</text></navLabel><content src="ch1.xhtml"/></navPoint><navPoint id="n2" playOrder="2"><navLabel><text>Chapter 2</text></navLabel><content src="ch2.xhtml"/></navPoint><navPoint id="n3" playOrder="3"><navLabel><text>Chapter 3</text></navLabel><content src="ch3.xhtml"/></navPoint></navMap></ncx>"#,
        defl,
    );
    for n in 1..=3 {
        add(&format!("OEBPS/ch{n}.xhtml"), &chapter(n), defl);
    }
    z.finish().unwrap().into_inner()
}

fn png(shade: u8) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut e = png::Encoder::new(&mut out, 32, 48);
        e.set_color(png::ColorType::Grayscale);
        e.set_depth(png::BitDepth::Eight);
        let mut w = e.write_header().unwrap();
        let mut data = vec![shade; 32 * 48];
        for y in 10..30 {
            for x in 8..24 {
                data[y * 32 + x] = 255 - shade;
            }
        }
        w.write_image_data(&data).unwrap();
    }
    out
}

fn make_cbz() -> Vec<u8> {
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (i, s) in [20u8, 230].iter().enumerate() {
        z.start_file(format!("page{:02}.png", i + 1), o).unwrap();
        z.write_all(&png(*s)).unwrap();
    }
    z.finish().unwrap().into_inner()
}

fn write(name: &str, data: &[u8]) -> PathBuf {
    let p = tmp(name);
    std::fs::write(&p, data).unwrap();
    p
}

fn has_dark_and_white(img: &rosie_reader::GreyImage) -> bool {
    img.pixels.iter().any(|&p| p < 64) && img.pixels.iter().any(|&p| p > 192)
}

#[test]
fn pdf_basics() {
    let p = write("t.pdf", &make_pdf());
    let doc = Document::open(&p, &small()).unwrap();
    assert!(!doc.is_reflowable());
    assert_eq!(doc.page_count(), 2);
    let img = doc.render(0, 400, 600).unwrap();
    assert_eq!((img.width, img.height), (400, 600));
    assert_eq!(img.pixels.len(), 400 * 600);
    assert!(has_dark_and_white(&img));
    // A wide frame: the page keeps its aspect ratio and is centered on white.
    let wide = doc.render(0, 900, 600).unwrap();
    assert_eq!(wide.pixels.len(), 900 * 600);
    assert_eq!(wide.pixels[300], 255);
    assert!(doc.render(2, 400, 600).is_err());

    let hits = doc.search("rosie", 0, 10, 400, 600).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].page, 0);
    assert!(!hits[0].rects.is_empty());
    let (x, y, w, h) = hits[0].rects[0];
    assert!(x >= 0 && y >= 0 && w > 0 && h > 0 && x + (w as i32) <= 400 && y + (h as i32) <= 600);
    assert!(doc.search("second", 1, 10, 400, 600).unwrap().iter().all(|h| h.page == 1));
    assert!(doc.search("nonexistent", 0, 10, 400, 600).unwrap().is_empty());

    assert_eq!(doc.location(1).unwrap(), Location { chapter: 0, offset: 1.0 });
    assert_eq!(doc.page_of(&Location { chapter: 0, offset: 1.0 }).unwrap(), 1);
}

#[test]
fn bad_files_are_errors() {
    let bad = write("bad.pdf", b"this is not a document");
    assert!(Document::open(&bad, &Reflow::default()).is_err());
    assert!(Document::open(&tmp("missing.epub"), &Reflow::default()).is_err());
}

#[test]
fn epub_layout_toc_location() {
    let p = write("t.epub", &make_epub());
    let mut doc = Document::open(&p, &small()).unwrap();
    assert!(doc.is_reflowable());
    let pages = doc.page_count();
    assert!(pages >= 6, "pages {pages}");
    let img = doc.render(1, 400, 600).unwrap();
    assert_eq!((img.width, img.height), (400, 600));
    assert!(has_dark_and_white(&img));

    let (title, author) = doc.metadata();
    assert_eq!(title.as_deref(), Some("Shore Notes"));
    assert_eq!(author.as_deref(), Some("A. Writer"));

    let toc = doc.toc().unwrap();
    assert_eq!(toc.len(), 3, "{toc:?}");
    assert_eq!(toc[0].title, "Chapter 1");
    assert!(toc.iter().all(|e| e.level == 0 && e.page.is_some()));
    assert_eq!(toc[0].page, Some(0));
    assert!(toc[1].page.unwrap() > 0 && toc[2].page.unwrap() > toc[1].page.unwrap());

    // Mid-book location survives relayout with a bigger font.
    let mid = pages / 2;
    let loc = doc.location(mid).unwrap();
    let s: Location = loc.to_string().parse().unwrap();
    assert_eq!(s, loc);
    let big = Reflow { font_size: 16.0, ..small() };
    doc.relayout(&big).unwrap();
    assert!(doc.page_count() > pages, "{} vs {pages}", doc.page_count());
    let back = doc.page_of(&loc).unwrap();
    let loc2 = doc.location(back).unwrap();
    assert_eq!(loc2.chapter, loc.chapter);
    assert!((loc2.offset - loc.offset).abs() < 0.2, "{loc:?} {loc2:?}");

    // Search finds text in the reflowed book.
    let hits = doc.search("gulls", 0, 3, 400, 600).unwrap();
    assert_eq!(hits.len(), 3);
    assert!(hits[0].page < hits[1].page);

    // Margins and line spacing change the layout too.
    let airy = Reflow { margin: 40.0, line_spacing: 2.0, ..big };
    doc.relayout(&airy).unwrap();
    assert!(doc.page_count() > pages);
}

#[test]
fn cbz_opens() {
    let p = write("t.cbz", &make_cbz());
    let doc = Document::open(&p, &small()).unwrap();
    assert!(!doc.is_reflowable());
    assert_eq!(doc.page_count(), 2);
    let img = doc.render(1, 400, 600).unwrap();
    assert_eq!(img.pixels.len(), 400 * 600);
    assert!(img.pixels.iter().any(|&p| p < 100));
}

#[test]
fn location_string() {
    let l = Location { chapter: 3, offset: 0.4375 };
    assert_eq!(l.to_string().parse::<Location>().unwrap(), l);
    assert!("nonsense".parse::<Location>().is_err());
}

#[test]
fn user_font_changes_layout() {
    let font = PathBuf::from("/usr/share/fonts/Adwaita/AdwaitaMono-Regular.ttf");
    if !font.exists() {
        return;
    }
    let p = write("f.epub", &make_epub());
    let mut doc = Document::open(&p, &small()).unwrap();
    let before = doc.page_count();
    doc.relayout(&Reflow { font: Some(font), ..small() }).unwrap();
    // A monospace face is wider than MuPDF's built-in serif, so the text takes more pages.
    assert!(doc.page_count() > before, "{} vs {before}", doc.page_count());
}

#[test]
fn css_only_relayout_takes_effect() {
    let p = write("d.epub", &make_epub());
    let mut doc = Document::open(&p, &small()).unwrap();
    let base = doc.page_count();
    doc.relayout(&Reflow { margin: 60.0, ..small() }).unwrap();
    let wide_margin = doc.page_count();
    assert!(wide_margin > base, "{wide_margin} vs {base}");
    doc.relayout(&Reflow { line_spacing: 2.5, ..small() }).unwrap();
    assert!(doc.page_count() > base);
    doc.relayout(&small()).unwrap();
    assert_eq!(doc.page_count(), base);
}
