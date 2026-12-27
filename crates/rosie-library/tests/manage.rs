//! The background listing (progressive, cancellable), the not-a-book filter, hide/show
//! and delete.

use rosie_library::*;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

struct Env {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    cfg: Config,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("books");
    std::fs::create_dir_all(&root).unwrap();
    let cfg = Config {
        books_dir: root.clone(),
        db_path: tmp.path().join("data/lib.db"),
        thumbs_dir: tmp.path().join("data/thumbs"),
        thumbs: ThumbSizes { grid: (30, 45), hero: (60, 90) },
        exclude: vec![],
        volume: None,
    };
    Env { _tmp: tmp, root, cfg }
}

/// A file of `n` bytes (not a parseable book: it is listed under its file name).
fn put(path: &Path, n: usize) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, vec![b'x'; n]).unwrap();
}

fn wait(what: &str, mut cond: impl FnMut() -> bool) {
    let t = Instant::now();
    while !cond() {
        assert!(t.elapsed() < Duration::from_secs(60), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn wait_listed(lib: &Library) {
    wait("the listing", || lib.indexing().is_none_or(|i| i.listing.is_none()));
}

fn list_bg(lib: &mut Library) -> ScanReport {
    assert_eq!(lib.scan_background().unwrap(), ScanReport::default());
    wait_listed(lib);
    lib.take_report().expect("report")
}

fn names(v: &[Book]) -> Vec<String> {
    let mut n: Vec<String> = v.iter().map(|b| b.path.file_name().unwrap().to_string_lossy().into_owned()).collect();
    n.sort();
    n
}

fn id_of(lib: &Library, file: &str) -> BookId {
    let all = lib.all(Sort::Title).unwrap();
    let hid: Vec<Book> = lib.hidden().unwrap().into_iter().map(|(b, _)| b).collect();
    all.into_iter().chain(hid).find(|b| b.path.file_name().unwrap() == file).unwrap_or_else(|| panic!("no {file}")).id
}

// ------------------------------------------------------------------ progressive listing

/// 450 books in 9 folders. With the gate closed the walk stops after its first batch (200
/// books): those are in the library while the listing is still running, the UI can read
/// and write meanwhile, and nothing is forgotten until the walk ends.
#[test]
fn books_appear_while_the_walk_goes() {
    let e = env();
    for d in 0..9 {
        for i in 0..50 {
            put(&e.root.join(format!("Dir {d}/Book {d}-{i:02}.epub")), 5000);
        }
    }
    let mut lib = Library::open(e.cfg.clone()).unwrap();
    test_gate(&e.root, true);
    let t = Instant::now();
    assert_eq!(lib.scan_background().unwrap(), ScanReport::default());
    assert!(t.elapsed() < Duration::from_millis(500));
    wait("the first batch", || lib.take_changed());
    let ix = lib.indexing().unwrap();
    assert!(ix.listing.is_some_and(|n| n >= 200), "{ix:?}");
    let first = lib.all(Sort::Title).unwrap();
    assert_eq!(first.len(), 200);
    // Phase 2 waits for the end of the listing.
    assert_eq!(ix.done, 0);
    // The UI writes while the walk is paused (and while it is not: transactions are short).
    let t = Instant::now();
    lib.set_progress(first[0].id, 0.5, "loc").unwrap();
    assert!(t.elapsed() < Duration::from_secs(2));
    assert!(lib.take_report().is_none());
    test_gate(&e.root, false);
    wait_listed(&lib);
    let r = lib.take_report().unwrap();
    assert_eq!(r.added + r.unchanged, 450);
    assert_eq!(lib.all(Sort::Title).unwrap().len(), 450);
    assert!(lib.take_changed());
    assert!(!lib.take_changed());
    // The progress written meanwhile survived the rest of the listing.
    assert_eq!(lib.book(first[0].id).unwrap().progress, 0.5);
    // A second scan of the same card changes nothing and says so.
    let r = list_bg(&mut lib);
    assert_eq!((r.added, r.updated, r.removed, r.unchanged), (0, 0, 0, 450));
    assert!(!lib.take_changed());
}

/// A walk cut short (card ejected, another scan, drop) never forgets books.
#[test]
fn cancelled_walk_forgets_nothing() {
    let e = env();
    for d in 0..9 {
        for i in 0..50 {
            put(&e.root.join(format!("Dir {d}/Book {d}-{i:02}.epub")), 5000);
        }
    }
    let mut lib = Library::open(e.cfg.clone()).unwrap();
    lib.scan().unwrap();
    assert_eq!(lib.all(Sort::Title).unwrap().len(), 450);
    for i in 0..10 {
        std::fs::remove_file(e.root.join(format!("Dir 0/Book 0-{i:02}.epub"))).unwrap();
    }
    // set_sources during the listing.
    test_gate(&e.root, true);
    lib.scan_background().unwrap();
    wait("a batch", || lib.indexing().unwrap().listing.is_some_and(|n| n >= 200));
    let t = Instant::now();
    lib.set_sources(vec![], vec![]);
    assert!(t.elapsed() < Duration::from_secs(5));
    assert_eq!(lib.indexing(), None);
    assert!(lib.take_report().is_none());
    assert_eq!(lib.all(Sort::Title).unwrap().len(), 450);
    // A second scan_background while one runs restarts it.
    lib.scan_background().unwrap();
    wait("a batch", || lib.indexing().unwrap().listing.is_some_and(|n| n >= 200));
    lib.scan_background().unwrap();
    assert_eq!(lib.all(Sort::Title).unwrap().len(), 450);
    test_gate(&e.root, false);
    wait_listed(&lib);
    let r = lib.take_report().unwrap();
    assert_eq!((r.removed, r.unchanged), (10, 440));
    assert!(lib.take_report().is_none());
    assert_eq!(lib.all(Sort::Title).unwrap().len(), 440);
    // Drop during the listing (USB drive mode right after): returns, the database is sound.
    for i in 10..20 {
        std::fs::remove_file(e.root.join(format!("Dir 0/Book 0-{i:02}.epub"))).unwrap();
    }
    test_gate(&e.root, true);
    lib.scan_background().unwrap();
    wait("a batch", || lib.indexing().unwrap().listing.is_some_and(|n| n >= 200));
    let t = Instant::now();
    drop(lib);
    assert!(t.elapsed() < Duration::from_secs(5));
    test_gate(&e.root, false);
    let lib = Library::open(e.cfg.clone()).unwrap();
    assert_eq!(lib.all(Sort::Title).unwrap().len(), 440);
}

/// A fresh card the walk cancelled keeps the books it had listed; the next listing finishes it.
#[test]
fn cancelled_fresh_listing_keeps_its_batches() {
    let e = env();
    for d in 0..6 {
        for i in 0..50 {
            put(&e.root.join(format!("D{d}/B{d}-{i:02}.epub")), 3000);
        }
    }
    let mut lib = Library::open(e.cfg.clone()).unwrap();
    test_gate(&e.root, true);
    lib.scan_background().unwrap();
    wait("a batch", || lib.take_changed());
    lib.set_sources(vec![], vec![]);
    test_gate(&e.root, false);
    let n = lib.all(Sort::Title).unwrap().len();
    assert_eq!(n, 200);
    let r = list_bg(&mut lib);
    assert_eq!(r.added + r.unchanged, 300);
    assert_eq!(lib.all(Sort::Title).unwrap().len(), 300);
}

// ------------------------------------------------------------------------------ filter

fn junk_card(e: &Env) {
    let r = &e.root;
    put(&r.join("Books/Real Book.epub"), 4000);
    put(&r.join("Books/Story.txt"), 20_000);
    put(&r.join("Books/License to Kill.txt"), 90_000);
    put(&r.join("Download/Manual.pdf"), 400_000);
    put(&r.join("Software/tool/README.txt"), 5000);
    put(&r.join("Software/tool/LICENSE.txt"), 9000);
    put(&r.join("DCIM/notes.txt"), 300_000);
    put(&r.join("Music/Artist/booklet.pdf"), 500_000);
    put(&r.join("Notes/log.txt"), 100);
    // Folders never entered, even for a format that is always a book.
    put(&r.join("Android/data/com.app/hidden.epub"), 4000);
    put(&r.join("Android/obb/x.epub"), 4000);
    put(&r.join("LOST.DIR/y.epub"), 4000);
    put(&r.join("System Volume Information/z.epub"), 4000);
    put(&r.join("proj/node_modules/pkg/doc.txt"), 4000);
    // Android/media is entered.
    put(&r.join("Android/media/Comic.cbz"), 4000);
}

#[test]
fn filter_drops_non_books_but_keeps_them_recoverable() {
    let e = env();
    junk_card(&e);
    let mut lib = Library::open(e.cfg.clone()).unwrap();
    let r = lib.scan().unwrap();
    let all = lib.all(Sort::Title).unwrap();
    assert_eq!(
        names(&all),
        ["Comic.cbz", "License to Kill.txt", "Manual.pdf", "Real Book.epub", "Story.txt"],
    );
    assert_eq!(r.added, 5);
    let filtered: Vec<(String, HiddenWhy)> =
        lib.hidden().unwrap().into_iter().map(|(b, w)| (b.path.strip_prefix(&e.root).unwrap().to_string_lossy().into_owned(), w)).collect();
    assert_eq!(
        filtered,
        [
            ("DCIM/notes.txt".to_string(), HiddenWhy::Filtered),
            ("Music/Artist/booklet.pdf".to_string(), HiddenWhy::Filtered),
            ("Notes/log.txt".to_string(), HiddenWhy::Filtered),
            ("Software/tool/LICENSE.txt".to_string(), HiddenWhy::Filtered),
            ("Software/tool/README.txt".to_string(), HiddenWhy::Filtered),
        ]
    );
    // Filtered books are not in any view.
    assert!(lib.search("readme").unwrap().is_empty());
    let top = lib.folder(None).unwrap();
    assert!(top.folders.iter().all(|f| f.name != "Software" && f.name != "DCIM" && f.name != "Music"), "{:?}", top.folders);
    // Show one: it stays shown through rescans and a restart, and gets its phase-2 work.
    let id = id_of(&lib, "README.txt");
    lib.set_hidden(id, false).unwrap();
    assert!(names(&lib.all(Sort::Title).unwrap()).contains(&"README.txt".to_string()));
    assert!(lib.take_changed());
    lib.scan().unwrap();
    assert!(names(&lib.all(Sort::Title).unwrap()).contains(&"README.txt".to_string()));
    drop(lib);
    let mut lib = Library::open(e.cfg.clone()).unwrap();
    assert!(names(&lib.all(Sort::Title).unwrap()).contains(&"README.txt".to_string()));
    let r = list_bg(&mut lib);
    assert_eq!((r.added, r.removed), (0, 0));
    assert!(names(&lib.all(Sort::Title).unwrap()).contains(&"README.txt".to_string()));
    // Hiding it again by hand lists it as hidden by the user, first.
    lib.set_hidden(id, true).unwrap();
    let h = lib.hidden().unwrap();
    assert_eq!((h[0].0.id, h[0].1), (id, HiddenWhy::User));
    assert_eq!(h.len(), 5);
}

/// Filtered books get no phase-2 work until shown.
#[test]
fn filtered_books_are_not_indexed_until_shown() {
    let e = env();
    // A real cover so that "indexed" is visible: a Calibre-style cover next to each file.
    let jpg = {
        let img = image::RgbImage::from_pixel(40, 60, image::Rgb([200, 30, 30]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
        out.into_inner()
    };
    put(&e.root.join("Kept/Tale.txt"), 20_000);
    std::fs::write(e.root.join("Kept/Tale.jpg"), &jpg).unwrap();
    put(&e.root.join("Software/README.txt"), 5000);
    std::fs::write(e.root.join("Software/README.jpg"), &jpg).unwrap();
    let mut lib = Library::open(e.cfg.clone()).unwrap();
    list_bg(&mut lib);
    wait("indexing", || lib.indexing().is_none());
    assert!(lib.book(id_of(&lib, "Tale.txt")).unwrap().cover_thumb.is_some());
    let id = id_of(&lib, "README.txt");
    assert!(lib.book(id).unwrap().cover_thumb.is_none());
    lib.set_hidden(id, false).unwrap();
    wait("indexing", || lib.book(id).unwrap().cover_thumb.is_some());
}

/// Existing databases (before the filter) are judged at the next scan.
#[test]
fn a_changed_file_is_judged_again() {
    let e = env();
    put(&e.root.join("Download/note.txt"), 300);
    let mut lib = Library::open(e.cfg.clone()).unwrap();
    lib.scan().unwrap();
    assert!(lib.all(Sort::Title).unwrap().is_empty());
    put(&e.root.join("Download/note.txt"), 60_000);
    let r = lib.scan().unwrap();
    assert_eq!(r.updated, 1);
    assert_eq!(names(&lib.all(Sort::Title).unwrap()), ["note.txt"]);
    assert!(lib.hidden().unwrap().is_empty());
}

// --------------------------------------------------------------------------- hide / show

#[test]
fn hide_and_show_survive_rescans_and_restarts() {
    let e = env();
    put(&e.root.join("Ann/One.epub"), 4000);
    put(&e.root.join("Ann/Two.epub"), 4000);
    put(&e.root.join("Bob/Three.epub"), 4000);
    let mut lib = Library::open(e.cfg.clone()).unwrap();
    lib.scan().unwrap();
    let (one, two) = (id_of(&lib, "One.epub"), id_of(&lib, "Two.epub"));
    lib.set_progress(one, 0.3, "x").unwrap();
    assert_eq!(lib.continue_reading(10).unwrap().len(), 1);
    lib.take_changed();
    lib.set_hidden(one, true).unwrap();
    std::thread::sleep(Duration::from_millis(3));
    lib.set_hidden(two, true).unwrap();
    assert!(lib.take_changed());
    assert_eq!(names(&lib.all(Sort::Title).unwrap()), ["Three.epub"]);
    assert!(lib.continue_reading(10).unwrap().is_empty());
    assert_eq!(lib.recently_added(10).unwrap().len(), 1);
    assert!(lib.search("one").unwrap().is_empty());
    assert!(lib.by_author("Ann").unwrap().is_empty());
    assert_eq!(lib.folder(Some(&e.root.join("Ann"))).unwrap().books.len(), 0);
    // book(id) still answers; the hidden list: most recently hidden first.
    assert_eq!(lib.book(one).unwrap().progress, 0.3);
    let h = lib.hidden().unwrap();
    assert_eq!(h.iter().map(|(b, w)| (b.id, *w)).collect::<Vec<_>>(), [(two, HiddenWhy::User), (one, HiddenWhy::User)]);
    // Rescan, a changed file on the same path, a restart.
    lib.scan().unwrap();
    put(&e.root.join("Ann/One.epub"), 4321);
    let r = lib.scan().unwrap();
    assert_eq!(r.updated, 1);
    assert_eq!(names(&lib.all(Sort::Title).unwrap()), ["Three.epub"]);
    drop(lib);
    let mut lib = Library::open(e.cfg.clone()).unwrap();
    assert_eq!(names(&lib.all(Sort::Title).unwrap()), ["Three.epub"]);
    let r = list_bg(&mut lib);
    assert_eq!((r.updated, r.removed), (0, 0));
    assert_eq!(names(&lib.all(Sort::Title).unwrap()), ["Three.epub"]);
    lib.set_hidden(one, false).unwrap();
    assert_eq!(names(&lib.all(Sort::Title).unwrap()), ["One.epub", "Three.epub"]);
    assert_eq!(lib.hidden().unwrap().len(), 1);
    assert!(matches!(lib.set_hidden(BookId(9999), true), Err(Error::NotFound(_))));
}

// ------------------------------------------------------------------------------- delete

fn calibre_like(e: &Env) -> (PathBuf, PathBuf) {
    // Author/Title/Title - Author.epub with the book's own cover.jpg and metadata.opf.
    let d = e.root.join("Ann Lee/Moon Garden");
    put(&d.join("Moon Garden - Ann Lee.epub"), 6000);
    put(&d.join("cover.jpg"), 300);
    put(&d.join("metadata.opf"), 300);
    put(&d.join("Moon Garden - Ann Lee.jpg"), 300);
    put(&d.join("Moon Garden - Ann Lee.sdr/metadata.epub.lua"), 100);
    let other = e.root.join("Other/Keep Me.epub");
    put(&other, 6000);
    (d, other)
}

#[test]
fn delete_removes_file_sidecars_folders_and_row() {
    let e = env();
    let (d, other) = calibre_like(&e);
    let mut lib = Library::open(e.cfg.clone()).unwrap();
    lib.scan().unwrap();
    let id = id_of(&lib, "Moon Garden - Ann Lee.epub");
    let thumb = lib.book(id).unwrap().cover_thumb;
    lib.take_changed();
    lib.delete(id).unwrap();
    assert!(lib.take_changed());
    assert!(!d.exists(), "folder with its cover, opf and sdr is gone");
    assert!(!e.root.join("Ann Lee").exists(), "emptied parent too");
    assert!(e.root.exists());
    assert!(other.exists());
    if let Some(t) = thumb {
        assert!(!t.exists());
    }
    assert!(matches!(lib.book(id), Err(Error::NotFound(_))));
    assert_eq!(names(&lib.all(Sort::Title).unwrap()), ["Keep Me.epub"]);
    // It does not come back.
    let r = lib.scan().unwrap();
    assert_eq!((r.added, r.removed), (0, 0));
    assert_eq!(names(&lib.all(Sort::Title).unwrap()), ["Keep Me.epub"]);
    // Deleting the last book of a root leaves the root.
    let id = id_of(&lib, "Keep Me.epub");
    lib.delete(id).unwrap();
    assert!(e.root.exists() && !e.root.join("Other").exists());
}

#[test]
fn delete_keeps_what_other_books_need() {
    let e = env();
    let d = e.root.join("Ann/Shared");
    put(&d.join("Tale.epub"), 6000);
    put(&d.join("Tale.mobi"), 6000);
    put(&d.join("Tale.jpg"), 300);
    put(&d.join("Second.epub"), 6000);
    put(&d.join("cover.jpg"), 300);
    put(&d.join("metadata.opf"), 300);
    let mut lib = Library::open(e.cfg.clone()).unwrap();
    lib.scan().unwrap();
    lib.delete(id_of(&lib, "Tale.epub")).unwrap();
    assert!(d.join("Tale.jpg").exists(), "another format of Tale is left");
    assert!(d.join("cover.jpg").exists() && d.join("metadata.opf").exists(), "another book is in the folder");
    lib.delete(id_of(&lib, "Tale.mobi")).unwrap();
    assert!(!d.join("Tale.jpg").exists());
    assert!(d.join("cover.jpg").exists());
    lib.delete(id_of(&lib, "Second.epub")).unwrap();
    assert!(!e.root.join("Ann").exists());
}

#[test]
fn delete_missing_file_succeeds_and_readonly_fails_without_changes() {
    let e = env();
    put(&e.root.join("A/gone.epub"), 6000);
    put(&e.root.join("B/stuck.epub"), 6000);
    let mut lib = Library::open(e.cfg.clone()).unwrap();
    lib.scan().unwrap();
    let (gone, stuck) = (id_of(&lib, "gone.epub"), id_of(&lib, "stuck.epub"));
    std::fs::remove_file(e.root.join("A/gone.epub")).unwrap();
    lib.delete(gone).unwrap();
    assert!(matches!(lib.book(gone), Err(Error::NotFound(_))));
    assert!(matches!(lib.delete(gone), Err(Error::NotFound(_))));
    // Read-only folder: the file cannot be removed (root ignores the mode, skip there).
    use std::os::unix::fs::PermissionsExt;
    let dir = e.root.join("B");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let as_root = unsafe { libc::geteuid() } == 0;
    let r = lib.delete(stuck);
    // (As root the file went, and the folder it left empty with it.)
    let back = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755));
    assert!(as_root || back.is_ok(), "{back:?}");
    if !as_root {
        assert!(matches!(r, Err(Error::Io(_))), "{r:?}");
        assert!(dir.join("stuck.epub").exists());
        assert_eq!(lib.book(stuck).unwrap().title, "stuck");
        assert_eq!(lib.all(Sort::Title).unwrap().len(), 1);
    }
}

/// `metadata.calibre` keeps listing a deleted book: it does not come back, and its entry
/// does not attach to an unrelated file.
#[test]
fn deleted_book_listed_by_calibre_stays_deleted() {
    let e = env();
    put(&e.root.join("Ann/Alpha - Ann.epub"), 6000);
    put(&e.root.join("Ann/Beta - Ann.epub"), 7000);
    std::fs::write(
        e.root.join("metadata.calibre"),
        r#"[{"lpath":"Ann/Alpha - Ann.epub","title":"Alpha Calibre","authors":["Ann"],"size":6000},
            {"lpath":"Ann/Beta - Ann.epub","title":"Beta Calibre","authors":["Ann"],"size":7000}]"#,
    )
    .unwrap();
    let mut lib = Library::open(e.cfg.clone()).unwrap();
    lib.scan().unwrap();
    assert_eq!(names(&lib.all(Sort::Title).unwrap()), ["Alpha - Ann.epub", "Beta - Ann.epub"]);
    lib.delete(id_of(&lib, "Alpha - Ann.epub")).unwrap();
    // An unrelated new file (other name, other size) does not inherit the stale entry.
    put(&e.root.join("New/Gamma.epub"), 9999);
    let r = lib.scan().unwrap();
    assert_eq!((r.added, r.removed), (1, 0));
    let all = lib.all(Sort::Title).unwrap();
    let titles: Vec<&str> = all.iter().map(|b| b.title.as_str()).collect();
    assert_eq!(titles, ["Beta Calibre", "Gamma"]);
    // The same file name copied back gets its Calibre metadata again (the one-candidate rule).
    put(&e.root.join("Restored/Alpha - Ann.epub"), 6000);
    lib.scan().unwrap();
    let all = lib.all(Sort::Title).unwrap();
    assert!(all.iter().any(|b| b.title == "Alpha Calibre" && b.path.ends_with("Restored/Alpha - Ann.epub")));
}
