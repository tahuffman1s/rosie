//! One generated fixture per format: metadata, covers, scanner rules.

use rosie_library::*;
use std::io::Write;
use std::path::{Path, PathBuf};
use zip::write::SimpleFileOptions;

struct Env {
    _tmp: tempfile::TempDir,
    books: PathBuf,
    cfg: Config,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let books = tmp.path().join("books");
    std::fs::create_dir_all(&books).unwrap();
    let cfg = Config {
        books_dir: books.clone(),
        db_path: tmp.path().join("lib.db"),
        thumbs_dir: tmp.path().join("thumbs"),
        thumbs: ThumbSizes {
            grid: (30, 45),
            hero: (60, 90),
        },
        exclude: vec![],
        volume: None,
    };
    Env {
        _tmp: tmp,
        books,
        cfg,
    }
}

fn scan(e: &Env) -> (Library, ScanReport) {
    let mut lib = Library::open(e.cfg.clone()).unwrap();
    let r = lib.scan().unwrap();
    (lib, r)
}

fn one(lib: &Library, file_title: &str) -> Book {
    let v = lib.all(Sort::Title).unwrap();
    v.iter()
        .find(|b| b.title == file_title)
        .unwrap_or_else(|| {
            panic!(
                "no {file_title}: {:?}",
                v.iter().map(|b| &b.title).collect::<Vec<_>>()
            )
        })
        .clone()
}

fn img(w: u32, h: u32, fmt: image::ImageFormat) -> Vec<u8> {
    let i = image::RgbImage::from_pixel(w, h, image::Rgb([200, 30, 30]));
    let mut out = std::io::Cursor::new(Vec::new());
    i.write_to(&mut out, fmt).unwrap();
    out.into_inner()
}
fn png(w: u32, h: u32) -> Vec<u8> {
    img(w, h, image::ImageFormat::Png)
}
fn jpeg(w: u32, h: u32) -> Vec<u8> {
    img(w, h, image::ImageFormat::Jpeg)
}

fn zip_file(path: &Path, files: &[(&str, &[u8])]) {
    let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for (n, d) in files {
        z.start_file(*n, SimpleFileOptions::default()).unwrap();
        z.write_all(d).unwrap();
    }
    // Padding over the filter's 1 KiB floor for small documents.
    z.start_file("padding.bin", SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).unwrap();
    z.write_all(&[7u8; 1200]).unwrap();
    z.finish().unwrap();
}

fn cover_size(b: &Book) -> (u32, u32) {
    let g = image::open(b.cover_thumb.as_ref().expect("cover")).unwrap();
    (g.width(), g.height())
}

fn be32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_be_bytes());
}

/// Minimal MOBI: record 0 (headers + EXTH), then two image records (thumb, cover).
fn mobi(title: &str, author: &str, cover: &[u8], thumb: &[u8]) -> Vec<u8> {
    let mut exth = Vec::new();
    let mut n = 0;
    let mut rec = |ty: u32, data: &[u8]| {
        be32(&mut exth, ty);
        be32(&mut exth, 8 + data.len() as u32);
        exth.extend_from_slice(data);
        n += 1;
    };
    rec(100, author.as_bytes());
    rec(503, title.as_bytes());
    rec(524, b"en");
    rec(105, b"Fantasy");
    rec(105, b"Adventure");
    rec(201, &1u32.to_be_bytes()); // cover = first image + 1
    rec(202, &0u32.to_be_bytes());
    let mut ex = b"EXTH".to_vec();
    be32(&mut ex, 12 + exth.len() as u32);
    be32(&mut ex, n);
    ex.extend(exth);
    while ex.len() % 4 != 0 {
        ex.push(0);
    }
    let hlen = 232usize;
    let mut r0 = vec![0u8; 16 + hlen];
    r0[16..20].copy_from_slice(b"MOBI");
    r0[20..24].copy_from_slice(&(hlen as u32).to_be_bytes());
    r0[28..32].copy_from_slice(&65001u32.to_be_bytes());
    let name_off = (16 + hlen + ex.len()) as u32;
    r0[84..88].copy_from_slice(&name_off.to_be_bytes());
    r0[88..92].copy_from_slice(&(b"Full Name".len() as u32).to_be_bytes());
    r0[108..112].copy_from_slice(&1u32.to_be_bytes()); // first image record index
    r0[128..132].copy_from_slice(&0x40u32.to_be_bytes());
    r0.extend(ex);
    r0.extend_from_slice(b"Full Name");
    let recs: [&[u8]; 3] = [&r0, thumb, cover];
    let mut f = vec![0u8; 78];
    f[..4].copy_from_slice(b"Test");
    f[60..68].copy_from_slice(b"BOOKMOBI");
    f[76..78].copy_from_slice(&3u16.to_be_bytes());
    let mut off = 78 + 8 * 3 + 2;
    for r in &recs {
        be32(&mut f, off as u32);
        be32(&mut f, 0);
        off += r.len();
    }
    f.extend([0, 0]);
    for r in recs {
        f.extend_from_slice(r);
    }
    f
}

#[test]
fn format_from_path() {
    let f = |p: &str| Format::from_path(Path::new(p));
    assert_eq!(f("a.EPUB"), Some(Format::Epub));
    assert_eq!(f("a.azw"), Some(Format::Azw3));
    assert_eq!(f("a.AZW3"), Some(Format::Azw3));
    assert_eq!(f("a.mobi"), Some(Format::Mobi));
    assert_eq!(f("a.fb2.zip"), Some(Format::Fbz));
    assert_eq!(f("a.FBZ"), Some(Format::Fbz));
    assert_eq!(f("a.zip"), None);
    assert_eq!(f("a.xhtml"), Some(Format::Html));
    assert_eq!(f("a.htm"), Some(Format::Html));
    assert_eq!(f("a.djv"), Some(Format::Djvu));
    assert_eq!(f("a.djvu"), Some(Format::Djvu));
    for (e, fm) in [
        ("cbr", Format::Cbr),
        ("txt", Format::Txt),
        ("rtf", Format::Rtf),
        ("docx", Format::Docx),
        ("odt", Format::Odt),
        ("cbz", Format::Cbz),
        ("pdf", Format::Pdf),
    ] {
        assert_eq!(f(&format!("x.{e}")), Some(fm));
    }
    assert_eq!(f("x.png"), None);
}

#[test]
fn mobi_exth() {
    let e = env();
    std::fs::write(
        e.books.join("m.mobi"),
        mobi("The Hobbit", "J. R. R. Tolkien", &png(20, 40), &jpeg(5, 5)),
    )
    .unwrap();
    std::fs::write(
        e.books.join("k.azw3"),
        mobi("Kindle Book", "A. Writer", &jpeg(40, 20), &png(5, 5)),
    )
    .unwrap();
    let (lib, r) = scan(&e);
    assert_eq!((r.added, r.failed), (2, 0));
    let b = one(&lib, "The Hobbit");
    assert_eq!(b.format, Format::Mobi);
    assert_eq!(b.authors, ["J. R. R. Tolkien"]);
    assert_eq!(b.language.as_deref(), Some("en"));
    assert_eq!(b.tags, ["Fantasy", "Adventure"]);
    assert_eq!(b.sort_title, "Hobbit, The");
    assert_eq!(cover_size(&b), (23, 45)); // the 20x40 PNG cover (not the thumb) fit into 30x45
    let k = one(&lib, "Kindle Book");
    assert_eq!(k.format, Format::Azw3);
    assert_eq!(cover_size(&k), (30, 15));
}

#[test]
fn docx_and_odt() {
    let e = env();
    zip_file(
        &e.books.join("d.docx"),
        &[
            ("docProps/core.xml", br#"<?xml version="1.0"?><cp:coreProperties xmlns:cp="x" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Report</dc:title><dc:creator>Ann Doe</dc:creator><dc:language>en-US</dc:language></cp:coreProperties>"#),
            ("docProps/thumbnail.jpeg", &jpeg(30, 40)),
        ],
    );
    zip_file(
        &e.books.join("o.odt"),
        &[
            ("meta.xml", br#"<?xml version="1.0"?><office:document-meta xmlns:office="o" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:meta="m"><office:meta><dc:title>Essay</dc:title><meta:initial-creator>Bob Roe</meta:initial-creator><dc:language>de</dc:language><meta:keyword>one</meta:keyword></office:meta></office:document-meta>"#),
            ("Thumbnails/thumbnail.png", &png(40, 30)),
        ],
    );
    let (lib, r) = scan(&e);
    assert_eq!((r.added, r.failed), (2, 0));
    let d = one(&lib, "Report");
    assert_eq!(
        (d.format, d.authors.clone(), d.language.as_deref()),
        (Format::Docx, vec!["Ann Doe".to_string()], Some("en-US"))
    );
    assert_eq!(cover_size(&d), (30, 40));
    let o = one(&lib, "Essay");
    assert_eq!(
        (o.format, o.authors.clone(), o.tags.clone()),
        (
            Format::Odt,
            vec!["Bob Roe".to_string()],
            vec!["one".to_string()]
        )
    );
    assert_eq!(cover_size(&o), (30, 23));
}

#[test]
fn fbz_both_names() {
    let e = env();
    let fb2 = r##"<?xml version="1.0" encoding="utf-8"?><FictionBook xmlns="http://www.gribuser.ru/xml/fictionbook/2.0"><description><title-info><author><first-name>Lev</first-name><last-name>T</last-name></author><book-title>Zipped Tale</book-title><lang>ru</lang></title-info></description><body><section><p>x</p></section></body></FictionBook>"##;
    zip_file(&e.books.join("a.fbz"), &[("a.fb2", fb2.as_bytes())]);
    zip_file(
        &e.books.join("b.fb2.zip"),
        &[(
            "b.fb2",
            fb2.replace("Zipped Tale", "Second Tale").as_bytes(),
        )],
    );
    let (lib, r) = scan(&e);
    assert_eq!((r.added, r.failed), (2, 0));
    let a = one(&lib, "Zipped Tale");
    assert_eq!(
        (a.format, a.authors.clone(), a.language.as_deref()),
        (Format::Fbz, vec!["Lev T".to_string()], Some("ru"))
    );
    assert_eq!(one(&lib, "Second Tale").format, Format::Fbz);
}

#[test]
fn html_rtf_txt() {
    let e = env();
    std::fs::write(e.books.join("p.html"), format!("<!DOCTYPE html><html lang=\"fr\"><head><TITLE>\n Tom &amp; Jerry </TITLE><meta name=\"Author\" content='Hanna B.'><meta name=\"keywords\" content=\"cat, mouse\"></head><body>hi</body></html>{}", " ".repeat(1200))).unwrap();
    std::fs::write(e.books.join("q.htm"), format!("<html><body>no title</body></html>{}", " ".repeat(1200))).unwrap();
    let rtf = "{\\rtf1\\ansi{\\fonttbl{\\f0 Arial;}}{\\info{\\title Caf\\'e9 Notes}{\\author Cy Poe}}\\pard hello\\par}";
    std::fs::write(e.books.join("r.rtf"), rtf.to_string() + &" ".repeat(1200)).unwrap();
    std::fs::write(
        e.books.join("Ursula_K_Le_Guin - The_Dispossessed.txt"),
        " ".repeat(2500),
    )
    .unwrap();
    std::fs::write(e.books.join("plain_name.txt"), " ".repeat(2500)).unwrap();
    let (lib, r) = scan(&e);
    assert_eq!((r.added, r.failed), (5, 0));
    let h = one(&lib, "Tom & Jerry");
    assert_eq!(
        (
            h.format,
            h.authors.clone(),
            h.tags.clone(),
            h.language.as_deref()
        ),
        (
            Format::Html,
            vec!["Hanna B.".to_string()],
            vec!["cat".to_string(), "mouse".to_string()],
            Some("fr")
        )
    );
    assert!(h.cover_thumb.is_none());
    assert_eq!(one(&lib, "q").format, Format::Html);
    let rtf = one(&lib, "Caf\u{e9} Notes");
    assert_eq!(
        (rtf.format, rtf.authors.clone()),
        (Format::Rtf, vec!["Cy Poe".to_string()])
    );
    let t = one(&lib, "The Dispossessed");
    assert_eq!(
        (t.format, t.authors.clone()),
        (Format::Txt, vec!["Ursula K Le Guin".to_string()])
    );
    assert!(t.cover_thumb.is_none());
    let p = one(&lib, "plain name");
    assert!(p.authors.is_empty());
}

#[test]
fn cbz_comicinfo_and_gif_webp_covers() {
    let e = env();
    let info = r#"<?xml version="1.0"?><ComicInfo><Title>Issue One</Title><Series>Spark</Series><Number>1</Number><Writer>Al, Bo</Writer></ComicInfo>"#;
    zip_file(
        &e.books.join("c.cbz"),
        &[
            ("ComicInfo.xml", info.as_bytes()),
            ("001.gif", &img(20, 40, image::ImageFormat::Gif)),
        ],
    );
    zip_file(
        &e.books.join("w.cbz"),
        &[("001.webp", &img(40, 20, image::ImageFormat::WebP))],
    );
    let (lib, r) = scan(&e);
    assert_eq!((r.added, r.failed), (2, 0));
    let c = one(&lib, "Issue One");
    assert_eq!(
        c.series,
        Some(Series {
            name: "Spark".into(),
            index: Some(1.0)
        })
    );
    assert_eq!(c.authors, ["Al", "Bo"]);
    assert_eq!(cover_size(&c), (23, 45));
    let w = one(&lib, "w");
    assert_eq!(cover_size(&w), (30, 15));
}

#[test]
fn cbr_djvu_names_only() {
    let e = env();
    std::fs::write(e.books.join("Jane Doe - Some_Comic.cbr"), b"Rar!not really").unwrap();
    // scan_one is a real DjVu book (when the host tools exist); scan_two is a stub.
    let real = rosie_djvu::fixture::make_book("library");
    match &real {
        Some(p) => drop(std::fs::copy(p, e.books.join("scan_one.djvu")).unwrap()),
        None => std::fs::write(e.books.join("scan_one.djvu"), b"AT&TFORM").unwrap(),
    }
    std::fs::write(e.books.join("scan_two.djv"), b"AT&TFORM").unwrap();
    let (lib, r) = scan(&e);
    assert_eq!((r.added, r.failed), (3, 0));
    let c = one(&lib, "Some Comic");
    assert_eq!(
        (c.format, c.authors.clone()),
        (Format::Cbr, vec!["Jane Doe".to_string()])
    );
    assert_eq!(one(&lib, "scan two").format, Format::Djvu);
    assert!(one(&lib, "scan two").cover_thumb.is_none());
    if real.is_some() {
        // The cover is the rendered first page.
        let b = one(&lib, "scan one");
        assert_eq!(b.format, Format::Djvu);
        let g = image::open(b.cover_thumb.as_ref().expect("djvu cover")).unwrap().to_luma8();
        assert!(g.pixels().any(|p| p.0[0] < 250), "cover has ink");
    } else {
        assert_eq!(one(&lib, "scan one").format, Format::Djvu);
    }
}

#[test]
fn pdf_cover_is_first_page() {
    let e = env();
    std::fs::write(
        e.books.join("paper.pdf"),
        // A comment line pads it over the filter's 1 KiB floor.
        [&b"%PDF-1.1\n%"[..], &[b'x'; 1200][..], &b"\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 200]>>endobj\ntrailer<</Root 1 0 R/Size 4>>\n%%EOF\n"[..]].concat(),
    )
    .unwrap();
    let (lib, _) = scan(&e);
    let b = one(&lib, "paper");
    let (w, h) = cover_size(&b);
    assert!(w <= 30 && h <= 45 && w.max(h) >= 44);
}

#[test]
fn exclude_and_hidden_folders() {
    let mut e = env();
    for d in ["keep", "logos", ".hidden", "keep/.cache"] {
        std::fs::create_dir_all(e.books.join(d)).unwrap();
        std::fs::write(
            e.books
                .join(d)
                .join(format!("{}.txt", d.replace(['/', '.'], "_"))),
            " ".repeat(2500),
        )
        .unwrap();
    }
    e.cfg.exclude = vec![e.books.join("logos")];
    let (lib, r) = scan(&e);
    assert_eq!(r.added, 1);
    assert_eq!(lib.all(Sort::Title).unwrap()[0].title, "keep");
}
