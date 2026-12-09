use super::*;
use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc};
use std::io::Write;

const WORDS: &[(&str, &str)] = &[
    ("box", "a container with a lid"),
    ("cat", "a small <b>furry</b> animal<br>&amp; pet"),
    ("run", "to move fast on foot"),
    ("walk", "to move on foot"),
    ("Zebra", "a striped animal"),
];

/// Writes `name.ifo/.idx/.dict` (and `.syn`) below `dir`; `dz`: the data as dictzip.
fn make(dir: &Path, name: &str, dz: bool) -> PathBuf {
    let mut idx = Vec::new();
    let mut dict = Vec::new();
    for (w, d) in WORDS {
        idx.extend_from_slice(w.as_bytes());
        idx.push(0);
        idx.extend_from_slice(&(dict.len() as u32).to_be_bytes());
        idx.extend_from_slice(&(d.len() as u32).to_be_bytes());
        dict.extend_from_slice(d.as_bytes());
    }
    let ifo = dir.join(format!("{name}.ifo"));
    std::fs::write(&ifo, format!("StarDict's dict ifo file\nversion=2.4.2\nbookname=Tiny {name}\nwordcount={}\nidxfilesize={}\nsametypesequence=m\n", WORDS.len(), idx.len())).unwrap();
    std::fs::write(dir.join(format!("{name}.idx")), &idx).unwrap();
    if dz {
        std::fs::write(dir.join(format!("{name}.dict.dz")), dictzip(&dict, 16)).unwrap();
    } else {
        std::fs::write(dir.join(format!("{name}.dict")), &dict).unwrap();
    }
    // "kitty" is a synonym of "cat" (entry 1).
    let mut syn = b"kitty\0".to_vec();
    syn.extend_from_slice(&1u32.to_be_bytes());
    std::fs::write(dir.join(format!("{name}.syn")), syn).unwrap();
    ifo
}

/// A dictzip file: gzip with the `RA` chunk table, each chunk deflated and flushed.
fn dictzip(data: &[u8], chunk: usize) -> Vec<u8> {
    let mut comp: Vec<Vec<u8>> = Vec::new();
    for c in data.chunks(chunk) {
        let mut e = DeflateEncoder::new(Vec::new(), Compression::default());
        e.write_all(c).unwrap();
        e.flush().unwrap();
        let mut v = e.finish().unwrap();
        // finish() ends the stream (final block); each chunk is independently inflatable.
        comp.push(std::mem::take(&mut v));
    }
    let mut ra = vec![1, 0];
    ra.extend_from_slice(&(chunk as u16).to_le_bytes());
    ra.extend_from_slice(&(comp.len() as u16).to_le_bytes());
    for c in &comp {
        ra.extend_from_slice(&(c.len() as u16).to_le_bytes());
    }
    let mut out = vec![0x1f, 0x8b, 8, 4, 0, 0, 0, 0, 0, 3];
    out.extend_from_slice(&((ra.len() + 4) as u16).to_le_bytes());
    out.extend_from_slice(b"RA");
    out.extend_from_slice(&(ra.len() as u16).to_le_bytes());
    out.extend_from_slice(&ra);
    for c in &comp {
        out.extend_from_slice(c);
    }
    let mut crc = Crc::new();
    crc.update(data);
    out.extend_from_slice(&crc.sum().to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out
}

#[test]
fn plain_lookup_is_case_insensitive_and_strips_markup() {
    let d = tempfile::tempdir().unwrap();
    let dict = Dictionary::open(&make(d.path(), "a", false)).unwrap();
    assert_eq!(dict.name, "Tiny a");
    assert_eq!(dict.word_count(), 5);
    let e = dict.lookup("BOX").unwrap();
    assert_eq!(e.len(), 1);
    assert_eq!(e[0].headword, "box");
    assert_eq!(e[0].text, "a container with a lid");
    assert_eq!(dict.lookup("zebra").unwrap()[0].headword, "Zebra");
    assert!(dict.lookup("dog").unwrap().is_empty());
    // Markup in a text field is not stripped for `m`; for html it is.
    assert_eq!(strip_markup("a <b>furry</b> animal<br>&amp; pet &#65;"), "a furry animal\n& pet A");
}

#[test]
fn synonyms_resolve_to_the_headword() {
    let d = tempfile::tempdir().unwrap();
    let dict = Dictionary::open(&make(d.path(), "a", false)).unwrap();
    let e = dict.lookup("Kitty").unwrap();
    assert_eq!(e[0].headword, "cat");
}

#[test]
fn dictzip_reads_entries_across_chunks() {
    let d = tempfile::tempdir().unwrap();
    let dict = Dictionary::open(&make(d.path(), "z", true)).unwrap();
    for (w, text) in WORDS {
        let e = dict.lookup(w).unwrap();
        assert_eq!(e.len(), 1, "{w}");
        assert_eq!(e[0].text, *text, "{w}");
    }
}


#[test]
fn inflections_fall_back_to_the_base_form() {
    let d = tempfile::tempdir().unwrap();
    let dict = Dictionary::open(&make(d.path(), "a", false)).unwrap();
    let m = |w: &str| dict.define(w).unwrap().map(|d| d.matched);
    assert_eq!(m("Boxes,").as_deref(), Some("box"));
    assert_eq!(m("\u{201c}walked\u{201d}").as_deref(), Some("walk"));
    assert_eq!(m("walking").as_deref(), Some("walk"));
    assert_eq!(m("running.").as_deref(), Some("run"));
    assert_eq!(m("cat's").as_deref(), Some("cat"));
    assert_eq!(m("cats").as_deref(), Some("cat"));
    assert_eq!(m("Zebra").as_deref(), Some("Zebra"));
    assert_eq!(m("unknownword"), None);
}

#[test]
fn candidates_order_and_find() {
    assert_eq!(candidates("Cities,")[0], "Cities,");
    assert!(candidates("cities").contains(&"city".to_string()));
    assert!(candidates("studied").contains(&"study".to_string()));
    assert!(candidates("hoped").contains(&"hope".to_string()));
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir(d.path().join("sub")).unwrap();
    make(&d.path().join("sub"), "x", false);
    make(d.path(), "y", true);
    let f = find(d.path());
    assert_eq!(f.len(), 2);
}

#[test]
fn bad_ifo_is_an_error() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("x.ifo");
    std::fs::write(&p, "hello").unwrap();
    assert!(Dictionary::open(&p).is_err());
}
