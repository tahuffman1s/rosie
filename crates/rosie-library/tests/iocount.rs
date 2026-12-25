//! What phase 2 reads per book. A fresh library with one book is scanned (listing, then
//! metadata and cover thumbnail) and the file reads of that book are counted: opens,
//! `read` calls, seeks, bytes. The counters are the library's own (`io_stats`, every
//! book file and sidecar goes through them) and, as a cross-check that also covers the
//! renderer (MuPDF opens PDFs and the like by itself), the process's `rchar`/`syscr`
//! from /proc/self/io.
//!
//! `cargo test -p rosie-library --test iocount -- --nocapture` prints the table. The
//! EPUB and CBZ tests assert upper bounds so a book never gets read whole for its
//! metadata and cover again. `ROSIE_IOCOUNT_PAGE_KB` sets the CBZ page size (default 64
//! KiB; 400 gives an 80 MB comic like a real one).

use rosie_library::io_stats::{self, IoStats};
use rosie_library::*;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use zip::write::SimpleFileOptions;

/// The counters are global: one measurement at a time.
static LOCK: Mutex<()> = Mutex::new(());

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }
}

/// A JPEG of about `target` bytes (noise amplitude found by trying).
fn jpeg_of(w: u32, h: u32, target: usize) -> Vec<u8> {
    let mut best = Vec::new();
    for amp in [20u32, 40, 60, 80, 110, 150] {
        let mut rng = Rng(7);
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            let mut c = |base: u32| (base as i32 + (rng.next() % (amp as u64 * 2 + 1)) as i32 - amp as i32).clamp(0, 255) as u8;
            image::Rgb([c(x * 255 / w), c(y * 255 / h), c((x + y) * 255 / (w + h))])
        });
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
        best = out.into_inner();
        if best.len() >= target {
            break;
        }
    }
    best
}

fn text(n: usize, seed: u64) -> String {
    const W: [&str; 12] = ["the", "river", "went", "quietly", "under", "an", "old", "stone", "bridge", "and", "morning", "light"];
    let mut rng = Rng(seed | 1);
    let mut s = String::with_capacity(n + 16);
    while s.len() < n {
        s.push_str(W[(rng.next() % 12) as usize]);
        s.push(' ');
    }
    s
}

fn zip_of(path: &Path, files: &[(&str, &[u8], bool)]) {
    let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for (name, data, deflate) in files {
        let m = if *deflate { zip::CompressionMethod::Deflated } else { zip::CompressionMethod::Stored };
        z.start_file(*name, SimpleFileOptions::default().compression_method(m)).unwrap();
        z.write_all(data).unwrap();
    }
    z.finish().unwrap();
}

/// A realistic EPUB: 60 deflated XHTML chapters, a 500 KB cover JPEG, two fonts, a few
/// images, an OPF with a cover meta, container.xml, nav.
fn epub(path: &Path) -> usize {
    epub_with(path, true)
}

fn epub_with(path: &Path, with_cover: bool) -> usize {
    let cover = if with_cover { jpeg_of(700, 1000, 500_000) } else { Vec::new() };
    let container = br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
    let mut manifest = String::new();
    if with_cover {
        manifest.push_str(r#"<item id="cvr" href="images/cover.jpg" media-type="image/jpeg"/>"#);
    }
    let mut spine = String::new();
    for i in 0..60 {
        manifest.push_str(&format!(r#"<item id="c{i}" href="text/ch{i:02}.xhtml" media-type="application/xhtml+xml"/>"#));
        spine.push_str(&format!(r#"<itemref idref="c{i}"/>"#));
    }
    let opf = format!(
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="2.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:opf="http://www.idpf.org/2007/opf"><dc:title>A Long Novel</dc:title><dc:creator>Ann Author</dc:creator><dc:language>en</dc:language>{}</metadata><manifest>{manifest}</manifest><spine>{spine}</spine></package>"#,
        if with_cover { r#"<meta name="cover" content="cvr"/>"# } else { "" }
    );
    let chapters: Vec<(String, Vec<u8>)> = (0..60)
        .map(|i| {
            let body = format!("<?xml version=\"1.0\"?><html xmlns=\"http://www.w3.org/1999/xhtml\"><body><h1>Chapter {i}</h1><p>{}</p></body></html>", text(30_000, i + 1));
            (format!("OEBPS/text/ch{i:02}.xhtml"), body.into_bytes())
        })
        .collect();
    let (font1, font2) = (Rng(3).bytes(120_000), Rng(4).bytes(90_000));
    let imgs: Vec<Vec<u8>> = (0..4).map(|i| Rng(10 + i).bytes(40_000)).collect();
    let mut files: Vec<(&str, &[u8], bool)> = vec![
        ("mimetype", b"application/epub+zip", false),
        ("META-INF/container.xml", container, true),
        ("OEBPS/content.opf", opf.as_bytes(), true),
    ];
    if with_cover {
        files.push(("OEBPS/images/cover.jpg", &cover, true));
    }
    for (n, d) in &chapters {
        files.push((n, d, true));
    }
    files.push(("OEBPS/fonts/a.otf", &font1, true));
    files.push(("OEBPS/fonts/b.otf", &font2, true));
    let names: Vec<String> = (0..4).map(|i| format!("OEBPS/images/fig{i}.jpg")).collect();
    for (n, d) in names.iter().zip(&imgs) {
        files.push((n, d, true));
    }
    zip_of(path, &files);
    cover.len()
}

/// A comic: 200 stored pages; the first is a real JPEG, the rest bytes of `page_kb` KiB.
fn cbz(path: &Path) -> usize {
    let kb: usize = std::env::var("ROSIE_IOCOUNT_PAGE_KB").ok().and_then(|v| v.parse().ok()).unwrap_or(64);
    let first = jpeg_of(800, 1200, kb << 10);
    let rest = Rng(5).bytes(kb << 10);
    let names: Vec<String> = (0..200).map(|i| format!("page_{i:03}.jpg")).collect();
    let mut files: Vec<(&str, &[u8], bool)> = Vec::new();
    for (i, n) in names.iter().enumerate() {
        files.push((n, if i == 0 { &first } else { &rest }, false));
    }
    zip_of(path, &files);
    first.len()
}

fn be32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_be_bytes());
}

/// MOBI with `ntext` 4 KiB text records, then a thumb and a cover image record.
fn mobi(path: &Path, ntext: usize) {
    let (cover, thumb) = (jpeg_of(600, 900, 300_000), jpeg_of(100, 150, 0));
    let mut exth = Vec::new();
    let mut n = 0;
    let mut rec = |ty: u32, data: &[u8]| {
        be32(&mut exth, ty);
        be32(&mut exth, 8 + data.len() as u32);
        exth.extend_from_slice(data);
        n += 1;
    };
    rec(100, b"Ann Author");
    rec(503, b"A Mobi Book");
    rec(524, b"en");
    rec(201, &1u32.to_be_bytes());
    rec(202, &0u32.to_be_bytes());
    let mut ex = b"EXTH".to_vec();
    be32(&mut ex, 12 + exth.len() as u32);
    be32(&mut ex, n);
    ex.extend(exth);
    while !ex.len().is_multiple_of(4) {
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
    r0[108..112].copy_from_slice(&((1 + ntext) as u32).to_be_bytes());
    r0[128..132].copy_from_slice(&0x40u32.to_be_bytes());
    r0.extend(ex);
    r0.extend_from_slice(b"Full Name");
    let mut recs: Vec<Vec<u8>> = vec![r0];
    for i in 0..ntext {
        recs.push(text(4096, 90 + i as u64).into_bytes());
    }
    recs.push(thumb);
    recs.push(cover);
    let nrec = recs.len();
    let mut f = vec![0u8; 78];
    f[..4].copy_from_slice(b"Test");
    f[60..68].copy_from_slice(b"BOOKMOBI");
    f[76..78].copy_from_slice(&(nrec as u16).to_be_bytes());
    let mut off = 78 + 8 * nrec + 2;
    for r in &recs {
        be32(&mut f, off as u32);
        be32(&mut f, 0);
        off += r.len();
    }
    f.extend([0, 0]);
    for r in recs {
        f.extend_from_slice(&r);
    }
    std::fs::write(path, f).unwrap();
}

fn fb2_xml(body_bytes: usize, cover: &[u8]) -> String {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(cover);
    format!(
        r##"<?xml version="1.0" encoding="utf-8"?><FictionBook xmlns="http://www.gribuser.ru/xml/fictionbook/2.0" xmlns:l="http://www.w3.org/1999/xlink"><description><title-info><genre>sf</genre><author><first-name>Ann</first-name><last-name>Author</last-name></author><book-title>An Fb2 Book</book-title><lang>en</lang><coverpage><image l:href="#cover.jpg"/></coverpage></title-info></description><body><section><p>{}</p></section></body><binary id="cover.jpg" content-type="image/jpeg">{b64}</binary></FictionBook>"##,
        text(body_bytes, 5)
    )
}

/// A PDF of `n` text pages with a proper cross-reference table.
fn pdf(path: &Path, n: usize) {
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offs = Vec::new();
    let obj = |out: &mut Vec<u8>, offs: &mut Vec<usize>, body: String| {
        offs.push(out.len());
        out.extend(format!("{} 0 obj\n{body}\nendobj\n", offs.len()).into_bytes());
    };
    obj(&mut out, &mut offs, "<</Type/Catalog/Pages 2 0 R>>".into());
    let kids: String = (0..n).map(|i| format!("{} 0 R ", 4 + 2 * i)).collect();
    obj(&mut out, &mut offs, format!("<</Type/Pages/Kids[{kids}]/Count {n}>>"));
    obj(&mut out, &mut offs, "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".into());
    for i in 0..n {
        let page = 4 + 2 * i;
        obj(&mut out, &mut offs, format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Resources<</Font<</F1 3 0 R>>>>/Contents {} 0 R>>", page + 1));
        let mut c = String::from("BT /F1 11 Tf 40 750 Td 13 TL\n");
        for l in 0..55 {
            c.push_str(&format!("({}) '\n", text(80, (i * 100 + l) as u64).replace(['(', ')'], "")));
        }
        c.push_str("ET");
        obj(&mut out, &mut offs, format!("<</Length {}>>\nstream\n{c}\nendstream", c.len()));
    }
    let x = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", offs.len() + 1).into_bytes());
    for o in &offs {
        out.extend(format!("{o:010} 00000 n \n").into_bytes());
    }
    out.extend(format!("trailer\n<</Size {}/Root 1 0 R>>\nstartxref\n{x}\n%%EOF\n", offs.len() + 1).into_bytes());
    std::fs::write(path, out).unwrap();
}

fn docx(path: &Path) {
    let core = br#"<?xml version="1.0"?><cp:coreProperties xmlns:cp="x" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Report</dc:title><dc:creator>Ann Doe</dc:creator></cp:coreProperties>"#;
    let body = format!("<w:document><w:body><w:p>{}</w:p></w:body></w:document>", text(1_500_000, 8));
    let media = Rng(6).bytes(300_000);
    let thumb = jpeg_of(200, 280, 0);
    zip_of(
        path,
        &[
            ("[Content_Types].xml", b"<Types/>", true),
            ("word/document.xml", body.as_bytes(), true),
            ("word/media/image1.png", &media, true),
            ("docProps/core.xml", core, true),
            ("docProps/thumbnail.jpeg", &thumb, true),
        ],
    );
}

fn odt(path: &Path) {
    let meta = br#"<?xml version="1.0"?><office:document-meta xmlns:office="o" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:meta="m"><office:meta><dc:title>Essay</dc:title><meta:initial-creator>Bob Roe</meta:initial-creator></office:meta></office:document-meta>"#;
    let content = format!("<office:document-content><text:p>{}</text:p></office:document-content>", text(1_500_000, 9));
    let png = {
        let mut o = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(200, 280, image::Rgb([20, 90, 160])).write_to(&mut o, image::ImageFormat::Png).unwrap();
        o.into_inner()
    };
    zip_of(
        path,
        &[
            ("mimetype", b"application/vnd.oasis.opendocument.text", false),
            ("content.xml", content.as_bytes(), true),
            ("meta.xml", meta, true),
            ("Thumbnails/thumbnail.png", &png, true),
        ],
    );
}

fn proc_io() -> (u64, u64) {
    let s = std::fs::read_to_string("/proc/self/io").unwrap_or_default();
    let get = |k: &str| s.lines().find_map(|l| l.strip_prefix(k)).and_then(|v| v.trim().parse().ok()).unwrap_or(0);
    (get("rchar:"), get("syscr:"))
}

#[derive(Debug)]
struct Row {
    stats: IoStats,
    /// Bytes and read syscalls of the whole process (the renderer's included).
    proc_bytes: u64,
    proc_reads: u64,
    book: Book,
}

fn config(tmp: &Path, books: &Path) -> Config {
    Config {
        books_dir: books.to_owned(),
        db_path: tmp.join("lib.db"),
        thumbs_dir: tmp.join("thumbs"),
        thumbs: ThumbSizes { grid: (216, 324), hero: (360, 540) },
        exclude: vec![],
        volume: None,
    }
}

/// Writes the book with `make` into an empty library's folder, scans, and counts what the
/// scan read.
fn measure(name: &str, file: &str, make: impl FnOnce(&Path)) -> Row {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let books = tmp.path().join("books");
    std::fs::create_dir_all(&books).unwrap();
    let mut lib = Library::open(config(tmp.path(), &books)).unwrap();
    lib.scan().unwrap();
    let path: PathBuf = books.join(file);
    make(&path);
    let size = std::fs::metadata(&path).unwrap().len();
    if let Ok(d) = std::env::var("ROSIE_IOCOUNT_KEEP") {
        std::fs::copy(&path, Path::new(&d).join(file)).unwrap();
    }
    let before = proc_io();
    io_stats::reset();
    let r = lib.scan().unwrap();
    let stats = io_stats::stats();
    let after = proc_io();
    assert_eq!(r.added, 1, "{name}");
    let book = lib.all(Sort::Title).unwrap().into_iter().next().unwrap();
    let row = Row { stats, proc_bytes: after.0 - before.0, proc_reads: after.1 - before.1, book };
    eprintln!(
        "{name:<8} file {size:>10} | opens {:>2} misses {:>2} reads {:>4} seeks {:>4} bytes {:>9} | process: reads {:>5} bytes {:>10}",
        stats.opens, stats.misses, stats.reads, stats.seeks, stats.bytes, row.proc_reads, row.proc_bytes
    );
    row
}

#[test]
fn epub_reads_directory_opf_and_cover_only() {
    let mut cover = 0;
    let r = measure("epub", "a.epub", |p| cover = epub(p));
    assert_eq!(r.book.title, "A Long Novel");
    assert!(r.book.cover_thumb.is_some());
    // The 1.2 MB file: the end of it with the directory, the two small XML entries, the
    // cover entry; one read each.
    check(&r, 1, 8, 0, cover as u64 + 40_000);
}

#[test]
fn cbz_reads_directory_and_first_page_only() {
    let mut page = 0;
    let r = measure("cbz", "a.cbz", |p| page = cbz(p));
    assert!(r.book.cover_thumb.is_some());
    // 200 pages: the directory and that one page; every other page stays unread.
    check(&r, 1, 6, 0, page as u64 + 40_000);
}

/// opens, read calls, seeks and bytes at most.
fn check(r: &Row, opens: u64, reads: u64, seeks: u64, bytes: u64) {
    let s = r.stats;
    assert!(s.opens <= opens, "opens {} > {opens}: {s:?}", s.opens);
    assert!(s.reads <= reads, "reads {} > {reads}: {s:?}", s.reads);
    assert!(s.seeks <= seeks, "seeks {} > {seeks}: {s:?}", s.seeks);
    assert!(s.bytes <= bytes, "bytes {} > {bytes}: {s:?}", s.bytes);
}

/// Every other format: the table, and the covers and titles still come out.
#[test]
fn other_formats_table() {
    let has = |r: &Row, title: &str| {
        assert_eq!(r.book.title, title);
        assert!(r.book.cover_thumb.is_some(), "{title}: cover");
    };
    let r = measure("mobi", "a.mobi", |p| mobi(p, 500));
    has(&r, "A Mobi Book");
    // Head of the file with record 0, then the cover record.
    check(&r, 1, 4, 2, 32_846 + 300_000 + 40_000);
    let r = measure("fb2", "a.fb2", |p| std::fs::write(p, fb2_xml(2_500_000, &jpeg_of(600, 900, 300_000))).unwrap());
    has(&r, "An Fb2 Book");
    let r = measure("fbz", "a.fbz", |p| {
        let x = fb2_xml(2_500_000, &jpeg_of(600, 900, 300_000));
        zip_of(p, &[("a.fb2", x.as_bytes(), true)]);
    });
    has(&r, "An Fb2 Book");
    check(&r, 1, 4, 0, 700_000);
    let r = measure("docx", "a.docx", docx);
    has(&r, "Report");
    check(&r, 1, 6, 0, 40_000);
    let r = measure("odt", "a.odt", odt);
    has(&r, "Essay");
    check(&r, 1, 6, 0, 40_000);
    measure("epub-nocover", "n.epub", |p| {
        epub_with(p, false);
    });
    measure("pdf", "a.pdf", |p| pdf(p, 100));
    measure("cbr", "a.cbr", |p| std::fs::write(p, [&b"Rar!\x1a\x07\x00"[..], &Rng(2).bytes(2_000_000)[..]].concat()).unwrap());
    let r = measure("txt", "a.txt", |p| std::fs::write(p, text(2_000_000, 12)).unwrap());
    check(&r, 0, 0, 0, 0);
    if let Some(d) = rosie_djvu::fixture::make_book("iocount") {
        measure("djvu", "a.djvu", |p| {
            std::fs::copy(&d, p).unwrap();
        });
    }
}

/// A book whose (path, size, mtime) the index holds is not read again: not by a rescan,
/// not after a restart, not when only Calibre's metadata for it changed.
#[test]
fn unchanged_books_are_never_read_again() {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let books = tmp.path().join("books");
    std::fs::create_dir_all(&books).unwrap();
    epub(&books.join("a.epub"));
    cbz(&books.join("b.cbz"));
    let cfg = config(tmp.path(), &books);
    let mut lib = Library::open(cfg.clone()).unwrap();
    io_stats::reset();
    lib.scan().unwrap();
    let first = io_stats::stats();
    assert!(first.opens >= 2, "{first:?}");
    let thumbs: Vec<_> = lib.all(Sort::Title).unwrap().into_iter().map(|b| b.cover_thumb).collect();
    assert!(thumbs.iter().all(|t| t.is_some()));
    // The same files again.
    io_stats::reset();
    let r = lib.scan().unwrap();
    assert_eq!((r.added, r.updated, r.unchanged), (0, 0, 2));
    assert_eq!(io_stats::stats(), IoStats::default(), "a rescan read book files");
    // A restart.
    drop(lib);
    let mut lib = Library::open(cfg.clone()).unwrap();
    io_stats::reset();
    lib.scan().unwrap();
    assert_eq!(io_stats::stats(), IoStats::default(), "a scan after a restart read book files");
    // Only Calibre's metadata changed (metadata.calibre rewritten): the books stay unread
    // and their covers stay.
    let meta = serde_json::json!([
        {"lpath": "a.epub", "title": "Retitled", "authors": ["New Author"]},
        {"lpath": "b.cbz", "title": "Comic", "authors": ["C. Artist"]}
    ]);
    std::fs::write(books.join("metadata.calibre"), serde_json::to_vec(&meta).unwrap()).unwrap();
    io_stats::reset();
    let r = lib.scan().unwrap();
    assert_eq!(r.updated, 2, "{r:?}");
    assert_eq!(io_stats::stats(), IoStats::default(), "a Calibre metadata update read book files");
    let all = lib.all(Sort::Title).unwrap();
    assert!(all.iter().any(|b| b.title == "Retitled"));
    assert_eq!(all.iter().map(|b| b.cover_thumb.clone()).collect::<Vec<_>>(), thumbs);
}
