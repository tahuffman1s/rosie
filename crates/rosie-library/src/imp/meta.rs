//! Metadata readers: Calibre JSON / OPF sidecars, EPUB, FB2, plus the cover bytes.

use super::more;
use crate::Format;
use roxmltree::{Document, Node, ParsingOptions};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Default, Clone, Debug)]
pub struct Meta {
    pub title: Option<String>,
    pub sort_title: Option<String>,
    pub authors: Vec<String>,
    pub series: Option<String>,
    pub series_index: Option<f64>,
    pub tags: Vec<String>,
    pub language: Option<String>,
}

impl Meta {
    /// Fills every field this one lacks from `lower` (lower precedence).
    pub fn fill_from(&mut self, lower: Meta) {
        if self.title.is_none() {
            self.title = lower.title;
        }
        if self.sort_title.is_none() {
            self.sort_title = lower.sort_title;
        }
        if self.authors.is_empty() {
            self.authors = lower.authors;
        }
        if self.series.is_none() {
            self.series = lower.series;
            self.series_index = lower.series_index;
        }
        if self.tags.is_empty() {
            self.tags = lower.tags;
        }
        if self.language.is_none() {
            self.language = lower.language;
        }
    }
}

/// What reading a book file itself yields.
pub struct Extracted {
    /// `None` when the file could not be parsed.
    pub meta: Option<Meta>,
    pub cover: Option<Vec<u8>>,
}

pub fn derive_sort_title(title: &str) -> String {
    let t = title.trim();
    for art in ["The ", "A ", "An "] {
        if t.len() > art.len() && t.is_char_boundary(art.len()) && t[..art.len()].eq_ignore_ascii_case(art) {
            let rest = t[art.len()..].trim_start();
            if !rest.is_empty() {
                return format!("{}, {}", rest, &t[..art.len() - 1]);
            }
        }
    }
    t.to_string()
}

pub(super) fn clean(s: &str) -> Option<String> {
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

pub(super) fn parse_xml(xml: &str) -> Option<Document<'_>> {
    let opts = ParsingOptions { allow_dtd: true, ..Default::default() };
    Document::parse_with_options(xml, opts).ok()
}

pub(super) fn name_is(n: &Node, name: &str) -> bool {
    n.is_element() && n.tag_name().name() == name
}

fn child<'a, 'b>(n: Node<'a, 'b>, name: &str) -> Option<Node<'a, 'b>> {
    n.children().find(|c| name_is(c, name))
}

pub(super) fn text(n: Node) -> Option<String> {
    let t: String = n.descendants().filter(|d| d.is_text()).filter_map(|d| d.text()).collect();
    clean(&t)
}

// ---- Calibre ----

/// One book of a `metadata.calibre` file.
#[derive(Default, Clone, Debug)]
pub struct CalEntry {
    pub meta: Meta,
    /// Base64 JPEG/PNG of the `thumbnail` entry, if it has one (decoded only when used).
    pub thumb_b64: Option<String>,
}

impl CalEntry {
    /// Title and authors are known: the book file need not be read for metadata.
    pub fn complete(&self) -> bool {
        self.meta.title.is_some() && !self.meta.authors.is_empty()
    }

    pub fn thumbnail(&self) -> Option<Vec<u8>> {
        use base64::Engine;
        let b = self.thumb_b64.as_deref()?;
        base64::engine::general_purpose::STANDARD.decode(b).ok()
    }
}

/// A parsed `metadata.calibre`; keys are the absolute book paths.
pub type CalMap = HashMap<PathBuf, CalEntry>;

/// Largest `thumbnail` kept per book (base64 length); bigger ones are skipped.
const MAX_THUMB_B64: usize = 400_000;

/// The fields Rosie uses of one `metadata.calibre` item; everything else (the large
/// `user_metadata`, ...) is skipped by the parser without being built.
#[derive(serde::Deserialize)]
struct RawItem {
    lpath: Option<serde_json::Value>,
    title: Option<serde_json::Value>,
    title_sort: Option<serde_json::Value>,
    authors: Option<serde_json::Value>,
    series: Option<serde_json::Value>,
    series_index: Option<serde_json::Value>,
    tags: Option<serde_json::Value>,
    device_collections: Option<serde_json::Value>,
    languages: Option<serde_json::Value>,
    thumbnail: Option<serde_json::Value>,
}

/// Parses `dir/metadata.calibre` (`lpath`s are relative to `dir`). Empty when it is
/// missing or not a JSON list.
pub fn load_calibre_file(dir: &Path) -> CalMap {
    match std::fs::read(dir.join("metadata.calibre")) {
        Ok(data) => parse_calibre(dir, &data),
        Err(_) => CalMap::new(),
    }
}

pub fn parse_calibre(dir: &Path, data: &[u8]) -> CalMap {
    let mut map = CalMap::new();
    // The fast path builds only the fields above; a file with odd items (not objects,
    // wrong types) is parsed again in full and its odd items are skipped.
    let items: Vec<RawItem> = match serde_json::from_slice::<Vec<RawItem>>(data) {
        Ok(v) => v,
        Err(_) => match serde_json::from_slice::<Vec<serde_json::Value>>(data) {
            Ok(v) => v.into_iter().filter_map(|x| serde_json::from_value(x).ok()).collect(),
            Err(_) => return map,
        },
    };
    let none = serde_json::Value::Null;
    let strs = |v: &Option<serde_json::Value>| -> Vec<String> {
        v.as_ref()
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str()).filter_map(clean).collect())
            .unwrap_or_default()
    };
    let s = |v: &Option<serde_json::Value>| v.as_ref().unwrap_or(&none).as_str().and_then(clean);
    for it in items {
        let Some(lpath) = it.lpath.as_ref().and_then(|v| v.as_str()) else { continue };
        // Tags, then the device collections Calibre keeps for the book (no duplicates).
        let mut tags = strs(&it.tags);
        for c in strs(&it.device_collections) {
            if !tags.contains(&c) {
                tags.push(c);
            }
        }
        // `thumbnail` is [width, height, base64 image].
        let thumb_b64 = it
            .thumbnail
            .as_ref()
            .and_then(|t| t.as_array())
            .and_then(|t| t.get(2))
            .and_then(|v| v.as_str())
            .filter(|b| !b.is_empty() && b.len() <= MAX_THUMB_B64)
            .map(str::to_string);
        let series = s(&it.series);
        let m = Meta {
            title: s(&it.title),
            sort_title: s(&it.title_sort),
            authors: strs(&it.authors),
            series_index: if series.is_some() { it.series_index.as_ref().and_then(|v| v.as_f64()) } else { None },
            series,
            tags,
            language: strs(&it.languages).into_iter().next(),
        };
        let rel = lpath.replace('\\', "/");
        let rel = rel.trim_start_matches('/');
        if rel.split('/').any(|c| c == "..") {
            continue;
        }
        map.insert(dir.join(rel), CalEntry { meta: m, thumb_b64 });
    }
    map
}

// ---- OPF ----

pub struct Opf {
    pub meta: Meta,
    /// Cover image href as written in the manifest.
    pub cover_href: Option<String>,
}

pub fn parse_opf(xml: &str) -> Option<Opf> {
    let doc = parse_xml(xml)?;
    let root = doc.root_element();
    let md = child(root, "metadata")?;
    let mut m = Meta::default();
    let mut cover_id = None;
    let mut collection: Option<(Option<String>, String)> = None; // (xml id, name)
    let mut calibre_series = None;
    for n in md.children().filter(|n| n.is_element()) {
        match n.tag_name().name() {
            "title" if m.title.is_none() => m.title = text(n),
            "creator" => {
                if let Some(t) = text(n) {
                    m.authors.push(t)
                }
            }
            "language" if m.language.is_none() => m.language = text(n),
            "subject" => {
                if let Some(t) = text(n) {
                    m.tags.push(t)
                }
            }
            "meta" => {
                let content = n.attribute("content");
                match (n.attribute("name"), n.attribute("property")) {
                    (Some("calibre:series"), _) => calibre_series = content.and_then(clean),
                    (Some("calibre:series_index"), _) => {
                        m.series_index = content.and_then(|c| c.trim().parse().ok())
                    }
                    (Some("calibre:title_sort"), _) => m.sort_title = content.and_then(clean),
                    (Some("cover"), _) => cover_id = content.map(|s| s.to_string()),
                    (_, Some("belongs-to-collection")) if collection.is_none() => {
                        if let Some(t) = text(n) {
                            collection = Some((n.attribute("id").map(|s| s.to_string()), t));
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    if let Some(s) = calibre_series {
        m.series = Some(s);
    } else if let Some((id, name)) = collection {
        m.series = Some(name);
        if m.series_index.is_none() {
            if let Some(id) = id {
                let target = format!("#{id}");
                m.series_index = md
                    .children()
                    .filter(|n| name_is(n, "meta"))
                    .find(|n| {
                        n.attribute("refines") == Some(target.as_str())
                            && n.attribute("property") == Some("group-position")
                    })
                    .and_then(|n| text(n))
                    .and_then(|t| t.parse().ok());
            }
        }
    }
    if m.series.is_none() {
        m.series_index = None;
    }
    // Cover.
    let mut cover_href = None;
    if let Some(man) = child(root, "manifest") {
        let items: Vec<Node> = man.children().filter(|n| name_is(n, "item")).collect();
        let by_id = cover_id.as_ref().and_then(|id| items.iter().find(|i| i.attribute("id") == Some(id.as_str())));
        let by_prop = items.iter().find(|i| {
            i.attribute("properties").map_or(false, |p| p.split_whitespace().any(|w| w == "cover-image"))
        });
        let by_name = items.iter().find(|i| {
            let img = i.attribute("media-type").map_or(false, |t| t.starts_with("image/"));
            let id = i.attribute("id").unwrap_or("").to_ascii_lowercase();
            let href = i.attribute("href").unwrap_or("").to_ascii_lowercase();
            img && (id.contains("cover") || href.contains("cover"))
        });
        cover_href = by_id.or(by_prop).or(by_name).and_then(|i| i.attribute("href")).map(|s| s.to_string());
    }
    Some(Opf { meta: m, cover_href })
}

// ---- helpers for zip ----

pub(super) fn read_entry<R: Read + std::io::Seek>(z: &mut zip::ZipArchive<R>, name: &str) -> Option<Vec<u8>> {
    let f = z.by_name(name).ok()?;
    let mut buf = Vec::new();
    f.take(64 << 20).read_to_end(&mut buf).ok()?;
    Some(buf)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() && s.is_char_boundary(i + 1) && s.is_char_boundary(i + 3) {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn resolve(base_dir: &str, href: &str) -> String {
    let href = href.split('#').next().unwrap_or("");
    let mut parts: Vec<&str> = base_dir.split('/').filter(|s| !s.is_empty()).collect();
    let decoded = percent_decode(href);
    for seg in decoded.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

// ---- formats ----

pub fn read_book(path: &Path, format: Format) -> Extracted {
    let r = match format {
        Format::Epub => read_epub(path),
        Format::Cbz => read_cbz(path),
        Format::Fb2 => read_fb2(path),
        Format::Fbz => read_fbz(path),
        Format::Mobi | Format::Azw3 => more::read_mobi(path),
        Format::Docx => more::read_docx(path),
        Format::Odt => more::read_odt(path),
        Format::Html => more::read_html(path),
        Format::Rtf => more::read_rtf(path),
        Format::Txt | Format::Cbr | Format::Djvu => {
            Some(Extracted { meta: Some(more::from_file_name(path)), cover: None })
        }
        Format::Pdf => Some(Extracted { meta: Some(Meta::default()), cover: None }),
    };
    r.unwrap_or(Extracted { meta: None, cover: None })
}

fn read_epub(path: &Path) -> Option<Extracted> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(path).ok()?).ok()?;
    let container = String::from_utf8(read_entry(&mut z, "META-INF/container.xml")?).ok()?;
    let opf_path = {
        let doc = parse_xml(&container)?;
        let rf = doc.descendants().find(|n| name_is(n, "rootfile"))?;
        rf.attribute("full-path")?.to_string()
    };
    let opf_xml = String::from_utf8_lossy(&read_entry(&mut z, &opf_path)?).into_owned();
    let opf = parse_opf(&opf_xml)?;
    let dir = opf_path.rsplit_once('/').map(|x| x.0).unwrap_or("");
    let cover = opf.cover_href.as_deref().and_then(|h| {
        read_entry(&mut z, &resolve(dir, h)).or_else(|| read_entry(&mut z, &resolve("", h)))
    });
    Some(Extracted { meta: Some(opf.meta), cover })
}

fn is_image_name(n: &str) -> bool {
    let l = n.to_ascii_lowercase();
    [".jpg", ".jpeg", ".png", ".gif", ".webp"].iter().any(|e| l.ends_with(e))
}

/// Largest cover image entry read from a comic (uncompressed bytes).
const MAX_COVER_BYTES: u64 = 24 << 20;

fn read_cbz(path: &Path) -> Option<Extracted> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(path).ok()?).ok()?;
    let mut names: Vec<String> = z
        .file_names()
        .filter_map(|n| n.ok())
        .filter(|n| !n.ends_with('/') && !n.starts_with("__MACOSX") && is_image_name(n))
        .map(|s| s.to_string())
        .collect();
    names.sort_by_key(|n| n.to_ascii_lowercase());
    // The first page only, and not one too big to decode on the device.
    let cover = names
        .first()
        .filter(|n| z.by_name(n).map(|e| e.size() <= MAX_COVER_BYTES).unwrap_or(false))
        .and_then(|n| read_entry(&mut z, n));
    let info = z.file_names().filter_map(|n| n.ok()).find(|n| n.eq_ignore_ascii_case("ComicInfo.xml")).map(|n| n.to_string());
    let meta = info
        .and_then(|n| read_entry(&mut z, &n))
        .and_then(|b| more::comic_info(&String::from_utf8_lossy(&b)))
        .unwrap_or_default();
    Some(Extracted { meta: Some(meta), cover })
}

fn read_fb2(path: &Path) -> Option<Extracted> {
    parse_fb2(&String::from_utf8(std::fs::read(path).ok()?).ok()?)
}

fn read_fbz(path: &Path) -> Option<Extracted> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(path).ok()?).ok()?;
    let name = z.file_names().filter_map(|n| n.ok()).find(|n| n.to_ascii_lowercase().ends_with(".fb2"))?.to_string();
    parse_fb2(&String::from_utf8(read_entry(&mut z, &name)?).ok()?)
}

fn parse_fb2(xml: &str) -> Option<Extracted> {
    let doc = parse_xml(xml)?;
    let desc = doc.descendants().find(|n| name_is(n, "description"))?;
    let ti = child(desc, "title-info")?;
    let mut m = Meta::default();
    m.title = child(ti, "book-title").and_then(text);
    for a in ti.children().filter(|n| name_is(n, "author")) {
        let parts: Vec<String> = ["first-name", "middle-name", "last-name"]
            .iter()
            .filter_map(|k| child(a, k).and_then(text))
            .collect();
        let name = if parts.is_empty() { child(a, "nickname").and_then(text) } else { Some(parts.join(" ")) };
        if let Some(n) = name {
            m.authors.push(n);
        }
    }
    m.tags = ti.children().filter(|n| name_is(n, "genre")).filter_map(text).collect();
    m.language = child(ti, "lang").and_then(text);
    if let Some(seq) = child(ti, "sequence") {
        m.series = seq.attribute("name").and_then(clean);
        if m.series.is_some() {
            m.series_index = seq.attribute("number").and_then(|n| n.trim().parse().ok());
        }
    }
    let cover = child(ti, "coverpage")
        .and_then(|cp| cp.descendants().find(|n| name_is(n, "image")))
        .and_then(|img| img.attributes().find(|a| a.name() == "href").map(|a| a.value().trim_start_matches('#').to_string()))
        .and_then(|id| {
            let bin = doc.descendants().find(|n| name_is(n, "binary") && n.attribute("id") == Some(id.as_str()))?;
            use base64::Engine;
            let raw: String = bin.text()?.chars().filter(|c| !c.is_whitespace()).collect();
            base64::engine::general_purpose::STANDARD.decode(raw).ok()
        });
    Some(Extracted { meta: Some(m), cover })
}
