//! Optional, read-only KOReader sidecar support.
//!
//! KOReader keeps per-book state in `<book dir>/<stem>.sdr/metadata.<ext>.lua`, a Lua table
//! literal. We never run Lua: a small tokenizer and a recursive-descent reader over the table
//! constructor pull out the few facts we care about (reading progress, finished, last change).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// What a KOReader sidecar says about a book.
#[derive(Clone, Debug, PartialEq)]
pub struct KoState {
    /// 0.0..=1.0 (`percent_finished`), when present and sane.
    pub percent: Option<f32>,
    /// `summary.status == "complete"`.
    pub finished: bool,
    /// `summary.modified` as Unix seconds (date at 00:00 UTC), when it parses as YYYY-MM-DD.
    pub modified: Option<i64>,
}

/// Sidecars bigger than this are not read.
const MAX_FILE: u64 = 4 * 1024 * 1024;
/// Deepest table nesting accepted.
const MAX_DEPTH: usize = 64;
/// Most tokens accepted in one file.
const MAX_TOKENS: usize = 1_000_000;

/// The `.sdr` folder name KOReader uses for a book file name (stem + ".sdr"), e.g. for matching
/// folder listings.
pub fn sdr_name(book_file_name: &str) -> String {
    let stem = match book_file_name.rfind('.') {
        Some(i) if i > 0 => &book_file_name[..i],
        _ => book_file_name,
    };
    format!("{stem}.sdr")
}

/// The sidecar file for a book: `<dir>/<stem>.sdr/metadata.<ext>.lua`, ext as in the file name,
/// else a case-insensitive match of the ext, else (only if exactly one) any `metadata.*.lua` in
/// the .sdr folder. `None` if none exists. Never creates anything.
pub fn sidecar_file(book: &Path) -> Option<PathBuf> {
    let name = book.file_name()?.to_string_lossy().into_owned();
    let dir = match book.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let sdr = dir.join(sdr_name(&name));
    let ext = match name.rfind('.') {
        Some(i) if i > 0 => &name[i + 1..],
        _ => "",
    };
    if !ext.is_empty() {
        let exact = sdr.join(format!("metadata.{ext}.lua"));
        if exact.is_file() {
            return Some(exact);
        }
    }
    let mut want = Vec::new();
    let mut any = Vec::new();
    for entry in fs::read_dir(&sdr).ok()?.flatten() {
        let n = entry.file_name().to_string_lossy().to_lowercase();
        if !n.starts_with("metadata.") || !n.ends_with(".lua") || n.len() <= "metadata..lua".len() {
            continue;
        }
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if !ext.is_empty() && n == format!("metadata.{}.lua", ext.to_lowercase()) {
            want.push(path.clone());
        }
        any.push(path);
    }
    want.sort();
    if let Some(p) = want.into_iter().next() {
        return Some(p);
    }
    if any.len() == 1 {
        return any.pop();
    }
    None
}

/// `sidecar_file` + read (refuse files over 4 MiB, invalid UTF-8 -> lossy is fine) + `parse`;
/// also returns the sidecar file's mtime as Unix seconds (0 if unknown).
pub fn read(book: &Path) -> Option<(KoState, i64)> {
    let file = sidecar_file(book)?;
    let meta = fs::metadata(&file).ok()?;
    if meta.len() > MAX_FILE {
        return None;
    }
    let bytes = fs::read(&file).ok()?;
    if bytes.len() as u64 > MAX_FILE {
        return None;
    }
    let state = parse(&String::from_utf8_lossy(&bytes))?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64);
    Some((state, mtime))
}

/// Parses the text; `None` on any doubt (not a `return { ... }` table, unbalanced, a percent that
/// is NaN/negative/>1.0001, neither percent nor a status present...). Only top-level
/// `percent_finished` and `summary.status`/`summary.modified` count. Nothing is executed.
pub fn parse(src: &str) -> Option<KoState> {
    let toks = lex(src.as_bytes())?;
    let mut p = Parser { toks: &toks, pos: 0 };
    if p.next()? != &Tok::Ident("return".into()) {
        return None;
    }
    let top = p.table(0)?;
    if p.peek() == Some(&Tok::Sep) {
        p.pos += 1;
    }
    if p.pos != toks.len() {
        return None;
    }

    let mut percent = None;
    if let Some(Value::Num(n)) = get(&top, "percent_finished") {
        let n = *n;
        if n.is_nan() || !(0.0..=1.0001).contains(&n) {
            return None;
        }
        percent = Some((n as f32).min(1.0));
    }
    let mut status = None;
    let mut modified = None;
    if let Some(Value::Table(sum)) = get(&top, "summary") {
        if let Some(Value::Str(s)) = get(sum, "status") {
            status = Some(s.as_str());
        }
        if let Some(Value::Str(s)) = get(sum, "modified") {
            modified = parse_date(s);
        }
    }
    if percent.is_none() && status.is_none() {
        return None;
    }
    Some(KoState { percent, finished: status == Some("complete"), modified })
}

/// `YYYY-MM-DD` (optionally followed by a space or `T` and a time) as Unix seconds at 00:00 UTC.
fn parse_date(s: &str) -> Option<i64> {
    let b = s.trim().as_bytes();
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    if b.len() > 10 && b[10] != b' ' && b[10] != b'T' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i64> {
        let part = &b[r];
        if part.iter().all(u8::is_ascii_digit) {
            std::str::from_utf8(part).ok()?.parse().ok()
        } else {
            None
        }
    };
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let dim = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if d < 1 || d > dim {
        return None;
    }
    Some(days_from_civil(y, m, d) * 86_400)
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

// ---- values ----

#[derive(Debug)]
enum Value {
    Num(f64),
    Str(String),
    Other,
    Table(Vec<(Option<String>, Value)>),
}

/// The last entry with this string key (Lua: later assignments win).
fn get<'a>(t: &'a [(Option<String>, Value)], key: &str) -> Option<&'a Value> {
    t.iter().rev().find(|(k, _)| k.as_deref() == Some(key)).map(|(_, v)| v)
}

// ---- tokenizer ----

#[derive(Debug, PartialEq)]
enum Tok {
    Ident(String),
    Str(String),
    Num(f64),
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Eq,
    /// `,` or `;`
    Sep,
    Minus,
}

/// If a long bracket (`[[`, `[==[`) opens at `i`, returns (level, index after the opener).
fn long_open(b: &[u8], i: usize) -> Option<(usize, usize)> {
    if b.get(i) != Some(&b'[') {
        return None;
    }
    let mut j = i + 1;
    while b.get(j) == Some(&b'=') {
        j += 1;
    }
    (b.get(j) == Some(&b'[')).then_some((j - i - 1, j + 1))
}

/// Start and end index (past the closer) of the closing bracket of the given level.
fn long_close(b: &[u8], mut i: usize, level: usize) -> Option<(usize, usize)> {
    while i < b.len() {
        if b[i] == b']' {
            let mut j = i + 1;
            while b.get(j) == Some(&b'=') {
                j += 1;
            }
            if j - i - 1 == level && b.get(j) == Some(&b']') {
                return Some((i, j + 1));
            }
        }
        i += 1;
    }
    None
}

fn lex(b: &[u8]) -> Option<Vec<Tok>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if out.len() > MAX_TOKENS {
            return None;
        }
        let c = b[i];
        match c {
            b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c => i += 1,
            b'-' if b.get(i + 1) == Some(&b'-') => {
                i += 2;
                if let Some((level, start)) = long_open(b, i) {
                    i = long_close(b, start, level)?.1;
                } else {
                    while i < b.len() && b[i] != b'\n' {
                        i += 1;
                    }
                }
            }
            b'-' => {
                out.push(Tok::Minus);
                i += 1;
            }
            b'{' => {
                out.push(Tok::LBrace);
                i += 1;
            }
            b'}' => {
                out.push(Tok::RBrace);
                i += 1;
            }
            b'=' => {
                out.push(Tok::Eq);
                i += 1;
            }
            b',' | b';' => {
                out.push(Tok::Sep);
                i += 1;
            }
            b']' => {
                out.push(Tok::RBracket);
                i += 1;
            }
            b'[' => {
                if let Some((level, start)) = long_open(b, i) {
                    let mut s = start;
                    if b.get(s) == Some(&b'\r') {
                        s += 1;
                    }
                    if b.get(s) == Some(&b'\n') {
                        s += 1;
                    }
                    let (end, next) = long_close(b, s, level)?;
                    out.push(Tok::Str(String::from_utf8_lossy(&b[s..end]).into_owned()));
                    i = next;
                } else {
                    out.push(Tok::LBracket);
                    i += 1;
                }
            }
            b'"' | b'\'' => {
                let (s, next) = quoted(b, i)?;
                out.push(Tok::Str(s));
                i = next;
            }
            b'0'..=b'9' | b'.' => {
                let (n, next) = number(b, i)?;
                out.push(Tok::Num(n));
                i = next;
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                out.push(Tok::Ident(String::from_utf8_lossy(&b[start..i]).into_owned()));
            }
            _ => return None,
        }
    }
    Some(out)
}

fn number(b: &[u8], start: usize) -> Option<(f64, usize)> {
    let mut i = start;
    if b[i] == b'0' && matches!(b.get(i + 1), Some(b'x') | Some(b'X')) {
        i += 2;
        let s = i;
        while i < b.len() && b[i].is_ascii_hexdigit() {
            i += 1;
        }
        if i == s || (i < b.len() && (b[i] == b'.' || b[i].is_ascii_alphanumeric())) {
            return None;
        }
        let digits = std::str::from_utf8(&b[s..i]).ok()?.trim_start_matches('0');
        let n = if digits.is_empty() { 0 } else { u128::from_str_radix(digits, 16).ok()? };
        return Some((n as f64, i));
    }
    while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'.') {
        i += 1;
    }
    if matches!(b.get(i), Some(b'e') | Some(b'E')) {
        i += 1;
        if matches!(b.get(i), Some(b'+') | Some(b'-')) {
            i += 1;
        }
        let s = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == s {
            return None;
        }
    }
    if i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
        return None;
    }
    let n: f64 = std::str::from_utf8(&b[start..i]).ok()?.parse().ok()?;
    Some((n, i))
}

/// A quoted string starting at `start` (the quote); returns it and the index after the end quote.
fn quoted(b: &[u8], start: usize) -> Option<(String, usize)> {
    let q = b[start];
    let mut out: Vec<u8> = Vec::new();
    let mut i = start + 1;
    loop {
        let c = *b.get(i)?;
        i += 1;
        if c == q {
            return Some((String::from_utf8_lossy(&out).into_owned(), i));
        }
        match c {
            b'\n' => return None,
            b'\\' => {
                let e = *b.get(i)?;
                i += 1;
                match e {
                    b'a' => out.push(7),
                    b'b' => out.push(8),
                    b'f' => out.push(12),
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'v' => out.push(11),
                    b'\\' | b'"' | b'\'' | b'\n' => out.push(e),
                    b'z' => {
                        while matches!(b.get(i), Some(b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c)) {
                            i += 1;
                        }
                    }
                    b'x' => {
                        let h = std::str::from_utf8(b.get(i..i + 2)?).ok()?;
                        out.push(u8::from_str_radix(h, 16).ok()?);
                        i += 2;
                    }
                    b'u' => {
                        if b.get(i) != Some(&b'{') {
                            return None;
                        }
                        let close = b[i..].iter().position(|&x| x == b'}')? + i;
                        let h = std::str::from_utf8(&b[i + 1..close]).ok()?;
                        let ch = char::from_u32(u32::from_str_radix(h, 16).ok()?)?;
                        let mut buf = [0u8; 4];
                        out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        i = close + 1;
                    }
                    b'0'..=b'9' => {
                        let mut n = u32::from(e - b'0');
                        for _ in 0..2 {
                            match b.get(i) {
                                Some(d) if d.is_ascii_digit() => {
                                    n = n * 10 + u32::from(d - b'0');
                                    i += 1;
                                }
                                _ => break,
                            }
                        }
                        out.push(u8::try_from(n).ok()?);
                    }
                    _ => return None,
                }
            }
            _ => out.push(c),
        }
    }
}

// ---- parser ----

struct Parser<'a> {
    toks: &'a [Tok],
    pos: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn next(&mut self) -> Option<&Tok> {
        let t = self.toks.get(self.pos);
        self.pos += 1;
        t
    }

    /// A table constructor; the `{` is the next token.
    fn table(&mut self, depth: usize) -> Option<Vec<(Option<String>, Value)>> {
        if depth > MAX_DEPTH || self.next()? != &Tok::LBrace {
            return None;
        }
        let mut entries = Vec::new();
        loop {
            if self.peek()? == &Tok::RBrace {
                self.pos += 1;
                return Some(entries);
            }
            let key = match self.peek()? {
                Tok::LBracket => {
                    self.pos += 1;
                    let k = match self.value(depth + 1)? {
                        Value::Str(s) => Some(s),
                        Value::Num(_) => None,
                        _ => return None,
                    };
                    if self.next()? != &Tok::RBracket || self.next()? != &Tok::Eq {
                        return None;
                    }
                    k
                }
                Tok::Ident(name) if self.toks.get(self.pos + 1) == Some(&Tok::Eq) => {
                    let k = name.clone();
                    self.pos += 2;
                    Some(k)
                }
                _ => None,
            };
            let v = self.value(depth + 1)?;
            entries.push((key, v));
            match self.peek()? {
                Tok::Sep => self.pos += 1,
                Tok::RBrace => {}
                _ => return None,
            }
        }
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        match self.peek()? {
            Tok::LBrace => self.table(depth).map(Value::Table),
            Tok::Str(_) => match self.next()? {
                Tok::Str(s) => Some(Value::Str(s.clone())),
                _ => None,
            },
            Tok::Num(n) => {
                let n = *n;
                self.pos += 1;
                Some(Value::Num(n))
            }
            Tok::Minus => {
                self.pos += 1;
                match self.next()? {
                    Tok::Num(n) => Some(Value::Num(-*n)),
                    _ => None,
                }
            }
            Tok::Ident(id) if matches!(id.as_str(), "true" | "false" | "nil") => {
                self.pos += 1;
                Some(Value::Other)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REAL: &str = r#"-- we can read Lua syntax here!
return {
    ["cre_dom_version"] = 20240114,
    ["doc_pages"] = 312,
    ["percent_finished"] = 0.4271,
    ["last_xpointer"] = "/body/DocFragment[12]/body/p[3]/text().0",
    ["highlight"] = { [1] = { ["text"] = "a \"quoted\" }{ string", }, },
    ["stats"] = { ["pages"] = 312, ["title"] = "x", },
    ["summary"] = {
        ["modified"] = "2024-05-02",
        ["status"] = "reading",   -- or "complete", "abandoned", "tbr"
    },
}
"#;

    #[test]
    fn realistic_file() {
        let s = parse(REAL).unwrap();
        assert_eq!(s.percent, Some(0.4271));
        assert!(!s.finished);
        assert_eq!(s.modified, Some(1_714_608_000));
    }

    #[test]
    fn date_math() {
        assert_eq!(parse_date("1970-01-01"), Some(0));
        assert_eq!(parse_date("2000-02-29"), Some(951_782_400));
        assert_eq!(parse_date("2024-05-02 10:11:12"), Some(1_714_608_000));
        assert_eq!(parse_date("2023-02-29"), None);
        assert_eq!(parse_date("2024-13-01"), None);
        assert_eq!(parse_date("2024-5-2"), None);
        assert_eq!(parse_date("1969-12-31"), Some(-86_400));
    }

    #[test]
    fn complete_status() {
        let s = parse(r#"return { ["summary"] = { ["status"] = "complete" } }"#).unwrap();
        assert!(s.finished);
        assert_eq!(s.percent, None);
        assert_eq!(s.modified, None);
    }

    #[test]
    fn missing_summary_keeps_percent() {
        let s = parse("return { percent_finished = 1 }").unwrap();
        assert_eq!(s.percent, Some(1.0));
        assert!(!s.finished);
    }

    #[test]
    fn nothing_useful_is_none() {
        assert_eq!(parse("return { [\"doc_pages\"] = 3 }"), None);
        assert_eq!(parse("return {}"), None);
    }

    #[test]
    fn nested_decoys_ignored() {
        let src = r#"return {
            ["stats"] = { ["percent_finished"] = 0.9, ["summary"] = { ["status"] = "complete" } },
            ["note"] = "x [\"percent_finished\"] = 0.9, status = \"complete\"",
            ["highlight"] = { { ["percent_finished"] = 0.8 } },
            ["percent_finished"] = 0.25,
        }"#;
        let s = parse(src).unwrap();
        assert_eq!(s.percent, Some(0.25));
        assert!(!s.finished);
        // Decoys alone give nothing.
        assert_eq!(parse(r#"return { ["stats"] = { ["percent_finished"] = 0.9 } }"#), None);
        // summary must be top level.
        let nested = r#"return { ["x"] = { ["summary"] = { ["status"] = "complete" } } }"#;
        assert_eq!(parse(nested), None);
    }

    #[test]
    fn comments_with_braces() {
        let src = "return { -- } } {{\n --[[ } \n ]] percent_finished = 0.5, --[==[ ]] } ]==]\n }";
        assert_eq!(parse(src).unwrap().percent, Some(0.5));
    }

    #[test]
    fn strings_of_all_kinds() {
        let src = "return { a = [[ } {\nx]], b = [==[ ]] }]==], c = 'it\\'s }', \
                   d = \"\\65\\x41\\u{41}\\z   B\", summary = { status = 'complete' } }";
        let s = parse(src).unwrap();
        assert!(s.finished);
        let toks = lex(b"\"\\65\\x41\\u{41}\\z   B\\n\"").unwrap();
        assert_eq!(toks, vec![Tok::Str("AAAB\n".into())]);
        let toks = lex(b"[[\nabc]]").unwrap();
        assert_eq!(toks, vec![Tok::Str("abc".into())]);
    }

    #[test]
    fn number_forms() {
        let n = |s: &str| match lex(s.as_bytes()).unwrap().as_slice() {
            [Tok::Num(n)] => *n,
            t => panic!("{t:?}"),
        };
        assert_eq!(n("12"), 12.0);
        assert_eq!(n("0x1F"), 31.0);
        assert_eq!(n("1e-3"), 0.001);
        assert_eq!(n(".5"), 0.5);
        assert_eq!(n("2.5E2"), 250.0);
        assert!(lex(b"0x").is_none());
        assert!(lex(b"1e").is_none());
        assert!(lex(b"12abc").is_none());
        assert_eq!(parse("return { percent_finished = 0x0 }").unwrap().percent, Some(0.0));
        assert_eq!(parse("return { percent_finished = 1e-1, }").unwrap().percent, Some(0.1));
    }

    #[test]
    fn percent_limits() {
        assert_eq!(parse("return { percent_finished = 1.5 }"), None);
        assert_eq!(parse("return { percent_finished = -0.1 }"), None);
        assert_eq!(parse("return { percent_finished = 1.00005 }").unwrap().percent, Some(1.0));
        // A string or table percent counts as absent.
        let s = parse(r#"return { percent_finished = "0.5", summary = { status = "tbr" } }"#);
        assert_eq!(s.unwrap().percent, None);
        assert_eq!(parse(r#"return { percent_finished = "0.5" }"#), None);
        let t = parse("return { percent_finished = {}, summary = { status = 'x' } }");
        assert_eq!(t.unwrap().percent, None);
    }

    #[test]
    fn garbage_is_none() {
        for bad in [
            "",
            "return",
            "return {",
            "return { percent_finished = 0.5",
            "return { percent_finished = 0.5 } }",
            "{ percent_finished = 0.5 }",
            "percent_finished = 0.5",
            "return { percent_finished = 0.5 } extra",
            "return { percent_finished = }",
            "return { [\"a\" = 1 }",
            "return { a = \"unterminated }",
            "return { a = [[ never closed }",
            "return { --[[ never closed }",
            "return { a = foo(1) }",
            "return { a = 1 b = 2 }",
            "return \"x\"",
            "\u{0}\u{1}binary",
        ] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn deep_nesting_bomb() {
        let n = 200_000;
        let src = format!("return {}{}", "{".repeat(n), "}".repeat(n));
        assert_eq!(parse(&src), None);
        let open_only = format!("return {}", "{ a = ".repeat(n));
        assert_eq!(parse(&open_only), None);
        // Just inside the limit still parses.
        let ok = format!(
            "return {{ percent_finished = 0.5, x = {}{} }}",
            "{".repeat(30),
            "}".repeat(30)
        );
        assert!(parse(&ok).is_some());
    }

    #[test]
    fn token_limit() {
        let src = format!("return {{ {} }}", "1,".repeat(MAX_TOKENS));
        assert_eq!(parse(&src), None);
    }

    #[test]
    fn sdr_names() {
        assert_eq!(sdr_name("Foo Bar.epub"), "Foo Bar.sdr");
        assert_eq!(sdr_name("a.b.c.pdf"), "a.b.c.sdr");
        assert_eq!(sdr_name("noext"), "noext.sdr");
        assert_eq!(sdr_name(".hidden"), ".hidden.sdr");
    }

    fn make(dir: &Path, sdr: &str, file: &str, body: &str) -> PathBuf {
        let d = dir.join(sdr);
        fs::create_dir_all(&d).unwrap();
        let p = d.join(file);
        fs::write(&p, body).unwrap();
        p
    }

    #[test]
    fn sidecar_exact_and_read() {
        let t = tempfile::tempdir().unwrap();
        let book = t.path().join("Foo Bar.epub");
        fs::write(&book, b"x").unwrap();
        assert_eq!(sidecar_file(&book), None);
        assert_eq!(read(&book), None);
        let p = make(t.path(), "Foo Bar.sdr", "metadata.epub.lua", REAL);
        assert_eq!(sidecar_file(&book), Some(p));
        let (s, mtime) = read(&book).unwrap();
        assert_eq!(s.percent, Some(0.4271));
        assert!(mtime > 1_600_000_000);
    }

    #[test]
    fn sidecar_ignores_old() {
        let t = tempfile::tempdir().unwrap();
        let book = t.path().join("a.epub");
        make(t.path(), "a.sdr", "metadata.epub.lua.old", REAL);
        assert_eq!(sidecar_file(&book), None);
        let p = make(t.path(), "a.sdr", "metadata.epub.lua", REAL);
        assert_eq!(sidecar_file(&book), Some(p));
    }

    #[test]
    fn sidecar_case_insensitive_ext() {
        let t = tempfile::tempdir().unwrap();
        let book = t.path().join("a.EPUB");
        make(t.path(), "a.sdr", "metadata.pdf.lua", REAL);
        let p = make(t.path(), "a.sdr", "metadata.epub.lua", REAL);
        assert_eq!(sidecar_file(&book), Some(p));
    }

    #[test]
    fn sidecar_single_fallback_only() {
        let t = tempfile::tempdir().unwrap();
        let book = t.path().join("a.epub");
        let p = make(t.path(), "a.sdr", "metadata.fb2.lua", REAL);
        make(t.path(), "a.sdr", "metadata.fb2.lua.old", REAL);
        assert_eq!(sidecar_file(&book), Some(p));
        make(t.path(), "a.sdr", "metadata.pdf.lua", REAL);
        assert_eq!(sidecar_file(&book), None);
    }

    #[test]
    fn read_refuses_huge_and_bad_files() {
        let t = tempfile::tempdir().unwrap();
        let book = t.path().join("a.epub");
        let big = format!("return {{ percent_finished = 0.5, --{}\n }}", "x".repeat(5 * 1024 * 1024));
        let p = make(t.path(), "a.sdr", "metadata.epub.lua", &big);
        assert_eq!(read(&book), None);
        fs::write(&p, "not lua at all").unwrap();
        assert_eq!(read(&book), None);
        fs::write(&p, b"return { percent_finished = 0.5, x = \"\xff\xfe\" }").unwrap();
        assert_eq!(read(&book).unwrap().0.percent, Some(0.5));
    }
}
