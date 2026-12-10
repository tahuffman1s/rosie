//! KF8 (AZW3, and the KF8 half of combined MOBI files) to an in-memory EPUB. PalmDOC
//! text with trailing entries stripped, FDST flows, SKEL/FRAG indexes (INDX/TAGX/CNCX)
//! to rebuild the XHTML parts, `kindle:` links rewritten, OPF from EXTH, navigation from
//! the NCX index. HUFF/CDIC and DRM are refused with a clear error.
//!
//! Derived from KindleUnpack (https://github.com/kevinhendricks/KindleUnpack): the
//! PalmDOC decompressor, the INDX/TAGX tag-map reader (`read_index`, after
//! `mobi_index.py`) and the skeleton/fragment reassembly with its insert-position
//! repair (after `K8Processor.buildParts` in `mobi_k8proc.py`) are translations of
//! that code into Rust, not independent re-implementations.
//! KindleUnpack: Based on initial mobipocket version Copyright (C) 2009 Charles M.
//! Hannum; extensive extensions and improvements Copyright (C) 2009-2014 P. Durrant,
//! K. Hendricks, S. Siebert, fandrieu, DiapDealer, nickredding, tkeo.
//! Licensed GPL-3.0 (version 3, as its README states); incorporated into this
//! AGPL-3.0-or-later work under GPL-3.0 section 13.

use crate::zipw::ZipWriter;
use crate::{Error, Meta, Result};
use std::collections::HashMap;

pub struct Book {
    pub epub: Vec<u8>,
    pub meta: Meta,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Probe {
    No,
    /// Pure KF8: the file has no MOBI6 half to fall back on.
    Only,
    /// MOBI6 with a KF8 half after a BOUNDARY record.
    Combined,
}

fn err<T>(m: &str) -> Result<T> {
    Err(Error::Open(m.to_string()))
}

fn u16_at(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(o..o + 2)?.try_into().ok()?))
}
fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(o..o + 4)?.try_into().ok()?))
}

struct Pdb<'a> {
    data: &'a [u8],
    offs: Vec<usize>,
}

impl<'a> Pdb<'a> {
    fn new(data: &'a [u8]) -> Option<Pdb<'a>> {
        if data.get(60..68) != Some(b"BOOKMOBI") {
            return None;
        }
        let n = u16_at(data, 76)? as usize;
        let mut offs = Vec::with_capacity(n);
        for i in 0..n {
            offs.push(u32_at(data, 78 + 8 * i)? as usize);
        }
        Some(Pdb { data, offs })
    }
    fn len(&self) -> usize {
        self.offs.len()
    }
    fn rec(&self, i: usize) -> &'a [u8] {
        let Some(&s) = self.offs.get(i) else {
            return &[];
        };
        let e = self.offs.get(i + 1).copied().unwrap_or(self.data.len());
        self.data.get(s..e.max(s)).unwrap_or(&[])
    }
}

fn exth_records(rec0: &[u8]) -> Vec<(u32, Vec<u8>)> {
    let mut v = Vec::new();
    let Some(hlen) = u32_at(rec0, 20) else {
        return v;
    };
    let e = 16 + hlen as usize;
    if rec0.get(e..e + 4) != Some(b"EXTH") {
        return v;
    }
    let (Some(n), mut p) = (u32_at(rec0, e + 8), e + 12) else {
        return v;
    };
    for _ in 0..n {
        let (Some(t), Some(l)) = (u32_at(rec0, p), u32_at(rec0, p + 4)) else {
            break;
        };
        let l = l as usize;
        let Some(d) = (if l >= 8 { rec0.get(p + 8..p + l) } else { None }) else {
            break;
        };
        v.push((t, d.to_vec()));
        p += l;
    }
    v
}

/// (base record, combined).
fn locate(pdb: &Pdb) -> Option<(usize, bool)> {
    let rec0 = pdb.rec(0);
    if rec0.get(16..20) != Some(b"MOBI") {
        return None;
    }
    if u32_at(rec0, 36) == Some(8) {
        return Some((0, false));
    }
    for (t, d) in exth_records(rec0) {
        if t == 121 && d.len() == 4 {
            let b = u32::from_be_bytes([d[0], d[1], d[2], d[3]]) as usize;
            if b > 0 && b < pdb.len() && u32_at(pdb.rec(b), 36) == Some(8) {
                return Some((b, true));
            }
        }
    }
    None
}

pub fn probe(data: &[u8]) -> Probe {
    match Pdb::new(data).and_then(|p| locate(&p)) {
        None => Probe::No,
        Some((_, false)) => Probe::Only,
        Some((_, true)) => Probe::Combined,
    }
}

fn palmdoc(i: &[u8]) -> Vec<u8> {
    let mut o: Vec<u8> = Vec::with_capacity(i.len() * 2);
    let mut p = 0;
    while p < i.len() {
        let c = i[p];
        p += 1;
        match c {
            1..=8 => {
                let e = (p + c as usize).min(i.len());
                o.extend_from_slice(&i[p..e]);
                p = e;
            }
            0 | 9..=0x7f => o.push(c),
            0xC0..=0xFF => {
                o.push(b' ');
                o.push(c ^ 0x80);
            }
            _ => {
                if p >= i.len() {
                    break;
                }
                let cc = ((c as usize) << 8) | i[p] as usize;
                p += 1;
                let m = (cc >> 3) & 0x7ff;
                let n = (cc & 7) + 3;
                if m == 0 || m > o.len() {
                    continue;
                }
                for _ in 0..n {
                    o.push(o[o.len() - m]);
                }
            }
        }
    }
    o
}

fn trim_trailing(mut data: &[u8], trailers: u32, multibyte: bool) -> &[u8] {
    for _ in 0..trailers {
        let mut num = 0usize;
        for &v in data
            .iter()
            .rev()
            .take(4)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
        {
            if v & 0x80 != 0 {
                num = 0;
            }
            num = (num << 7) | (v & 0x7f) as usize;
        }
        data = &data[..data.len().saturating_sub(num)];
    }
    if multibyte {
        if let Some(&l) = data.last() {
            data = &data[..data.len().saturating_sub((l & 3) as usize + 1)];
        }
    }
    data
}

type TagMap = HashMap<u32, Vec<u32>>;

fn vwi(d: &[u8], pos: &mut usize) -> Option<u32> {
    let mut v = 0u32;
    loop {
        let b = *d.get(*pos)?;
        *pos += 1;
        v = (v << 7) | (b & 0x7f) as u32;
        if b & 0x80 != 0 {
            return Some(v);
        }
    }
}

struct Index {
    entries: Vec<(Vec<u8>, TagMap)>,
    cncx: HashMap<usize, Vec<u8>>,
}

fn read_index(pdb: &Pdb, idx: usize) -> Option<Index> {
    let head = pdb.rec(idx);
    if head.get(0..4) != Some(b"INDX") {
        return None;
    }
    let hlen = u32_at(head, 4)? as usize;
    let count = u32_at(head, 0x18)? as usize;
    let nctoc = u32_at(head, 0x34)? as usize;
    // CNCX strings
    let mut cncx = HashMap::new();
    for j in 0..nctoc {
        let d = pdb.rec(idx + count + 1 + j);
        let mut off = 0;
        while off < d.len() && d[off] != 0 {
            let at = off;
            let len = vwi(d, &mut off)? as usize;
            cncx.insert(at + j * 0x10000, d.get(off..off + len)?.to_vec());
            off += len;
        }
    }
    // TAGX
    if head.get(hlen..hlen + 4) != Some(b"TAGX") {
        return None;
    }
    let first = u32_at(head, hlen + 4)? as usize;
    let cbc = u32_at(head, hlen + 8)? as usize;
    let mut tags = Vec::new();
    let mut i = 12;
    while i + 4 <= first {
        let t = head.get(hlen + i..hlen + i + 4)?;
        tags.push((t[0], t[1], t[2], t[3]));
        i += 4;
    }
    let mut entries = Vec::new();
    for r in idx + 1..=idx + count {
        let d = pdb.rec(r);
        if d.get(0..4) != Some(b"INDX") {
            return None;
        }
        let idxt = u32_at(d, 0x14)? as usize;
        let n = u32_at(d, 0x18)? as usize;
        let mut pos = Vec::new();
        for j in 0..n {
            pos.push(u16_at(d, idxt + 4 + 2 * j)? as usize);
        }
        for j in 0..n {
            let s = pos[j];
            let tl = *d.get(s)? as usize;
            let text = d.get(s + 1..s + 1 + tl)?.to_vec();
            let cstart = s + 1 + tl;
            let mut dp = cstart + cbc;
            let mut ci = 0;
            let mut sel: Vec<(u32, Option<u32>, Option<u32>, u32)> = Vec::new();
            for &(tag, vpe, mut mask, end) in &tags {
                if end == 1 {
                    ci += 1;
                    continue;
                }
                let cb = *d.get(cstart + ci)?;
                let mut value = (cb & mask) as u32;
                if value != 0 {
                    if value == mask as u32 {
                        if mask.count_ones() > 1 {
                            let nbytes = vwi(d, &mut dp)?;
                            sel.push((tag as u32, None, Some(nbytes), vpe as u32));
                        } else {
                            sel.push((tag as u32, Some(1), None, vpe as u32));
                        }
                    } else {
                        while mask & 1 == 0 {
                            mask >>= 1;
                            value >>= 1;
                        }
                        sel.push((tag as u32, Some(value), None, vpe as u32));
                    }
                }
            }
            let mut map = TagMap::new();
            for (tag, vc, vb, vpe) in sel {
                let mut vals = Vec::new();
                if let Some(vc) = vc {
                    for _ in 0..vc * vpe {
                        vals.push(vwi(d, &mut dp)?);
                    }
                } else {
                    let start = dp;
                    while dp - start < vb.unwrap_or(0) as usize {
                        vals.push(vwi(d, &mut dp)?);
                    }
                }
                map.insert(tag, vals);
            }
            entries.push((text, map));
        }
    }
    Some(Index { entries, cncx })
}

fn image_ext(d: &[u8]) -> Option<(&'static str, &'static str)> {
    if d.starts_with(&[0xFF, 0xD8]) {
        Some(("jpg", "image/jpeg"))
    } else if d.starts_with(b"\x89PNG") {
        Some(("png", "image/png"))
    } else if d.starts_with(b"GIF8") {
        Some(("gif", "image/gif"))
    } else if d.starts_with(b"BM") && d.len() > 30 {
        Some(("bmp", "image/bmp"))
    } else {
        None
    }
}

fn xml_esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn decode(b: &[u8], utf8: bool) -> String {
    if utf8 {
        String::from_utf8_lossy(b).into_owned()
    } else {
        b.iter().map(|&c| crate::rtf::cp1252(c)).collect()
    }
}

struct Links<'a> {
    parts_of_frag: &'a [usize],
    images: &'a HashMap<usize, String>,
    flows: &'a HashMap<usize, String>,
}

impl Links<'_> {
    fn resolve(&self, tok: &str) -> String {
        let tok = tok.split('?').next().unwrap_or("");
        let f: Vec<&str> = tok.split(':').collect();
        let b32 = |s: &str| usize::from_str_radix(s, 32).ok();
        let r = match f.as_slice() {
            ["kindle", "embed", n, ..] => b32(n).and_then(|n| self.images.get(&n)).cloned(),
            ["kindle", "flow", n, ..] => b32(n).and_then(|n| self.flows.get(&n)).cloned(),
            ["kindle", "pos", "fid", n, ..] => b32(n)
                .and_then(|n| self.parts_of_frag.get(n))
                .map(|p| format!("part{p:04}.xhtml")),
            _ => None,
        };
        r.unwrap_or_else(|| "missing".to_string())
    }

    fn rewrite(&self, text: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(text.len());
        let mut i = 0;
        while i < text.len() {
            if text[i..].starts_with(b"kindle:") {
                let mut j = i;
                while j < text.len()
                    && !matches!(
                        text[j],
                        b'"' | b'\'' | b')' | b'<' | b'>' | b' ' | b'\n' | b'\r' | b'\t'
                    )
                {
                    j += 1;
                }
                let tok = String::from_utf8_lossy(&text[i..j]).into_owned();
                out.extend_from_slice(self.resolve(&tok).as_bytes());
                i = j;
            } else {
                out.push(text[i]);
                i += 1;
            }
        }
        out
    }
}

pub fn to_epub(data: &[u8]) -> Result<Book> {
    let pdb = Pdb::new(data).ok_or_else(|| Error::Open("not a MOBI/AZW file".into()))?;
    let Some((base, _)) = locate(&pdb) else {
        return err("no KF8 data in this file");
    };
    let rec0 = pdb.rec(base);
    let compression = u16_at(rec0, 0).unwrap_or(0);
    match compression {
        1 | 2 => {}
        17480 => return err("KF8 with HUFF/CDIC compression is not supported"),
        c => return Err(Error::Open(format!("unknown compression {c}"))),
    }
    if u16_at(rec0, 12).unwrap_or(0) != 0 {
        return err("DRM-protected book");
    }
    let nrec = u16_at(rec0, 8).unwrap_or(0) as usize;
    let hlen = u32_at(rec0, 20).unwrap_or(0) as usize;
    if hlen + 16 < 0xF8 {
        return err("KF8 header too short");
    }
    let utf8 = u32_at(rec0, 28) == Some(65001);
    let (mut multibyte, mut trailers) = (false, 0u32);
    if hlen >= 0xE4 && u32_at(rec0, 0x68).unwrap_or(0) >= 5 {
        let mut flags = u16_at(rec0, 0xF2).unwrap_or(0);
        multibyte = flags & 1 != 0;
        while flags > 1 {
            if flags & 2 != 0 {
                trailers += 1;
            }
            flags >>= 1;
        }
    }
    let mut raw = Vec::new();
    for i in 1..=nrec {
        let r = trim_trailing(pdb.rec(base + i), trailers, multibyte);
        if compression == 2 {
            raw.extend(palmdoc(r));
        } else {
            raw.extend_from_slice(r);
        }
    }
    let at = |o: usize| {
        u32_at(rec0, o)
            .filter(|&v| v != 0xFFFF_FFFF)
            .map(|v| v as usize + base)
    };
    // flows
    let mut starts = vec![0usize];
    if let (Some(f), Some(cnt)) = (at(0xC0), u32_at(rec0, 0xC4)) {
        if cnt > 1 {
            let d = pdb.rec(f);
            if d.get(0..4) == Some(b"FDST") {
                starts.clear();
                for k in 0..u32_at(d, 8).unwrap_or(0) as usize {
                    starts.push(u32_at(d, 12 + 8 * k).unwrap_or(0) as usize);
                }
            }
        }
    }
    starts.push(raw.len());
    let flow = |j: usize| -> &[u8] {
        let s = starts[j].min(raw.len());
        let e = starts[j + 1].min(raw.len()).max(s);
        &raw[s..e]
    };
    let nflows = starts.len() - 1;
    let text = flow(0);
    // skeletons and fragments
    let skel = at(0xFC)
        .and_then(|i| read_index(&pdb, i))
        .ok_or_else(|| Error::Open("KF8 skeleton index missing".into()))?;
    let frag = at(0xF8)
        .and_then(|i| read_index(&pdb, i))
        .ok_or_else(|| Error::Open("KF8 fragment index missing".into()))?;
    let mut fragtbl = Vec::new(); // (insertpos, filenum, length)
    for (t, m) in &frag.entries {
        let ins: usize = String::from_utf8_lossy(t).trim().parse().unwrap_or(0);
        let g = |k: u32, i: usize| m.get(&k).and_then(|v| v.get(i)).copied().unwrap_or(0) as usize;
        fragtbl.push((ins, g(3, 0), g(6, 1)));
    }
    let mut parts: Vec<Vec<u8>> = Vec::new();
    let mut frag_part = vec![0usize; fragtbl.len()];
    let mut fptr = 0;
    for (n, (_, m)) in skel.entries.iter().enumerate() {
        let g = |k: u32, i: usize| m.get(&k).and_then(|v| v.get(i)).copied().unwrap_or(0) as usize;
        let (fcount, spos, slen) = (g(1, 0), g(6, 0), g(6, 1));
        let mut baseptr = spos + slen;
        let mut sk = text
            .get(spos..baseptr)
            .ok_or_else(|| Error::Open("KF8 skeleton out of range".into()))?
            .to_vec();
        for _ in 0..fcount {
            let Some(&(ins, _, len)) = fragtbl.get(fptr) else {
                break;
            };
            let slice = text.get(baseptr..baseptr + len).unwrap_or(&[]);
            let mut at_ = ins.saturating_sub(spos).min(sk.len());
            // An insert point inside a tag: move it after that tag.
            let head_in_tag = sk[..at_].iter().rposition(|&c| c == b'<')
                > sk[..at_].iter().rposition(|&c| c == b'>');
            if head_in_tag {
                if let Some(e) = sk[at_..].iter().position(|&c| c == b'>') {
                    at_ += e + 1;
                }
            }
            sk.splice(at_..at_, slice.iter().copied());
            frag_part[fptr] = n;
            baseptr += len;
            fptr += 1;
        }
        parts.push(sk);
    }
    // resources
    let first_res = at(0x6C).unwrap_or(base + nrec + 1);
    let mut images = HashMap::new();
    let mut image_files: Vec<(String, &'static str, &[u8])> = Vec::new();
    for r in first_res..pdb.len() {
        let d = pdb.rec(r);
        if let Some((ext, mime)) = image_ext(d) {
            let n = r - first_res + 1;
            let name = format!("img{n:05}.{ext}");
            images.insert(n, name.clone());
            image_files.push((name, mime, d));
        }
    }
    let mut flows = HashMap::new();
    for j in 1..nflows {
        let f = flow(j);
        let svg = f.windows(4).any(|w| w.eq_ignore_ascii_case(b"<svg"));
        flows.insert(j, format!("flow{j:04}.{}", if svg { "svg" } else { "css" }));
    }
    let links = Links {
        parts_of_frag: &frag_part,
        images: &images,
        flows: &flows,
    };
    let dec = |b: &[u8]| decode(&links.rewrite(b), utf8);
    // metadata
    let ex = exth_records(rec0);
    let ex_s = |t: u32| -> Vec<String> {
        ex.iter()
            .filter(|(k, _)| *k == t)
            .map(|(_, v)| decode(v, utf8).trim().to_string())
            .collect()
    };
    let mut meta = Meta::default();
    if let (Some(o), Some(l)) = (u32_at(rec0, 0x54), u32_at(rec0, 0x58)) {
        let name = rec0
            .get(o as usize..(o as usize).saturating_add(l as usize))
            .map(|b| decode(b, utf8))
            .unwrap_or_default();
        if !name.trim().is_empty() {
            meta.title = Some(name.trim().to_string());
        }
    }
    if let Some(t) = ex_s(503).into_iter().next().filter(|t| !t.is_empty()) {
        meta.title = Some(t);
    }
    meta.authors = ex_s(100)
        .into_iter()
        .flat_map(|a| {
            a.split(" & ")
                .map(|s| s.trim().to_string())
                .collect::<Vec<_>>()
        })
        .filter(|a| !a.is_empty())
        .collect();
    meta.publisher = ex_s(101).into_iter().next();
    meta.description = ex_s(103).into_iter().next();
    meta.language = ex_s(524).into_iter().next();
    // navigation
    let mut nav: Vec<(String, usize, usize)> = Vec::new(); // title, level, part
    if let Some(ncx) = at(0xF4).and_then(|i| read_index(&pdb, i)) {
        for (_, m) in &ncx.entries {
            let label = m
                .get(&3)
                .and_then(|v| v.first())
                .and_then(|o| ncx.cncx.get(&(*o as usize)));
            let part = m
                .get(&6)
                .and_then(|v| v.first())
                .and_then(|f| frag_part.get(*f as usize));
            if let (Some(l), Some(&p)) = (label, part) {
                let lvl = m.get(&4).and_then(|v| v.first()).copied().unwrap_or(0) as usize;
                nav.push((decode(l, utf8), lvl, p));
            }
        }
    }
    // assemble the EPUB
    let title = meta.title.clone().unwrap_or_else(|| "Untitled".into());
    let mut opf = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?><package xmlns=\"http://www.idpf.org/2007/opf\" version=\"2.0\" unique-identifier=\"id\"><metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">");
    opf.push_str(&format!(
        "<dc:title>{}</dc:title><dc:identifier id=\"id\">rosie-kf8</dc:identifier>",
        xml_esc(&title)
    ));
    for a in &meta.authors {
        opf.push_str(&format!("<dc:creator>{}</dc:creator>", xml_esc(a)));
    }
    opf.push_str(&format!(
        "<dc:language>{}</dc:language>",
        xml_esc(meta.language.as_deref().unwrap_or("en"))
    ));
    opf.push_str("</metadata><manifest><item id=\"ncx\" href=\"toc.ncx\" media-type=\"application/x-dtbncx+xml\"/>");
    let mut spine = String::new();
    for i in 0..parts.len() {
        opf.push_str(&format!(
            "<item id=\"p{i}\" href=\"part{i:04}.xhtml\" media-type=\"application/xhtml+xml\"/>"
        ));
        spine.push_str(&format!("<itemref idref=\"p{i}\"/>"));
    }
    for (j, name) in &flows {
        let mt = if name.ends_with("svg") {
            "image/svg+xml"
        } else {
            "text/css"
        };
        opf.push_str(&format!(
            "<item id=\"f{j}\" href=\"{name}\" media-type=\"{mt}\"/>"
        ));
    }
    for (k, (name, mt, _)) in image_files.iter().enumerate() {
        opf.push_str(&format!(
            "<item id=\"i{k}\" href=\"{name}\" media-type=\"{mt}\"/>"
        ));
    }
    opf.push_str(&format!(
        "</manifest><spine toc=\"ncx\">{spine}</spine></package>"
    ));
    let mut ncx = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?><ncx xmlns=\"http://www.daisy.org/z3986/2005/ncx/\" version=\"2005-1\"><head/><docTitle><text>");
    ncx.push_str(&xml_esc(&title));
    ncx.push_str("</text></docTitle><navMap>");
    for (k, (t, _lvl, p)) in nav.iter().enumerate() {
        // Flat map: nesting from KF8 depth is dropped; the order is what the reader needs.
        ncx.push_str(&format!(
            "<navPoint id=\"n{k}\" playOrder=\"{}\"><navLabel><text>{}</text></navLabel><content src=\"part{p:04}.xhtml\"/></navPoint>",
            k + 1,
            xml_esc(t)
        ));
    }
    ncx.push_str("</navMap></ncx>");
    let mut z = ZipWriter::default();
    z.add("mimetype", b"application/epub+zip");
    z.add(
        "META-INF/container.xml",
        b"<?xml version=\"1.0\"?><container version=\"1.0\" xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\"><rootfiles><rootfile full-path=\"OEBPS/content.opf\" media-type=\"application/oebps-package+xml\"/></rootfiles></container>",
    );
    z.add("OEBPS/content.opf", opf.as_bytes());
    z.add("OEBPS/toc.ncx", ncx.as_bytes());
    for (i, p) in parts.iter().enumerate() {
        z.add(&format!("OEBPS/part{i:04}.xhtml"), dec(p).as_bytes());
    }
    for (j, name) in &flows {
        z.add(&format!("OEBPS/{name}"), dec(flow(*j)).as_bytes());
    }
    for (name, _, d) in &image_files {
        z.add(&format!("OEBPS/{name}"), d);
    }
    Ok(Book {
        epub: z.finish(),
        meta,
    })
}
