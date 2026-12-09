//! Calibre's built-in content server (`calibre-server`, "Share over the net"):
//! the JSON `/ajax` API for browsing, `/get` for covers and book files.
//!
//! Everything here blocks; call it from a worker thread.

use std::fmt;
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine;
use serde_json::{Map, Value};

use crate::storage::{CalibreBook, DeviceStorage, DirStorage};

#[derive(Debug)]
pub struct ServerError(pub String);

impl fmt::Display for ServerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ServerError {}

type Res<T> = Result<T, ServerError>;

fn err<T>(m: impl Into<String>) -> Res<T> {
    Err(ServerError(m.into()))
}

#[derive(Debug, Clone, PartialEq)]
pub struct LibraryInfo {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Libraries {
    pub list: Vec<LibraryInfo>,
    pub default: String,
}

/// A book of the server's library as `/ajax/books` describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct RemoteBook {
    pub id: u64,
    pub title: String,
    pub authors: Vec<String>,
    pub series: Option<String>,
    pub series_index: Option<f64>,
    pub tags: Vec<String>,
    /// Upper-case, e.g. `EPUB`.
    pub formats: Vec<String>,
    /// Plain text (HTML stripped).
    pub comments: String,
    pub languages: Vec<String>,
    pub raw: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Paged<T> {
    pub items: Vec<T>,
    pub total: usize,
    pub offset: usize,
}

/// A name in an author, series or tag listing.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub name: String,
    pub count: usize,
}

/// The listings the app offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Authors,
    Series,
    Tags,
}

impl Category {
    pub fn title(self) -> &'static str {
        match self {
            Category::Authors => "Authors",
            Category::Series => "Series",
            Category::Tags => "Tags",
        }
    }
    /// The search field (`authors:"=Name"`).
    pub fn field(self) -> &'static str {
        match self {
            Category::Authors => "authors",
            Category::Series => "series",
            Category::Tags => "tags",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Newest,
    Title,
    Author,
    Series,
}

impl Order {
    fn params(self) -> (&'static str, &'static str) {
        match self {
            Order::Newest => ("timestamp", "desc"),
            Order::Title => ("sort", "asc"),
            Order::Author => ("author_sort", "asc"),
            Order::Series => ("series", "asc"),
        }
    }
}

/// Our preference when a book comes in several formats: what the reader handles best.
const FORMAT_PREFERENCE: [&str; 9] = ["EPUB", "KEPUB", "AZW3", "FB2", "MOBI", "PDF", "CBZ", "TXT", "DJVU"];

pub fn best_format(formats: &[String]) -> Option<String> {
    FORMAT_PREFERENCE.iter().find(|f| formats.iter().any(|x| x.eq_ignore_ascii_case(f))).map(|s| s.to_string())
}

pub struct Server {
    base: String,
    origin: String,
    auth: Option<String>,
    agent: ureq::Agent,
}

/// "host:8080", "http://host:8080/" -> "http://host:8080".
pub fn normalize_url(url: &str) -> String {
    let u = url.trim().trim_end_matches('/');
    if u.is_empty() || u.contains("://") {
        u.to_owned()
    } else {
        format!("http://{u}")
    }
}

fn enc(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// Calibre search term matching exactly `value` in `field`.
pub fn exact_query(field: &str, value: &str) -> String {
    format!("{field}:\"={}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

fn strip_html(s: &str) -> String {
    let mut o = String::new();
    let mut tag = false;
    for c in s.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => {
                tag = false;
                if !o.ends_with(' ') && !o.is_empty() {
                    o.push(' ');
                }
            }
            c if !tag => o.push(c),
            _ => {}
        }
    }
    let o = o.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&nbsp;", " ");
    o.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Server {
    pub fn new(url: &str, user: Option<&str>, password: Option<&str>) -> Res<Server> {
        let base = normalize_url(url);
        let Some(rest) = base.strip_prefix("http://").or_else(|| base.strip_prefix("https://")) else {
            return err("enter the server address, e.g. 192.168.1.20:8080");
        };
        if rest.is_empty() {
            return err("enter the server address, e.g. 192.168.1.20:8080");
        }
        let scheme_len = base.len() - rest.len();
        let host_end = rest.find('/').map_or(base.len(), |i| scheme_len + i);
        let origin = base[..host_end].to_owned();
        let auth = user.filter(|u| !u.is_empty()).map(|u| {
            let raw = format!("{u}:{}", password.unwrap_or(""));
            format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(raw))
        });
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(30))
            .timeout_write(Duration::from_secs(30))
            .build();
        Ok(Server { base, origin, auth, agent })
    }

    fn url(&self, path: &str) -> String {
        if path.starts_with('/') {
            // Server-provided paths already carry any URL prefix.
            if !self.base[self.origin.len()..].is_empty() && !path.starts_with(&self.base[self.origin.len()..]) {
                return format!("{}{}", self.base, path);
            }
            format!("{}{}", self.origin, path)
        } else {
            format!("{}/{}", self.base, path)
        }
    }

    fn get(&self, path: &str) -> Res<ureq::Response> {
        let mut req = self.agent.get(&self.url(path));
        if let Some(a) = &self.auth {
            req = req.set("Authorization", a);
        }
        req.call().map_err(|e| match e {
            ureq::Error::Status(401, _) => ServerError("the server wants a user name and password".into()),
            ureq::Error::Status(404, _) => ServerError("not found on the server".into()),
            ureq::Error::Status(c, _) => ServerError(format!("server answered {c}")),
            ureq::Error::Transport(t) => ServerError(format!("cannot reach the server: {t}")),
        })
    }

    fn json(&self, path: &str) -> Res<Value> {
        let resp = self.get(path)?;
        let mut body = Vec::new();
        resp.into_reader().take(32 << 20).read_to_end(&mut body).map_err(|e| ServerError(format!("reading the answer: {e}")))?;
        serde_json::from_slice(&body).map_err(|e| ServerError(format!("the server's answer is not calibre's: {e}")))
    }

    pub fn libraries(&self) -> Res<Libraries> {
        let v = self.json("/ajax/library-info")?;
        let map = v.get("library_map").and_then(Value::as_object).ok_or_else(|| ServerError("no library list in the answer".into()))?;
        let list: Vec<LibraryInfo> = map.iter().map(|(id, n)| LibraryInfo { id: id.clone(), name: n.as_str().unwrap_or(id).to_owned() }).collect();
        let default = v.get("default_library").and_then(Value::as_str).map(str::to_owned).or_else(|| list.first().map(|l| l.id.clone())).unwrap_or_default();
        Ok(Libraries { list, default })
    }

    /// Authors, series and tags of a library with the URL of each listing.
    pub fn categories(&self, lib: &str) -> Res<Vec<(Category, String)>> {
        let v = self.json(&format!("/ajax/categories/{}", enc(lib)))?;
        let mut out = Vec::new();
        for c in v.as_array().into_iter().flatten() {
            let name = c.get("name").and_then(Value::as_str).unwrap_or("").to_lowercase();
            let url = c.get("url").and_then(Value::as_str);
            let cat = match name.as_str() {
                "authors" => Category::Authors,
                "series" => Category::Series,
                "tags" => Category::Tags,
                _ => continue,
            };
            if let Some(u) = url {
                out.push((cat, u.to_owned()));
            }
        }
        Ok(out)
    }

    /// One page of names of a category (`url` from [`Server::categories`]).
    pub fn category_items(&self, url: &str, offset: usize, num: usize) -> Res<Paged<Group>> {
        let sep = if url.contains('?') { '&' } else { '?' };
        let v = self.json(&format!("{url}{sep}num={num}&offset={offset}"))?;
        let items = v
            .get("items")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|i| Some(Group { name: i.get("name")?.as_str()?.to_owned(), count: i.get("count").and_then(Value::as_u64).unwrap_or(0) as usize }))
            .collect();
        Ok(Paged { items, total: v.get("total_num").and_then(Value::as_u64).unwrap_or(0) as usize, offset })
    }

    /// Search (empty query: everything), one page of books in `order`.
    pub fn search(&self, lib: &str, query: &str, order: Order, offset: usize, num: usize) -> Res<Paged<RemoteBook>> {
        let (sort, dir) = order.params();
        let v = self.json(&format!("/ajax/search/{}?query={}&sort={sort}&sort_order={dir}&num={num}&offset={offset}", enc(lib), enc(query)))?;
        let ids: Vec<u64> = v.get("book_ids").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64).collect();
        let total = v.get("total_num").and_then(Value::as_u64).unwrap_or(ids.len() as u64) as usize;
        Ok(Paged { items: self.books(lib, &ids)?, total, offset })
    }

    /// Details of the given books, in the given order.
    pub fn books(&self, lib: &str, ids: &[u64]) -> Res<Vec<RemoteBook>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let list: Vec<String> = ids.iter().map(u64::to_string).collect();
        let v = self.json(&format!("/ajax/books/{}?ids={}", enc(lib), list.join(",")))?;
        Ok(ids.iter().filter_map(|id| parse_book(*id, v.get(id.to_string())?)).collect())
    }

    /// A cover thumbnail (JPEG) fitting `w` x `h`.
    pub fn thumb(&self, lib: &str, id: u64, w: u32, h: u32) -> Res<Vec<u8>> {
        self.bytes(&format!("/get/thumb/{id}/{}?sz={w}x{h}", enc(lib)))
    }

    pub fn cover(&self, lib: &str, id: u64) -> Res<Vec<u8>> {
        self.bytes(&format!("/get/cover/{id}/{}", enc(lib)))
    }

    fn bytes(&self, path: &str) -> Res<Vec<u8>> {
        let mut b = Vec::new();
        self.get(path)?.into_reader().take(16 << 20).read_to_end(&mut b).map_err(|e| ServerError(e.to_string()))?;
        Ok(b)
    }

    /// Download the best format of `book` into `store` with its metadata and
    /// cover; returns the `lpath`. `progress(done, total)` is called while the
    /// file streams (total 0 when unknown); `stop` cancels.
    pub fn download(
        &self,
        lib: &str,
        book: &RemoteBook,
        store: &mut DirStorage,
        stop: &AtomicBool,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Res<String> {
        let Some(fmt) = best_format(&book.formats) else {
            return err("this book has no format Rosie can read");
        };
        let resp = self.get(&format!("/get/{fmt}/{}/{}", book.id, enc(lib)))?;
        let len: Option<u64> = resp.header("content-length").and_then(|v| v.parse().ok());
        let mut lpath = lpath_for(book, &fmt.to_lowercase());
        let uuid = book.raw.get("uuid").and_then(Value::as_str);
        if let Some(old) = store.books().ok().and_then(|b| b.into_iter().find(|b| b.lpath == lpath)) {
            if old.uuid() != uuid {
                lpath = format!("{}-{}", lpath.rsplit_once('.').map_or(lpath.as_str(), |x| x.0), book.id) + &format!(".{}", fmt.to_lowercase());
            }
        }
        let len = len.ok_or_else(|| ServerError("the server did not give the file size".into()))?;
        if len > store.free_space() {
            return err("no space left on the card");
        }
        struct Counting<'a, R> {
            r: R,
            done: u64,
            total: u64,
            stop: &'a AtomicBool,
            cb: &'a mut dyn FnMut(u64, u64),
            last: u64,
        }
        impl<R: Read> Read for Counting<'_, R> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.stop.load(Ordering::Relaxed) {
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
                }
                let n = self.r.read(buf)?;
                self.done += n as u64;
                if self.done - self.last >= 32 << 10 || self.done == self.total {
                    self.last = self.done;
                    (self.cb)(self.done, self.total);
                }
                Ok(n)
            }
        }
        let mut rd = Counting { r: resp.into_reader(), done: 0, total: len, stop, cb: progress, last: 0 };
        let cb = CalibreBook { lpath: lpath.clone(), metadata: device_metadata(book) };
        store.store_book(&cb, &mut rd, len).map_err(|e| ServerError(format!("saving the book: {e}")))?;
        if let Ok(jpeg) = self.thumb(lib, book.id, 300, 450) {
            if !jpeg.is_empty() {
                let _ = store.store_cover(&lpath, &jpeg);
            }
        }
        Ok(lpath)
    }
}

fn parse_book(id: u64, v: &Value) -> Option<RemoteBook> {
    let o = v.as_object()?;
    let strs = |k: &str| -> Vec<String> { o.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default() };
    let s = |k: &str| o.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
    Some(RemoteBook {
        id,
        title: s("title").unwrap_or_else(|| "Untitled".into()),
        authors: strs("authors"),
        series: s("series"),
        series_index: o.get("series_index").and_then(Value::as_f64),
        tags: strs("tags"),
        formats: strs("formats").into_iter().map(|f| f.to_uppercase()).collect(),
        comments: s("comments").map(|c| strip_html(&c)).unwrap_or_default(),
        languages: strs("languages"),
        raw: o.clone(),
    })
}

/// Calibre's device metadata dict from the server's description of a book.
pub fn device_metadata(b: &RemoteBook) -> Map<String, Value> {
    let mut m = Map::new();
    for k in ["uuid", "title", "authors", "author_sort", "series", "series_index", "tags", "languages", "publisher", "pubdate", "timestamp", "last_modified", "rating", "comments", "identifiers"] {
        if let Some(v) = b.raw.get(k).filter(|v| !v.is_null()) {
            m.insert(k.into(), v.clone());
        }
    }
    if let Some(v) = b.raw.get("sort").filter(|v| v.is_string()) {
        m.insert("title_sort".into(), v.clone());
    }
    m.insert("application_id".into(), b.id.into());
    m.entry("title").or_insert_with(|| b.title.clone().into());
    m
}

fn clean_component(s: &str, max: usize) -> String {
    let t: String = s.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c }).collect();
    let t = t.trim().trim_matches('.').trim();
    let t: String = t.chars().take(max).collect();
    if t.is_empty() { "_".into() } else { t.trim().to_owned() }
}

/// `Author/Title - Author.ext`, like Calibre's default save template.
pub fn lpath_for(b: &RemoteBook, ext: &str) -> String {
    let author = b.authors.first().map(String::as_str).unwrap_or("Unknown");
    let a = clean_component(author, 60);
    let t = clean_component(&b.title, 80);
    format!("{a}/{t} - {a}.{ext}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_and_queries() {
        assert_eq!(normalize_url(" 10.0.0.2:8080/ "), "http://10.0.0.2:8080");
        assert_eq!(normalize_url("https://x.org/cal/"), "https://x.org/cal");
        assert_eq!(exact_query("authors", "A \"B\""), "authors:\"=A \\\"B\\\"\"");
        assert_eq!(enc("a b/ü"), "a%20b%2F%C3%BC");
    }

    #[test]
    fn format_choice_and_paths() {
        let f = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(best_format(&f(&["PDF", "EPUB"])).as_deref(), Some("EPUB"));
        assert_eq!(best_format(&f(&["PDF", "MOBI"])).as_deref(), Some("MOBI"));
        assert_eq!(best_format(&f(&["LIT"])), None);
        let b = parse_book(1, &serde_json::json!({"title": "A/B: C?", "authors": ["Ann. Lee"], "comments": "<p>Hi &amp; <b>bye</b></p>"})).unwrap();
        assert_eq!(lpath_for(&b, "epub"), "Ann. Lee/A_B_ C_ - Ann. Lee.epub");
        assert_eq!(b.comments, "Hi & bye");
    }
}
