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

/// A dictzip file as `dictzip` writes it: gzip with the `RA` chunk table and one deflate
/// stream that is full-flushed at every chunk end (no final block until the last chunk), so
/// a chunk inflates on its own only if the reader accepts input that stops without a final
/// block, and the whole file is still one valid gzip member.
fn dictzip(data: &[u8], chunk: usize) -> Vec<u8> {
    use flate2::{Compress, FlushCompress};
    let mut z = Compress::new(Compression::default(), false);
    let mut comp: Vec<Vec<u8>> = Vec::new();
    let n = data.chunks(chunk).count();
    for (i, c) in data.chunks(chunk).enumerate() {
        let flush = if i + 1 == n { FlushCompress::Finish } else { FlushCompress::Full };
        let mut v = Vec::with_capacity(c.len() + 1024);
        let start = z.total_in();
        loop {
            let used = (z.total_in() - start) as usize;
            z.compress_vec(&c[used..], &mut v, flush).unwrap();
            if (z.total_in() - start) as usize == c.len() && v.len() < v.capacity() {
                break;
            }
            v.reserve(4096);
        }
        comp.push(v);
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

// ---- big dictionaries -------------------------------------------------------------

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
}

#[derive(Clone, Copy, Default)]
struct Opt {
    dz: bool,
    wide: bool,
    shuffle: bool,
    gz_idx: bool,
}

fn article(i: usize) -> String {
    format!("article number {i} of the generated dictionary")
}

/// `n` entries "w000000".., plus the special words below. Returns the ifo and the entries
/// in the order they were written to the `.idx`.
fn make_big(dir: &Path, n: usize, o: Opt) -> (PathBuf, Vec<(String, String)>) {
    let mut e: Vec<(String, String)> = (0..n).map(|i| (format!("w{i:06}"), article(i))).collect();
    e.push(("Apple".into(), "fruit one".into()));
    e.push(("apple".into(), "fruit two".into()));
    e.push(("APPLE".into(), "fruit three".into()));
    e.push(("bank".into(), "river side".into()));
    e.push(("bank".into(), "money place".into()));
    e.push(("\u{c9}cole".into(), "a school".into()));
    if o.shuffle {
        let mut r = Rng(7);
        for i in (1..e.len()).rev() {
            e.swap(i, r.next() as usize % (i + 1));
        }
    } else {
        e.sort_by(|a, b| stardict_cmp(a.0.as_bytes(), b.0.as_bytes()));
    }
    let (mut idx, mut dict) = (Vec::new(), Vec::new());
    for (w, d) in &e {
        idx.extend_from_slice(w.as_bytes());
        idx.push(0);
        if o.wide {
            idx.extend_from_slice(&(dict.len() as u64).to_be_bytes());
        } else {
            idx.extend_from_slice(&(dict.len() as u32).to_be_bytes());
        }
        idx.extend_from_slice(&(d.len() as u32).to_be_bytes());
        dict.extend_from_slice(d.as_bytes());
    }
    let ifo = dir.join("big.ifo");
    let bits = if o.wide { "idxoffsetbits=64\n" } else { "" };
    std::fs::write(&ifo, format!("StarDict's dict ifo file\nversion=3.0.0\nbookname=Big\nwordcount={}\nidxfilesize={}\n{bits}sametypesequence=m\n", e.len(), idx.len())).unwrap();
    if o.gz_idx {
        let mut g = flate2::write::GzEncoder::new(Vec::new(), Compression::fast());
        g.write_all(&idx).unwrap();
        std::fs::write(dir.join("big.idx.gz"), g.finish().unwrap()).unwrap();
    } else {
        std::fs::write(dir.join("big.idx"), &idx).unwrap();
    }
    if o.dz {
        std::fs::write(dir.join("big.dict.dz"), dictzip(&dict, 32000)).unwrap();
    } else {
        std::fs::write(dir.join("big.dict"), &dict).unwrap();
    }
    // Synonyms "syn0000" .. for every 100th generated word, in StarDict order.
    let pos = |w: &str| e.iter().position(|x| x.0 == w).unwrap() as u32;
    let mut syn: Vec<(String, u32)> = (0..n / 100).map(|j| (format!("syn{j:04}"), pos(&format!("w{:06}", j * 100)))).collect();
    syn.push(("Fruit".into(), pos("Apple")));
    syn.sort_by(|a, b| stardict_cmp(a.0.as_bytes(), b.0.as_bytes()));
    let mut s = Vec::new();
    for (w, i) in &syn {
        s.extend_from_slice(w.as_bytes());
        s.push(0);
        s.extend_from_slice(&i.to_be_bytes());
    }
    std::fs::write(dir.join("big.syn"), s).unwrap();
    (ifo, e)
}

fn texts(d: &Dictionary, w: &str) -> Vec<String> {
    let mut t: Vec<String> = d.lookup(w).unwrap().into_iter().map(|e| e.text).collect();
    t.sort();
    t
}

fn check_big(o: Opt) {
    let dir = tempfile::tempdir().unwrap();
    let n = 20_000;
    let (ifo, _) = make_big(dir.path(), n, o);
    let d = Dictionary::open(&ifo).unwrap();
    assert_eq!(d.word_count(), n + 6);
    assert_eq!(d.idx.perm.is_some(), o.shuffle, "fallback only for an unsorted index");
    let mut r = Rng(42);
    for _ in 0..300 {
        let i = r.next() as usize % n;
        let e = d.lookup(&format!("w{i:06}")).unwrap();
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].text, article(i));
        assert_eq!(texts(&d, &format!("W{i:06}")), vec![article(i)]);
    }
    // Mixed case: all three spellings come back, however the word is typed.
    assert_eq!(texts(&d, "apple"), vec!["fruit one", "fruit three", "fruit two"]);
    assert_eq!(texts(&d, "APPLE").len(), 3);
    assert_eq!(texts(&d, "\u{e9}cole"), vec!["a school"]);
    // One word present twice.
    assert_eq!(texts(&d, "Bank"), vec!["money place", "river side"]);
    // Synonyms, any case, and a synonym of a mixed-case word.
    assert_eq!(texts(&d, "syn0005"), vec![article(500)]);
    assert_eq!(texts(&d, "SYN0199"), vec![article(19900)]);
    assert_eq!(texts(&d, "fruit").len(), 1);
    assert_eq!(texts(&d, "fruit")[0], "fruit one");
    // Missing words, before, between and after all headwords.
    for w in ["", "a", "w", "w999999", "w000000x", "zzz", "~"] {
        assert!(d.lookup(w).unwrap().is_empty(), "{w:?}");
    }
    assert_eq!(d.define("w000010,").unwrap().unwrap().entries[0].text, article(10));
}

#[test]
fn big_plain() {
    check_big(Opt::default());
}

#[test]
fn big_dictzip() {
    check_big(Opt { dz: true, ..Opt::default() });
}

#[test]
fn big_wide_offsets() {
    check_big(Opt { wide: true, dz: true, ..Opt::default() });
}

#[test]
fn unsorted_index_falls_back_to_a_permutation() {
    check_big(Opt { shuffle: true, ..Opt::default() });
}

#[test]
fn gzipped_index_is_read_from_memory() {
    check_big(Opt { gz_idx: true, ..Opt::default() });
}

#[test]
fn dictionary_is_send_and_sync_and_shareable() {
    fn ok<T: Send + Sync>() {}
    ok::<Dictionary>();
    let dir = tempfile::tempdir().unwrap();
    let (ifo, _) = make_big(dir.path(), 1000, Opt::default());
    let d = std::sync::Arc::new(Dictionary::open(&ifo).unwrap());
    let hs: Vec<_> = (0..4)
        .map(|t| {
            let d = d.clone();
            std::thread::spawn(move || {
                for i in (t..1000).step_by(4) {
                    assert_eq!(d.lookup(&format!("w{i:06}")).unwrap()[0].text, article(i));
                }
            })
        })
        .collect();
    for h in hs {
        h.join().unwrap();
    }
}

#[test]
fn info_reads_only_the_ifo() {
    let d = tempfile::tempdir().unwrap();
    let ifo = d.path().join("only.ifo");
    std::fs::write(&ifo, "StarDict's dict ifo file\nbookname=Only Name\nwordcount=1234\n").unwrap();
    let i = info(&ifo).unwrap();
    assert_eq!((i.name.as_str(), i.words), ("Only Name", 1234));
    std::fs::write(&ifo, "StarDict's dict ifo file\nwordcount=5\n").unwrap();
    assert_eq!(info(&ifo).unwrap().name, "only");
    assert!(info(&d.path().join("none.ifo")).is_err());
}

#[test]
fn find_skips_hidden_folders() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir(d.path().join(".tmp")).unwrap();
    make(&d.path().join(".tmp"), "x", false);
    make(d.path(), "y", false);
    assert_eq!(find(d.path()).len(), 1);
}

fn timing(n: usize, dz: bool) {
    let dir = tempfile::tempdir().unwrap();
    let (ifo, _) = make_big(dir.path(), n, Opt { dz, ..Opt::default() });
    let t = std::time::Instant::now();
    let d = Dictionary::open(&ifo).unwrap();
    let open = t.elapsed();
    let mut r = Rng(1);
    let t = std::time::Instant::now();
    for _ in 0..1000 {
        let i = r.next() as usize % n;
        assert_eq!(d.lookup(&format!("w{i:06}")).unwrap()[0].text, article(i));
    }
    let per = t.elapsed() / 1000;
    println!("{n} entries, dz={dz}: open {open:?}, lookup avg {per:?}");
    assert!(per < std::time::Duration::from_millis(50), "lookup too slow: {per:?}");
}

#[test]
fn timing_100k_plain_and_dictzip() {
    timing(100_000, false);
    timing(100_000, true);
}

/// `cargo test -p rosie-dict --release -- --ignored --nocapture`
#[test]
#[ignore]
fn timing_500k_open() {
    timing(500_000, true);
}

#[test]
fn real_dictzip_chunks_without_final_blocks_are_read_and_file_is_valid_gzip() {
    // Regression: DeflateDecoder::read_to_end failed with "incomplete deflate stream" on
    // every real .dict.dz because only the last chunk ends with a final block.
    let data: Vec<u8> = (0..200_000u32).flat_map(|i| format!("entry {i} some text\n").into_bytes()).collect();
    let dz = dictzip(&data, 7000);
    let mut whole = Vec::new();
    flate2::read::GzDecoder::new(&dz[..]).read_to_end(&mut whole).unwrap();
    assert_eq!(whole, data, "the test writer makes one valid gzip member");
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("z.dict.dz"), &dz).unwrap();
    // One entry spanning a chunk boundary, one inside the last chunk.
    let a = (6990u32, 40u32);
    let b = (data.len() as u32 - 30, 30u32);
    let mut idx = Vec::new();
    for (w, (o, n)) in [("alpha", a), ("omega", b)] {
        idx.extend_from_slice(w.as_bytes());
        idx.push(0);
        idx.extend_from_slice(&o.to_be_bytes());
        idx.extend_from_slice(&n.to_be_bytes());
    }
    std::fs::write(d.path().join("z.idx"), &idx).unwrap();
    let ifo = d.path().join("z.ifo");
    std::fs::write(&ifo, format!("StarDict's dict ifo file\nversion=2.4.2\nbookname=z\nwordcount=2\nidxfilesize={}\nsametypesequence=m\n", idx.len())).unwrap();
    let dict = Dictionary::open(&ifo).unwrap();
    for (w, (o, n)) in [("alpha", a), ("omega", b)] {
        let e = dict.lookup(w).unwrap();
        let want = String::from_utf8_lossy(&data[o as usize..(o + n) as usize]).trim().to_string();
        assert_eq!(e[0].text, want, "{w}");
    }
}
