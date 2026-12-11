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
    chapter_of(n, 30)
}

fn chapter_of(n: usize, paragraphs: usize) -> String {
    let mut s = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>Chapter {n}</title></head><body><h1>Chapter {n}</h1>"
    );
    for p in 0..paragraphs {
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
    make_epub_with(&[30, 30, 30])
}

/// An EPUB with one chapter per entry, each that many paragraphs long.
fn make_epub_with(paragraphs: &[usize]) -> Vec<u8> {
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
    let items: String = (1..=paragraphs.len()).map(|n| format!(r#"<item id="c{n}" href="ch{n}.xhtml" media-type="application/xhtml+xml"/>"#)).collect();
    let refs: String = (1..=paragraphs.len()).map(|n| format!(r#"<itemref idref="c{n}"/>"#)).collect();
    add(
        "OEBPS/content.opf",
        &format!(r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">rosie-test</dc:identifier><dc:title>Shore Notes</dc:title><dc:creator>A. Writer</dc:creator><dc:language>en</dc:language></metadata><manifest><item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/><item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>{items}</manifest><spine toc="ncx">{refs}</spine></package>"#),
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
    for (i, &n) in paragraphs.iter().enumerate() {
        add(&format!("OEBPS/ch{}.xhtml", i + 1), &chapter_of(i + 1, n), defl);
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
fn missing_font_file_falls_back() {
    // A user font removed from disk (the Fonts app) while it is still the chosen one: MuPDF
    // warns and uses its own font; opening, relayout and rendering still work.
    let p = write("missing-font.epub", &make_epub());
    let gone = Some(tmp("no-such-font-Regular.ttf"));
    let rf = Reflow { font: gone.clone(), font_bold: gone, ..small() };
    let mut doc = Document::open(&p, &rf).unwrap();
    assert!(doc.page_count() > 0);
    assert!(has_dark_and_white(&doc.render(0, 400, 600).unwrap()));
    doc.relayout(&Reflow { font_size: 14.0, ..rf }).unwrap();
    assert!(has_dark_and_white(&doc.render(0, 400, 600).unwrap()));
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

// ---- more formats -------------------------------------------------------------------

const WORDS: &str = "Rosie walked along the quiet shore while the tide came in";

fn body_text(n: usize) -> String {
    (0..n).map(|i| format!("{WORDS} number {i}.")).collect::<Vec<_>>().join(" ")
}

/// Opens, checks it paginates, renders ink, and finds `needle`.
fn check_text_book(path: &std::path::Path, needle: &str) -> Document {
    let doc = Document::open(path, &small()).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert!(doc.is_reflowable(), "{}", path.display());
    assert!(doc.page_count() >= 1);
    let inked = (0..doc.page_count().min(3)).any(|p| has_dark_and_white(&doc.render(p, 400, 600).unwrap()));
    assert!(inked, "{} first pages blank", path.display());
    assert!(!doc.search(needle, 0, 5, 400, 600).unwrap().is_empty(), "{needle} not found in {}", path.display());
    let cover = doc.cover(100, 150).unwrap();
    assert_eq!((cover.width, cover.height, cover.pixels.len()), (100, 150, 15000));
    assert!(cover.pixels.iter().any(|&p| p < 250), "{} cover blank", path.display());
    doc
}

fn pdb(records: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0u8; 78];
    out[..9].copy_from_slice(b"Test_Book");
    out[60..68].copy_from_slice(b"BOOKMOBI");
    out[76..78].copy_from_slice(&(records.len() as u16).to_be_bytes());
    let mut off = 78 + 8 * records.len() + 2;
    for (i, r) in records.iter().enumerate() {
        out.extend_from_slice(&(off as u32).to_be_bytes());
        out.extend_from_slice(&[0, 0, 0, i as u8]);
        off += r.len();
    }
    out.extend_from_slice(&[0, 0]);
    for r in records {
        out.extend_from_slice(r);
    }
    out
}

/// A MOBI 6 book: uncompressed UTF-8 HTML text records, EXTH title/author/language.
fn make_mobi() -> Vec<u8> {
    let html = format!("<html><head></head><body><h1>Chapter</h1><p>{}</p></body></html>", body_text(40));
    let text: Vec<&[u8]> = html.as_bytes().chunks(4096).collect();
    let be32 = |v: u32| v.to_be_bytes();
    let mut exth = Vec::new();
    let recs = [(100u32, "Ann Author & Bob Writer"), (524, "en"), (503, "The Mobi Title")];
    for (t, s) in recs {
        exth.extend_from_slice(&be32(t));
        exth.extend_from_slice(&be32(8 + s.len() as u32));
        exth.extend_from_slice(s.as_bytes());
    }
    let mut exth_block = b"EXTH".to_vec();
    exth_block.extend_from_slice(&be32(12 + exth.len() as u32));
    exth_block.extend_from_slice(&be32(3));
    exth_block.extend_from_slice(&exth);
    while exth_block.len() % 4 != 0 {
        exth_block.push(0);
    }
    let mut r0 = Vec::new();
    r0.extend_from_slice(&1u16.to_be_bytes()); // no compression
    r0.extend_from_slice(&[0, 0]);
    r0.extend_from_slice(&be32(html.len() as u32));
    r0.extend_from_slice(&(text.len() as u16).to_be_bytes());
    r0.extend_from_slice(&4096u16.to_be_bytes());
    r0.extend_from_slice(&[0, 0, 0, 0]); // no encryption
    let mut mobi = vec![0u8; 232];
    mobi[..4].copy_from_slice(b"MOBI");
    mobi[4..8].copy_from_slice(&be32(232));
    mobi[8..12].copy_from_slice(&be32(2));
    mobi[12..16].copy_from_slice(&be32(65001)); // UTF-8
    mobi[20..24].copy_from_slice(&be32(6)); // version
    let name_off = 16 + 232 + exth_block.len();
    mobi[68..72].copy_from_slice(&be32(name_off as u32)); // full name offset (rec0 + 84 - 16)
    mobi[72..76].copy_from_slice(&be32(8));
    mobi[76..80].copy_from_slice(&be32(9)); // language
    mobi[112..116].copy_from_slice(&be32(0x40)); // EXTH present
    r0.extend_from_slice(&mobi);
    r0.extend_from_slice(&exth_block);
    r0.extend_from_slice(b"Ignored!");
    let mut recs = vec![r0];
    recs.extend(text.iter().map(|t| t.to_vec()));
    pdb(&recs)
}

#[test]
fn mobi_and_azw3_container() {
    let data = make_mobi();
    let p = write("t.mobi", &data);
    let doc = check_text_book(&p, "tide came in");
    let m = doc.meta();
    assert_eq!(m.title.as_deref(), Some("The Mobi Title"));
    assert_eq!(m.authors, vec!["Ann Author".to_string(), "Bob Writer".to_string()]);
    assert_eq!(m.language.as_deref(), Some("en"));
    assert_eq!(doc.metadata().0.as_deref(), Some("The Mobi Title"));
    // Same container under the Kindle names.
    check_text_book(&write("t.azw3", &data), "tide came in");
    check_text_book(&write("t.azw", &data), "tide came in");
    // Misnamed: sniffed by content.
    check_text_book(&write("t.bin", &data), "tide came in");
}

fn make_fb2() -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><FictionBook xmlns=\"http://www.gribuser.ru/xml/fictionbook/2.0\">\
         <description><title-info><genre>prose</genre><author><first-name>Ann</first-name><last-name>Author</last-name></author>\
         <book-title>The FB2 Title</book-title><lang>en</lang></title-info></description>\
         <body><section><title><p>Chapter One</p></title><p>{}</p></section></body></FictionBook>",
        body_text(40)
    )
}

#[test]
fn fb2_and_fbz() {
    let fb2 = make_fb2();
    check_text_book(&write("t.fb2", fb2.as_bytes()), "tide came in");
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    z.start_file("book.fb2", zip::write::SimpleFileOptions::default()).unwrap();
    z.write_all(fb2.as_bytes()).unwrap();
    let zipped = z.finish().unwrap().into_inner();
    check_text_book(&write("t.fbz", &zipped), "tide came in");
    check_text_book(&write("t.fb2.zip", &zipped), "tide came in");
}

#[test]
fn txt_html_xhtml() {
    let txt = body_text(60).replace(". ", ".\n");
    check_text_book(&write("t.txt", txt.as_bytes()), "tide came in");
    let html = format!("<html><head><title>H</title></head><body><h1>Head</h1><p>{}</p></body></html>", body_text(40));
    let doc = check_text_book(&write("t.html", html.as_bytes()), "tide came in");
    assert_eq!(doc.meta().title.as_deref(), Some("H"));
    check_text_book(&write("t.htm", html.as_bytes()), "tide came in");
    let xhtml = format!(
        "<?xml version=\"1.0\"?><html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>X</title></head><body><p>{}</p></body></html>",
        body_text(40)
    );
    check_text_book(&write("t.xhtml", xhtml.as_bytes()), "tide came in");
}

#[test]
fn docx_opens() {
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default();
    z.start_file("[Content_Types].xml", o).unwrap();
    z.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
    )
    .unwrap();
    z.start_file("_rels/.rels", o).unwrap();
    z.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
    )
    .unwrap();
    // MuPDF insists on the (here empty) part relationships file.
    z.start_file("word/_rels/document.xml.rels", o).unwrap();
    z.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"/>"#).unwrap();
    z.start_file("word/document.xml", o).unwrap();
    let paras: String = (0..40)
        .map(|i| format!(r#"<w:p><w:r><w:t>{WORDS} number {i}.</w:t></w:r></w:p>"#))
        .collect();
    z.write_all(
        format!(r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{paras}</w:body></w:document>"#)
            .as_bytes(),
    )
    .unwrap();
    let data = z.finish().unwrap().into_inner();
    check_text_book(&write("t.docx", &data), "tide came in");
}

#[test]
fn rtf_opens() {
    let mut rtf = String::from(r"{\rtf1\ansi\deff0{\fonttbl{\f0 Times;}}{\colortbl;\red0\green0\blue0;}{\info{\title The RTF Title}{\author Ann Author}}");
    for i in 0..40 {
        rtf.push_str(&format!(r"\pard {WORDS} \b number\b0  {i} caf\'e9 荤?\par "));
    }
    rtf.push('}');
    let doc = check_text_book(&write("t.rtf", rtf.as_bytes()), "tide came in");
    let m = doc.meta();
    assert_eq!(m.title.as_deref(), Some("The RTF Title"));
    assert_eq!(m.authors, vec!["Ann Author".to_string()]);
    assert!(!doc.search("caf\u{e9}", 0, 1, 400, 600).unwrap().is_empty());
    // Misnamed RTF is sniffed.
    check_text_book(&write("t.dat", rtf.as_bytes()), "tide came in");
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
    }
    !c
}

/// RAR4 with method 0x30 (stored) entries.
fn make_rar4(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    fn block(kind: u8, flags: u16, body: &[u8]) -> Vec<u8> {
        let mut h = vec![kind];
        h.extend_from_slice(&flags.to_le_bytes());
        h.extend_from_slice(&((7 + body.len()) as u16).to_le_bytes());
        h.extend_from_slice(body);
        let crc = (crc32(&h) & 0xFFFF) as u16;
        let mut out = crc.to_le_bytes().to_vec();
        out.extend_from_slice(&h);
        out
    }
    let mut out = b"Rar!\x1a\x07\x00".to_vec();
    out.extend(block(0x73, 0, &[0; 6]));
    for (name, data) in files {
        let mut b = Vec::new();
        b.extend_from_slice(&(data.len() as u32).to_le_bytes()); // packed
        b.extend_from_slice(&(data.len() as u32).to_le_bytes()); // unpacked
        b.push(3); // host OS: unix
        b.extend_from_slice(&crc32(data).to_le_bytes());
        b.extend_from_slice(&0x5800_0000u32.to_le_bytes()); // dos time
        b.push(20); // unpack version
        b.push(0x30); // stored
        b.extend_from_slice(&(name.len() as u16).to_le_bytes());
        b.extend_from_slice(&0o644u32.to_le_bytes());
        b.extend_from_slice(name.as_bytes());
        out.extend(block(0x74, 0x8000, &b));
        out.extend_from_slice(data);
    }
    out.extend(block(0x7B, 0x4000, &[]));
    out
}

#[test]
fn cbr_opens() {
    let rar = make_rar4(&[("page01.png", png(20)), ("page02.png", png(230))]);
    let p = write("t.cbr", &rar);
    let doc = Document::open(&p, &small()).unwrap();
    assert!(!doc.is_reflowable());
    assert_eq!(doc.page_count(), 2);
    let img = doc.render(1, 400, 600).unwrap();
    assert!(img.pixels.iter().any(|&p| p < 100));
    let cover = doc.cover(80, 120).unwrap();
    assert_eq!((cover.width, cover.height), (80, 120));
    assert!(has_dark_and_white(&cover));
}

#[test]
fn cover_pdf_and_extensions() {
    let p = write("c.pdf", &make_pdf());
    let doc = Document::open(&p, &small()).unwrap();
    assert!(has_dark_and_white(&doc.cover(200, 300).unwrap()));
    let ext = rosie_reader::supported_extensions();
    for e in ["epub", "pdf", "cbz", "cbr", "mobi", "azw3", "fb2", "fbz", "txt", "html", "docx", "rtf"] {
        assert!(ext.contains(&e), "{e}");
    }
}

// ---- KF8 / AZW3 ---------------------------------------------------------------------

fn vwi(v: u32) -> Vec<u8> {
    let mut groups = vec![(v & 0x7f) as u8];
    let mut v = v >> 7;
    while v > 0 {
        groups.push((v & 0x7f) as u8);
        v >>= 7;
    }
    groups[0] |= 0x80; // the last byte (in forward order) carries the stop bit
    groups.reverse();
    groups
}

/// Greedy PalmDOC compressor (literals and LZ77 pairs; enough to exercise both paths).
fn palmdoc_compress(d: &[u8]) -> Vec<u8> {
    let mut o = Vec::new();
    let mut i = 0;
    while i < d.len() {
        let mut best = (0usize, 0usize);
        let lo = i.saturating_sub(2047);
        for j in lo..i {
            let mut l = 0;
            while l < 10 && i + l < d.len() && d[j + l] == d[i + l] {
                l += 1;
            }
            if l >= 3 && l > best.0 {
                best = (l, i - j);
            }
        }
        if best.0 >= 3 {
            let v = 0x8000u16 | ((best.1 as u16) << 3) | (best.0 as u16 - 3);
            o.extend_from_slice(&v.to_be_bytes());
            i += best.0;
        } else {
            let b = d[i];
            if b == 0 || (9..0x80).contains(&b) {
                o.push(b);
            } else {
                o.push(1);
                o.push(b);
            }
            i += 1;
        }
    }
    o
}

fn indx_header(tags: &[(u8, u8, u8, u8)], cbc: u32, ndata: u32, total: u32, nctoc: u32) -> Vec<u8> {
    let mut r = vec![0u8; 0xC0];
    r[..4].copy_from_slice(b"INDX");
    let mut set = |o: usize, v: u32| r[o..o + 4].copy_from_slice(&v.to_be_bytes());
    set(4, 0xC0);
    set(0x18, ndata);
    set(0x1C, 65001);
    set(0x24, total);
    set(0x34, nctoc);
    r.extend_from_slice(b"TAGX");
    r.extend_from_slice(&(12 + 4 * tags.len() as u32).to_be_bytes());
    r.extend_from_slice(&cbc.to_be_bytes());
    for t in tags {
        r.extend_from_slice(&[t.0, t.1, t.2, t.3]);
    }
    r
}

fn indx_data(entries: &[Vec<u8>]) -> Vec<u8> {
    let mut r = vec![0u8; 0xC0];
    r[..4].copy_from_slice(b"INDX");
    r[4..8].copy_from_slice(&0xC0u32.to_be_bytes());
    let mut offs = Vec::new();
    for e in entries {
        offs.push(r.len() as u16);
        r.extend_from_slice(e);
    }
    let idxt = r.len() as u32;
    r[0x14..0x18].copy_from_slice(&idxt.to_be_bytes());
    r[0x18..0x1C].copy_from_slice(&(entries.len() as u32).to_be_bytes());
    r.extend_from_slice(b"IDXT");
    for o in offs {
        r.extend_from_slice(&o.to_be_bytes());
    }
    r
}

fn entry(key: &str, cb: u8, vals: &[u32]) -> Vec<u8> {
    let mut e = vec![key.len() as u8];
    e.extend_from_slice(key.as_bytes());
    e.push(cb);
    for v in vals {
        e.extend(vwi(*v));
    }
    e
}

fn exth_block(items: &[(u32, &str)]) -> Vec<u8> {
    let mut body = Vec::new();
    for (t, s) in items {
        body.extend_from_slice(&t.to_be_bytes());
        body.extend_from_slice(&(8 + s.len() as u32).to_be_bytes());
        body.extend_from_slice(s.as_bytes());
    }
    let mut b = b"EXTH".to_vec();
    b.extend_from_slice(&(12 + body.len() as u32).to_be_bytes());
    b.extend_from_slice(&(items.len() as u32).to_be_bytes());
    b.extend_from_slice(&body);
    while b.len() % 4 != 0 {
        b.push(0);
    }
    b
}

/// A KF8 book: two XHTML parts (skeleton + fragment each), one CSS flow, one PNG,
/// an NCX index with two entries; PalmDOC text with a multibyte byte and one TBS
/// trailing entry on every record. `combined` puts a MOBI6 half in front.
/// Returns the file and the offset of the KF8 record 0.
fn make_kf8(combined: bool) -> (Vec<u8>, usize) {
    let skel = |t: &str| {
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>{t}</title>\
             <link rel=\"stylesheet\" type=\"text/css\" href=\"kindle:flow:0001?mime=text/css\"/></head><body></body></html>"
        )
    };
    let frag0 = format!(
        "<div><h1>Part One</h1><p>{} <a href=\"kindle:pos:fid:0001:off:0000000000\">next</a></p><img src=\"kindle:embed:0001?mime=image/png\"/></div>",
        body_text(30)
    );
    let frag1 = format!("<div><h1>Part Two</h1><p>Second part. {}</p></div>", body_text(20));
    let (s0, s1) = (skel("One"), skel("Two"));
    let ins0 = s0.find("</body>").unwrap();
    let pos1 = s0.len() + frag0.len();
    let ins1 = pos1 + s1.find("</body>").unwrap();
    let flow0 = format!("{s0}{frag0}{s1}{frag1}");
    let css = "body { margin: 0 } h1 { font-size: 2em }";
    let raw = format!("{flow0}{css}");
    let nt = raw.len().div_ceil(4096);
    let mut text_recs: Vec<Vec<u8>> = Vec::new();
    for c in raw.as_bytes().chunks(4096) {
        let mut r = palmdoc_compress(c);
        r.push(0); // multibyte overlap byte (size 1)
        r.extend_from_slice(&[0x41, 0x82]); // TBS entry of 2 bytes
        text_recs.push(r);
    }
    let fdst = {
        let mut f = b"FDST".to_vec();
        f.extend_from_slice(&12u32.to_be_bytes());
        f.extend_from_slice(&2u32.to_be_bytes());
        for (s, e) in [(0u32, flow0.len() as u32), (flow0.len() as u32, raw.len() as u32)] {
            f.extend_from_slice(&s.to_be_bytes());
            f.extend_from_slice(&e.to_be_bytes());
        }
        f
    };
    let skel_idx = (
        indx_header(&[(1, 1, 0x03, 0), (6, 2, 0x0C, 0), (0, 0, 0, 1)], 1, 1, 2, 0),
        indx_data(&[
            entry("SKEL0000000", 5, &[1, 0, s0.len() as u32]),
            entry("SKEL0000001", 5, &[1, pos1 as u32, s1.len() as u32]),
        ]),
    );
    let frag_idx = (
        indx_header(&[(2, 1, 0x01, 0), (3, 1, 0x02, 0), (4, 1, 0x04, 0), (6, 2, 0x08, 0), (0, 0, 0, 1)], 1, 1, 2, 0),
        indx_data(&[
            entry(&ins0.to_string(), 0x0F, &[0, 0, 0, 0, frag0.len() as u32]),
            entry(&ins1.to_string(), 0x0F, &[0, 1, 1, 0, frag1.len() as u32]),
        ]),
    );
    let mut cncx = vwi(8);
    cncx.extend_from_slice(b"Part One");
    cncx.extend(vwi(8));
    cncx.extend_from_slice(b"Part Two");
    let ncx_idx = (
        indx_header(&[(1, 1, 0x01, 0), (2, 1, 0x02, 0), (3, 1, 0x04, 0), (4, 1, 0x08, 0), (6, 2, 0x10, 0), (0, 0, 0, 1)], 1, 1, 2, 1),
        indx_data(&[entry("00", 0x1F, &[0, 10, 0, 0, 0, 0]), entry("01", 0x1F, &[pos1 as u32, 10, 9, 0, 1, 0])]),
    );
    let first_img = nt + 9;
    let mut r0 = Vec::new();
    r0.extend_from_slice(&2u16.to_be_bytes()); // PalmDOC
    r0.extend_from_slice(&[0, 0]);
    r0.extend_from_slice(&(raw.len() as u32).to_be_bytes());
    r0.extend_from_slice(&(nt as u16).to_be_bytes());
    r0.extend_from_slice(&4096u16.to_be_bytes());
    r0.extend_from_slice(&[0, 0, 0, 0]);
    let mut h = vec![0xFFu8; 264];
    let set = |h: &mut Vec<u8>, o: usize, v: u32| h[o - 16..o - 12].copy_from_slice(&v.to_be_bytes());
    h[..4].copy_from_slice(b"MOBI");
    set(&mut h, 20, 264);
    set(&mut h, 24, 2);
    set(&mut h, 28, 65001);
    set(&mut h, 36, 8);
    set(&mut h, 0x68, 8);
    set(&mut h, 0x6C, first_img as u32);
    set(&mut h, 0x80, 0x40);
    set(&mut h, 0xC0, nt as u32 + 1);
    set(&mut h, 0xC4, 2);
    set(&mut h, 0xF0, 3); // multibyte + one TBS trailer
    set(&mut h, 0xF4, nt as u32 + 6);
    set(&mut h, 0xF8, nt as u32 + 4);
    set(&mut h, 0xFC, nt as u32 + 2);
    set(&mut h, 0x104, 0xFFFF_FFFF);
    let exth = exth_block(&[(100, "Kay Author & Lee Writer"), (503, "The KF8 Title"), (524, "en")]);
    let name_off = 16 + 264 + exth.len() + 16;
    set(&mut h, 0x54, name_off as u32);
    set(&mut h, 0x58, 4);
    r0.extend_from_slice(&h);
    r0.extend_from_slice(&exth);
    r0.extend_from_slice(&[0; 16]);
    r0.extend_from_slice(b"Book");
    let mut recs = Vec::new();
    let base = if combined { 3 } else { 0 };
    if combined {
        let mut m = Vec::new();
        m.extend_from_slice(&1u16.to_be_bytes());
        m.extend_from_slice(&[0, 0]);
        let old = "<html><body><p>old half text</p></body></html>";
        m.extend_from_slice(&(old.len() as u32).to_be_bytes());
        m.extend_from_slice(&1u16.to_be_bytes());
        m.extend_from_slice(&4096u16.to_be_bytes());
        m.extend_from_slice(&[0; 4]);
        let mut mh = vec![0u8; 264];
        mh[..4].copy_from_slice(b"MOBI");
        mh[4..8].copy_from_slice(&264u32.to_be_bytes());
        mh[12..16].copy_from_slice(&65001u32.to_be_bytes());
        mh[20..24].copy_from_slice(&6u32.to_be_bytes());
        mh[112..116].copy_from_slice(&0x40u32.to_be_bytes());
        m.extend_from_slice(&mh);
        m.extend_from_slice(&exth_block(&[(121, "\0\0\0\u{3}")]));
        recs.push(m);
        recs.push(old.as_bytes().to_vec());
        recs.push(b"BOUNDARY".to_vec());
    }
    let r0_index = recs.len();
    recs.push(r0);
    recs.extend(text_recs);
    recs.push(fdst);
    recs.extend([skel_idx.0, skel_idx.1, frag_idx.0, frag_idx.1, ncx_idx.0, ncx_idx.1, cncx]);
    recs.push(png(20));
    assert_eq!(r0_index, base);
    let file = pdb(&recs);
    let off = 78 + 8 * recs.len() + 2 + recs[..r0_index].iter().map(|r| r.len()).sum::<usize>();
    (file, off)
}

#[test]
fn azw3_kf8_only() {
    let (data, _) = make_kf8(false);
    let p = write("k.azw3", &data);
    let doc = check_text_book(&p, "Second part");
    assert!(!doc.search("tide came in", 0, 5, 400, 600).unwrap().is_empty());
    let toc: Vec<String> = doc.toc().unwrap().into_iter().map(|t| t.title).collect();
    assert_eq!(toc, vec!["Part One".to_string(), "Part Two".to_string()]);
    let m = doc.meta();
    assert_eq!(m.title.as_deref(), Some("The KF8 Title"));
    assert_eq!(m.authors, vec!["Kay Author".to_string(), "Lee Writer".to_string()]);
    assert_eq!(m.language.as_deref(), Some("en"));
    // Two parts means at least two chapters in the location model.
    let last = doc.page_count() - 1;
    assert!(doc.location(last).unwrap().chapter >= 1);
    // Misnamed file: sniffed.
    check_text_book(&write("k.bin", &data), "Second part");
}

#[test]
fn kf8_half_of_a_combined_file_wins() {
    let (data, _) = make_kf8(true);
    let doc = check_text_book(&write("kc.azw3", &data), "Second part");
    assert!(doc.search("old half text", 0, 5, 400, 600).unwrap().is_empty());
    assert_eq!(doc.meta().title.as_deref(), Some("The KF8 Title"));
    check_text_book(&write("kc.mobi", &data), "Second part");
}

#[test]
fn kf8_huff_and_drm_are_clear_errors() {
    let (data, off) = make_kf8(false);
    let mut huff = data.clone();
    huff[off..off + 2].copy_from_slice(&17480u16.to_be_bytes());
    let e = Document::open(&write("h.azw3", &huff), &small()).err().expect("huff must fail");
    assert!(e.to_string().contains("HUFF"), "{e}");
    let mut drm = data;
    drm[off + 12..off + 14].copy_from_slice(&2u16.to_be_bytes());
    let e = Document::open(&write("d.azw3", &drm), &small()).err().expect("drm must fail");
    assert!(e.to_string().contains("DRM"), "{e}");
}

// ---- ODT ----------------------------------------------------------------------------

#[test]
fn odt_opens() {
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let def = zip::write::SimpleFileOptions::default();
    z.start_file("mimetype", stored).unwrap();
    z.write_all(b"application/vnd.oasis.opendocument.text").unwrap();
    z.start_file("meta.xml", def).unwrap();
    z.write_all(
        br#"<?xml version="1.0"?><office:document-meta xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:meta="urn:oasis:names:tc:opendocument:xmlns:meta:1.0"><office:meta><dc:title>The ODT Title</dc:title><dc:creator>Ann Author</dc:creator><dc:language>en-US</dc:language></office:meta></office:document-meta>"#,
    )
    .unwrap();
    z.start_file("Pictures/p.png", stored).unwrap();
    z.write_all(&png(20)).unwrap();
    z.start_file("content.xml", def).unwrap();
    let paras: String = (0..30).map(|i| format!("<text:p>{WORDS} number {i}.</text:p>")).collect();
    z.write_all(
        format!(
            r#"<?xml version="1.0"?><office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:xlink="http://www.w3.org/1999/xlink"><office:automatic-styles><style:style style:name="T1" style:family="text"><style:text-properties fo:font-weight="bold"/></style:style><style:style style:name="T2" style:family="text"><style:text-properties fo:font-style="italic"/></style:style></office:automatic-styles><office:body><office:text><text:h text:outline-level="1">Heading One</text:h><text:p>Plain <text:span text:style-name="T1">bold words</text:span> and <text:span text:style-name="T2">italic words</text:span>.<text:line-break/>After break<text:tab/>tabbed&amp;more</text:p><text:list><text:list-item><text:p>Item alpha</text:p></text:list-item><text:list-item><text:p>Item beta</text:p></text:list-item></text:list><table:table><table:table-row><table:table-cell><text:p>Cell one</text:p></table:table-cell><table:table-cell><text:p>Cell two</text:p></table:table-cell></table:table-row></table:table><text:p><draw:frame><draw:image xlink:href="Pictures/p.png"/></draw:frame></text:p>{paras}</office:text></office:body></office:document-content>"#
        )
        .as_bytes(),
    )
    .unwrap();
    let data = z.finish().unwrap().into_inner();
    let doc = check_text_book(&write("t.odt", &data), "tide came in");
    for w in ["Heading One", "bold words", "italic words", "Item beta", "Cell two", "tabbed"] {
        assert!(!doc.search(w, 0, 3, 400, 600).unwrap().is_empty(), "{w}");
    }
    let m = doc.meta();
    assert_eq!(m.title.as_deref(), Some("The ODT Title"));
    assert_eq!(m.authors, vec!["Ann Author".to_string()]);
    assert_eq!(m.language.as_deref(), Some("en-US"));
    check_text_book(&write("t.bin2", &data), "tide came in");
}

/// Waits for background page counting and takes it in, as the app's tick does.
fn finish_counting(doc: &mut Document, page: &mut usize) {
    let t = std::time::Instant::now();
    while doc.pending() {
        if let Some(p) = doc.refine(*page) {
            *page = p;
        }
        assert!(t.elapsed().as_secs() < 30, "background counting never finished");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// Chapters of very different lengths, so first estimates are wrong.
const UNEVEN: &[usize] = &[2, 45, 6, 70, 1, 25];

#[test]
fn lazy_open_matches_full_layout() {
    let p = write("lazy.epub", &make_epub_with(UNEVEN));
    let r = small();
    let full = Document::open(&p, &r).unwrap();
    let pages = full.page_count();
    assert!(pages > 20, "{pages}");
    for start in [0, 1, pages / 3, pages / 2, pages - 1] {
        let at = full.location(start).unwrap();
        let (mut doc, page) = Document::open_at(&p, &r, Some(&at)).unwrap();
        let mut page = doc.settle(page, false);
        // The page shown at once is the right one, before any counting finished.
        assert_eq!(doc.render(page, r.width, r.height).unwrap().pixels, full.render(start, r.width, r.height).unwrap().pixels, "start {start}");
        finish_counting(&mut doc, &mut page);
        assert_eq!(doc.page_count(), pages);
        assert_eq!(page, start);
        assert_eq!(doc.toc().unwrap(), full.toc().unwrap());
    }
}

#[test]
fn page_turns_before_counting_visit_every_page_once() {
    let p = write("turns.epub", &make_epub_with(UNEVEN));
    let r = small();
    let full = Document::open(&p, &r).unwrap();
    let pages = full.page_count();
    let want: Vec<Vec<u8>> = (0..pages).map(|i| full.render(i, r.width, r.height).unwrap().pixels).collect();
    // Start mid-book, turn forward to the end, then back to the start, never waiting for the
    // counter (each settle lays out at most the chapter it enters).
    let mid = pages / 2;
    let (mut doc, page) = Document::open_at(&p, &r, Some(&full.location(mid).unwrap())).unwrap();
    let mut page = doc.settle(page, false);
    let index = |img: &Vec<u8>| want.iter().position(|w| w == img);
    let first = index(&doc.render(page, r.width, r.height).unwrap().pixels);
    assert_eq!(first, Some(mid));
    let mut seen = vec![first.unwrap()];
    loop {
        let numbering = doc.numbering();
        let next = doc.settle(page + 1, false);
        if (next == page && doc.numbering() == numbering) || next >= doc.page_count() {
            break;
        }
        page = next;
        seen.push(index(&doc.render(page, r.width, r.height).unwrap().pixels).expect("a page of the book"));
    }
    assert_eq!(seen, (mid..pages).collect::<Vec<_>>(), "forward");
    let mut back = Vec::new();
    while page > 0 || doc.location(0).map_or(false, |l| l.chapter > 0) {
        let numbering = doc.numbering();
        let prev = doc.settle(page - 1, false);
        // The same number after a renumbering (an earlier chapter was longer than estimated)
        // is a different page.
        if prev == page && doc.numbering() == numbering {
            break;
        }
        page = prev;
        back.push(index(&doc.render(page, r.width, r.height).unwrap().pixels).expect("a page of the book"));
    }
    assert_eq!(back, (0..pages - 1).rev().collect::<Vec<_>>(), "backward");
}

#[test]
fn bold_font_files_on_and_off_come_back() {
    // As the app does it: bold weight sets the bold file as the regular face and bolds the
    // text; normal weight goes back to the regular file. MuPDF kept the bold face in use.
    let font = |f: &str| Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts").join(f));
    let normal = Reflow { font: font("Bitter-Regular.ttf"), font_bold: font("Bitter-Bold.ttf"), font_italic: font("Bitter-Italic.ttf"), ..small() };
    let bold = Reflow { font: font("Bitter-Bold.ttf"), bold: true, ..normal.clone() };
    let p = write("bold.epub", &make_epub());
    let mut doc = Document::open(&p, &normal).unwrap();
    let before = doc.render(1, 400, 600).unwrap().pixels;
    let pages = doc.page_count();
    doc.relayout(&bold).unwrap();
    assert_ne!(doc.render(1, 400, 600).unwrap().pixels, before, "bold looks the same");
    doc.relayout(&normal).unwrap();
    assert_eq!(doc.page_count(), pages);
    assert_eq!(doc.render(1, 400, 600).unwrap().pixels, before, "still bold after switching back");
    // The same through the reader's lazy path.
    let at = doc.location(1).unwrap();
    let page = doc.relayout_at(&bold, &at).unwrap();
    let shown = doc.settle(page, false);
    let _ = doc.render(shown, 400, 600).unwrap();
    let page = doc.relayout_at(&normal, &at).unwrap();
    let page = doc.settle(page, false);
    assert_eq!(page, 1);
    assert_eq!(doc.render(page, 400, 600).unwrap().pixels, before, "still bold after switching back (lazy)");
}
