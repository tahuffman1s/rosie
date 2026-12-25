//! Bulk fixture: a Calibre "send to device" SD card (Author/Title/Title - Author.ext plus a
//! big metadata.calibre) and an ignored timing test. Run with
//! `cargo test --release -p rosie-library --test bulk -- --ignored --nocapture bulk_timing`.

use base64::Engine;
use rosie_library::*;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;
use zip::write::SimpleFileOptions;

const PDF: &[u8] = b"%PDF-1.1\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 10 10]>>endobj\ntrailer<</Root 1 0 R/Size 4>>\n%%EOF\n";

/// Deterministic xorshift noise.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

fn jpeg_bytes(img: &image::RgbImage) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
    out.into_inner()
}

/// Gradient plus noise; `amp` is the noise amplitude (controls the compressed size).
fn noisy_jpeg(w: u32, h: u32, seed: u64, amp: u32) -> Vec<u8> {
    let mut rng = Rng(seed | 1);
    let img = image::RgbImage::from_fn(w, h, |x, y| {
        let n = |r: &mut Rng| (r.next() % (amp as u64 * 2 + 1)) as i32 - amp as i32;
        let c = |base: u32, r: &mut Rng| (base as i32 + n(r)).clamp(0, 255) as u8;
        image::Rgb([c(x * 255 / w, &mut rng), c(y * 255 / h, &mut rng), c((x + y) * 255 / (w + h), &mut rng)])
    });
    jpeg_bytes(&img)
}

fn write_zip(path: &Path, files: &[(&str, &[u8])]) {
    let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, data) in files {
        z.start_file(*name, stored).unwrap();
        z.write_all(data).unwrap();
    }
    z.finish().unwrap();
}

fn write_epub(path: &Path, title: &str, author: &str, cover: &[u8]) {
    let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let defl = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    z.start_file("mimetype", stored).unwrap();
    z.write_all(b"application/epub+zip").unwrap();
    z.start_file("META-INF/container.xml", defl).unwrap();
    z.write_all(br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#).unwrap();
    let opf = format!(
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="2.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:opf="http://www.idpf.org/2007/opf"><dc:title>{title}</dc:title><dc:creator>{author}</dc:creator><dc:language>en</dc:language><meta name="cover" content="cvr"/></metadata><manifest><item id="cvr" href="cover.jpg" media-type="image/jpeg"/></manifest></package>"#
    );
    z.start_file("OEBPS/content.opf", defl).unwrap();
    z.write_all(opf.as_bytes()).unwrap();
    z.start_file("OEBPS/cover.jpg", stored).unwrap();
    z.write_all(cover).unwrap();
    z.finish().unwrap();
}

pub struct Fixture {
    pub root: PathBuf,
    /// Every book file, in creation order.
    pub books: Vec<PathBuf>,
    /// Books that have an entry in metadata.calibre (subset of `books`).
    pub in_calibre: Vec<PathBuf>,
    /// Books with a Calibre sidecar `<Title> - <Author>.jpg`.
    pub with_sidecar: Vec<PathBuf>,
    pub metadata_calibre: PathBuf,
    pub big_jpeg_len: usize,
    pub metadata_len: u64,
}

/// n books: 70/300 epub, 5/300 pdf, 210/300 cbz, remainder txt.
pub fn fixture(root: &Path, n: usize) -> Fixture {
    let n_epub = n * 70 / 300;
    let n_pdf = (n * 5 / 300).max(1);
    let n_cbz = n * 210 / 300;
    let big = noisy_jpeg(2400, 3600, 7, 16);
    let small_cover = noisy_jpeg(200, 300, 11, 20);
    let page = noisy_jpeg(60, 90, 13, 10);
    let thumb_b64 = base64::engine::general_purpose::STANDARD.encode(noisy_jpeg(100, 150, 17, 20));
    let pad = "x".repeat(2000);

    let mut books = Vec::new();
    let mut in_calibre = Vec::new();
    let mut with_sidecar = Vec::new();
    let mut meta = Vec::new();
    for i in 0..n {
        let author = format!("Author {:03}", i % 97);
        let title = format!("Title {i:04}");
        let ext = if i < n_epub {
            "epub"
        } else if i < n_epub + n_pdf {
            "pdf"
        } else if i < n_epub + n_pdf + n_cbz {
            "cbz"
        } else {
            "txt"
        };
        let dir = root.join(&author).join(&title);
        std::fs::create_dir_all(&dir).unwrap();
        let stem = format!("{title} - {author}");
        let path = dir.join(format!("{stem}.{ext}"));
        match ext {
            "epub" => write_epub(&path, &title, &author, &small_cover),
            "pdf" => std::fs::write(&path, [&b"%PDF-1.1\n%"[..], &[b'x'; 1200][..], &b"\n"[..], &PDF[9..]].concat()).unwrap(),
            "cbz" => write_zip(
                &path,
                &[("000.jpg", &big), ("001.jpg", &page), ("002.jpg", &page), ("003.jpg", &page)],
            ),
            _ => std::fs::write(&path, format!("{title} by {author}\n\nOnce upon a time.\n{}", " ".repeat(1200))).unwrap(),
        }
        if i % 5 == 0 {
            std::fs::write(dir.join(format!("{stem}.jpg")), &small_cover).unwrap();
            with_sidecar.push(path.clone());
        }
        if i % 10 != 9 {
            let lpath = format!("{author}/{title}/{stem}.{ext}");
            let mut um = serde_json::Map::new();
            for k in 0..8 {
                um.insert(format!("#col{k}"), serde_json::json!({"datatype": "text", "is_multiple": {}, "#value#": format!("{k}{pad}")}));
            }
            let mut o = serde_json::json!({
                "lpath": lpath, "title": title, "title_sort": title,
                "authors": [author], "author_sort": author,
                "tags": [format!("tag{}", i % 7), "fiction"],
                "series": null, "series_index": 1.0,
                "languages": ["eng"], "user_metadata": um,
            });
            if i % 4 == 0 {
                o["series"] = format!("Series {}", i % 11).into();
                o["series_index"] = ((i % 5) as f64 + 1.0).into();
            }
            if i % 2 == 0 {
                o["thumbnail"] = serde_json::json!([100, 150, thumb_b64]);
            }
            meta.push(o);
            in_calibre.push(path.clone());
        }
        books.push(path);
    }
    let metadata_calibre = root.join("metadata.calibre");
    // Pad so the file lands around 9-10 MB however many books there are.
    let base = serde_json::to_vec(&meta).unwrap().len();
    let per_book = 9_500_000usize.saturating_sub(base) / meta.len().max(1);
    for o in &mut meta {
        o["user_metadata"]["#pad"] = serde_json::json!({"#value#": "y".repeat(per_book)});
    }
    std::fs::write(&metadata_calibre, serde_json::to_vec(&meta).unwrap()).unwrap();
    let metadata_len = std::fs::metadata(&metadata_calibre).unwrap().len();
    Fixture { root: root.to_owned(), books, in_calibre, with_sidecar, metadata_calibre, big_jpeg_len: big.len(), metadata_len }
}

fn config(root: &Path, tmp: &Path) -> Config {
    Config {
        books_dir: root.to_owned(),
        db_path: tmp.join("lib.db"),
        thumbs_dir: tmp.join("thumbs"),
        thumbs: ThumbSizes { grid: (216, 324), hero: (360, 540) },
        exclude: vec![],
        volume: None,
    }
}

/// Waits until the background thread has nothing left; panics after `limit`.
fn wait_idle(lib: &Library, limit: std::time::Duration) {
    let t = Instant::now();
    while lib.indexing().is_some() {
        assert!(t.elapsed() < limit, "background indexing still busy after {limit:?}: {:?}", lib.indexing());
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Waits until the background listing is over (phase 2 may still run); panics after `limit`.
fn wait_listed(lib: &Library, limit: std::time::Duration) {
    let t = Instant::now();
    while lib.indexing().is_some_and(|i| i.listing.is_some()) {
        assert!(t.elapsed() < limit, "listing still busy after {limit:?}: {:?}", lib.indexing());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// `scan_background` returns at once with a zero report; this waits for the listing and
/// returns its real report.
fn list_bg(lib: &mut Library) -> ScanReport {
    let r = lib.scan_background().unwrap();
    assert_eq!(r, ScanReport::default());
    wait_listed(lib, std::time::Duration::from_secs(120));
    lib.take_report().expect("a finished listing has a report")
}

/// The card as an extra root (like the SD card on the device), the internal books folder empty.
fn card_config(tmp: &Path) -> (Config, PathBuf) {
    let internal = tmp.join("internal");
    std::fs::create_dir_all(&internal).unwrap();
    (config(&internal, tmp), tmp.join("sd"))
}

fn run(n: usize) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("sd");
    std::fs::create_dir_all(&root).unwrap();
    let t = Instant::now();
    let fx = fixture(&root, n);
    eprintln!(
        "n={n}: generation {:?} ({} books, {} in metadata.calibre, {} sidecars, metadata.calibre {} bytes, big jpeg {} bytes)",
        t.elapsed(), fx.books.len(), fx.in_calibre.len(), fx.with_sidecar.len(), fx.metadata_len, fx.big_jpeg_len
    );
    {
        let mut lib = Library::open(config(&root, tmp.path())).unwrap();
        let t = Instant::now();
        let r = lib.scan().unwrap();
        eprintln!("n={n}: full synchronous scan {:?} ({r:?})", t.elapsed());
        let t = Instant::now();
        let r = lib.scan().unwrap();
        eprintln!("n={n}: rescan {:?} ({r:?})", t.elapsed());
        let all = lib.all(Sort::Title).unwrap();
        eprintln!("n={n}: books {}, with cover_thumb {}", all.len(), all.iter().filter(|b| b.cover_thumb.is_some()).count());
    }
    let tmp2 = tempfile::tempdir().unwrap();
    let mut lib = Library::open(config(&root, tmp2.path())).unwrap();
    let t = Instant::now();
    lib.scan_background().unwrap();
    let ret = t.elapsed();
    let r = list_bg(&mut lib);
    let p1 = t.elapsed();
    let listed = lib.all(Sort::Title).unwrap().len();
    eprintln!("n={n}: scan_background returned {ret:?}, listing done {p1:?} ({r:?}), {listed} books listed, {:?}", lib.indexing());
    wait_idle(&lib, std::time::Duration::from_secs(600));
    eprintln!("n={n}: phase 2 done {:?} after the start", t.elapsed());
    drop(lib);
    // A new process (empty metadata.calibre cache), nothing changed.
    let mut lib = Library::open(config(&root, tmp2.path())).unwrap();
    let t = Instant::now();
    let r = list_bg(&mut lib);
    eprintln!("n={n}: restart rescan {:?} ({r:?}), indexing {:?}", t.elapsed(), lib.indexing());
}

#[test]
#[ignore]
fn bulk_timing() {
    run(300);
}

/// Phase 1 lists a 300-book card with a 9.5 MB metadata.calibre in well under the bound,
/// with Calibre's titles, without reading the books.
#[test]
fn phase1_lists_the_card_fast() {
    let tmp = tempfile::tempdir().unwrap();
    let (cfg, sd) = card_config(tmp.path());
    let fx = fixture(&sd, 300);
    let mut lib = Library::open(cfg).unwrap();
    lib.set_sources(vec![sd.clone()], vec![]);
    // Keep the background thread out of the measurement.
    lib.hold_background(std::time::Duration::from_secs(60));
    let t = Instant::now();
    lib.scan_background().unwrap();
    // Returns at once: the walk is on a background thread.
    assert!(t.elapsed() < std::time::Duration::from_millis(500), "scan_background blocked {:?}", t.elapsed());
    wait_listed(&lib, std::time::Duration::from_secs(120));
    let r = lib.take_report().unwrap();
    assert!(lib.take_report().is_none());
    assert_eq!(r.added, 300);
    let all = lib.all(Sort::Title).unwrap();
    assert_eq!(all.len(), 300);
    // Calibre's metadata is there at once, the rest under the file name.
    let first = all.iter().find(|b| b.path == fx.in_calibre[0]).unwrap();
    assert_eq!(first.title, "Title 0000");
    assert_eq!(first.authors, ["Author 000"]);
    assert!(all.iter().all(|b| b.cover_thumb.is_none()));
    assert_eq!(lib.indexing(), Some(Indexing { done: 0, total: 300, listing: None }));
}

/// Background indexing finishes; an eject keeps its results, a remount redoes nothing, and
/// an eject in the middle continues where it stopped.
#[test]
fn remount_does_not_reindex() {
    let tmp = tempfile::tempdir().unwrap();
    let (cfg, sd) = card_config(tmp.path());
    fixture(&sd, 30);
    // A book metadata.calibre does not list: its metadata is read in the background.
    let extra = sd.join("Loose/loose.epub");
    std::fs::create_dir_all(extra.parent().unwrap()).unwrap();
    write_epub(&extra, "Embedded Title", "Emb Author", &noisy_jpeg(60, 90, 3, 10));
    let mut lib = Library::open(cfg.clone()).unwrap();
    lib.set_sources(vec![sd.clone()], vec![]);
    list_bg(&mut lib);
    wait_idle(&lib, std::time::Duration::from_secs(310));
    let all = lib.all(Sort::Title).unwrap();
    assert_eq!(all.len(), 31);
    let cbz: Vec<&Book> = all.iter().filter(|b| b.format == Format::Cbz).collect();
    assert!(!cbz.is_empty() && cbz.iter().all(|b| b.cover_thumb.is_some()));
    let updated = lib.take_updated();
    assert_eq!(updated.len(), 31);
    let b = all.iter().find(|b| b.path == extra).unwrap();
    assert_eq!((b.title.as_str(), b.authors.clone()), ("Embedded Title", vec!["Emb Author".to_string()]));
    let thumb = cbz[0].cover_thumb.clone().unwrap();
    let thumb_time = std::fs::metadata(&thumb).unwrap().modified().unwrap();

    // Eject: hidden, kept.
    lib.set_sources(vec![], vec![sd.clone()]);
    let r = list_bg(&mut lib);
    assert_eq!((r.added, r.removed), (0, 0));
    assert!(lib.all(Sort::Title).unwrap().is_empty());
    // Remount: back at once, nothing to do.
    lib.set_sources(vec![sd.clone()], vec![]);
    assert_eq!(lib.all(Sort::Title).unwrap().len(), 31);
    let r = list_bg(&mut lib);
    assert_eq!((r.added, r.updated, r.removed, r.unchanged), (0, 0, 0, 31));
    assert_eq!(lib.indexing(), None);
    // Also after a restart (the metadata.calibre cache is empty then).
    drop(lib);
    let mut lib = Library::open(cfg.clone()).unwrap();
    lib.set_sources(vec![sd.clone()], vec![]);
    let r = list_bg(&mut lib);
    assert_eq!((r.added, r.updated, r.unchanged), (0, 0, 31));
    assert_eq!(lib.indexing(), None);
    assert_eq!(std::fs::metadata(&thumb).unwrap().modified().unwrap(), thumb_time);
    assert!(lib.take_updated().is_empty());

    // A second card: eject while indexing, the finished books stay finished.
    let tmp = tempfile::tempdir().unwrap();
    let (cfg, sd) = card_config(tmp.path());
    fixture(&sd, 30);
    let mut lib = Library::open(cfg.clone()).unwrap();
    lib.set_sources(vec![sd.clone()], vec![]);
    list_bg(&mut lib);
    let t = Instant::now();
    while lib.indexing().is_some_and(|i| i.done < 5) {
        assert!(t.elapsed() < std::time::Duration::from_secs(120));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    lib.set_sources(vec![], vec![sd.clone()]);
    list_bg(&mut lib);
    // Let a book in flight finish.
    wait_idle(&lib, std::time::Duration::from_secs(120));
    let done_before = lib.take_updated().len();
    assert!(done_before >= 5 && done_before < 30, "{done_before}");
    lib.set_sources(vec![sd.clone()], vec![]);
    list_bg(&mut lib);
    let left = lib.indexing().unwrap();
    assert_eq!(left.total, 30 - done_before);
    wait_idle(&lib, std::time::Duration::from_secs(300));
    assert_eq!(lib.take_updated().len(), 30 - done_before);
}
