//! OpenDocument text (ODT) to HTML: paragraphs, headings, bold/italic (from the
//! automatic and named styles), lists, tables, links, line breaks, tabs, and images from
//! `Pictures/` as data URIs. `meta.xml` gives the metadata. Zip entries are read through
//! the MuPDF shim.

use crate::Meta;
use std::collections::HashMap;
use std::ffi::{c_char, CString};
use std::path::Path;

extern "C" {
    fn rr_zip_read(
        path: *const c_char,
        name: *const c_char,
        out: *mut *mut u8,
        len: *mut usize,
    ) -> i32;
    fn rr_free(p: *mut std::ffi::c_void);
}

pub fn zip_entry(path: &Path, name: &str) -> Option<Vec<u8>> {
    use std::os::unix::ffi::OsStrExt;
    let p = CString::new(path.as_os_str().as_bytes()).ok()?;
    let n = CString::new(name).ok()?;
    let mut out: *mut u8 = std::ptr::null_mut();
    let mut len = 0usize;
    // SAFETY: the shim fills out/len on success; the buffer is copied then freed.
    unsafe {
        if rr_zip_read(p.as_ptr(), n.as_ptr(), &mut out, &mut len) != 0 || out.is_null() {
            return None;
        }
        let v = std::slice::from_raw_parts(out, len).to_vec();
        rr_free(out as *mut _);
        Some(v)
    }
}

// ---- a small XML tokenizer ----------------------------------------------------------

#[derive(Debug)]
enum Tok {
    Open(String, Vec<(String, String)>, bool), // name, attrs, self-closing
    Close(String),
    Text(String),
}

fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(e) = rest.find(';') else { break };
        let ent = &rest[1..e];
        match ent {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ => {
                let n = ent
                    .strip_prefix("#x")
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .or_else(|| ent.strip_prefix('#').and_then(|d| d.parse().ok()));
                if let Some(c) = n.and_then(char::from_u32) {
                    out.push(c);
                }
            }
        }
        rest = &rest[e + 1..];
    }
    out.push_str(rest);
    out
}

fn tokenize(xml: &str) -> Vec<Tok> {
    let mut toks = Vec::new();
    let mut rest = xml;
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix('<') {
            if let Some(r) = r.strip_prefix("!--") {
                rest = r.find("-->").map_or("", |e| &r[e + 3..]);
            } else if let Some(r) = r.strip_prefix("![CDATA[") {
                let e = r.find("]]>").unwrap_or(r.len());
                toks.push(Tok::Text(r[..e].to_string()));
                rest = r.get(e + 3..).unwrap_or("");
            } else if r.starts_with('?') || r.starts_with('!') {
                rest = r.find('>').map_or("", |e| &r[e + 1..]);
            } else if let Some(r) = r.strip_prefix('/') {
                let e = r.find('>').unwrap_or(r.len());
                toks.push(Tok::Close(r[..e].trim().to_string()));
                rest = r.get(e + 1..).unwrap_or("");
            } else {
                let b = r.as_bytes();
                let mut i = 0;
                let mut q = 0u8;
                while i < b.len() {
                    match (q, b[i]) {
                        (0, b'>') => break,
                        (0, c @ (b'"' | b'\'')) => q = c,
                        (c, d) if c != 0 && c == d => q = 0,
                        _ => {}
                    }
                    i += 1;
                }
                let inner = &r[..i.min(r.len())];
                let selfc = inner.ends_with('/');
                let inner = inner.trim_end_matches('/');
                let name_end = inner
                    .find(|c: char| c.is_whitespace())
                    .unwrap_or(inner.len());
                let name = inner[..name_end].to_string();
                let mut attrs = Vec::new();
                let mut a = &inner[name_end..];
                loop {
                    a = a.trim_start();
                    let Some(eq) = a.find('=') else { break };
                    let key = a[..eq].trim().to_string();
                    let v = a[eq + 1..].trim_start();
                    let Some(qc) = v.chars().next().filter(|c| *c == '"' || *c == '\'') else {
                        break;
                    };
                    let Some(end) = v[1..].find(qc) else { break };
                    attrs.push((key, unescape(&v[1..1 + end])));
                    a = &v[end + 2..];
                }
                toks.push(Tok::Open(name, attrs, selfc));
                rest = r.get(i + 1..).unwrap_or("");
            }
        } else {
            let e = rest.find('<').unwrap_or(rest.len());
            toks.push(Tok::Text(unescape(&rest[..e])));
            rest = &rest[e..];
        }
    }
    toks
}

fn attr<'a>(a: &'a [(String, String)], k: &str) -> Option<&'a str> {
    a.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
}

// ---- styles -------------------------------------------------------------------------

#[derive(Default, Clone, Copy)]
struct Look {
    bold: bool,
    italic: bool,
}

#[derive(Default)]
struct Styles {
    own: HashMap<String, (Option<bool>, Option<bool>)>,
    parent: HashMap<String, String>,
}

impl Styles {
    fn read(&mut self, xml: &str) {
        let mut cur: Option<String> = None;
        for t in tokenize(xml) {
            match t {
                Tok::Open(n, a, _) if n == "style:style" => {
                    if let Some(name) = attr(&a, "style:name") {
                        cur = Some(name.to_string());
                        self.own.entry(name.to_string()).or_default();
                        if let Some(p) = attr(&a, "style:parent-style-name") {
                            self.parent.insert(name.to_string(), p.to_string());
                        }
                    }
                }
                Tok::Open(n, a, _) if n == "style:text-properties" => {
                    if let Some(c) = &cur {
                        let e = self.own.entry(c.clone()).or_default();
                        if let Some(w) = attr(&a, "fo:font-weight") {
                            e.0 = Some(w == "bold" || w.parse::<u32>().map_or(false, |v| v >= 600));
                        }
                        if let Some(s) = attr(&a, "fo:font-style") {
                            e.1 = Some(s == "italic" || s == "oblique");
                        }
                    }
                }
                Tok::Close(n) if n == "style:style" => cur = None,
                _ => {}
            }
        }
    }

    fn look(&self, name: &str) -> Look {
        let mut l = Look::default();
        let mut chain = Vec::new();
        let mut n = Some(name);
        while let Some(x) = n {
            if chain.len() > 8 {
                break;
            }
            chain.push(x);
            n = self.parent.get(x).map(|s| s.as_str());
        }
        for x in chain.iter().rev() {
            if let Some((b, i)) = self.own.get(*x) {
                if let Some(b) = b {
                    l.bold = *b;
                }
                if let Some(i) = i {
                    l.italic = *i;
                }
            }
        }
        l
    }
}

fn b64(d: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(d.len() * 4 / 3 + 4);
    for c in d.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        s.push(if c.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    s
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub struct Odt {
    pub html: String,
    pub meta: Meta,
}

/// Converts the ODT at `path`; `None` if it has no content.xml.
pub fn to_html(path: &Path) -> Option<Odt> {
    let content = String::from_utf8_lossy(&zip_entry(path, "content.xml")?).into_owned();
    let mut styles = Styles::default();
    if let Some(s) = zip_entry(path, "styles.xml") {
        styles.read(&String::from_utf8_lossy(&s));
    }
    styles.read(&content);

    let mut html =
        String::from("<html><head><meta charset=\"utf-8\"/><title></title></head><body>\n");
    // Stack of open elements: (tag name, closing html, look before).
    let mut stack: Vec<(String, String, Look)> = Vec::new();
    let mut look = Look::default();
    let mut in_text = 0usize; // depth inside office:text
    let mut skip = 0usize; // depth inside skipped subtrees (notes, annotations)
    let mut inline_open = (false, false);
    let toks = tokenize(&content);

    fn sync(html: &mut String, open: &mut (bool, bool), want: Look) {
        if open.0 == want.bold && open.1 == want.italic {
            return;
        }
        if open.1 {
            html.push_str("</i>");
        }
        if open.0 {
            html.push_str("</b>");
        }
        *open = (false, false);
        if want.bold {
            html.push_str("<b>");
            open.0 = true;
        }
        if want.italic {
            html.push_str("<i>");
            open.1 = true;
        }
    }
    fn close_inline(html: &mut String, open: &mut (bool, bool)) {
        sync(html, open, Look::default());
    }

    for t in toks {
        match t {
            Tok::Open(n, a, selfc) => {
                if n == "office:text" {
                    in_text += 1;
                }
                if in_text == 0 {
                    continue;
                }
                if skip > 0 {
                    if !selfc {
                        skip += 1;
                    }
                    continue;
                }
                if matches!(
                    n.as_str(),
                    "text:note"
                        | "office:annotation"
                        | "text:table-of-content-source"
                        | "text:sequence-decls"
                        | "text:tracked-changes"
                ) {
                    if !selfc {
                        skip = 1;
                    }
                    continue;
                }
                let before = look;
                let mut close = String::new();
                match n.as_str() {
                    "text:h" => {
                        let lv = attr(&a, "text:outline-level")
                            .and_then(|l| l.parse::<u32>().ok())
                            .unwrap_or(1)
                            .clamp(1, 6);
                        html.push_str(&format!("<h{lv}>"));
                        close = format!("</h{lv}>\n");
                    }
                    "text:p" => {
                        html.push_str("<p>");
                        close = "</p>\n".into();
                    }
                    "text:list" => {
                        html.push_str("<ul>\n");
                        close = "</ul>\n".into();
                    }
                    "text:list-item" | "text:list-header" => {
                        html.push_str("<li>");
                        close = "</li>\n".into();
                    }
                    "table:table" => {
                        html.push_str("<table border=\"1\">\n");
                        close = "</table>\n".into();
                    }
                    "table:table-row" => {
                        html.push_str("<tr>");
                        close = "</tr>\n".into();
                    }
                    "table:table-cell" => {
                        html.push_str("<td>");
                        close = "</td>".into();
                    }
                    "text:a" => {
                        html.push_str(&format!(
                            "<a href=\"{}\">",
                            esc(attr(&a, "xlink:href").unwrap_or("#")).replace('"', "&quot;")
                        ));
                        close = "</a>".into();
                    }
                    "draw:image" => {
                        if let Some(href) = attr(&a, "xlink:href") {
                            let mime = match href
                                .rsplit('.')
                                .next()
                                .map(|e| e.to_ascii_lowercase())
                                .as_deref()
                            {
                                Some("png") => Some("png"),
                                Some("jpg") | Some("jpeg") => Some("jpeg"),
                                Some("gif") => Some("gif"),
                                _ => None,
                            };
                            if let (Some(m), Some(d)) = (mime, zip_entry(path, href)) {
                                close_inline(&mut html, &mut inline_open);
                                html.push_str(&format!(
                                    "<img src=\"data:image/{m};base64,{}\"/>",
                                    b64(&d)
                                ));
                            }
                        }
                    }
                    "text:s" => {
                        let c = attr(&a, "text:c")
                            .and_then(|c| c.parse().ok())
                            .unwrap_or(1usize)
                            .min(200);
                        html.push_str(&"&#160;".repeat(c));
                    }
                    "text:tab" => html.push_str("&#160;&#160;&#160;&#160;"),
                    "text:line-break" => html.push_str("<br/>"),
                    "text:span" | "text:a-style" => {}
                    _ => {}
                }
                if let Some(sn) = attr(&a, "text:style-name") {
                    let l = styles.look(sn);
                    if n == "text:span" {
                        look = Look {
                            bold: look.bold || l.bold,
                            italic: look.italic || l.italic,
                        };
                    } else if matches!(n.as_str(), "text:p" | "text:h") {
                        look = l;
                    }
                }
                if !selfc {
                    stack.push((n, close, before));
                } else if !close.is_empty() {
                    close_inline(&mut html, &mut inline_open);
                    html.push_str(&close);
                }
            }
            Tok::Close(n) => {
                if skip > 0 {
                    skip -= 1;
                    continue;
                }
                if n == "office:text" {
                    in_text = in_text.saturating_sub(1);
                    continue;
                }
                if in_text == 0 {
                    continue;
                }
                if let Some(pos) = stack.iter().rposition(|(m, _, _)| *m == n) {
                    while stack.len() > pos {
                        let (_, close, before) = stack.pop().unwrap();
                        if !close.is_empty() {
                            close_inline(&mut html, &mut inline_open);
                            html.push_str(&close);
                        }
                        look = before;
                    }
                }
            }
            Tok::Text(s) => {
                if in_text == 0 || skip > 0 || stack.is_empty() {
                    continue;
                }
                if s.trim().is_empty()
                    && !matches!(
                        stack.last().map(|x| x.0.as_str()),
                        Some("text:p" | "text:h" | "text:span" | "text:a")
                    )
                {
                    continue;
                }
                sync(&mut html, &mut inline_open, look);
                html.push_str(&esc(&s));
            }
        }
    }
    close_inline(&mut html, &mut inline_open);
    html.push_str("</body></html>");

    let mut meta = Meta::default();
    if let Some(m) = zip_entry(path, "meta.xml") {
        let xml = String::from_utf8_lossy(&m).into_owned();
        let mut cur = String::new();
        for t in tokenize(&xml) {
            match t {
                Tok::Open(n, _, false) => cur = n,
                Tok::Close(_) => cur.clear(),
                Tok::Text(s) => {
                    let s = s.trim().to_string();
                    if s.is_empty() {
                        continue;
                    }
                    match cur.as_str() {
                        "dc:title" => meta.title = Some(s),
                        "dc:creator" => meta.authors.push(s),
                        "meta:initial-creator" if meta.authors.is_empty() => meta.authors.push(s),
                        "dc:language" => meta.language = Some(s),
                        "dc:description" | "dc:subject" if meta.description.is_none() => {
                            meta.description = Some(s)
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }
    if let Some(t) = &meta.title {
        html = html.replacen("<title></title>", &format!("<title>{}</title>", esc(t)), 1);
    }
    Some(Odt { html, meta })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes_and_unescapes() {
        let t = tokenize("<a x=\"1&amp;2\"><b/>t &lt; u</a>");
        assert!(matches!(&t[0], Tok::Open(n, a, false) if n == "a" && a[0].1 == "1&2"));
        assert!(matches!(&t[1], Tok::Open(n, _, true) if n == "b"));
        assert!(matches!(&t[2], Tok::Text(s) if s == "t < u"));
        assert_eq!(b64(b"Man"), "TWFu");
        assert_eq!(b64(b"Ma"), "TWE=");
    }
}
