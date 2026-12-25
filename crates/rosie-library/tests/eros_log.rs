//! eros writes crash logs as small `.txt` files to `eros-log/` at the root of the card and
//! of internal storage: they are never books, and the folder is not even read.
use rosie_library::*;
use std::path::Path;

fn write(p: &Path, len: usize) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, vec![b'x'; len]).unwrap();
}

#[test]
fn eros_log_is_never_listed() {
    let t = tempfile::tempdir().unwrap();
    let (books, card) = (t.path().join("books"), t.path().join("sd"));
    // Like the owner's card: crash logs of 2-11 KB at the card root, one book beside them.
    for (i, len) in [2_048usize, 4_000, 7_500, 11_264].iter().enumerate() {
        write(&card.join(format!("eros-log/crash-2026120{i}-101500.txt")), *len);
        write(&books.join(format!("eros-log/rosie-{i}.txt")), *len);
    }
    write(&card.join("Novel.txt"), 200_000);
    // An `eros-log` folder deeper down is read, but its logs are filtered, not listed.
    write(&card.join("backup/eros-log/boot.txt"), 8_000);
    let cfg = Config {
        books_dir: books.clone(),
        db_path: t.path().join("data/library.db"),
        thumbs_dir: t.path().join("data/thumbs"),
        thumbs: ThumbSizes::default(),
        exclude: vec![],
        volume: None,
    };
    let mut lib = Library::open(cfg).unwrap();
    lib.set_sources(vec![card.clone()], vec![]);
    lib.scan().unwrap();
    let all = lib.all(Sort::Title).unwrap();
    let names: Vec<String> = all.iter().map(|b| b.path.to_string_lossy().into_owned()).collect();
    assert_eq!(names, vec![card.join("Novel.txt").to_string_lossy().into_owned()], "listed: {names:?}");
    // Nothing from a root-level eros-log reaches the database at all; the deeper one is
    // recoverable from Hidden as filtered.
    let hidden = lib.hidden().unwrap();
    assert!(hidden.iter().all(|(b, _)| !b.path.starts_with(card.join("eros-log")) && !b.path.starts_with(books.join("eros-log"))));
    assert!(hidden.iter().any(|(b, why)| b.path.ends_with("backup/eros-log/boot.txt") && *why == HiddenWhy::Filtered));
}
