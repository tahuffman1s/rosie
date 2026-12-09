//! StarDict dictionaries: `.ifo` + `.idx` + `.dict` (or `.dict.dz`, dictzip) and an
//! optional `.syn`. Lookup is case-insensitive and falls back to simple English
//! inflections ("walked", "boxes", "running").
//!
//! The index is read into memory when a dictionary is opened; entries are read from the
//! data file on demand (dictzip: only the chunks that hold the entry).
use flate2::read::DeflateDecoder;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// One dictionary on disk.
pub struct Dictionary {
    /// `bookname` of the `.ifo`.
    pub name: String,
    ifo: PathBuf,
    dict: PathBuf,
    dz: Option<Dz>,
    /// Entry table in file order: headword, offset, size.
    words: Vec<(String, u64, u32)>,
    /// Lowercase key (headword or synonym) to `words` index, sorted by key.
    keys: Vec<(String, u32)>,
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

struct Dz {
    chunk_len: usize,
    /// Compressed start of each chunk (+ one past the end), from the file start.
    starts: Vec<u64>,
}

fn bad(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

impl Dictionary {
    /// Opens the dictionary described by `ifo` (`name.ifo`; `name.idx`, `name.dict[.dz]`
    /// and `name.syn` sit next to it).
    pub fn open(ifo: &Path) -> io::Result<Dictionary> {
        let text = std::fs::read_to_string(ifo)?;
        let mut lines = text.lines();
        let magic = lines.next().unwrap_or("");
        if !magic.starts_with("StarDict's dict ifo file") {
            return Err(bad("not a StarDict .ifo"));
        }
        let mut name = String::new();
        let mut same_type = None;
        let mut offset_bits = 32;
        for l in lines {
            let Some((k, v)) = l.split_once('=') else { continue };
            match k.trim() {
                "bookname" => name = v.trim().to_string(),
                "sametypesequence" => same_type = Some(v.trim().to_string()),
                "idxoffsetbits" => offset_bits = v.trim().parse().unwrap_or(32),
                _ => {}
            }
        }
        if name.is_empty() {
            name = ifo.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        }
        let base = ifo.with_extension("");
        let idx_path = base.with_extension("idx");
        let idx = match std::fs::read(&idx_path) {
            Ok(b) => b,
            Err(_) => {
                // A gzipped index (`.idx.gz`) is allowed by the format.
                let gz = std::fs::read(base.with_extension("idx.gz"))?;
                let mut v = Vec::new();
                flate2::read::GzDecoder::new(&gz[..]).read_to_end(&mut v)?;
                v
            }
        };
        let words = parse_idx(&idx, offset_bits == 64)?;
        let (dict, dz) = {
            let plain = base.with_extension("dict");
            if plain.exists() {
                (plain, None)
            } else {
                let dz = base.with_extension("dict.dz");
                let hdr = read_dz_header(&dz)?;
                (dz, Some(hdr))
            }
        };
        let mut keys: Vec<(String, u32)> = words.iter().enumerate().map(|(i, w)| (w.0.to_lowercase(), i as u32)).collect();
        if let Ok(syn) = std::fs::read(base.with_extension("syn")) {
            let mut p = 0;
            while let Some(z) = syn[p..].iter().position(|&b| b == 0) {
                let word = String::from_utf8_lossy(&syn[p..p + z]).to_lowercase();
                let at = p + z + 1;
                if at + 4 > syn.len() {
                    break;
                }
                let i = u32::from_be_bytes([syn[at], syn[at + 1], syn[at + 2], syn[at + 3]]);
                if (i as usize) < words.len() {
                    keys.push((word, i));
                }
                p = at + 4;
            }
        }
        keys.sort();
        Ok(Dictionary { name, ifo: ifo.to_path_buf(), dict, dz, words, keys, same_type })
    }

    pub fn path(&self) -> &Path {
        &self.ifo
    }

    pub fn word_count(&self) -> usize {
        self.words.len()
    }

    /// The articles whose headword or synonym is `word` (case-insensitive, exact).
    pub fn lookup(&self, word: &str) -> io::Result<Vec<Entry>> {
        let key = word.to_lowercase();
        let first = self.keys.partition_point(|(k, _)| k.as_str() < key.as_str());
        let mut seen: Vec<u32> = Vec::new();
        let mut out = Vec::new();
        for (k, i) in &self.keys[first..] {
            if *k != key {
                break;
            }
            if seen.contains(i) {
                continue;
            }
            seen.push(*i);
            let (hw, off, size) = &self.words[*i as usize];
            let data = self.read_data(*off, *size)?;
            out.push(Entry { headword: hw.clone(), text: render(&data, self.same_type.as_deref()) });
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
        let mut f = File::open(&self.dict)?;
        let size = size as usize;
        let Some(dz) = &self.dz else {
            f.seek(SeekFrom::Start(off))?;
            let mut v = vec![0u8; size];
            f.read_exact(&mut v)?;
            return Ok(v);
        };
        let mut out = Vec::with_capacity(size);
        let first = off as usize / dz.chunk_len;
        let last = (off as usize + size).div_ceil(dz.chunk_len).max(first + 1);
        for c in first..last {
            if c + 1 >= dz.starts.len() {
                return Err(bad("entry beyond the dictzip data"));
            }
            f.seek(SeekFrom::Start(dz.starts[c]))?;
            let mut comp = vec![0u8; (dz.starts[c + 1] - dz.starts[c]) as usize];
            f.read_exact(&mut comp)?;
            let mut raw = Vec::with_capacity(dz.chunk_len);
            DeflateDecoder::new(&comp[..]).read_to_end(&mut raw)?;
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

fn parse_idx(b: &[u8], wide: bool) -> io::Result<Vec<(String, u64, u32)>> {
    let n = if wide { 8 } else { 4 };
    let mut out = Vec::new();
    let mut p = 0;
    while p < b.len() {
        let z = b[p..].iter().position(|&c| c == 0).ok_or_else(|| bad("truncated .idx"))?;
        let word = String::from_utf8_lossy(&b[p..p + z]).into_owned();
        let at = p + z + 1;
        if at + n + 4 > b.len() {
            return Err(bad("truncated .idx"));
        }
        let off = b[at..at + n].iter().fold(0u64, |a, &x| a << 8 | x as u64);
        let s = &b[at + n..at + n + 4];
        out.push((word, off, u32::from_be_bytes([s[0], s[1], s[2], s[3]])));
        p = at + n + 4;
    }
    Ok(out)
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
            b'g' | b'x' | b'h' | b'k' | b'w' | b'W' if t != b'W' => strip_markup(&s),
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

/// One field of type `t` at the start of `d`: its bytes and how many bytes it took.
fn field(t: u8, d: &[u8], last: bool) -> (&[u8], usize) {
    if last && same_seq_last(t) {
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

/// With `sametypesequence` the last field has neither size nor terminator.
fn same_seq_last(_t: u8) -> bool {
    true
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
                if depth > 0 {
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
    let mut add = |s: String, out: &mut Vec<String>| {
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
