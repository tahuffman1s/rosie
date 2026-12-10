//! Metadata readers: Calibre JSON / OPF sidecars, EPUB, FB2, plus the cover bytes.

use super::zipdir::Zip;
use super::{cio, more};
use crate::Format;
use roxmltree::{Document, Node, ParsingOptions};
use std::collections::HashMap;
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
    /// Calibre's uuid of the book, when the file carries one (EPUB OPF identifier).
    pub uuid: Option<String>,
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
        if self.uuid.is_none() {
            self.uuid = lower.uuid;
        }
    }
}

/// What reading a book file itself yields.
pub struct Extracted {
    /// `None` when the file could not be parsed.
    pub meta: Option<Meta>,
    /// Reads the book's own cover when called; `None` when the book has none.
    pub cover: Option<CoverFn>,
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

/// One book of a `metadata.calibre` file (or of a Calibre library's `metadata.db`).
#[derive(Default, Clone, Debug)]
pub struct CalEntry {
    pub meta: Meta,
    /// Base64 JPEG/PNG of the `thumbnail` entry, if it has one (decoded only when used).
    pub thumb_b64: Option<String>,
    /// Calibre's book uuid.
    pub uuid: Option<String>,
    /// File size Calibre recorded, if any.
    pub size: Option<u64>,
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

/// Folding for tolerant name matching: lower case, `\\` as `/`, accents and combining
/// marks dropped (so NFC and NFD spellings of one name, and names differing only in
/// case, fold the same). Not a full Unicode normalization: Latin letters are what file
/// systems and Calibre disagree on in practice.
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let c = if c == '\\' { '/' } else { c };
        if ('\u{300}'..='\u{36f}').contains(&c) {
            continue;
        }
        match base_letter(c) {
            Some(b) => out.push_str(b),
            None => out.extend(c.to_lowercase()),
        }
    }
    out
}

/// The base letters of a precomposed Latin letter (lower case), for `fold`.
fn base_letter(c: char) -> Option<&'static str> {
    const TABLE: &[(char, &str)] = &[
        ('à', "a"), ('á', "a"), ('â', "a"), ('ã', "a"), ('ä', "a"), ('å', "a"), ('ā', "a"), ('ă', "a"), ('ą', "a"),
        ('ç', "c"), ('ć', "c"), ('ĉ', "c"), ('ċ', "c"), ('č', "c"), ('ď', "d"),
        ('è', "e"), ('é', "e"), ('ê', "e"), ('ë', "e"), ('ē', "e"), ('ĕ', "e"), ('ė', "e"), ('ę', "e"), ('ě', "e"),
        ('ĝ', "g"), ('ğ', "g"), ('ġ', "g"), ('ģ', "g"), ('ĥ', "h"),
        ('ì', "i"), ('í', "i"), ('î', "i"), ('ï', "i"), ('ĩ', "i"), ('ī', "i"), ('ĭ', "i"), ('į', "i"),
        ('ĵ', "j"), ('ķ', "k"), ('ĺ', "l"), ('ļ', "l"), ('ľ', "l"),
        ('ñ', "n"), ('ń', "n"), ('ņ', "n"), ('ň', "n"),
        ('ò', "o"), ('ó', "o"), ('ô', "o"), ('õ', "o"), ('ö', "o"), ('ō', "o"), ('ŏ', "o"), ('ő', "o"),
        ('ŕ', "r"), ('ŗ', "r"), ('ř', "r"), ('ś', "s"), ('ŝ', "s"), ('ş', "s"), ('š', "s"),
        ('ţ', "t"), ('ť', "t"),
        ('ù', "u"), ('ú', "u"), ('û', "u"), ('ü', "u"), ('ũ', "u"), ('ū', "u"), ('ŭ', "u"), ('ů', "u"), ('ű', "u"), ('ų', "u"),
        ('ŵ', "w"), ('ý', "y"), ('ÿ', "y"), ('ŷ', "y"), ('ź', "z"), ('ż', "z"), ('ž', "z"),
    ];
    let mut l = c.to_lowercase();
    let lc = l.next()?;
    if l.next().is_some() || lc.is_ascii() {
        return None;
    }
    TABLE.iter().find(|(k, _)| *k == lc).map(|(_, v)| *v)
}

/// Key for matching a book by title and first author when its path differs.
pub fn title_author_key(title: &str, author: &str) -> String {
    let squash = |s: &str| fold(s).chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    format!("{}\u{1}{}", squash(title), squash(author))
}

/// Parsed Calibre metadata of one folder: entries by absolute book path, with tolerant
/// lookups (folded path, uuid, title + author) for books whose path differs from what
/// Calibre recorded.
#[derive(Default, Clone, Debug)]
pub struct CalMap {
    exact: HashMap<PathBuf, CalEntry>,
    folded: HashMap<String, PathBuf>,
    by_uuid: HashMap<String, PathBuf>,
    /// title+author key -> paths (several when Calibre lists duplicates).
    by_title: HashMap<String, Vec<PathBuf>>,
}

impl CalMap {
    pub fn new() -> CalMap {
        CalMap::default()
    }

    /// Adds an entry; an existing one under the same path is replaced.
    pub fn insert(&mut self, path: PathBuf, e: CalEntry) {
        self.folded.insert(fold(&path.to_string_lossy()), path.clone());
        if let Some(u) = &e.uuid {
            self.by_uuid.insert(u.trim().to_ascii_lowercase(), path.clone());
        }
        if let (Some(t), Some(a)) = (&e.meta.title, e.meta.authors.first()) {
            let v = self.by_title.entry(title_author_key(t, a)).or_default();
            if !v.contains(&path) {
                v.push(path.clone());
            }
        }
        self.exact.insert(path, e);
    }




    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.exact.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.exact.is_empty()
    }

    #[cfg(test)]
    pub fn get_exact(&self, path: &Path) -> Option<&CalEntry> {
        self.exact.get(path)
    }

    /// The entry for `path`: exactly, else ignoring case, accents and NFC/NFD.
    /// Returns the path Calibre recorded with it.
    pub fn get(&self, path: &Path) -> Option<(&Path, &CalEntry)> {
        if let Some((k, e)) = self.exact.get_key_value(path) {
            return Some((k.as_path(), e));
        }
        let k = self.folded.get(&fold(&path.to_string_lossy()))?;
        self.exact.get(k).map(|e| (k.as_path(), e))
    }

    pub fn by_uuid(&self, uuid: &str) -> Option<(&Path, &CalEntry)> {
        let k = self.by_uuid.get(&uuid.trim().to_ascii_lowercase())?;
        self.exact.get(k).map(|e| (k.as_path(), e))
    }

    /// Entries with this title and first author (folded).
    pub fn by_title_author(&self, title: &str, author: &str) -> Vec<(&Path, &CalEntry)> {
        self.by_title
            .get(&title_author_key(title, author))
            .map(|v| v.iter().filter_map(|k| self.exact.get(k).map(|e| (k.as_path(), e))).collect())
            .unwrap_or_default()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Path, &CalEntry)> {
        self.exact.iter().map(|(k, e)| (k.as_path(), e))
    }

    /// Adds `other`'s entries that this one lacks (this one wins).
    pub fn merge_lower(&mut self, other: CalMap) {
        for (k, e) in other.exact {
            if self.get(&k).is_none() {
                self.insert(k, e);
            }
        }
    }
}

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
    uuid: Option<serde_json::Value>,
    size: Option<serde_json::Value>,
    /// Category name -> items; a book's non-empty categories count as its collections.
    user_categories: Option<serde_json::Value>,
    /// Custom columns; a `#collections` (or `#collection`) one counts as collections.
    user_metadata: Option<serde_json::Value>,
}

/// The values of a `#collections` custom column in `user_metadata`, if the book has one.
fn custom_collections(um: Option<&serde_json::Value>) -> Vec<String> {
    let Some(um) = um.and_then(|v| v.as_object()) else { return Vec::new() };
    let mut out = Vec::new();
    for (k, col) in um {
        let k = k.trim_start_matches('#').to_ascii_lowercase();
        if k != "collections" && k != "collection" {
            continue;
        }
        match col.get("#value#") {
            Some(serde_json::Value::Array(a)) => out.extend(a.iter().filter_map(|x| x.as_str()).filter_map(clean)),
            Some(serde_json::Value::String(s)) => out.extend(s.split(',').filter_map(clean)),
            _ => {}
        }
    }
    out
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
    // A number, or a number written as a string ("2", "1.5").
    let num = |v: &serde_json::Value| v.as_f64().or_else(|| v.as_str().and_then(|t| t.trim().parse().ok())).filter(|x: &f64| x.is_finite());
    for it in items {
        let Some(lpath) = it.lpath.as_ref().and_then(|v| v.as_str()) else { continue };
        // Tags, then the device collections Calibre keeps for the book, a collections
        // column and user categories (no duplicates).
        let mut tags = strs(&it.tags);
        let mut more = strs(&it.device_collections);
        more.extend(custom_collections(it.user_metadata.as_ref()));
        if let Some(uc) = it.user_categories.as_ref().and_then(|v| v.as_object()) {
            for (name, items) in uc {
                if items.as_array().is_some_and(|a| !a.is_empty()) {
                    more.extend(clean(name));
                }
            }
        }
        for c in more {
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
            series_index: if series.is_some() { it.series_index.as_ref().and_then(num) } else { None },
            series,
            tags,
            language: strs(&it.languages).into_iter().next(),
            uuid: None,
        };
        let rel = lpath.replace('\\', "/");
        let rel = rel.trim_start_matches('/');
        if rel.is_empty() || rel.split('/').any(|c| c == "..") {
            continue;
        }
        let uuid = s(&it.uuid);
        let size = it.size.as_ref().and_then(|v| v.as_u64());
        map.insert(dir.join(rel), CalEntry { meta: m, thumb_b64, uuid, size });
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
            "identifier" => {
                // Calibre writes its uuid as <dc:identifier opf:scheme="calibre" id="calibre_id"> /
                // id="uuid_id"; take one that looks like a uuid.
                let scheme = n.attributes().find(|a| a.name() == "scheme").map(|a| a.value().to_ascii_lowercase());
                let id = n.attribute("id").unwrap_or("").to_ascii_lowercase();
                if let Some(t) = text(n) {
                    let t = t.trim_start_matches("urn:uuid:").to_string();
                    let looks = t.len() == 36 && t.chars().filter(|c| *c == '-').count() == 4 && t.chars().all(|c| c == '-' || c.is_ascii_hexdigit());
                    if looks && (scheme.as_deref() == Some("calibre") || id.contains("uuid") || id.contains("calibre")) {
                        m.uuid = Some(t.to_ascii_lowercase());
                    }
                }
            }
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

/// Largest entry read from a zip book (inflated).
pub(super) const MAX_ENTRY: u64 = 64 << 20;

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

/// Reads the book's own cover when asked (the file stays open until then, so it is not
/// opened or scanned twice).
pub type CoverFn = Box<dyn FnOnce() -> Option<Vec<u8>>>;

/// Reads the metadata of a book file and prepares its cover. Nothing but what that needs
/// is read: the cover itself only when the returned `cover` is called.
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
        // Nothing inside: the file and folder names (`heur`) describe them.
        Format::Txt | Format::Cbr | Format::Djvu => Some(Extracted { meta: Some(Meta::default()), cover: None }),
        Format::Pdf => Some(Extracted { meta: Some(Meta::default()), cover: None }),
    };
    r.unwrap_or(Extracted { meta: None, cover: None })
}

fn read_epub(path: &Path) -> Option<Extracted> {
    let mut z = Zip::open(path)?;
    let container = String::from_utf8(z.read("META-INF/container.xml", MAX_ENTRY)?).ok()?;
    let opf_path = {
        let doc = parse_xml(&container)?;
        let rf = doc.descendants().find(|n| name_is(n, "rootfile"))?;
        rf.attribute("full-path")?.to_string()
    };
    let opf_xml = String::from_utf8_lossy(&z.read(&opf_path, MAX_ENTRY)?).into_owned();
    let opf = parse_opf(&opf_xml)?;
    let dir = opf_path.rsplit_once('/').map(|x| x.0).unwrap_or("").to_string();
    let cover: Option<CoverFn> = opf.cover_href.map(|h| {
        Box::new(move || {
            let first = resolve(&dir, &h);
            z.read(&first, MAX_ENTRY).or_else(|| z.read(&resolve("", &h), MAX_ENTRY))
        }) as CoverFn
    });
    Some(Extracted { meta: Some(opf.meta), cover })
}

fn is_image_name(n: &str) -> bool {
    let l = n.to_ascii_lowercase();
    [".jpg", ".jpeg", ".png", ".gif", ".webp"].iter().any(|e| l.ends_with(e))
}

/// Largest cover image entry read from a comic (uncompressed bytes).
const MAX_COVER_BYTES: u64 = 24 << 20;

/// Order of page names as a reader shows them: case ignored, runs of digits by value
/// (`page2` before `page10`).
fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (a, b) = (a.to_ascii_lowercase(), b.to_ascii_lowercase());
    let (mut x, mut y) = (a.as_bytes(), b.as_bytes());
    while let (Some(&c), Some(&d)) = (x.first(), y.first()) {
        if c.is_ascii_digit() && d.is_ascii_digit() {
            let (nx, ny) = (x.iter().take_while(|c| c.is_ascii_digit()).count(), y.iter().take_while(|c| c.is_ascii_digit()).count());
            let (dx, dy) = (x[..nx].iter().position(|&c| c != b'0').map_or(&x[nx..nx], |p| &x[p..nx]), y[..ny].iter().position(|&c| c != b'0').map_or(&y[ny..ny], |p| &y[p..ny]));
            let o = dx.len().cmp(&dy.len()).then_with(|| dx.cmp(dy));
            if o != std::cmp::Ordering::Equal {
                return o;
            }
            (x, y) = (&x[nx..], &y[ny..]);
        } else if c != d {
            return c.cmp(&d);
        } else {
            (x, y) = (&x[1..], &y[1..]);
        }
    }
    x.len().cmp(&y.len())
}

fn read_cbz(path: &Path) -> Option<Extracted> {
    let mut z = Zip::open(path)?;
    let names = z.names();
    // The first page by name, from the directory alone, and not one too big to decode on
    // the device.
    let first = names
        .iter()
        .filter(|(n, _)| !n.ends_with('/') && !n.starts_with("__MACOSX") && is_image_name(n))
        .min_by(|a, b| natural_cmp(&a.0, &b.0))
        .filter(|(_, size)| *size <= MAX_COVER_BYTES)
        .map(|(n, _)| n.clone());
    let info = names.iter().find(|(n, _)| n.eq_ignore_ascii_case("ComicInfo.xml")).map(|(n, _)| n.clone());
    let meta = info
        .and_then(|n| z.read(&n, MAX_ENTRY))
        .and_then(|b| more::comic_info(&String::from_utf8_lossy(&b)))
        .unwrap_or_default();
    let cover: Option<CoverFn> = first.map(|n| Box::new(move || z.read(&n, MAX_COVER_BYTES)) as CoverFn);
    Some(Extracted { meta: Some(meta), cover })
}

/// FB2 starts with its `<description>`: the head of the file gives the metadata, and the
/// cover (a base64 `<binary>` after the text) is looked for only when asked for.
fn read_fb2(path: &Path) -> Option<Extracted> {
    use std::io::Read;
    let mut f = cio::open(path).ok()?;
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = 16 << 10;
    let end = loop {
        let at = buf.len();
        buf.resize(at + chunk, 0);
        let n = f.read(&mut buf[at..]).ok()?;
        buf.truncate(at + n);
        if let Some(e) = description_end(&buf, at.saturating_sub(32)) {
            break e;
        }
        if n == 0 {
            return None;
        }
        chunk = 64 << 10;
    };
    let root = root_tag(&buf)?;
    let mut head = buf[..end].to_vec();
    head.extend_from_slice(format!("</{root}>").as_bytes());
    let doc_xml = String::from_utf8(head).ok()?;
    let doc = parse_xml(&doc_xml)?;
    let (meta, cover_id) = fb2_info(&doc)?;
    let rest = buf.split_off(end);
    let cover: Option<CoverFn> = cover_id.map(|id| Box::new(move || scan_binary(f, rest, &id)) as CoverFn);
    Some(Extracted { meta: Some(meta), cover })
}

/// Where the first `</description>` (any prefix) ends in `b`, searching from `from`.
fn description_end(b: &[u8], from: usize) -> Option<usize> {
    const KEY: &[u8] = b"description>";
    let mut at = from;
    while let Some(i) = b.get(at..)?.windows(KEY.len()).position(|w| w == KEY) {
        let end = at + i + KEY.len();
        let mut p = at + i;
        while p > 0 && (b[p - 1].is_ascii_alphanumeric() || matches!(b[p - 1], b':' | b'_' | b'-')) {
            p -= 1;
        }
        if p >= 2 && &b[p - 2..p] == b"</" {
            return Some(end);
        }
        at = end;
    }
    None
}

/// The name of the document's root element as written (with its prefix).
fn root_tag(b: &[u8]) -> Option<String> {
    let mut i = 0;
    while let Some(p) = b[i..].iter().position(|&c| c == b'<') {
        let s = i + p + 1;
        if b.get(s).is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_') {
            let e = b[s..].iter().position(|c| c.is_ascii_whitespace() || matches!(c, b'>' | b'/'))?;
            return String::from_utf8(b[s..s + e].to_vec()).ok();
        }
        i = s;
    }
    None
}

/// The decoded content of `<binary id="id">` read on from `f`; `buf` is what was read past
/// the description already. The file is read once, front to back, 256 KiB at a time.
fn scan_binary(mut f: cio::Counted, mut buf: Vec<u8>, id: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    use std::io::Read;
    const CHUNK: usize = 256 << 10;
    let mut eof = false;
    let mut more = |buf: &mut Vec<u8>| -> bool {
        if eof {
            return false;
        }
        let at = buf.len();
        buf.resize(at + CHUNK, 0);
        let n = f.read(&mut buf[at..]).unwrap_or(0);
        buf.truncate(at + n);
        eof = n == 0;
        n > 0
    };
    let find = |b: &[u8], from: usize, key: &[u8]| b.get(from..).and_then(|s| s.windows(key.len()).position(|w| w == key)).map(|i| i + from);
    let mut at = 0;
    loop {
        let Some(t) = find(&buf, at, b"binary") else {
            // Keep the last bytes (a tag may straddle two chunks) and read on.
            let keep = buf.len().saturating_sub(16);
            buf.drain(..keep);
            at = 0;
            if !more(&mut buf) {
                return None;
            }
            continue;
        };
        // A `<binary` (or `<prefix:binary`) tag, not the word in some text.
        if t == 0 || !matches!(buf[t - 1], b'<' | b':') {
            at = t + 6;
            continue;
        }
        let gt = loop {
            if let Some(g) = find(&buf, t, b">") {
                break g;
            }
            if !more(&mut buf) {
                return None;
            }
        };
        let tag = String::from_utf8_lossy(&buf[t..gt]).into_owned();
        if !["\"", "'"].iter().any(|q| tag.contains(&format!("id={q}{id}{q}"))) {
            at = gt + 1;
            continue;
        }
        let end = loop {
            if let Some(e) = find(&buf, gt + 1, b"<") {
                break e;
            }
            if !more(&mut buf) {
                break buf.len();
            }
        };
        let raw: Vec<u8> = buf[gt + 1..end].iter().copied().filter(|c| !c.is_ascii_whitespace()).collect();
        return base64::engine::general_purpose::STANDARD.decode(raw).ok();
    }
}

fn read_fbz(path: &Path) -> Option<Extracted> {
    let mut z = Zip::open(path)?;
    let name = z.names().into_iter().map(|n| n.0).find(|n| n.to_ascii_lowercase().ends_with(".fb2"))?;
    let xml = String::from_utf8(z.read(&name, MAX_ENTRY)?).ok()?;
    let doc = parse_xml(&xml)?;
    let (meta, cover_id) = fb2_info(&doc)?;
    let cover = cover_id.and_then(|id| fb2_binary(&doc, &id));
    Some(Extracted { meta: Some(meta), cover: cover.map(|c| Box::new(move || Some(c)) as CoverFn) })
}

/// Title, authors, ... and the id of the cover `<binary>` from an FB2 document's description.
fn fb2_info(doc: &Document) -> Option<(Meta, Option<String>)> {
    let desc = doc.descendants().find(|n| name_is(n, "description"))?;
    let ti = child(desc, "title-info")?;
    let mut m = Meta { title: child(ti, "book-title").and_then(text), ..Default::default() };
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
    let cover_id = child(ti, "coverpage")
        .and_then(|cp| cp.descendants().find(|n| name_is(n, "image")))
        .and_then(|img| img.attributes().find(|a| a.name() == "href").map(|a| a.value().trim_start_matches('#').to_string()));
    Some((m, cover_id))
}

/// The decoded `<binary id="id">` of a whole FB2 document.
fn fb2_binary(doc: &Document, id: &str) -> Option<Vec<u8>> {
    let bin = doc.descendants().find(|n| name_is(n, "binary") && n.attribute("id") == Some(id))?;
    use base64::Engine;
    let raw: String = bin.text()?.chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD.decode(raw).ok()
}

#[cfg(test)]
mod tests {
    use super::natural_cmp;

    #[test]
    fn pages_sort_the_way_a_reader_shows_them() {
        let mut v = vec!["page10.jpg", "Page2.jpg", "page1.jpg", "page01b.jpg", "cover.jpg", "page9.jpg"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["cover.jpg", "page1.jpg", "page01b.jpg", "Page2.jpg", "page9.jpg", "page10.jpg"]);
    }
}
