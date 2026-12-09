//! Readers for MOBI/AZW3, DOCX, ODT, HTML, RTF, and file-name derived metadata.

use super::meta::{clean, name_is, parse_xml, read_entry, text, Extracted, Meta};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

// ---- file names (TXT, CBR, DJVU) ----

/// Title (and "Author - Title" split) from a file name.
pub fn from_file_name(path: &Path) -> Meta {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stem = stem.replace('_', " ");
    let stem = stem.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut m = Meta::default();
    match stem.split_once(" - ") {
        Some((a, t)) if clean(a).is_some() && clean(t).is_some() => {
            m.authors = vec![a.trim().to_string()];
            m.title = clean(t);
        }
        _ => m.title = clean(&stem),
    }
    m
}

// ---- MOBI / AZW3 ----

fn u16at(b: &[u8], o: usize) -> Option<usize> {
    Some(u16::from_be_bytes(b.get(o..o + 2)?.try_into().ok()?) as usize)
}

fn u32at(b: &[u8], o: usize) -> Option<usize> {
    Some(u32::from_be_bytes(b.get(o..o + 4)?.try_into().ok()?) as usize)
}

fn decode_text(b: &[u8], utf8: bool) -> Option<String> {
    let s = if utf8 {
        String::from_utf8_lossy(b).into_owned()
    } else {
        b.iter().map(|&c| c as char).collect()
    };
    clean(&s)
}

pub fn read_mobi(path: &Path) -> Option<Extracted> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut head = vec![0u8; 78 + 8 * 4096];
    let n = f.read(&mut head).ok()?;
    head.truncate(n);
    if head.get(60..68)? != b"BOOKMOBI" && head.get(60..68)? != b"TEXtREAd" {
        return None;
    }
    let nrec = u16at(&head, 76)?;
    let rec_off = |i: usize| -> Option<usize> { u32at(&head, 78 + 8 * i) };
    let file_len = f.metadata().ok()?.len() as usize;
    let rec_end = |i: usize| rec_off(i + 1).filter(|_| i + 1 < nrec).unwrap_or(file_len);
    let r0 = rec_off(0)?;
    let r0_len = rec_end(0).checked_sub(r0)?.min(1 << 20);
    let mut rec0 = vec![0u8; r0_len];
    f.seek(SeekFrom::Start(r0 as u64)).ok()?;
    f.read_exact(&mut rec0).ok()?;
    if rec0.get(16..20)? != b"MOBI" {
        return Some(Extracted {
            meta: Some(Meta::default()),
            cover: None,
        });
    }
    let hlen = u32at(&rec0, 20)?;
    let utf8 = u32at(&rec0, 28)? == 65001;
    let mut m = Meta::default();
    if let (Some(off), Some(len)) = (u32at(&rec0, 84), u32at(&rec0, 88)) {
        m.title = rec0
            .get(off..off.checked_add(len)?)
            .and_then(|b| decode_text(b, utf8));
    }
    let first_image = u32at(&rec0, 108);
    let has_exth = u32at(&rec0, 128).map_or(false, |fl| fl & 0x40 != 0);
    let (mut cover_off, mut thumb_off) = (None, None);
    if has_exth {
        let e = 16 + hlen;
        if rec0.get(e..e + 4) == Some(b"EXTH") {
            let count = u32at(&rec0, e + 8)?;
            let mut p = e + 12;
            for _ in 0..count {
                let (Some(ty), Some(len)) = (u32at(&rec0, p), u32at(&rec0, p + 4)) else {
                    break;
                };
                if len < 8 {
                    break;
                }
                let Some(data) = rec0.get(p + 8..p + len) else {
                    break;
                };
                match ty {
                    100 => m.authors.extend(decode_text(data, utf8)),
                    503 => {
                        if let Some(t) = decode_text(data, utf8) {
                            m.title = Some(t)
                        }
                    }
                    524 => m.language = decode_text(data, utf8),
                    105 => m.tags.extend(decode_text(data, utf8)),
                    201 => cover_off = u32at(data, 0),
                    202 => thumb_off = u32at(data, 0),
                    _ => {}
                }
                p += len;
            }
        }
    }
    let mut cover = None;
    if let Some(fi) = first_image {
        for off in [cover_off, thumb_off].into_iter().flatten() {
            let i = fi + off;
            if i >= nrec {
                continue;
            }
            let (Some(s), e) = (rec_off(i), rec_end(i)) else {
                continue;
            };
            if e <= s || e - s > 32 << 20 {
                continue;
            }
            let mut buf = vec![0u8; e - s];
            if f.seek(SeekFrom::Start(s as u64)).is_ok() && f.read_exact(&mut buf).is_ok() {
                cover = Some(buf);
                break;
            }
        }
    }
    Some(Extracted {
        meta: Some(m),
        cover,
    })
}

// ---- DOCX / ODT ----

fn open_zip(path: &Path) -> Option<zip::ZipArchive<std::fs::File>> {
    zip::ZipArchive::new(std::fs::File::open(path).ok()?).ok()
}

fn named_entry(z: &mut zip::ZipArchive<std::fs::File>, prefix: &str) -> Option<Vec<u8>> {
    let name = z
        .file_names()
        .filter_map(|n| n.ok())
        .find(|n| n.to_ascii_lowercase().starts_with(prefix))?
        .to_string();
    read_entry(z, &name)
}

pub fn read_docx(path: &Path) -> Option<Extracted> {
    let mut z = open_zip(path)?;
    let mut m = Meta::default();
    if let Some(xml) = read_entry(&mut z, "docProps/core.xml") {
        let xml = String::from_utf8_lossy(&xml).into_owned();
        if let Some(doc) = parse_xml(&xml) {
            for n in doc.root_element().children().filter(|n| n.is_element()) {
                match n.tag_name().name() {
                    "title" => m.title = text(n),
                    "creator" => m.authors.extend(text(n)),
                    "language" => m.language = text(n),
                    _ => {}
                }
            }
        }
    }
    let cover = named_entry(&mut z, "docprops/thumbnail.");
    Some(Extracted {
        meta: Some(m),
        cover,
    })
}

pub fn read_odt(path: &Path) -> Option<Extracted> {
    let mut z = open_zip(path)?;
    let mut m = Meta::default();
    if let Some(xml) = read_entry(&mut z, "meta.xml") {
        let xml = String::from_utf8_lossy(&xml).into_owned();
        if let Some(doc) = parse_xml(&xml) {
            let mut initial = None;
            for n in doc.descendants().filter(|n| n.is_element()) {
                match n.tag_name().name() {
                    "title" => m.title = m.title.take().or_else(|| text(n)),
                    "creator" => m.authors.extend(text(n)),
                    "initial-creator" => initial = text(n),
                    "language" => m.language = text(n),
                    "keyword" => m.tags.extend(text(n)),
                    _ => {}
                }
            }
            if m.authors.is_empty() {
                m.authors.extend(initial);
            }
        }
    }
    let cover = read_entry(&mut z, "Thumbnails/thumbnail.png");
    Some(Extracted {
        meta: Some(m),
        cover,
    })
}

// ---- HTML ----

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';').filter(|&e| e <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..end];
        let ch = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => ent
                .strip_prefix('#')
                .and_then(|n| match n.strip_prefix(['x', 'X']) {
                    Some(h) => u32::from_str_radix(h, 16).ok(),
                    None => n.parse().ok(),
                })
                .and_then(char::from_u32),
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(name) {
        let at = from + i;
        from = at + name.len();
        let before_ok = at == 0 || lower.as_bytes()[at - 1].is_ascii_whitespace();
        let rest = tag[from..].trim_start();
        if !before_ok || !rest.starts_with('=') {
            continue;
        }
        let v = rest[1..].trim_start();
        let (q, body) = match v.chars().next()? {
            q @ ('"' | '\'') => (Some(q), &v[1..]),
            _ => (None, v),
        };
        let end = match q {
            Some(q) => body.find(q)?,
            None => body
                .find(|c: char| c.is_whitespace() || c == '>')
                .unwrap_or(body.len()),
        };
        return Some(unescape(&body[..end]));
    }
    None
}

pub fn read_html(path: &Path) -> Option<Extracted> {
    let mut buf = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(256 << 10)
        .read_to_end(&mut buf)
        .ok()?;
    let s = String::from_utf8_lossy(&buf).into_owned();
    let lower = s.to_ascii_lowercase();
    let mut m = Meta::default();
    if let Some(a) = lower.find("<title") {
        if let Some(gt) = lower[a..].find('>') {
            let from = a + gt + 1;
            if let Some(end) = lower[from..].find("</title") {
                m.title = clean(
                    &unescape(&s[from..from + end])
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" "),
                );
            }
        }
    }
    let mut p = 0;
    while let Some(i) = lower[p..].find("<meta") {
        let start = p + i;
        let end = lower[start..].find('>').map_or(s.len(), |e| start + e);
        let tag = &s[start..end];
        p = end.max(start + 5);
        let name = attr(tag, "name").map(|n| n.to_ascii_lowercase());
        let content = attr(tag, "content").and_then(|c| clean(&c));
        match (name.as_deref(), content) {
            (Some("author"), Some(c)) if m.authors.is_empty() => m.authors.push(c),
            (Some("keywords"), Some(c)) => m.tags.extend(c.split(',').filter_map(clean)),
            (Some("language"), Some(c)) if m.language.is_none() => m.language = Some(c),
            _ => {}
        }
    }
    if m.language.is_none() {
        if let Some(i) = lower.find("<html") {
            let end = lower[i..].find('>').map_or(s.len(), |e| i + e);
            m.language = attr(&s[i..end], "lang").and_then(|l| clean(&l));
        }
    }
    Some(Extracted {
        meta: Some(m),
        cover: None,
    })
}

// ---- RTF ----

/// The text of the group `{\<word> ...}` inside `s`, with escapes decoded.
fn rtf_group(s: &str, word: &str) -> Option<String> {
    let pat = format!("{{\\{word}");
    let mut from = 0;
    while let Some(i) = s[from..].find(&pat) {
        let start = from + i + pat.len();
        from = start;
        // The control word must end here (not "\titlepg").
        if s[start..]
            .chars()
            .next()
            .map_or(false, |c| c.is_ascii_alphabetic())
        {
            continue;
        }
        let b = s.as_bytes();
        let (mut p, mut depth) = (start, 1);
        let mut out = String::new();
        while p < b.len() && depth > 0 {
            match b[p] {
                b'{' => depth += 1,
                b'}' => depth -= 1,
                b'\\' => {
                    p += 1;
                    match b.get(p) {
                        Some(b'\'') => {
                            if let Some(v) = s
                                .get(p + 1..p + 3)
                                .and_then(|h| u8::from_str_radix(h, 16).ok())
                            {
                                out.push(v as char);
                            }
                            p += 2;
                        }
                        Some(b'u')
                            if b.get(p + 1)
                                .map_or(false, |c| c.is_ascii_digit() || *c == b'-') =>
                        {
                            let e = s[p + 1..]
                                .find(|c: char| !(c.is_ascii_digit() || c == '-'))
                                .map_or(s.len(), |e| p + 1 + e);
                            if let Ok(n) = s[p + 1..e].parse::<i32>() {
                                if let Some(c) = char::from_u32(n.rem_euclid(65536) as u32) {
                                    out.push(c);
                                }
                            }
                            p = e;
                            if b.get(p) == Some(&b'?') {
                                p += 1;
                            }
                            continue;
                        }
                        Some(&c) if c.is_ascii_alphabetic() => {
                            while b
                                .get(p)
                                .map_or(false, |c| c.is_ascii_alphanumeric() || *c == b'-')
                            {
                                p += 1;
                            }
                            if b.get(p) == Some(&b' ') {
                                p += 1;
                            }
                            continue;
                        }
                        Some(&c @ (b'\\' | b'{' | b'}')) => out.push(c as char),
                        _ => {}
                    }
                }
                c => {
                    if depth == 1 || c != b'\r' && c != b'\n' {
                        if c != b'\r' && c != b'\n' {
                            out.push(c as char);
                        }
                    }
                }
            }
            p += 1;
        }
        return clean(&out);
    }
    None
}

pub fn read_rtf(path: &Path) -> Option<Extracted> {
    let mut buf = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(64 << 10)
        .read_to_end(&mut buf)
        .ok()?;
    let s: String = buf.iter().map(|&c| c as char).collect();
    if !s.starts_with("{\\rtf") {
        return None;
    }
    let mut m = Meta::default();
    if let Some(i) = s.find("{\\info") {
        let info = &s[i..];
        m.title = rtf_group(info, "title");
        m.authors.extend(rtf_group(info, "author"));
        m.tags.extend(
            rtf_group(info, "keywords")
                .iter()
                .flat_map(|k| k.split(',').filter_map(clean)),
        );
    }
    Some(Extracted {
        meta: Some(m),
        cover: None,
    })
}

// ---- ComicInfo.xml ----

pub fn comic_info(xml: &str) -> Option<Meta> {
    let doc = parse_xml(xml)?;
    let root = doc.root_element();
    if !name_is(&root, "ComicInfo") {
        return None;
    }
    let get = |k: &str| root.children().find(|c| name_is(c, k)).and_then(text);
    let mut m = Meta::default();
    m.title = get("Title");
    m.series = get("Series");
    if m.series.is_some() {
        m.series_index = get("Number").and_then(|n| n.parse().ok());
    }
    if let Some(w) = get("Writer") {
        m.authors = w.split(',').filter_map(clean).collect();
    }
    if let Some(g) = get("Genre") {
        m.tags = g.split(',').filter_map(clean).collect();
    }
    m.language = get("LanguageISO");
    Some(m)
}
