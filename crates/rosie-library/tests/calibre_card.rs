//! Integration tests for reading a Calibre "send to device" card: `metadata.calibre`,
//! tolerant lpath matching, file-name guesses, KOReader sidecars, `metadata.db` libraries.
//! Everything here is synthetic.

use rosie_library::*;
use serde_json::{json, Value};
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
        thumbs: ThumbSizes { grid: (30, 45), hero: (60, 90) },
        exclude: vec![],
        volume: None,
    };
    Env { _tmp: tmp, books, cfg }
}

fn open(e: &Env) -> Library {
    Library::open(e.cfg.clone()).unwrap()
}

fn png(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    let img = image::RgbImage::from_pixel(w, h, image::Rgb(rgb));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// A comic archive with one png page; `n` makes its size and content differ from others.
fn cbz(path: &Path, n: u32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    z.start_file("001.png", SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).unwrap();
    z.write_all(&png(8 + n, 12, [n as u8, 90, 30])).unwrap();
    z.finish().unwrap();
}

/// A minimal epub; `uuid` goes in a calibre identifier like Calibre writes it.
fn epub(path: &Path, title: &str, authors: &[&str], uuid: Option<&str>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let defl = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    z.start_file("mimetype", stored).unwrap();
    z.write_all(b"application/epub+zip").unwrap();
    z.start_file("META-INF/container.xml", defl).unwrap();
    z.write_all(br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#).unwrap();
    let mut md = format!("<dc:title>{title}</dc:title><dc:language>en</dc:language>");
    for a in authors {
        md += &format!("<dc:creator>{a}</dc:creator>");
    }
    if let Some(u) = uuid {
        md += &format!(r#"<dc:identifier opf:scheme="calibre" id="calibre_id">{u}</dc:identifier>"#);
    }
    let opf = format!(
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="2.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:opf="http://www.idpf.org/2007/opf">{md}</metadata><manifest/></package>"#
    );
    z.start_file("OEBPS/content.opf", defl).unwrap();
    z.write_all(opf.as_bytes()).unwrap();
    z.finish().unwrap();
}

fn put(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn size(path: &Path) -> u64 {
    std::fs::metadata(path).unwrap().len()
}

/// A metadata.calibre entry as Calibre writes it: no thumbnail, author_sort null.
fn entry(lpath: &str, title: &str, authors: &[&str], file_size: u64) -> Value {
    json!({
        "lpath": lpath, "title": title, "authors": authors, "author_sort": null,
        "series": null, "series_index": null, "tags": [], "uuid": format!("uuid-{title}"),
        "size": file_size, "last_modified": "2024-03-01T10:00:00+00:00",
    })
}

/// Text fixtures are padded: the not-a-book filter drops tiny text files.
fn pad(s: &str) -> String {
    format!("{s}\n{}", " ".repeat(2500))
}

fn write_json(dir: &Path, name: &str, entries: &[Value]) {
    put(&dir.join(name), serde_json::to_string(entries).unwrap().as_bytes());
}

fn all(lib: &Library) -> Vec<Book> {
    lib.all(Sort::Title).unwrap()
}

fn by_title(lib: &Library, t: &str) -> Book {
    all(lib).into_iter().find(|b| b.title == t).unwrap_or_else(|| panic!("no book titled {t:?}"))
}

fn titles(v: &[Book]) -> Vec<String> {
    v.iter().map(|b| b.title.clone()).collect()
}

fn file_names(v: &[Book]) -> Vec<String> {
    let mut n: Vec<String> = v.iter().map(|b| b.path.file_name().unwrap().to_string_lossy().into_owned()).collect();
    n.sort();
    n
}

const KO_READING: &str = "-- synthetic\nreturn {\n    [\"percent_finished\"] = 0.42,\n    [\"summary\"] = {\n        [\"modified\"] = \"2024-05-02\",\n        [\"status\"] = \"reading\",\n    },\n}\n";
const KO_DAWN_MTIME: u64 = 1_714_700_000;
const KO_COMPLETE: &str = "return {\n    [\"percent_finished\"] = 1,\n    [\"summary\"] = { [\"modified\"] = \"2024-06-01\", [\"status\"] = \"complete\", },\n}\n";

/// A card as Calibre's send-to-device leaves it, plus the odds a real card has.
fn card(with_json: bool) -> Env {
    let mut e = env();
    let b = e.books.clone();
    let f = |p: &str| b.join(p);

    let dawn = f("Fantasy/Ann Lee/Moon Saga (1) - Dawn.cbz");
    let dusk = f("Fantasy/Ann Lee/Moon Saga (2) - Dusk.cbz");
    let inter = f("Fantasy/Ann Lee/Moon Saga (1.5) - Interlude.cbz");
    let noon = f("Fantasy/Bob Roe/Sun Tales (1) - Noon.epub");
    let eve = f("Fantasy/Bob Roe/Sun Tales (2) - Eve.epub");
    let lone = f("Lone Book.epub");
    cbz(&dawn, 1);
    cbz(&dusk, 2);
    cbz(&inter, 3);
    epub(&noon, "Embedded Noon", &["Embedded Author"], None);
    epub(&eve, "Embedded Eve", &["Embedded Author"], None);
    epub(&lone, "Embedded Lone", &[], None);
    // In no JSON entry: the learned Tag/Author layout must give the author.
    cbz(&f("Fantasy/Cy Poe/Unlisted (3) - Extra.cbz"), 4);
    for n in ["alpha", "beta", "gamma"] {
        put(&f(&format!("Notes/{n}.txt")), pad(&format!("some text of {n}")).as_bytes());
    }
    // Odds a card has.
    put(&f("disk.img"), b"image");
    put(&f("run.log"), b"log");
    put(&f("README"), b"readme");
    put(&f("Notes/script.lua"), b"print(1)");
    // Skipped places, one with its own Calibre files and a book.
    let ghost = |p: &str| cbz(&f(p), 9);
    ghost(".Trash-1000/Trashed (1) - Ghost.cbz");
    put(&f(".Trash-1000/metadata.calibre"), serde_json::to_string(&[entry("Trashed (1) - Ghost.cbz", "Ghost Title", &["Ghost"], size(&f(".Trash-1000/Trashed (1) - Ghost.cbz")))]).unwrap().as_bytes());
    put(&f(".Trash-1000/.metadata.calibre"), b"[]");
    ghost(".calibre/Hidden.cbz");
    ghost(".covers/Cover.cbz");
    ghost("System Volume Information/Sys.cbz");
    ghost("$RECYCLE.BIN/Bin.cbz");
    ghost("LOST.DIR/Lost.cbz");
    ghost("Excluded/Skipme.cbz");
    epub(&f("Fantasy/Ann Lee/Moon Saga (1) - Dawn.sdr/Inside.epub"), "Inside Sdr", &[], None);
    e.cfg.exclude = vec![f("Excluded")];

    // KOReader state.
    let sdr = |p: &Path| p.with_extension("sdr");
    put(&sdr(&dawn).join("metadata.cbz.lua"), KO_READING.as_bytes());
    // Rosie takes last_read from the sidecar's mtime (KOReader rewrites it on every save).
    let f = std::fs::OpenOptions::new().write(true).open(sdr(&dawn).join("metadata.cbz.lua")).unwrap();
    f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(KO_DAWN_MTIME)).unwrap();
    drop(f);
    put(&sdr(&dawn).join("metadata.cbz.lua.old"), KO_COMPLETE.as_bytes());
    put(&sdr(&dusk).join("metadata.cbz.lua"), KO_COMPLETE.as_bytes());
    put(&sdr(&noon).join("metadata.epub.lua"), b"return { [\"percent_finished\"] = ");

    if with_json {
        let mut ents = vec![
            entry("Fantasy/Ann Lee/Moon Saga (1) - Dawn.cbz", "Dawn of Moon", &["Ann Lee"], size(&dawn)),
            entry("Fantasy/Ann Lee/Moon Saga (2) - Dusk.cbz", "Dusk of Moon", &["Ann Lee"], size(&dusk)),
            entry("Fantasy/Ann Lee/Moon Saga (1.5) - Interlude.cbz", "Moon Interlude", &["Ann Lee"], size(&inter)),
            entry("Fantasy/Bob Roe/Sun Tales (1) - Noon.epub", "High Noon", &["Bob Roe", "Cy Poe"], size(&noon)),
            entry("Fantasy/Bob Roe/Sun Tales (2) - Eve.epub", "Quiet Evening", &["Bob Roe"], size(&eve)),
            entry("Lone Book.epub", "A Lone Title", &["Dee Fox"], size(&lone)),
            // Stale: the file is gone and nothing matches it.
            entry("Fantasy/Ann Lee/Gone (9) - Missing.cbz", "Missing Book", &["Ann Lee"], 123_456_789),
        ];
        ents[0]["series"] = json!("Moon Saga");
        ents[0]["series_index"] = json!(1);
        ents[0]["tags"] = json!(["Fantasy", "Epic"]);
        ents[0]["device_collections"] = json!(["Shelf A"]);
        ents[0]["user_categories"] = json!({"Favs": ["x"]});
        ents[0]["user_metadata"] = json!({"#collections": {"#value#": ["Night"]}});
        ents[1]["series"] = json!("Moon Saga");
        ents[1]["series_index"] = json!(2.0);
        ents[1]["tags"] = json!(["Fantasy"]);
        ents[2]["series"] = json!("Moon Saga");
        ents[2]["series_index"] = json!(1.5);
        ents[3]["series"] = json!("Sun Tales");
        ents[3]["series_index"] = json!("1");
        ents[4]["series"] = json!("Sun Tales");
        ents[4]["series_index"] = json!("2.0");
        ents[4]["tags"] = json!(["Fantasy"]);
        write_json(&e.books, "metadata.calibre", &ents);
    }
    e
}

fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut v = vec![];
    for ent in walk(dir) {
        v.push((ent.clone(), std::fs::read(&ent).unwrap()));
    }
    v.sort();
    v
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

#[test]
fn every_json_entry_matched_with_json_metadata() {
    let e = card(true);
    let mut lib = open(&e);
    let r = lib.scan().unwrap();
    assert_eq!((r.added, r.removed, r.failed), (10, 0, 0));
    let books = all(&lib);
    assert_eq!(books.len(), 10, "{:?}", titles(&books));
    let dawn = by_title(&lib, "Dawn of Moon");
    assert_eq!(dawn.authors, ["Ann Lee"]);
    assert_eq!(dawn.path, e.books.join("Fantasy/Ann Lee/Moon Saga (1) - Dawn.cbz"));
    let noon = by_title(&lib, "High Noon");
    assert_eq!(noon.authors, ["Bob Roe", "Cy Poe"]);
    assert_eq!(by_title(&lib, "A Lone Title").authors, ["Dee Fox"]);
    assert_eq!(by_title(&lib, "Quiet Evening").format, Format::Epub);
    // File-name or embedded titles did not win.
    for t in ["Dawn", "Embedded Noon", "Embedded Lone", "Missing Book", "Ghost Title"] {
        assert!(!titles(&books).contains(&t.to_string()), "{t}");
    }
}

#[test]
fn stale_entries_create_no_books_and_skipped_content_is_not_listed() {
    let e = card(true);
    let mut lib = open(&e);
    lib.scan().unwrap();
    let names = file_names(&all(&lib));
    for bad in ["Trashed (1) - Ghost.cbz", "Hidden.cbz", "Cover.cbz", "Sys.cbz", "Bin.cbz", "Lost.cbz", "Skipme.cbz", "Inside.epub"] {
        assert!(!names.contains(&bad.to_string()), "{bad} listed: {names:?}");
    }
    for ignored in ["disk.img", "run.log", "README", "script.lua"] {
        assert!(!names.contains(&ignored.to_string()), "{ignored}");
    }
    assert!(lib.search("Missing").unwrap().is_empty());
    assert!(lib.search("Ghost").unwrap().is_empty());
    assert_eq!(names.len(), 10);
}

#[test]
fn books_absent_from_json_get_heuristic_metadata() {
    let e = card(true);
    let mut lib = open(&e);
    lib.scan().unwrap();
    let x = by_title(&lib, "Extra");
    assert_eq!(x.series, Some(Series { name: "Unlisted".into(), index: Some(3.0) }));
    assert_eq!(x.authors, ["Cy Poe"], "learned Tag/Author layout");
    for (t, f) in [("alpha", "alpha.txt"), ("beta", "beta.txt"), ("gamma", "gamma.txt")] {
        let b = by_title(&lib, t);
        assert_eq!(b.format, Format::Txt);
        assert!(b.path.ends_with(f));
        // The learned layout is for books at its depth: a shallow folder is not an author.
        assert!(b.authors.is_empty(), "{:?}", b.authors);
    }
}

#[test]
fn series_ordered_by_index_including_fractions() {
    let e = card(true);
    let mut lib = open(&e);
    lib.scan().unwrap();
    let s = lib.series().unwrap();
    let names: Vec<_> = s.iter().map(|g| (g.name.as_str(), g.count)).collect();
    assert!(names.contains(&("Moon Saga", 3)), "{names:?}");
    assert!(names.contains(&("Sun Tales", 2)), "{names:?}");
    assert_eq!(titles(&lib.by_series("Moon Saga").unwrap()), ["Dawn of Moon", "Moon Interlude", "Dusk of Moon"]);
    assert_eq!(titles(&lib.by_series("Sun Tales").unwrap()), ["High Noon", "Quiet Evening"]);
    let inter = by_title(&lib, "Moon Interlude");
    assert_eq!(inter.series.unwrap().index, Some(1.5));
    // Index given as a string.
    assert_eq!(by_title(&lib, "Quiet Evening").series.unwrap().index, Some(2.0));
}

#[test]
fn collections_from_tags_device_collections_user_categories_and_custom_column() {
    let e = card(true);
    let mut lib = open(&e);
    lib.scan().unwrap();
    let tags = lib.tags().unwrap();
    let count = |n: &str| tags.iter().find(|g| g.name == n).map(|g| g.count);
    assert_eq!(count("Fantasy"), Some(3), "{tags:?}");
    for n in ["Epic", "Shelf A", "Favs", "Night"] {
        assert_eq!(count(n), Some(1), "{n}: {tags:?}");
    }
    for n in ["Epic", "Shelf A", "Favs", "Night"] {
        assert_eq!(titles(&lib.by_tag(n).unwrap()), ["Dawn of Moon"], "{n}");
    }
    assert_eq!(titles(&lib.by_tag("Fantasy").unwrap()), ["Dawn of Moon", "Dusk of Moon", "Quiet Evening"]);
    let d = by_title(&lib, "Dawn of Moon");
    for n in ["Fantasy", "Epic", "Shelf A", "Favs", "Night"] {
        assert!(d.tags.contains(&n.to_string()), "{n}: {:?}", d.tags);
    }
}

#[test]
fn koreader_seeds_unopened_books_only() {
    let e = card(true);
    let mut lib = open(&e);
    lib.scan().unwrap();
    let dawn = by_title(&lib, "Dawn of Moon");
    assert_eq!(dawn.status, Status::Reading);
    assert!((dawn.progress - 0.42).abs() < 1e-4, "{}", dawn.progress);
    assert_eq!(dawn.last_read, Some(KO_DAWN_MTIME as i64));
    let dusk = by_title(&lib, "Dusk of Moon");
    assert_eq!(dusk.status, Status::Finished);
    assert!(dusk.last_read.is_some_and(|t| t > 1_700_000_000));
    // Garbage lua: ignored, not a crash.
    let noon = by_title(&lib, "High Noon");
    assert_eq!((noon.status, noon.last_read, noon.progress), (Status::New, None, 0.0));
    // No sidecar at all.
    assert_eq!(by_title(&lib, "Moon Interlude").status, Status::New);
}

#[test]
fn koreader_never_overwrites_rosie_progress_and_is_never_written() {
    let e = env();
    let book = e.books.join("Tag/Writer/Story.cbz");
    cbz(&book, 1);
    let mut lib = open(&e);
    lib.scan().unwrap();
    let id = all(&lib)[0].id;
    lib.set_progress(id, 0.1, "loc-1").unwrap();
    // KOReader state appears afterwards.
    let sdr = e.books.join("Tag/Writer/Story.sdr");
    put(&sdr.join("metadata.cbz.lua"), KO_COMPLETE.as_bytes());
    let before = snapshot(&sdr);
    // Force a rescan of the book too.
    let f = std::fs::OpenOptions::new().write(true).open(&book).unwrap();
    f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(100)).unwrap();
    drop(f);
    lib.scan().unwrap();
    let b = lib.book(id).unwrap();
    assert!((b.progress - 0.1).abs() < 1e-4, "{}", b.progress);
    assert_eq!(b.status, Status::Reading);
    assert_eq!(lib.location(id).unwrap().as_deref(), Some("loc-1"));
    assert_eq!(snapshot(&sdr), before);
}

#[test]
fn sdr_files_untouched_and_nothing_new_next_to_them() {
    let e = card(true);
    let before = snapshot(&e.books);
    let mut lib = open(&e);
    lib.scan().unwrap();
    lib.scan().unwrap();
    assert_eq!(snapshot(&e.books), before, "scans must not write anything on the card");
}

#[test]
fn second_scan_unchanged_and_does_not_reseed() {
    let e = card(true);
    let mut lib = open(&e);
    lib.scan().unwrap();
    let dawn = by_title(&lib, "Dawn of Moon");
    lib.set_progress(dawn.id, 0.7, "mine").unwrap();
    let before = by_title(&lib, "Dawn of Moon");
    let r = lib.scan().unwrap();
    assert_eq!((r.added, r.updated, r.removed, r.unchanged, r.failed), (0, 0, 0, 10, 0));
    let after = by_title(&lib, "Dawn of Moon");
    assert!((after.progress - 0.7).abs() < 1e-4, "{}", after.progress);
    assert_eq!(after.last_read, before.last_read);
    // A reopened library behaves the same.
    drop(lib);
    let mut lib = open(&e);
    let r = lib.scan().unwrap();
    assert_eq!((r.added, r.updated, r.removed, r.unchanged), (0, 0, 0, 10));
    assert!((by_title(&lib, "Dawn of Moon").progress - 0.7).abs() < 1e-4);
}

#[test]
fn no_metadata_calibre_still_lists_all_books() {
    let e = card(false);
    let mut lib = open(&e);
    let r = lib.scan().unwrap();
    assert_eq!((r.added, r.failed), (10, 0));
    let books = all(&lib);
    assert_eq!(books.len(), 10);
    let dawn = books.iter().find(|b| b.path.ends_with("Moon Saga (1) - Dawn.cbz")).unwrap();
    assert_eq!(dawn.title, "Dawn");
    assert_eq!(dawn.series, Some(Series { name: "Moon Saga".into(), index: Some(1.0) }));
    let inter = books.iter().find(|b| b.path.ends_with("Moon Saga (1.5) - Interlude.cbz")).unwrap();
    assert_eq!(inter.series.as_ref().unwrap().index, Some(1.5));
}

#[test]
fn lpath_differing_in_case_matches() {
    let e = env();
    let p = e.books.join("Tag/Writer/Some Book.cbz");
    cbz(&p, 1);
    write_json(&e.books, "metadata.calibre", &[entry("tag/WRITER/some book.CBZ", "Json Title", &["Json Author"], size(&p))]);
    let mut lib = open(&e);
    lib.scan().unwrap();
    let b = all(&lib);
    assert_eq!(titles(&b), ["Json Title"]);
    assert_eq!(b[0].authors, ["Json Author"]);
}

#[test]
fn lpath_nfd_matches_nfc_file_name() {
    let e = env();
    let p = e.books.join("Tag/Caf\u{e9}/Cr\u{e9}me Book.cbz");
    cbz(&p, 1);
    write_json(&e.books, "metadata.calibre", &[entry("Tag/Cafe\u{301}/Cre\u{301}me Book.cbz", "Json Title", &["Json Author"], 1)]);
    let mut lib = open(&e);
    lib.scan().unwrap();
    assert_eq!(titles(&all(&lib)), ["Json Title"]);
}

#[test]
fn lpath_with_backslashes_matches() {
    let e = env();
    let p = e.books.join("Tag/Writer/Some Book.cbz");
    cbz(&p, 1);
    write_json(&e.books, "metadata.calibre", &[entry("Tag\\Writer\\Some Book.cbz", "Json Title", &["Json Author"], size(&p))]);
    let mut lib = open(&e);
    lib.scan().unwrap();
    assert_eq!(titles(&all(&lib)), ["Json Title"]);
}

#[test]
fn stale_entry_matched_by_size_to_renamed_file() {
    let e = env();
    let renamed = e.books.join("Tag/Writer/New Name.cbz");
    cbz(&renamed, 1);
    cbz(&e.books.join("Tag/Writer/Other.cbz"), 5);
    write_json(&e.books, "metadata.calibre", &[entry("Tag/Writer/Old Name.cbz", "Json Title", &["Json Author"], size(&renamed))]);
    let mut lib = open(&e);
    lib.scan().unwrap();
    let b = all(&lib);
    assert_eq!(b.len(), 2);
    let j = by_title(&lib, "Json Title");
    assert!(j.path.ends_with("New Name.cbz"));
    assert_eq!(j.authors, ["Json Author"]);
}

#[test]
fn stale_entry_matched_by_name_to_moved_file() {
    let e = env();
    let moved = e.books.join("New Place/Same Name.cbz");
    cbz(&moved, 1);
    cbz(&e.books.join("New Place/Other.cbz"), 5);
    write_json(&e.books, "metadata.calibre", &[entry("Old Place/Same Name.cbz", "Json Title", &["Json Author"], 1)]);
    let mut lib = open(&e);
    lib.scan().unwrap();
    assert_eq!(all(&lib).len(), 2);
    assert!(by_title(&lib, "Json Title").path.ends_with("New Place/Same Name.cbz"));
}

#[test]
fn stale_entry_matched_by_uuid_in_epub_opf() {
    let e = env();
    let p = e.books.join("Else/qqq.epub");
    epub(&p, "Embedded Title", &["Embedded Author"], Some("3f2b8c1e-5d4a-4b7e-9a10-0c6d2e8f7a41"));
    epub(&e.books.join("Else/other.epub"), "Other Book", &["Someone"], Some("9a1c0e77-2b3d-4c5e-8f60-1a2b3c4d5e6f"));
    let mut ent = entry("Gone/zzz.epub", "Json Title", &["Json Author"], 1);
    ent["uuid"] = json!("3f2b8c1e-5d4a-4b7e-9a10-0c6d2e8f7a41");
    write_json(&e.books, "metadata.calibre", &[ent]);
    let mut lib = open(&e);
    lib.scan().unwrap();
    assert_eq!(all(&lib).len(), 2);
    let b = by_title(&lib, "Json Title");
    assert!(b.path.ends_with("qqq.epub"));
    assert_eq!(b.authors, ["Json Author"]);
    assert_eq!(by_title(&lib, "Other Book").authors, ["Someone"]);
}

#[test]
fn stale_entry_matched_by_title_and_first_author() {
    let e = env();
    epub(&e.books.join("Else/qqq.epub"), "The Shared Title", &["Pat Quill"], None);
    epub(&e.books.join("Else/other.epub"), "Other Book", &["Someone"], None);
    let mut ent = entry("Gone/zzz.epub", "The Shared Title", &["Pat Quill"], 1);
    ent["tags"] = json!(["FromJson"]);
    write_json(&e.books, "metadata.calibre", &[ent]);
    let mut lib = open(&e);
    lib.scan().unwrap();
    assert_eq!(all(&lib).len(), 2);
    assert_eq!(titles(&lib.by_tag("FromJson").unwrap()), ["The Shared Title"]);
}

#[test]
fn metadata_calibre_in_a_folder_below_the_root() {
    let e = env();
    let p = e.books.join("Device/Tag/Writer/Some Book.cbz");
    cbz(&p, 1);
    write_json(&e.books.join("Device"), "metadata.calibre", &[entry("Tag/Writer/Some Book.cbz", "Json Title", &["Json Author"], size(&p))]);
    let mut lib = open(&e);
    lib.scan().unwrap();
    assert_eq!(titles(&all(&lib)), ["Json Title"]);
}

#[test]
fn folders_top_and_nested() {
    let e = card(true);
    let mut lib = open(&e);
    lib.scan().unwrap();
    let top = lib.folder(None).unwrap();
    let names: Vec<(&str, usize)> = top.folders.iter().map(|f| (f.name.as_str(), f.count)).collect();
    assert_eq!(names, [("Fantasy", 6), ("Notes", 3)], "{names:?}");
    assert_eq!(titles(&top.books), ["A Lone Title"]);
    let fantasy = lib.folder(Some(&top.folders[0].path)).unwrap();
    let sub: Vec<(&str, usize)> = fantasy.folders.iter().map(|f| (f.name.as_str(), f.count)).collect();
    assert_eq!(sub, [("Ann Lee", 3), ("Bob Roe", 2), ("Cy Poe", 1)]);
    assert!(fantasy.books.is_empty());
    let ann = lib.folder(Some(&fantasy.folders[0].path)).unwrap();
    assert!(ann.folders.is_empty(), "the .sdr folder is not a folder of books");
    assert_eq!(ann.books.len(), 3);
    let notes = lib.folder(Some(&top.folders[1].path)).unwrap();
    assert_eq!(titles(&notes.books), ["alpha", "beta", "gamma"]);
}

#[test]
fn metadata_db_library_with_two_formats_of_one_book() {
    let e = env();
    let dir = e.books.join("Lib");
    let rel = "Ann Lee/Moon Garden (1)";
    epub(&dir.join(rel).join("Moon Garden - Ann Lee.epub"), "Embedded", &[], None);
    put(&dir.join(rel).join("Moon Garden - Ann Lee.txt"), pad("plain text version").as_bytes());
    put(&dir.join(rel).join("cover.jpg"), b"not really");
    let c = rusqlite::Connection::open(dir.join("metadata.db")).unwrap();
    c.execute_batch(
        "CREATE TABLE books (id INTEGER PRIMARY KEY, title TEXT, sort TEXT, timestamp TEXT, pubdate TEXT,
            series_index REAL DEFAULT 1.0, path TEXT, uuid TEXT);
         CREATE TABLE authors (id INTEGER PRIMARY KEY, name TEXT, sort TEXT);
         CREATE TABLE books_authors_link (id INTEGER PRIMARY KEY, book INTEGER, author INTEGER);
         CREATE TABLE data (id INTEGER PRIMARY KEY, book INTEGER, format TEXT, uncompressed_size INTEGER, name TEXT);
         CREATE TABLE series (id INTEGER PRIMARY KEY, name TEXT);
         CREATE TABLE books_series_link (id INTEGER PRIMARY KEY, book INTEGER, series INTEGER);
         INSERT INTO books VALUES (1,'Db Garden','Db Garden',NULL,NULL,2.0,'Ann Lee/Moon Garden (1)','u-1');
         INSERT INTO authors VALUES (1,'Ann Lee','Lee, Ann');
         INSERT INTO books_authors_link VALUES (1,1,1);
         INSERT INTO series VALUES (1,'Garden Series');
         INSERT INTO books_series_link VALUES (1,1,1);
         INSERT INTO data VALUES (1,1,'EPUB',100,'Moon Garden - Ann Lee'),(2,1,'TXT',100,'Moon Garden - Ann Lee');",
    )
    .unwrap();
    drop(c);
    let before = walk(&dir).len();
    let mut lib = open(&e);
    lib.scan().unwrap();
    let b = all(&lib);
    assert_eq!(b.len(), 2, "{:?}", titles(&b));
    for x in &b {
        assert_eq!(x.title, "Db Garden");
        assert_eq!(x.authors, ["Ann Lee"]);
        assert_eq!(x.series, Some(Series { name: "Garden Series".into(), index: Some(2.0) }));
    }
    assert_eq!(file_names(&b), ["Moon Garden - Ann Lee.epub", "Moon Garden - Ann Lee.txt"]);
    assert_eq!(lib.series().unwrap().len(), 1);
    assert_eq!(walk(&dir).len(), before, "nothing written next to metadata.db");
}
