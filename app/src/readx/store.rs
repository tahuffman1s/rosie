//! Per-book annotations (bookmarks, highlights, notes) and per-book reader settings,
//! one small text file per book under `<data>/annotations/`.
//!
//! The file is found by the book's path relative to the books folder plus its size, so a
//! rescan (new database ids) keeps it. Places are `rosie_reader::Location` strings, which
//! survive a relayout; a highlight also keeps its text so it can be found again on the
//! page.
//!
//! Format: first line `rosie-annotations 1`, then tab separated records with `\\`, `\t`
//! and `\n` escaped inside fields: `book<TAB>rel<TAB>size`, `set<TAB>key<TAB>value`,
//! `bm|hl|note<TAB>created<TAB>location<TAB>chapter<TAB>text<TAB>note`.
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Bookmark,
    Highlight,
    /// A highlight with a note.
    Note,
}

impl Kind {
    fn tag(self) -> &'static str {
        match self {
            Kind::Bookmark => "bm",
            Kind::Highlight => "hl",
            Kind::Note => "note",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub kind: Kind,
    /// Unix time of creation.
    pub at: i64,
    /// `Location` of the start (a bookmark: of the page).
    pub loc: String,
    /// The chapter, for lists and export.
    pub chapter: String,
    /// The highlighted words (a bookmark: the first words of the page).
    pub text: String,
    pub note: String,
    /// Index of the first word on its page when made: tells equal passages apart.
    pub hint: usize,
}

/// Identifies a book across rescans.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BookKey {
    pub rel: String,
    pub size: u64,
}

impl BookKey {
    pub fn new(books: &Path, path: &Path) -> BookKey {
        let rel = path.strip_prefix(books).unwrap_or(path).to_string_lossy().replace('\\', "/");
        BookKey { rel, size: std::fs::metadata(path).map(|m| m.len()).unwrap_or(0) }
    }

    /// The file name: a readable stem and a hash of the key.
    pub fn file_name(&self) -> String {
        let mut h: u64 = 0xcbf29ce484222325;
        for b in self.rel.bytes().chain([0]).chain(self.size.to_le_bytes()) {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        let stem: String = Path::new(&self.rel)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '-' })
            .take(40)
            .collect();
        format!("{stem}-{h:016x}.txt")
    }
}

#[derive(Debug)]
pub struct Annotations {
    pub key: BookKey,
    pub marks: Vec<Mark>,
    /// Per-book settings (`refresh`, `view`, ...), in file order.
    pub settings: Vec<(String, String)>,
    path: PathBuf,
    dirty: bool,
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n").replace('\r', "")
}

fn unesc(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some(o) => out.push(o),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

impl Annotations {
    /// Reads the book's file below `dir` (missing or unreadable: empty).
    pub fn load(dir: &Path, key: BookKey) -> Annotations {
        let path = dir.join(key.file_name());
        let mut a = Annotations { key, marks: Vec::new(), settings: Vec::new(), path, dirty: false };
        let Ok(text) = std::fs::read_to_string(&a.path) else { return a };
        for line in text.lines().skip(1) {
            let f: Vec<String> = line.split('\t').map(unesc).collect();
            match f[0].as_str() {
                "set" if f.len() >= 3 => a.settings.push((f[1].clone(), f[2].clone())),
                tag @ ("bm" | "hl" | "note") if f.len() >= 5 => {
                    let kind = match tag {
                        "bm" => Kind::Bookmark,
                        "hl" => Kind::Highlight,
                        _ => Kind::Note,
                    };
                    a.marks.push(Mark {
                        kind,
                        at: f[1].parse().unwrap_or(0),
                        loc: f[2].clone(),
                        chapter: f[3].clone(),
                        text: f[4].clone(),
                        note: f.get(5).cloned().unwrap_or_default(),
                        hint: f.get(6).and_then(|v| v.parse().ok()).unwrap_or(0),
                    });
                }
                _ => {}
            }
        }
        a
    }

    pub fn setting(&self, k: &str) -> Option<&str> {
        self.settings.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }

    pub fn set_setting(&mut self, k: &str, v: Option<String>) {
        self.settings.retain(|(n, _)| n != k);
        if let Some(v) = v {
            self.settings.push((k.to_string(), v));
        }
        self.dirty = true;
    }

    pub fn add(&mut self, m: Mark) {
        self.marks.push(m);
        self.dirty = true;
    }

    pub fn remove(&mut self, i: usize) {
        if i < self.marks.len() {
            self.marks.remove(i);
            self.dirty = true;
        }
    }

    pub fn of_kind(&self, k: Kind) -> Vec<usize> {
        self.marks.iter().enumerate().filter(|(_, m)| m.kind == k).map(|(i, _)| i).collect()
    }

    pub fn dirty(&self) -> bool {
        self.dirty
    }

    /// Writes the file if anything changed; an empty book leaves no file.
    pub fn save(&mut self) -> io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        if self.marks.is_empty() && self.settings.is_empty() {
            let _ = std::fs::remove_file(&self.path);
            self.dirty = false;
            return Ok(());
        }
        let mut s = String::from("rosie-annotations 1\n");
        s += &format!("book\t{}\t{}\n", esc(&self.key.rel), self.key.size);
        for (k, v) in &self.settings {
            s += &format!("set\t{}\t{}\n", esc(k), esc(v));
        }
        for m in &self.marks {
            s += &format!("{}\t{}\t{}\t{}\t{}\t{}\t{}\n", m.kind.tag(), m.at, esc(&m.loc), esc(&m.chapter), esc(&m.text), esc(&m.note), m.hint);
        }
        if let Some(d) = self.path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, s)?;
        std::fs::rename(&tmp, &self.path)?;
        self.dirty = false;
        Ok(())
    }
}

/// Markdown for the notes file: title, bookmarks, highlights and notes. `page_of` gives
/// the current page number (1-based) of a location string.
pub fn markdown(title: &str, author: &str, marks: &[Mark], page_of: &dyn Fn(&str) -> Option<usize>) -> String {
    let mut s = format!("# {title}\n\n");
    if !author.is_empty() {
        s += &format!("*{author}*\n\n");
    }
    let place = |m: &Mark| {
        let mut p = String::new();
        if !m.chapter.is_empty() {
            p += &m.chapter;
        }
        if let Some(n) = page_of(&m.loc) {
            if !p.is_empty() {
                p += ", ";
            }
            p += &format!("page {n}");
        }
        p
    };
    let mut part = |name: &str, kinds: &[Kind], out: &mut String| {
        let list: Vec<&Mark> = marks.iter().filter(|m| kinds.contains(&m.kind)).collect();
        if list.is_empty() {
            return;
        }
        *out += &format!("## {name}\n\n");
        for m in list {
            let at = place(m);
            if m.kind == Kind::Bookmark {
                *out += &format!("- {}{}\n", at, if m.text.is_empty() { String::new() } else { format!(": {}", m.text) });
            } else {
                for l in m.text.lines() {
                    *out += &format!("> {l}\n");
                }
                if !at.is_empty() {
                    *out += &format!(">\n> \u{2014} {at}\n");
                }
                if !m.note.is_empty() {
                    *out += &format!("\n{}\n", m.note);
                }
                *out += "\n";
            }
        }
        if !out.ends_with("\n\n") {
            *out += "\n";
        }
    };
    part("Bookmarks", &[Kind::Bookmark], &mut s);
    part("Highlights", &[Kind::Highlight], &mut s);
    part("Notes", &[Kind::Note], &mut s);
    s
}

/// A file name that every file system takes.
pub fn safe_name(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_alphanumeric() || " ._-()".contains(c) { c } else { '_' }).collect();
    let t = t.trim().trim_matches('.').to_string();
    if t.is_empty() { "book".to_string() } else { t.chars().take(80).collect() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> BookKey {
        BookKey { rel: "Jane Austen/Emma.epub".into(), size: 1234 }
    }

    #[test]
    fn roundtrip_with_odd_text() {
        let d = tempfile::tempdir().unwrap();
        let mut a = Annotations::load(d.path(), key());
        assert!(a.marks.is_empty());
        a.add(Mark { kind: Kind::Note, at: 5, loc: "3:0.25".into(), chapter: "Ch\t1".into(), text: "line one\nline two \\ end".into(), note: "my\nnote".into(), hint: 7 });
        a.add(Mark { kind: Kind::Bookmark, at: 6, loc: "4:0".into(), chapter: String::new(), text: "Dear".into(), note: String::new(), hint: 0 });
        a.set_setting("refresh", Some("8".into()));
        a.save().unwrap();
        let b = Annotations::load(d.path(), key());
        assert_eq!(b.marks, a.marks);
        assert_eq!(b.setting("refresh"), Some("8"));
        assert_eq!(b.of_kind(Kind::Bookmark), vec![1]);
    }

    #[test]
    fn key_ignores_rescan_but_not_size_and_empty_leaves_no_file() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(key().file_name(), key().file_name());
        assert_ne!(key().file_name(), BookKey { size: 1235, ..key() }.file_name());
        let mut a = Annotations::load(d.path(), key());
        a.add(Mark { kind: Kind::Highlight, at: 1, loc: "0:0".into(), chapter: String::new(), text: "x".into(), note: String::new(), hint: 0 });
        a.save().unwrap();
        assert!(d.path().join(key().file_name()).exists());
        a.remove(0);
        a.save().unwrap();
        assert!(!d.path().join(key().file_name()).exists());
    }

    #[test]
    fn markdown_lists_each_kind() {
        let marks = vec![
            Mark { kind: Kind::Bookmark, at: 1, loc: "1:0".into(), chapter: "One".into(), text: "It begins".into(), note: String::new(), hint: 0 },
            Mark { kind: Kind::Highlight, at: 2, loc: "2:0".into(), chapter: "Two".into(), text: "a fine line".into(), note: String::new(), hint: 0 },
            Mark { kind: Kind::Note, at: 3, loc: "2:0.5".into(), chapter: "Two".into(), text: "wise words".into(), note: "check this".into(), hint: 0 },
        ];
        let md = markdown("Emma", "Jane Austen", &marks, &|l| Some(l.len()));
        assert!(md.starts_with("# Emma\n\n*Jane Austen*\n\n## Bookmarks\n\n- One, page 3: It begins\n"), "{md}");
        assert!(md.contains("## Highlights\n\n> a fine line\n>\n> \u{2014} Two, page 3\n"), "{md}");
        assert!(md.contains("## Notes\n\n> wise words\n>\n> \u{2014} Two, page 5\n\ncheck this\n"), "{md}");
        assert_eq!(safe_name("A/B: C?"), "A_B_ C_");
    }
}
