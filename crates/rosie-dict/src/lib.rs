//! StarDict dictionaries: `.ifo` + `.idx` + `.dict` (or `.dict.dz`, dictzip) and an
//! optional `.syn`. Lookup is case-insensitive and falls back to simple English
//! inflections ("walked", "boxes", "running").
//!
//! Opening streams the `.idx` once and keeps only a `Vec<u32>` of entry offsets (4 bytes
//! per entry, not a `String` each). A lookup binary-searches the index *on disk* with
//! small positioned reads, using StarDict's own order (ASCII case fold, then bytes). An
//! index that is not in that order (some converters get it wrong) is handled with a sorted
//! permutation of entry numbers (another 4 bytes per entry). Articles are read from the
//! data file on demand (dictzip: only the chunks that hold the entry). A gzipped `.idx.gz`
//! or `.syn.gz` is decompressed into memory instead.
use flate2::{Decompress, FlushDecompress, Status};
use std::cmp::Ordering;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};

/// One dictionary on disk. `Send + Sync`: open it on a thread and share it with `Arc`.
pub struct Dictionary {
    /// `bookname` of the `.ifo`.
    pub name: String,
    ifo: PathBuf,
    data: File,
    dz: Option<Dz>,
    /// The `.idx`: entries are `headword\0 offset(4|8) size(4)`.
    idx: Table,
    /// The `.syn`: entries are `word\0 index(4)`.
    syn: Option<Table>,
    wide: bool,
    same_type: Option<String>,
}

/// An article.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub headword: String,
    /// Plain text: markup removed, paragraphs separated by newlines.
    pub text: String,
}

/// What `Dictionary::define` found.
#[derive(Clone, Debug, PartialEq)]
pub struct Definition {
    /// The form that matched (after normalisation).
    pub matched: String,
    pub entries: Vec<Entry>,
}

/// What the `.ifo` alone says (see [`info`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    pub ifo: PathBuf,
    pub name: String,
    pub words: u32,
}

struct Dz {
    chunk_len: usize,
    /// Compressed start of each chunk (+ one past the end), from the file start.
    starts: Vec<u64>,
}

fn bad(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

/// Where an index lives: a file read with positioned reads, or bytes (gzipped index).
enum Source {
    File(File),
    Mem(Vec<u8>),
}

impl Source {
    /// Reads up to `buf.len()` bytes at `off`; fewer only at the end.
    fn read_at(&self, off: u64, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Source::File(f) => {
                let mut n = 0;
                while n < buf.len() {
                    match f.read_at(&mut buf[n..], off + n as u64) {
                        Ok(0) => break,
                        Ok(k) => n += k,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        Err(e) => return Err(e),
                    }
                }
                Ok(n)
            }
            Source::Mem(v) => {
                let from = (off as usize).min(v.len());
                let n = buf.len().min(v.len() - from);
                buf[..n].copy_from_slice(&v[from..from + n]);
                Ok(n)
            }
        }
    }
}

/// A sorted list of `word\0 <tail bytes>` entries, addressed by their start offsets.
struct Table {
    src: Source,
    /// Start of each entry, in file order.
    offs: Vec<u32>,
    /// `Some` only when the file is not in StarDict order: file indices in sorted order.
    perm: Option<Vec<u32>>,
    /// Bytes after the terminating NUL of a word.
    tail: usize,
}

/// `g_ascii_strcasecmp`: bytewise, ASCII letters folded.
fn fold_cmp(a: &[u8], b: &[u8]) -> Ordering {
    a.iter().map(u8::to_ascii_lowercase).cmp(b.iter().map(u8::to_ascii_lowercase))
}

/// `stardict_strcmp`: the fold, then plain bytes as the tiebreak.
fn stardict_cmp(a: &[u8], b: &[u8]) -> Ordering {
    fold_cmp(a, b).then_with(|| a.cmp(b))
}

/// Streams the entries once: start offsets, and whether they are in (folded) order.
fn scan<R: BufRead>(mut r: R, tail: usize) -> io::Result<(Vec<u32>, bool)> {
    let (mut offs, mut sorted) = (Vec::new(), true);
    let (mut pos, mut word, mut prev, mut skip) = (0u64, Vec::new(), Vec::new(), vec![0u8; tail]);
    loop {
        word.clear();
        if r.read_until(0, &mut word)? == 0 {
            break;
        }
        if word.pop() != Some(0) {
            return Err(bad("truncated index"));
        }
        r.read_exact(&mut skip).map_err(|_| bad("truncated index"))?;
        if pos > u32::MAX as u64 || offs.len() >= u32::MAX as usize {
            return Err(bad("index larger than 4 GiB"));
        }
        if !offs.is_empty() && fold_cmp(&prev, &word) == Ordering::Greater {
            sorted = false;
        }
        offs.push(pos as u32);
        pos += (word.len() + 1 + tail) as u64;
        std::mem::swap(&mut prev, &mut word);
    }
    Ok((offs, sorted))
}

impl Table {
    fn build(src: Source, tail: usize) -> io::Result<Table> {
        let (offs, sorted) = match &src {
            Source::File(f) => scan(BufReader::with_capacity(1 << 16, f), tail)?,
            Source::Mem(v) => scan(&v[..], tail)?,
        };
        let mut t = Table { src, offs, perm: None, tail };
        if !sorted {
            // Not in StarDict order: sort the entry numbers by headword once (the words
            // are read and dropped; only the permutation stays).
            let mut v = Vec::with_capacity(t.offs.len());
            for i in 0..t.offs.len() {
                v.push((t.entry(i)?.0, i as u32));
            }
            v.sort_by(|a, b| stardict_cmp(&a.0, &b.0).then(a.1.cmp(&b.1)));
            t.perm = Some(v.into_iter().map(|x| x.1).collect());
        }
        Ok(t)
    }

    fn len(&self) -> usize {
        self.offs.len()
    }

    /// The word and the tail bytes of entry `i` (file order), by positioned reads.
    fn entry(&self, i: usize) -> io::Result<(Vec<u8>, Vec<u8>)> {
        let off = self.offs[i] as u64;
        let mut cap = 256;
        loop {
            let mut buf = vec![0u8; cap];
            let n = self.src.read_at(off, &mut buf)?;
            buf.truncate(n);
            if let Some(z) = buf.iter().position(|&c| c == 0) {
                if z + 1 + self.tail <= n {
                    let t = buf[z + 1..z + 1 + self.tail].to_vec();
                    buf.truncate(z);
                    return Ok((buf, t));
                }
            }
            if n < cap {
                return Err(bad("truncated index"));
            }
            cap *= 4;
        }
    }

    /// File indices of the entries whose word equals `key` under the ASCII fold.
    fn equal(&self, key: &[u8]) -> io::Result<Vec<usize>> {
        let at = |k: usize| self.perm.as_ref().map_or(k, |p| p[k] as usize);
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if fold_cmp(&self.entry(at(mid))?.0, key) == Ordering::Less {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let mut out = Vec::new();
        while lo < self.len() {
            let i = at(lo);
            if fold_cmp(&self.entry(i)?.0, key) != Ordering::Equal {
                break;
            }
            out.push(i);
            lo += 1;
        }
        Ok(out)
    }
}

struct Ifo {
    name: String,
    same_type: Option<String>,
    offset_bits: u32,
    words: u32,
}

fn parse_ifo(ifo: &Path) -> io::Result<Ifo> {
    let text = std::fs::read_to_string(ifo)?;
    let mut lines = text.lines();
    let magic = lines.next().unwrap_or("");
    if !magic.starts_with("StarDict's dict ifo file") {
        return Err(bad("not a StarDict .ifo"));
    }
    let mut r = Ifo { name: String::new(), same_type: None, offset_bits: 32, words: 0 };
    for l in lines {
        let Some((k, v)) = l.split_once('=') else { continue };
        match k.trim() {
            "bookname" => r.name = v.trim().to_string(),
            "sametypesequence" => r.same_type = Some(v.trim().to_string()),
            "idxoffsetbits" => r.offset_bits = v.trim().parse().unwrap_or(32),
            "wordcount" => r.words = v.trim().parse().unwrap_or(0),
            _ => {}
        }
    }
    if r.name.is_empty() {
        r.name = ifo.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    }
    Ok(r)
}

/// Reads only the `.ifo` of a dictionary: its name (`bookname`, else the file stem) and
/// word count. Cheap; does not touch the index.
pub fn info(ifo: &Path) -> io::Result<Info> {
    let i = parse_ifo(ifo)?;
    Ok(Info { ifo: ifo.to_path_buf(), name: i.name, words: i.words })
}

/// A table from `base.<ext>`, or from `base.<ext>.gz` (decompressed into memory).
fn open_table(base: &Path, ext: &str, tail: usize, required: bool) -> io::Result<Option<Table>> {
    match File::open(base.with_extension(ext)) {
        Ok(f) => return Table::build(Source::File(f), tail).map(Some),
        Err(e) if required && e.kind() != io::ErrorKind::NotFound => return Err(e),
        Err(_) => {}
    }
    match std::fs::read(base.with_extension(format!("{ext}.gz"))) {
        Ok(gz) => {
            let mut v = Vec::new();
            flate2::read::GzDecoder::new(&gz[..]).read_to_end(&mut v)?;
            Table::build(Source::Mem(v), tail).map(Some)
        }
        Err(e) if required => Err(e),
        Err(_) => Ok(None),
    }
}

impl Dictionary {
    /// Opens the dictionary described by `ifo` (`name.ifo`; `name.idx`, `name.dict[.dz]`
    /// and `name.syn` sit next to it). Reads the index sequentially once.
    pub fn open(ifo: &Path) -> io::Result<Dictionary> {
        let i = parse_ifo(ifo)?;
        let wide = i.offset_bits == 64;
        let base = ifo.with_extension("");
        let idx = open_table(&base, "idx", if wide { 12 } else { 8 }, true)?.ok_or_else(|| bad("no .idx"))?;
        let (path, dz) = {
            let plain = base.with_extension("dict");
            if plain.exists() {
                (plain, None)
            } else {
                let dz = base.with_extension("dict.dz");
                let hdr = read_dz_header(&dz)?;
                (dz, Some(hdr))
            }
        };
        let data = File::open(path)?;
        let syn = open_table(&base, "syn", 4, false).ok().flatten();
        Ok(Dictionary { name: i.name, ifo: ifo.to_path_buf(), data, dz, idx, syn, wide, same_type: i.same_type })
    }

    pub fn path(&self) -> &Path {
        &self.ifo
    }

    pub fn word_count(&self) -> usize {
        self.idx.len()
    }

    /// The articles whose headword or synonym is `word` (case-insensitive, exact).
    ///
    /// The index is searched under the ASCII fold, so the word is searched as typed, in
    /// lowercase, uppercase and capitalised (which covers "École" for "école"); hits are
    /// then kept only if the full Unicode lowercase forms are equal.
    pub fn lookup(&self, word: &str) -> io::Result<Vec<Entry>> {
        let key = word.to_lowercase();
        let lower = |b: &[u8]| String::from_utf8_lossy(b).to_lowercase();
        let mut variants = vec![word.to_string(), key.clone(), word.to_uppercase()];
        let mut cs = key.chars();
        if let Some(c) = cs.next() {
            variants.push(c.to_uppercase().chain(cs).collect());
        }
        variants.dedup();
        let mut seen: Vec<&str> = Vec::new();
        let mut hits: Vec<usize> = Vec::new();
        for v in &variants {
            if seen.contains(&v.as_str()) {
                continue;
            }
            seen.push(v);
            for i in self.idx.equal(v.as_bytes())? {
                if lower(&self.idx.entry(i)?.0) == key {
                    hits.push(i);
                }
            }
            if let Some(syn) = &self.syn {
                for s in syn.equal(v.as_bytes())? {
                    let (w, t) = syn.entry(s)?;
                    let target = u32::from_be_bytes([t[0], t[1], t[2], t[3]]) as usize;
                    if lower(&w) == key && target < self.idx.len() {
                        hits.push(target);
                    }
                }
            }
        }
        hits.sort_unstable();
        hits.dedup();
        let mut out = Vec::new();
        for i in hits {
            let (hw, t) = self.idx.entry(i)?;
            let n = if self.wide { 8 } else { 4 };
            let off = t[..n].iter().fold(0u64, |a, &x| a << 8 | x as u64);
            let size = u32::from_be_bytes([t[n], t[n + 1], t[n + 2], t[n + 3]]);
            let data = self.read_data(off, size)?;
            out.push(Entry { headword: String::from_utf8_lossy(&hw).into_owned(), text: render(&data, self.same_type.as_deref()) });
        }
        Ok(out)
    }

    /// Looks `word` up as typed, then in the forms `candidates` makes of it.
    pub fn define(&self, word: &str) -> io::Result<Option<Definition>> {
        for c in candidates(word) {
            let entries = self.lookup(&c)?;
            if !entries.is_empty() {
                return Ok(Some(Definition { matched: c, entries }));
            }
        }
        Ok(None)
    }

    fn read_data(&self, off: u64, size: u32) -> io::Result<Vec<u8>> {
        if size > 64 << 20 {
            return Err(bad("article too large"));
        }
        let f = &self.data;
        let size = size as usize;
        let Some(dz) = &self.dz else {
            let mut v = vec![0u8; size];
            f.read_exact_at(&mut v, off)?;
            return Ok(v);
        };
        let mut out = Vec::with_capacity(size);
        let first = off as usize / dz.chunk_len;
        let last = (off as usize + size).div_ceil(dz.chunk_len).max(first + 1);
        for c in first..last {
            if c + 1 >= dz.starts.len() {
                return Err(bad("entry beyond the dictzip data"));
            }
            let mut comp = vec![0u8; (dz.starts[c + 1] - dz.starts[c]) as usize];
            f.read_exact_at(&mut comp, dz.starts[c])?;
            let raw = inflate_chunk(&comp, dz.chunk_len)?;
            let base = c * dz.chunk_len;
            let from = (off as usize).saturating_sub(base).min(raw.len());
            let to = (off as usize + size).saturating_sub(base).min(raw.len());
            out.extend_from_slice(&raw[from..to]);
        }
        if out.len() != size {
            return Err(bad("short dictzip entry"));
        }
        Ok(out)
    }
}

/// Inflates one dictzip chunk. `dictzip` ends every chunk but the last with a full flush,
/// not a final block, so the raw deflate data simply stops there: a decoder that insists on
/// a final block (`DeflateDecoder::read_to_end`) fails with "incomplete deflate stream" on
/// every real `.dict.dz`. Inflate until the chunk's input is used up instead.
fn inflate_chunk(comp: &[u8], chunk_len: usize) -> io::Result<Vec<u8>> {
    let cap = chunk_len.max(1);
    let mut d = Decompress::new(false);
    let mut raw: Vec<u8> = Vec::with_capacity(cap);
    while (d.total_in() as usize) < comp.len() {
        if raw.len() == raw.capacity() {
            if raw.len() >= cap.saturating_mul(4) {
                return Err(bad("dictzip chunk too large"));
            }
            raw.reserve(cap);
        }
        let before = (d.total_in(), d.total_out());
        let st = d.decompress_vec(&comp[d.total_in() as usize..], &mut raw, FlushDecompress::Sync).map_err(|e| bad(format!("bad dictzip chunk: {e}")))?;
        if st == Status::StreamEnd || ((d.total_in(), d.total_out()) == before && raw.len() < raw.capacity()) {
            break;
        }
    }
    Ok(raw)
}

/// Reads the dictzip header (gzip with an `RA` extra field listing the chunk sizes).
fn read_dz_header(path: &Path) -> io::Result<Dz> {
    let mut f = File::open(path)?;
    let mut h = [0u8; 12];
    f.read_exact(&mut h)?;
    if h[0] != 0x1f || h[1] != 0x8b || h[3] & 4 == 0 {
        return Err(bad("not a dictzip file"));
    }
    let flags = h[3];
    let xlen = u16::from_le_bytes([h[10], h[11]]) as usize;
    let mut extra = vec![0u8; xlen];
    f.read_exact(&mut extra)?;
    let mut p = 0;
    let mut ra = None;
    while p + 4 <= extra.len() {
        let len = u16::from_le_bytes([extra[p + 2], extra[p + 3]]) as usize;
        if &extra[p..p + 2] == b"RA" && p + 4 + len <= extra.len() {
            ra = Some(&extra[p + 4..p + 4 + len]);
        }
        p += 4 + len;
    }
    let ra = ra.filter(|r| r.len() >= 6).ok_or_else(|| bad("no dictzip chunk table"))?;
    let chunk_len = u16::from_le_bytes([ra[2], ra[3]]) as usize;
    let count = u16::from_le_bytes([ra[4], ra[5]]) as usize;
    if chunk_len == 0 || ra.len() < 6 + 2 * count {
        return Err(bad("bad dictzip chunk table"));
    }
    // Optional file name and comment (zero-terminated), then the deflate data.
    let mut pos = 12 + xlen as u64;
    for bit in [8u8, 16] {
        if flags & bit != 0 {
            f.seek(SeekFrom::Start(pos))?;
            let mut b = [0u8; 1];
            loop {
                f.read_exact(&mut b)?;
                pos += 1;
                if b[0] == 0 {
                    break;
                }
            }
        }
    }
    if flags & 2 != 0 {
        pos += 2;
    }
    let mut starts = vec![pos];
    for i in 0..count {
        let s = u16::from_le_bytes([ra[6 + 2 * i], ra[7 + 2 * i]]) as u64;
        starts.push(starts[i] + s);
    }
    Ok(Dz { chunk_len, starts })
}

/// Article bytes to plain text.
fn render(data: &[u8], same: Option<&str>) -> String {
    let mut parts: Vec<(u8, &[u8])> = Vec::new();
    let mut p = 0;
    match same {
        Some(seq) => {
            let seq = seq.as_bytes();
            for (i, &t) in seq.iter().enumerate() {
                if p > data.len() {
                    break;
                }
                let last = i + 1 == seq.len();
                let (body, next) = field(t, &data[p..], last);
                parts.push((t, body));
                p += next;
            }
        }
        None => {
            while p < data.len() {
                let t = data[p];
                let (body, next) = field(t, &data[p + 1..], false);
                parts.push((t, body));
                p += 1 + next;
            }
        }
    }
    let mut out = String::new();
    for (t, body) in parts {
        let s = String::from_utf8_lossy(body);
        let s = match t {
            b'm' | b'l' | b'q' => s.into_owned(),
            b't' | b'y' => format!("[{}]", s.trim()),
            b'g' | b'x' | b'h' | b'k' | b'w' => strip_markup(&s),
            _ => continue,
        };
        let s = s.trim();
        if !s.is_empty() {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(s);
        }
    }
    out
}

/// One field of type `t` at the start of `d`: its bytes and how many bytes it took. With
/// `sametypesequence` the last field has neither size nor terminator (`last`).
fn field(t: u8, d: &[u8], last: bool) -> (&[u8], usize) {
    if last {
        return (d, d.len());
    }
    if t.is_ascii_uppercase() {
        if d.len() < 4 {
            return (&[], d.len());
        }
        let n = u32::from_be_bytes([d[0], d[1], d[2], d[3]]) as usize;
        let end = (4 + n).min(d.len());
        (&d[4..end], end)
    } else {
        let z = d.iter().position(|&c| c == 0).unwrap_or(d.len());
        (&d[..z], (z + 1).min(d.len()))
    }
}

/// Removes tags, turns block breaks into newlines and decodes basic entities.
pub fn strip_markup(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '<' => {
                let mut tag = String::new();
                for t in chars.by_ref() {
                    if t == '>' {
                        break;
                    }
                    tag.push(t);
                }
                let name: String = tag.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase();
                if matches!(name.as_str(), "br" | "p" | "div" | "li" | "tr" | "dt" | "dd" | "blockquote") && !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            '&' => {
                let mut ent = String::new();
                let mut ok = false;
                while let Some(&n) = chars.peek() {
                    chars.next();
                    if n == ';' {
                        ok = true;
                        break;
                    }
                    ent.push(n);
                    if ent.len() > 8 {
                        break;
                    }
                }
                let rep = match ent.as_str() {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "nbsp" => Some(' '),
                    e if e.starts_with('#') => {
                        let n = if let Some(h) = e.strip_prefix("#x") { u32::from_str_radix(h, 16).ok() } else { e[1..].parse().ok() };
                        n.and_then(char::from_u32)
                    }
                    _ => None,
                };
                match (ok, rep) {
                    (true, Some(r)) => out.push(r),
                    _ => {
                        out.push('&');
                        out.push_str(&ent);
                        if ok {
                            out.push(';');
                        }
                    }
                }
            }
            c => out.push(c),
        }
    }
    // Collapse runs of blanks inside lines and drop empty lines.
    out.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
}

/// The `.ifo` files of the dictionaries below `dir` (two levels deep), by path.
pub fn find(dir: &Path) -> Vec<PathBuf> {
    fn walk(d: &Path, depth: u32, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                // Skip hidden folders (install scratch).
                let hidden = e.file_name().to_string_lossy().starts_with('.');
                if depth > 0 && !hidden {
                    walk(&p, depth - 1, out);
                }
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("ifo")) {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, 2, &mut out);
    out.sort();
    out
}

/// The forms of `word` to try, best first: as typed, lowercase, without surrounding
/// punctuation and a possessive, then simple English base forms.
pub fn candidates(word: &str) -> Vec<String> {
    let trimmed = word.trim_matches(|c: char| !c.is_alphanumeric());
    let mut out: Vec<String> = Vec::new();
    let add = |s: String, out: &mut Vec<String>| {
        if !s.is_empty() && !out.contains(&s) {
            out.push(s);
        }
    };
    let norm = trimmed.replace(['\u{2019}', '\u{2018}'], "'");
    let norm = norm.trim_matches('\'').to_string();
    add(word.trim().to_string(), &mut out);
    add(norm.clone(), &mut out);
    let lower = norm.to_lowercase();
    add(lower.clone(), &mut out);
    let base = lower.strip_suffix("'s").or_else(|| lower.strip_suffix("s'")).unwrap_or(&lower).to_string();
    add(base.clone(), &mut out);
    let w = base.as_str();
    let n = w.chars().count();
    let undouble = |stem: &str| -> Option<String> {
        let c: Vec<char> = stem.chars().collect();
        (c.len() >= 3 && c[c.len() - 1] == c[c.len() - 2] && !"aeiou".contains(c[c.len() - 1])).then(|| c[..c.len() - 1].iter().collect())
    };
    let mut stems: Vec<String> = Vec::new();
    if n > 3 {
        if let Some(s) = w.strip_suffix("ies") {
            stems.push(format!("{s}y"));
        }
        if let Some(s) = w.strip_suffix("ied") {
            stems.push(format!("{s}y"));
        }
        if let Some(s) = w.strip_suffix("ves") {
            stems.push(format!("{s}f"));
            stems.push(format!("{s}fe"));
        }
        for suf in ["es", "s"] {
            if let Some(s) = w.strip_suffix(suf) {
                if !s.ends_with('s') || suf == "es" {
                    stems.push(s.to_string());
                }
            }
        }
    }
    if n > 4 {
        for suf in ["ing", "ed", "er", "est", "ly", "ness", "ment"] {
            if let Some(s) = w.strip_suffix(suf) {
                if s.chars().count() < 2 {
                    continue;
                }
                stems.push(s.to_string());
                stems.push(format!("{s}e"));
                if let Some(u) = undouble(s) {
                    stems.push(u);
                }
                if let Some(t) = s.strip_suffix('i') {
                    stems.push(format!("{t}y"));
                }
            }
        }
    }
    for s in stems {
        add(s, &mut out);
    }
    out
}

#[cfg(test)]
mod tests;
