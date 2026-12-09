//! Title, authors and series guessed from file and folder names, for books that no
//! metadata names (no Calibre entry, nothing inside the file). Lowest precedence: every
//! field here only fills what nothing better gave.

use super::meta::{clean, fold, Meta};
use crate::Format;
use std::path::Path;

/// The file name without extension, `_` as spaces and runs of spaces collapsed.
fn tidy_stem(path: &Path) -> String {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    stem.replace('_', " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A series position: "3", "03", "1.5".
fn number(s: &str) -> Option<f64> {
    let s = s.trim();
    if s.is_empty() || s.len() > 8 || !s.chars().all(|c| c.is_ascii_digit() || c == '.') || s.starts_with('.') {
        return None;
    }
    s.parse::<f64>().ok().filter(|x| x.is_finite())
}

/// "Series (3) - Title" (Calibre's send-to-device template with the series).
fn series_paren(stem: &str) -> Option<(String, f64, Option<String>)> {
    let open = stem.find(" (")?;
    let close = open + 2 + stem[open + 2..].find(')')?;
    // Not a year or a Calibre id: series positions are small.
    let n = number(&stem[open + 2..close]).filter(|n| *n < 1000.0)?;
    let series = clean(&stem[..open])?;
    let rest = stem[close + 1..].trim_start();
    let title = match rest.strip_prefix("- ").or_else(|| rest.strip_prefix('-')) {
        Some(t) => clean(t),
        None if rest.is_empty() => None,
        None => return None,
    };
    Some((series, n, title))
}

/// Volume markers comics and series use: "Vol. 3", "Volume 3", "v03", "#3", "T3", "No. 3".
fn volume(stem: &str) -> Option<(String, f64)> {
    let lower = stem.to_lowercase();
    if lower.len() != stem.len() {
        return None; // case mapping changed byte offsets: don't guess
    }
    let b = lower.as_bytes();
    const MARKS: [&str; 10] = ["volume ", "vol. ", "vol.", "vol ", "tome ", "no. ", "book ", "#", "v", "t"];
    for i in 1..b.len() {
        // A marker starts a word.
        if !lower.is_char_boundary(i) || !matches!(b[i - 1], b' ' | b'-' | b',' | b'(') {
            continue;
        }
        for m in MARKS {
            if !lower[i..].starts_with(m) {
                continue;
            }
            let after = &stem[i + m.len()..];
            let digits: String = after.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
            let digits = digits.trim_end_matches('.');
            let Some(n) = number(digits) else { continue };
            // The number ends a word ("v03", not "v03x").
            if after[digits.len()..].chars().next().is_some_and(|c| c.is_alphanumeric()) {
                continue;
            }
            let series = stem[..i].trim_end_matches([' ', '-', ',', '(']);
            if let Some(series) = clean(series) {
                return Some((series, n));
            }
        }
    }
    None
}

/// A comic's trailing issue or volume number: "Series 012".
fn trailing_number(stem: &str) -> Option<(String, f64)> {
    let (head, tail) = stem.rsplit_once(' ')?;
    if tail.len() > 4 {
        return None;
    }
    let n = number(tail)?;
    Some((clean(head.trim_end_matches([' ', '-']))?, n))
}

fn is_comic(format: Format) -> bool {
    matches!(format, Format::Cbz | Format::Cbr | Format::Djvu | Format::Pdf)
}

/// What the file name says: "Series (N) - Title", "Author - Title", volume numbers.
/// `author` (from the folders) decides which side of "A - B" is the author.
pub fn from_name(path: &Path, format: Format, author: Option<&str>) -> Meta {
    let stem = tidy_stem(path);
    let mut m = Meta::default();
    if let Some((series, n, title)) = series_paren(&stem) {
        m.series = Some(series);
        m.series_index = Some(n);
        m.title = title.or_else(|| clean(&stem));
        return m;
    }
    match stem.split_once(" - ") {
        Some((a, t)) if clean(a).is_some() && clean(t).is_some() => {
            let (a, t) = (a.trim(), t.trim());
            match author {
                Some(au) if fold(au) == fold(t) => {
                    m.title = clean(a);
                    m.authors = vec![au.to_string()];
                }
                Some(au) if fold(au) == fold(a) => {
                    m.title = clean(t);
                    m.authors = vec![au.to_string()];
                }
                // The folders name someone else: the whole name is the title.
                Some(_) => m.title = clean(&stem),
                None => {
                    m.authors = vec![a.to_string()];
                    m.title = clean(t);
                }
            }
        }
        _ => m.title = clean(&stem),
    }
    let t = m.title.clone().unwrap_or_default();
    let vol = volume(&t).or_else(|| if is_comic(format) { trailing_number(&t) } else { None });
    if let Some((series, n)) = vol {
        m.series = Some(series);
        m.series_index = Some(n);
    }
    m
}

/// A folder name without Calibre's " (123)" book id.
fn strip_id(name: &str) -> &str {
    if let Some(open) = name.rfind(" (") {
        let inner = &name[open + 2..];
        if inner.len() > 1 && inner.ends_with(')') && inner[..inner.len() - 1].chars().all(|c| c.is_ascii_digit()) {
            return &name[..open];
        }
    }
    name
}

/// The folders between `root` and the book, nearest first.
pub fn folders_up(root: &Path, path: &Path) -> Vec<String> {
    let Ok(rel) = path.strip_prefix(root) else { return Vec::new() };
    let mut v: Vec<String> =
        rel.parent().into_iter().flat_map(|p| p.components()).map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    v.reverse();
    v
}

fn squash(s: &str) -> String {
    fold(s).chars().filter(|c| c.is_alphanumeric()).collect()
}

/// The author by Calibre's own layout, `Author/Title (id)/file` or `Author/Title/file`:
/// when the book's folder looks like its title, the folder above is the author.
fn calibre_layout_author(up: &[String], stem: &str) -> Option<String> {
    let (title_dir, author_dir) = (up.first()?, up.get(1)?);
    let (t, s) = (squash(strip_id(title_dir)), squash(stem));
    if t.len() >= 3 && (s.starts_with(&t) || t.starts_with(&s) || s.contains(&t)) {
        clean(author_dir)
    } else {
        None
    }
}

/// Where authors are in the folders under one root, as learned from Calibre's entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// Which folder above the book (1 = its own folder) names its first author.
    pub level: usize,
    /// How many folders deep those books are: only books at the same depth follow it.
    pub depth: usize,
}

/// The author layout of the books Calibre described under one root (e.g.
/// `Tag/Author/file`): the level most of them agree on, if at least three do and most do.
pub fn learn_author_level<'a>(samples: impl Iterator<Item = (Vec<String>, &'a [String])>) -> Option<Layout> {
    let mut hits = [0usize; 4];
    let mut deep = [0usize; 4];
    let mut depths: std::collections::HashMap<(usize, usize), usize> = std::collections::HashMap::new();
    for (up, authors) in samples {
        let names: Vec<String> = authors.iter().map(|a| fold(a)).collect();
        let joined = fold(&authors.join(" & "));
        for k in 1..=3 {
            let Some(f) = up.get(k - 1) else { break };
            deep[k] += 1;
            let f = fold(strip_id(f));
            if names.contains(&f) || f == joined {
                hits[k] += 1;
                *depths.entry((k, up.len())).or_default() += 1;
            }
        }
    }
    let level = (1..=3).filter(|&k| hits[k] >= 3 && hits[k] * 10 >= deep[k] * 6).max_by_key(|&k| hits[k])?;
    let depth = depths.iter().filter(|((k, _), _)| *k == level).max_by_key(|(_, n)| **n).map(|((_, d), _)| *d)?;
    Some(Layout { level, depth })
}

/// The best guess for a book that nothing else describes. `layout` is where authors are
/// in the folders under this root (`learn_author_level`), when known.
pub fn guess(root: &Path, path: &Path, format: Format, layout: Option<Layout>) -> Meta {
    let up = folders_up(root, path);
    let stem = tidy_stem(path);
    let author = match layout {
        Some(l) if l.depth == up.len() => up.get(l.level - 1).and_then(|f| clean(strip_id(f))),
        _ => calibre_layout_author(&up, &stem),
    };
    let mut m = from_name(path, format, author.as_deref());
    if m.authors.is_empty() {
        if let Some(a) = author {
            m.authors = vec![a];
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn g(rel: &str, format: Format, level: Option<usize>) -> Meta {
        let root = PathBuf::from("/card");
        let path = root.join(rel);
        let layout = level.map(|level| Layout { level, depth: folders_up(&root, &path).len() });
        guess(&root, &path, format, layout)
    }

    #[test]
    fn series_paren_template() {
        let m = g("Shelf/Jane Roe/Star Road (3) - The Long Way.epub", Format::Epub, None);
        assert_eq!(m.series.as_deref(), Some("Star Road"));
        assert_eq!(m.series_index, Some(3.0));
        assert_eq!(m.title.as_deref(), Some("The Long Way"));
        let m = g("x/Star Road (1.5) - Interlude.epub", Format::Epub, None);
        assert_eq!(m.series_index, Some(1.5));
    }

    #[test]
    fn author_dash_title() {
        let m = g("Jane Roe - A Quiet Book.epub", Format::Epub, None);
        assert_eq!(m.authors, vec!["Jane Roe"]);
        assert_eq!(m.title.as_deref(), Some("A Quiet Book"));
    }

    #[test]
    fn folder_author_decides_dash_side() {
        let m = g("Fiction/Jane Roe/A Quiet Book - Jane Roe.epub", Format::Epub, Some(1));
        assert_eq!(m.authors, vec!["Jane Roe"]);
        assert_eq!(m.title.as_deref(), Some("A Quiet Book"));
        let m = g("Fiction/Jane Roe/Part One - Beginnings.epub", Format::Epub, Some(1));
        assert_eq!(m.authors, vec!["Jane Roe"]);
        assert_eq!(m.title.as_deref(), Some("Part One - Beginnings"));
    }

    #[test]
    fn calibre_default_layout() {
        let m = g("Jane Roe/A Quiet Book (42)/A Quiet Book - Jane Roe.epub", Format::Epub, None);
        assert_eq!(m.authors, vec!["Jane Roe"]);
        assert_eq!(m.title.as_deref(), Some("A Quiet Book"));
        // A folder that is not the title says nothing.
        let m = g("Misc/Stuff/Notes.txt", Format::Txt, None);
        assert!(m.authors.is_empty());
        assert_eq!(m.title.as_deref(), Some("Notes"));
    }

    #[test]
    fn comic_volumes() {
        let m = g("Comics/Sky Pirates v03.cbz", Format::Cbz, None);
        assert_eq!((m.series.as_deref(), m.series_index), (Some("Sky Pirates"), Some(3.0)));
        let m = g("Comics/Sky Pirates Vol. 12 Storm.cbz", Format::Cbz, None);
        assert_eq!((m.series.as_deref(), m.series_index), (Some("Sky Pirates"), Some(12.0)));
        let m = g("Comics/Sky_Pirates_007.cbz", Format::Cbz, None);
        assert_eq!((m.series.as_deref(), m.series_index), (Some("Sky Pirates"), Some(7.0)));
        let m = g("Comics/Sky Pirates #5.cbz", Format::Cbz, None);
        assert_eq!(m.series_index, Some(5.0));
        // A bare number in a prose title is not a series.
        let m = g("Books/Room 101.epub", Format::Epub, None);
        assert!(m.series.is_none());
        // Words that only start like a marker are not one.
        let m = g("Books/Tea Time.cbz", Format::Cbz, None);
        assert!(m.series.is_none());
    }

    #[test]
    fn learns_level() {
        let a = vec!["Jane Roe".to_string()];
        let b = vec!["Sam Poe".to_string()];
        let s = vec![
            (vec!["Jane Roe".into(), "Shelf".into()], a.as_slice()),
            (vec!["jane roe".into(), "Shelf".into()], a.as_slice()),
            (vec!["Sam Poe".into(), "Other".into()], b.as_slice()),
            (vec!["Misc".into(), "Other".into()], b.as_slice()),
        ];
        assert_eq!(learn_author_level(s.into_iter()), Some(Layout { level: 1, depth: 2 }));
        let s = vec![(vec!["Jane Roe".into()], a.as_slice())];
        assert_eq!(learn_author_level(s.into_iter()), None);
    }

    #[test]
    fn layout_only_at_its_depth() {
        let root = PathBuf::from("/card");
        let l = Some(Layout { level: 1, depth: 2 });
        let m = guess(&root, &root.join("Shelf/Sam Poe/Untitled Draft.txt"), Format::Txt, l);
        assert_eq!(m.authors, vec!["Sam Poe"]);
        let m = guess(&root, &root.join("scratch-notes/Untitled Draft.txt"), Format::Txt, l);
        assert!(m.authors.is_empty());
    }

    #[test]
    fn learned_level_names_author() {
        let m = g("Shelf/Sam Poe/Untitled Draft.txt", Format::Txt, Some(1));
        assert_eq!(m.authors, vec!["Sam Poe"]);
        assert_eq!(m.title.as_deref(), Some("Untitled Draft"));
    }
}
