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
        thumbs_dir: books.join("thumbs"),
        thumbs: ThumbSizes { grid: (30, 45), hero: (60, 90) },
        exclude: vec![],
        volume: None,
    };
    Env { _tmp: tmp, books, cfg }
}

/// Text fixtures are padded: the not-a-book filter drops tiny text files.
fn pad(s: &str) -> String {
    format!("{s}\n{}", " ".repeat(2500))
}

fn png(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    let img = image::RgbImage::from_pixel(w, h, image::Rgb(rgb));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn jpeg(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_pixel(w, h, image::Rgb([200, 30, 30]));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
    out.into_inner()
}

struct EpubSpec<'a> {
    title: &'a str,
    authors: &'a [&'a str],
    tags: &'a [&'a str],
    series: Option<(&'a str, &'a str)>,
    title_sort: Option<&'a str>,
    cover: Option<Vec<u8>>,
}

fn epub(path: &Path, s: &EpubSpec) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let defl = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    z.start_file("mimetype", stored).unwrap();
    z.write_all(b"application/epub+zip").unwrap();
    z.start_file("META-INF/container.xml", defl).unwrap();
    z.write_all(br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#).unwrap();
    let mut md = format!("<dc:title>{}</dc:title><dc:language>en</dc:language>", s.title);
    for a in s.authors {
        md += &format!("<dc:creator>{a}</dc:creator>");
    }
    for t in s.tags {
        md += &format!("<dc:subject>{t}</dc:subject>");
    }
    if let Some((n, i)) = s.series {
        md += &format!(r#"<meta name="calibre:series" content="{n}"/><meta name="calibre:series_index" content="{i}"/>"#);
    }
    if let Some(t) = s.title_sort {
        md += &format!(r#"<meta name="calibre:title_sort" content="{t}"/>"#);
    }
    let mut manifest = String::new();
    if s.cover.is_some() {
        md += r#"<meta name="cover" content="cvr"/>"#;
        manifest += r#"<item id="cvr" href="images/my%20pic.png" media-type="image/png"/>"#;
    }
    let opf = format!(
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="2.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:opf="http://www.idpf.org/2007/opf">{md}</metadata><manifest>{manifest}</manifest></package>"#
    );
    z.start_file("OEBPS/content.opf", defl).unwrap();
    z.write_all(opf.as_bytes()).unwrap();
    if let Some(c) = &s.cover {
        z.start_file("OEBPS/images/my pic.png", stored).unwrap();
        z.write_all(c).unwrap();
    }
    z.finish().unwrap();
}

fn simple_epub(path: &Path, title: &str, authors: &[&str]) {
    epub(path, &EpubSpec { title, authors, tags: &[], series: None, title_sort: None, cover: None });
}

/// A PDF over the filter's 1 KiB floor (a comment line after the header).
fn pdf() -> Vec<u8> {
    [&b"%PDF-1.1\n%"[..], &[b'x'; 1200][..], &b"\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 10 10]>>endobj\ntrailer<</Root 1 0 R/Size 4>>\n%%EOF\n"[..]].concat()
}

fn open(e: &Env) -> Library {
    Library::open(e.cfg.clone()).unwrap()
}

fn titles(v: &[Book]) -> Vec<String> {
    v.iter().map(|b| b.title.clone()).collect()
}

fn by_title(lib: &Library, t: &str) -> Book {
    lib.all(Sort::Title).unwrap().into_iter().find(|b| b.title == t).unwrap()
}

#[test]
fn epub_metadata_and_cover() {
    let e = env();
    epub(
        &e.books.join("hobbit.epub"),
        &EpubSpec {
            title: "The Hobbit",
            authors: &["J. R. R. Tolkien", "Someone Else"],
            tags: &["Fantasy", "Classic"],
            series: Some(("Middle-earth", "1.5")),
            title_sort: None,
            cover: Some(png(100, 100, [10, 200, 10])),
        },
    );
    let mut lib = open(&e);
    let r = lib.scan().unwrap();
    assert_eq!((r.added, r.updated, r.removed, r.unchanged, r.failed), (1, 0, 0, 0, 0));
    let b = by_title(&lib, "The Hobbit");
    assert_eq!(b.sort_title, "Hobbit, The");
    assert_eq!(b.authors, ["J. R. R. Tolkien", "Someone Else"]);
    assert_eq!(b.tags, ["Fantasy", "Classic"]);
    assert_eq!(b.language.as_deref(), Some("en"));
    assert_eq!(b.format, Format::Epub);
    assert_eq!(b.series, Some(Series { name: "Middle-earth".into(), index: Some(1.5) }));
    assert_eq!(b.status, Status::New);
    assert!(b.added > 1_600_000_000);
    assert_eq!(b.path, e.books.join("hobbit.epub"));
    // thumbs: grey, fit inside, aspect kept
    let g = image::open(b.cover_thumb.as_ref().unwrap()).unwrap();
    assert!(matches!(g, image::DynamicImage::ImageLuma8(_)));
    assert!(g.width() <= 30 && g.height() <= 45 && g.width() == 30 && g.height() == 30);
    let h = image::open(b.cover_hero.as_ref().unwrap()).unwrap();
    assert!(matches!(h, image::DynamicImage::ImageLuma8(_)));
    assert_eq!((h.width(), h.height()), (60, 60));
    assert_eq!(b.cover_thumb.as_ref().unwrap().file_name().unwrap().to_str().unwrap(), format!("{}-grid.png", b.id.0));
}

#[test]
fn epub3_collection() {
    let e = env();
    let p = e.books.join("x.epub");
    simple_epub(&p, "tmp", &[]);
    // rewrite with an EPUB3 OPF
    let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
    let o = SimpleFileOptions::default();
    z.start_file("META-INF/container.xml", o).unwrap();
    z.write_all(br#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="c.opf"/></rootfiles></container>"#).unwrap();
    z.start_file("c.opf", o).unwrap();
    z.write_all(br##"<package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>E3</dc:title><meta property="belongs-to-collection" id="c1">Saga</meta><meta refines="#c1" property="group-position">3</meta></metadata><manifest><item id="i" href="art/cover-big.jpg" properties="cover-image" media-type="image/jpeg"/></manifest></package>"##).unwrap();
    z.start_file("art/cover-big.jpg", o).unwrap();
    z.write_all(&jpeg(40, 80)).unwrap();
    z.finish().unwrap();
    let mut lib = open(&e);
    lib.scan().unwrap();
    let b = by_title(&lib, "E3");
    assert_eq!(b.series, Some(Series { name: "Saga".into(), index: Some(3.0) }));
    let g = image::open(b.cover_thumb.unwrap()).unwrap();
    assert!(g.height() == 45 && g.width() <= 30);
}

#[test]
fn cover_by_name_fallback() {
    let e = env();
    let p = e.books.join("c.epub");
    let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
    let o = SimpleFileOptions::default();
    z.start_file("META-INF/container.xml", o).unwrap();
    z.write_all(br#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="c.opf"/></rootfiles></container>"#).unwrap();
    z.start_file("c.opf", o).unwrap();
    z.write_all(br#"<package xmlns="http://www.idpf.org/2007/opf"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>C</dc:title></metadata><manifest><item id="a" href="a.png" media-type="image/png"/><item id="my-cover" href="b.png" media-type="image/png"/></manifest></package>"#).unwrap();
    z.start_file("b.png", o).unwrap();
    z.write_all(&png(20, 20, [1, 2, 3])).unwrap();
    z.finish().unwrap();
    let mut lib = open(&e);
    lib.scan().unwrap();
    assert!(by_title(&lib, "C").cover_thumb.is_some());
}

#[test]
fn other_formats() {
    let e = env();
    std::fs::write(e.books.join("paper.pdf"), pdf()).unwrap();
    let mut z = zip::ZipWriter::new(std::fs::File::create(e.books.join("comic.cbz")).unwrap());
    let o = SimpleFileOptions::default();
    z.start_file("002.png", o).unwrap();
    z.write_all(&png(10, 10, [0, 0, 255])).unwrap();
    z.start_file("001.jpg", o).unwrap();
    z.write_all(&jpeg(90, 45)).unwrap();
    z.finish().unwrap();
    let b64 = {
        use std::fmt::Write;
        let mut s = String::new();
        // hand-rolled base64 of a PNG
        const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let data = png(30, 60, [90, 90, 90]);
        for c in data.chunks(3) {
            let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
            for i in 0..4 {
                if i <= c.len() {
                    write!(s, "{}", T[(n >> (18 - 6 * i) & 63) as usize] as char).unwrap();
                } else {
                    s.push('=');
                }
            }
            s.push('\n');
        }
        s
    };
    let fb2 = format!(
        r##"<?xml version="1.0" encoding="utf-8"?><FictionBook xmlns="http://www.gribuser.ru/xml/fictionbook/2.0" xmlns:l="http://www.w3.org/1999/xlink"><description><title-info><genre>sf</genre><genre>space</genre><author><first-name>Isaac</first-name><middle-name>Y.</middle-name><last-name>Asimov</last-name></author><book-title>Foundation</book-title><coverpage><image l:href="#c.png"/></coverpage><lang>en</lang><sequence name="Foundation Series" number="1"/></title-info></description><body><section><p>x</p></section></body><binary id="c.png" content-type="image/png">{b64}</binary></FictionBook>"##
    );
    std::fs::write(e.books.join("f.fb2"), fb2).unwrap();
    let mut lib = open(&e);
    let r = lib.scan().unwrap();
    assert_eq!((r.added, r.failed), (3, 0));
    let pdf = by_title(&lib, "paper");
    assert_eq!(pdf.format, Format::Pdf);
    assert!(pdf.cover_thumb.is_some() && pdf.authors.is_empty()); // first page rendered
    let cbz = by_title(&lib, "comic");
    let g = image::open(cbz.cover_thumb.unwrap()).unwrap();
    assert_eq!((g.width(), g.height()), (30, 15)); // first by name = the 90x45 jpeg
    let f = by_title(&lib, "Foundation");
    assert_eq!(f.authors, ["Isaac Y. Asimov"]);
    assert_eq!(f.tags, ["sf", "space"]);
    assert_eq!(f.language.as_deref(), Some("en"));
    assert_eq!(f.series, Some(Series { name: "Foundation Series".into(), index: Some(1.0) }));
    let g = image::open(f.cover_thumb.unwrap()).unwrap();
    assert_eq!(g.height(), 45);
}

#[test]
fn failed_parse_still_listed() {
    let e = env();
    std::fs::write(e.books.join("broken.epub"), b"not a zip").unwrap();
    let mut lib = open(&e);
    let r = lib.scan().unwrap();
    assert_eq!((r.added, r.failed), (1, 1));
    let b = by_title(&lib, "broken");
    assert_eq!(b.sort_title, "broken");
}

#[test]
fn sort_title_derivation() {
    let e = env();
    for (f, t) in [("1", "A Tale"), ("2", "An Apple"), ("3", "Theory"), ("4", "The")] {
        simple_epub(&e.books.join(format!("{f}.epub")), t, &["X"]);
    }
    let mut lib = open(&e);
    lib.scan().unwrap();
    let st = |t: &str| by_title(&lib, t).sort_title;
    assert_eq!(st("A Tale"), "Tale, A");
    assert_eq!(st("An Apple"), "Apple, An");
    assert_eq!(st("Theory"), "Theory");
    assert_eq!(st("The"), "The");
}

#[test]
fn sidecar_and_calibre_precedence() {
    let e = env();
    // book with embedded metadata, an opf sidecar and a cover.png sidecar
    let d = e.books.join("Author One/Book A (1)");
    epub(&d.join("a.epub"), &EpubSpec { title: "Embedded A", authors: &["Emb"], tags: &["emb"], series: Some(("EmbS", "9")), title_sort: None, cover: Some(png(50, 50, [255, 0, 0])) });
    std::fs::write(d.join("metadata.opf"), r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Sidecar A</dc:title><dc:creator>Side</dc:creator><dc:subject>side</dc:subject><meta name="calibre:series" content="SideS"/><meta name="calibre:series_index" content="2"/></metadata></package>"#).unwrap();
    std::fs::write(d.join("cover.png"), png(20, 100, [0, 0, 0])).unwrap();
    // book with sidecar only partially, embedded fills the rest
    let d2 = e.books.join("B");
    epub(&d2.join("b.epub"), &EpubSpec { title: "Embedded B", authors: &["EmbB"], tags: &["tb"], series: None, title_sort: None, cover: None });
    std::fs::write(d2.join("metadata.opf"), r#"<package xmlns="http://www.idpf.org/2007/opf"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Sidecar B</dc:title></metadata></package>"#).unwrap();
    // book with calibre json on top of everything
    let d3 = e.books.join("C");
    epub(&d3.join("c.epub"), &EpubSpec { title: "Embedded C", authors: &["EmbC"], tags: &[], series: None, title_sort: None, cover: None });
    std::fs::write(d3.join("metadata.opf"), r#"<package xmlns="http://www.idpf.org/2007/opf"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Sidecar C</dc:title><dc:language>fr</dc:language></metadata></package>"#).unwrap();
    std::fs::write(e.books.join("metadata.calibre"), r#"[
      {"lpath":"C/c.epub","title":"Calibre C","title_sort":"C, Calibre","authors":["Cal One","Cal Two"],"tags":["ct"],"series":"CalS","series_index":4.0,"languages":["de"]},
      {"lpath":"Author One/Book A (1)/a.epub","series":null,"title":"Calibre A"}
    ]"#).unwrap();
    let mut lib = open(&e);
    lib.scan().unwrap();
    let a = by_title(&lib, "Calibre A");
    assert_eq!(a.authors, ["Side"]);
    assert_eq!(a.tags, ["side"]);
    assert_eq!(a.series, Some(Series { name: "SideS".into(), index: Some(2.0) }));
    let g = image::open(a.cover_thumb.unwrap()).unwrap(); // cover.png (20x100) wins over embedded 50x50
    assert_eq!((g.width(), g.height()), (9, 45));
    let b = by_title(&lib, "Sidecar B");
    assert_eq!((b.authors.clone(), b.tags.clone()), (vec!["EmbB".to_string()], vec!["tb".to_string()]));
    let c = by_title(&lib, "Calibre C");
    assert_eq!(c.sort_title, "C, Calibre");
    assert_eq!(c.authors, ["Cal One", "Cal Two"]);
    assert_eq!(c.tags, ["ct"]);
    assert_eq!(c.language.as_deref(), Some("de"));
    assert_eq!(c.series, Some(Series { name: "CalS".into(), index: Some(4.0) }));
}

#[test]
fn incremental_scan() {
    let e = env();
    simple_epub(&e.books.join("a.epub"), "Alpha", &["A"]);
    simple_epub(&e.books.join("sub/b.epub"), "Beta", &["B"]);
    simple_epub(&e.books.join(".hidden/h.epub"), "Hidden", &["H"]);
    std::fs::create_dir_all(e.cfg.thumbs_dir.clone()).unwrap();
    simple_epub(&e.cfg.thumbs_dir.join("t.epub"), "InThumbs", &["T"]);
    let mut lib = open(&e);
    let r = lib.scan().unwrap();
    assert_eq!((r.added, r.unchanged), (2, 0));
    let r = lib.scan().unwrap();
    assert_eq!((r.added, r.updated, r.removed, r.unchanged), (0, 0, 0, 2));

    let a = by_title(&lib, "Alpha");
    lib.set_progress(a.id, 0.4, "loc:7").unwrap();
    let before = lib.book(a.id).unwrap();

    // modify: different content/size
    epub(&e.books.join("a.epub"), &EpubSpec { title: "Alpha 2", authors: &["A", "A2"], tags: &["t"], series: None, title_sort: None, cover: Some(png(30, 30, [5, 5, 5])) });
    let r = lib.scan().unwrap();
    assert_eq!((r.added, r.updated, r.removed, r.unchanged), (0, 1, 0, 1));
    let after = lib.book(a.id).unwrap();
    assert_eq!(after.title, "Alpha 2");
    assert_eq!(after.authors, ["A", "A2"]);
    assert_eq!((after.added, after.last_read, after.status), (before.added, before.last_read, Status::Reading));
    assert!((after.progress - 0.4).abs() < 1e-6);
    assert_eq!(lib.location(a.id).unwrap().as_deref(), Some("loc:7"));
    let thumb = after.cover_thumb.clone().unwrap();
    assert!(thumb.exists());

    // mtime-only change counts too
    let f = std::fs::OpenOptions::new().write(true).open(e.books.join("sub/b.epub")).unwrap();
    f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(100)).unwrap();
    drop(f);
    let r = lib.scan().unwrap();
    assert_eq!((r.updated, r.unchanged), (1, 1));

    // delete
    std::fs::remove_file(e.books.join("a.epub")).unwrap();
    let r = lib.scan().unwrap();
    assert_eq!((r.removed, r.unchanged, r.added), (1, 1, 0));
    assert!(!thumb.exists());
    assert!(matches!(lib.book(a.id), Err(Error::NotFound(_))));
    assert_eq!(lib.all(Sort::Title).unwrap().len(), 1);
}

#[test]
fn queries_and_sorts() {
    let e = env();
    let mk = |f: &str, t: &str, au: &[&str], tags: &[&str], s: Option<(&str, &str)>| {
        epub(&e.books.join(f), &EpubSpec { title: t, authors: au, tags, series: s, title_sort: None, cover: None });
    };
    mk("1.epub", "The Zebra", &["Zed Author", "Bob"], &["Animals", "Fun"], None);
    mk("2.epub", "apple pie", &["Bob"], &["Fun"], Some(("Pies", "2")));
    mk("3.epub", "Banana", &["Alice"], &[], Some(("Pies", "1")));
    mk("4.epub", "Cherry", &[], &["Fun"], Some(("Pies", "10")));
    let mut lib = open(&e);
    lib.scan().unwrap();
    fn id(lib: &Library, t: &str) -> BookId {
        by_title(lib, t).id
    }
    // pin the added timestamps through the DB-independent path: all share "now", so tiebreak is id-based; only check ordering rules that are deterministic.
    assert_eq!(titles(&lib.all(Sort::Title).unwrap()), ["apple pie", "Banana", "Cherry", "The Zebra"]);
    assert_eq!(titles(&lib.all(Sort::Author).unwrap()), ["Banana", "apple pie", "The Zebra", "Cherry"]);

    let authors = lib.authors().unwrap();
    assert_eq!(authors, vec![
        Group { name: "Alice".into(), count: 1 },
        Group { name: "Bob".into(), count: 2 },
        Group { name: "Zed Author".into(), count: 1 },
    ]);
    assert_eq!(titles(&lib.by_author("Bob").unwrap()), ["apple pie", "The Zebra"]);
    assert_eq!(lib.series().unwrap(), vec![Group { name: "Pies".into(), count: 3 }]);
    assert_eq!(titles(&lib.by_series("Pies").unwrap()), ["Banana", "apple pie", "Cherry"]);
    assert_eq!(lib.tags().unwrap(), vec![
        Group { name: "Animals".into(), count: 1 },
        Group { name: "Fun".into(), count: 3 },
    ]);
    assert_eq!(titles(&lib.by_tag("Fun").unwrap()), ["apple pie", "Cherry", "The Zebra"]);
    assert!(lib.by_tag("nope").unwrap().is_empty());
    assert_eq!(titles(&lib.search("ZEBRA").unwrap()), ["The Zebra"]);
    assert_eq!(titles(&lib.search("bob").unwrap()), ["apple pie", "The Zebra"]);
    assert_eq!(titles(&lib.search("pies").unwrap()), ["apple pie", "Banana", "Cherry"]);
    assert_eq!(titles(&lib.search("anim").unwrap()), ["The Zebra"]);
    assert_eq!(titles(&lib.search("zzz").unwrap()), Vec::<String>::new());

    // recently added: all equal timestamps here, so just check limit and membership
    assert_eq!(lib.recently_added(2).unwrap().len(), 2);
    assert_eq!(lib.all(Sort::Added).unwrap().len(), 4);

    // Recent / continue reading
    assert!(lib.continue_reading(10).unwrap().is_empty());
    lib.set_progress(id(&lib, "Banana"), 0.2, "b").unwrap();
    lib.set_progress(id(&lib, "Cherry"), 0.5, "c").unwrap();
    lib.set_status(id(&lib, "Cherry"), Status::Reading).unwrap();
    let cr = lib.continue_reading(10).unwrap();
    assert_eq!(cr.len(), 2);
    assert!(cr.iter().all(|b| b.status == Status::Reading));
    assert_eq!(lib.continue_reading(1).unwrap().len(), 1);
    let recent = lib.all(Sort::Recent).unwrap();
    // the two read books come first, unread after
    assert!(recent[..2].iter().all(|b| b.last_read.is_some()));
    assert!(recent[2..].iter().all(|b| b.last_read.is_none()));
    lib.set_status(id(&lib, "Banana"), Status::Finished).unwrap();
    assert_eq!(titles(&lib.continue_reading(10).unwrap()), ["Cherry"]);
}

#[test]
fn recent_and_added_ordering_with_distinct_times() {
    let e = env();
    simple_epub(&e.books.join("old.epub"), "Old", &[]);
    let mut lib = open(&e);
    lib.scan().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(2100));
    simple_epub(&e.books.join("new.epub"), "New", &[]);
    lib.scan().unwrap();
    assert_eq!(titles(&lib.recently_added(5).unwrap()), ["New", "Old"]);
    assert_eq!(titles(&lib.all(Sort::Added).unwrap()), ["New", "Old"]);
    assert_eq!(titles(&lib.all(Sort::Recent).unwrap()), ["New", "Old"]);
    let old = by_title(&lib, "Old").id;
    lib.set_progress(old, 0.1, "x").unwrap();
    assert_eq!(titles(&lib.all(Sort::Recent).unwrap()), ["Old", "New"]);
}

#[test]
fn progress_persists_across_reopen() {
    let e = env();
    simple_epub(&e.books.join("a.epub"), "Alpha", &[]);
    simple_epub(&e.books.join("b.epub"), "Beta", &[]);
    let (a, b);
    {
        let mut lib = open(&e);
        lib.scan().unwrap();
        a = by_title(&lib, "Alpha").id;
        b = by_title(&lib, "Beta").id;
        assert_eq!(lib.location(a).unwrap(), None);
        lib.set_progress(a, 0.5, "epub:3:120").unwrap();
        lib.set_progress(b, 1.7, "end").unwrap();
        assert_eq!(lib.book(b).unwrap().progress, 1.0);
        assert_eq!(lib.book(b).unwrap().status, Status::Finished);
        lib.set_progress(b, 0.9985, "almost").unwrap();
        assert_eq!(lib.book(b).unwrap().status, Status::Reading);
        lib.set_progress(b, -3.0, "neg").unwrap();
        assert_eq!(lib.book(b).unwrap().progress, 0.0);
        lib.set_progress(b, 0.999, "done").unwrap();
        lib.set_status(a, Status::Finished).unwrap();
    }
    let mut lib = open(&e);
    let r = lib.scan().unwrap();
    assert_eq!((r.unchanged, r.added), (2, 0));
    let ba = lib.book(a).unwrap();
    assert_eq!((ba.status, ba.progress), (Status::Finished, 0.5));
    assert!(ba.last_read.is_some());
    assert_eq!(lib.location(a).unwrap().as_deref(), Some("epub:3:120"));
    assert_eq!(lib.book(b).unwrap().status, Status::Finished);
    assert_eq!(lib.location(b).unwrap().as_deref(), Some("done"));
    lib.set_status(a, Status::New).unwrap();
    assert_eq!(lib.book(a).unwrap().status, Status::New);
    assert_eq!(lib.book(a).unwrap().progress, 0.5);
    assert!(matches!(lib.location(BookId(9999)), Err(Error::NotFound(_))));
    assert!(matches!(lib.set_progress(BookId(9999), 0.1, ""), Err(Error::NotFound(_))));
}

#[test]
fn calibre_metadata_changes_reach_unchanged_books() {
    let dir = tempfile::tempdir().unwrap();
    let books = dir.path().join("books");
    std::fs::create_dir_all(books.join("Calibre/Ann")).unwrap();
    std::fs::write(books.join("Calibre/Ann/b.txt"), pad("hello")).unwrap();
    let side = |tags: &str, idx: f64| {
        std::fs::write(
            books.join("Calibre/metadata.calibre"),
            format!(r#"[{{"lpath":"Ann/b.txt","title":"Bee","authors":["Ann"],"series":"Saga","series_index":{idx},"tags":{tags}}}]"#),
        )
        .unwrap();
    };
    side(r#"["fantasy"]"#, 1.0);
    let mut lib = Library::open(Config {
        books_dir: books.clone(),
        db_path: dir.path().join("l.db"),
        thumbs_dir: dir.path().join("t"),
        thumbs: Default::default(),
        exclude: vec![],
        volume: None,
    })
    .unwrap();
    assert_eq!(lib.scan().unwrap().added, 1);
    assert_eq!(lib.by_tag("fantasy").unwrap().len(), 1);
    assert_eq!(lib.scan().unwrap().unchanged, 1);
    side(r#"["fantasy","epic"]"#, 2.5);
    let r = lib.scan().unwrap();
    assert_eq!((r.updated, r.unchanged), (1, 0));
    assert_eq!(lib.by_tag("epic").unwrap().len(), 1);
    assert_eq!(lib.by_series("Saga").unwrap()[0].series.as_ref().unwrap().index, Some(2.5));
}

#[test]
fn extra_root_appears_hides_and_keeps_state() {
    let e = env();
    let sd = e._tmp.path().join("sd");
    simple_epub(&e.books.join("a.epub"), "Internal One", &["A"]);
    simple_epub(&sd.join("deep/b.epub"), "Card One", &["B"]);
    let mut lib = open(&e);
    // Not a source yet: only the internal book.
    lib.scan().unwrap();
    assert_eq!(titles(&lib.all(Sort::Title).unwrap()), ["Internal One"]);
    // Card mounted: scanned too.
    lib.set_sources(vec![sd.clone()], vec![]);
    let r = lib.scan().unwrap();
    assert_eq!(r.added, 1);
    let card = by_title(&lib, "Card One");
    lib.set_progress(card.id, 0.5, "loc").unwrap();
    // Ejected: hidden everywhere, not opened, but kept (files still there or not).
    lib.set_sources(vec![], vec![sd.clone()]);
    let r = lib.scan().unwrap();
    assert_eq!((r.removed, r.added), (0, 0));
    assert_eq!(titles(&lib.all(Sort::Title).unwrap()), ["Internal One"]);
    assert!(lib.book(card.id).is_err());
    assert!(lib.search("Card").unwrap().is_empty());
    assert!(lib.authors().unwrap().iter().all(|g| g.name != "B"));
    assert!(lib.continue_reading(5).unwrap().is_empty());
    // Back: same id, same progress.
    lib.set_sources(vec![sd.clone()], vec![]);
    let r = lib.scan().unwrap();
    assert_eq!((r.added, r.removed), (0, 0));
    let again = lib.book(card.id).unwrap();
    assert_eq!(again.progress, 0.5);
    // A card root that cannot be read during a scan does not forget its books.
    std::fs::remove_dir_all(&sd).unwrap();
    assert_eq!(lib.scan().unwrap().removed, 0);
    // A book deleted from a readable card is forgotten.
    simple_epub(&sd.join("c.epub"), "Other", &["C"]);
    lib.scan().unwrap();
    assert!(lib.book(card.id).is_err());
    assert_eq!(titles(&lib.all(Sort::Title).unwrap()), ["Internal One", "Other"]);
}

/// What Calibre's USB driver (the eros plugin) leaves on a drive: `metadata.calibre` with
/// lpaths relative to the drive root, collections, a thumbnail entry, and a cover next to
/// the book under its name.
#[test]
fn calibre_usb_drive_metadata_collections_and_covers() {
    use base64::Engine;
    let e = env();
    let sd = e._tmp.path().join("sd");
    // Internal drive: one book with a sidecar cover, one with only a metadata thumbnail,
    // one Calibre knows nothing about.
    std::fs::write(e.books.join("one.txt"), pad("hello")).unwrap();
    std::fs::write(e.books.join("one.jpg"), jpeg(40, 60)).unwrap();
    std::fs::create_dir_all(e.books.join("Shelf")).unwrap();
    std::fs::write(e.books.join("Shelf/two.txt"), pad("hello")).unwrap();
    std::fs::write(e.books.join("plain.txt"), pad("hello")).unwrap();
    let thumb = base64::engine::general_purpose::STANDARD.encode(png(20, 100, [0, 0, 0]));
    std::fs::write(
        e.books.join("metadata.calibre"),
        format!(
            r#"[
          {{"lpath":"one.txt","title":"Calibre One","title_sort":"One, Calibre","authors":["Ann","Bob"],"series":"Saga","series_index":2.5,
            "tags":["fantasy"],"device_collections":["Favourites","fantasy"],"uuid":"u1","thumbnail":null}},
          {{"lpath":"Shelf/two.txt","title":"Calibre Two","authors":["Cy"],"tags":[],"device_collections":["To read"],
            "thumbnail":[20,100,"{thumb}"]}}
        ]"#
        ),
    )
    .unwrap();
    // The SD card has its own file, with lpaths relative to the card.
    std::fs::create_dir_all(sd.join("Cards")).unwrap();
    std::fs::write(sd.join("Cards/three.txt"), pad("hello")).unwrap();
    std::fs::write(sd.join("metadata.calibre"), r#"[{"lpath":"Cards/three.txt","title":"Calibre Three","authors":["Di"],"tags":["card"]}]"#).unwrap();
    let mut lib = open(&e);
    lib.set_sources(vec![sd.clone()], vec![]);
    assert_eq!(lib.scan().unwrap().added, 4);

    let one = by_title(&lib, "Calibre One");
    assert_eq!(one.sort_title, "One, Calibre");
    assert_eq!(one.authors, ["Ann", "Bob"]);
    assert_eq!(one.series, Some(Series { name: "Saga".into(), index: Some(2.5) }));
    assert_eq!(one.tags, ["fantasy", "Favourites"]);
    let g = image::open(one.cover_thumb.unwrap()).unwrap(); // the 40x60 sidecar
    assert_eq!((g.width(), g.height()), (30, 45));

    let two = by_title(&lib, "Calibre Two");
    assert_eq!(two.tags, ["To read"]);
    let g = image::open(two.cover_thumb.unwrap()).unwrap(); // from the thumbnail entry (20x100)
    assert_eq!((g.width(), g.height()), (9, 45));

    let three = by_title(&lib, "Calibre Three");
    assert_eq!((three.authors.clone(), three.tags.clone()), (vec!["Di".to_string()], vec!["card".to_string()]));

    // Not in Calibre's list: falls back to the file name (embedded metadata: none for txt).
    assert!(lib.all(Sort::Title).unwrap().iter().any(|b| b.title == "plain"));
    assert_eq!(lib.by_tag("Favourites").unwrap().len(), 1);

    // Calibre changes collections later: an unchanged book picks it up.
    std::fs::write(
        e.books.join("metadata.calibre"),
        r#"[{"lpath":"one.txt","title":"Calibre One","authors":["Ann"],"tags":["fantasy"],"device_collections":["Done"]}]"#,
    )
    .unwrap();
    assert_eq!(lib.scan().unwrap().updated, 1);
    assert_eq!(lib.by_tag("Done").unwrap().len(), 1);
    assert!(lib.by_tag("Favourites").unwrap().is_empty());
}

#[test]
fn wireless_cover_folder_is_used() {
    let e = env();
    std::fs::create_dir_all(e.books.join(".covers/Ann")).unwrap();
    std::fs::create_dir_all(e.books.join("Ann")).unwrap();
    std::fs::write(e.books.join("Ann/b.txt"), pad("hello")).unwrap();
    std::fs::write(e.books.join(".covers/Ann/b.txt.jpg"), jpeg(40, 60)).unwrap();
    let mut lib = open(&e);
    lib.scan().unwrap();
    assert!(by_title(&lib, "b").cover_thumb.is_some());
}
