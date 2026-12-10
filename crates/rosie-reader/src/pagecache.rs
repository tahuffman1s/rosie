//! Page counts per chapter, kept on disk per book file and layout settings, so opening a book
//! again or going back to settings used before numbers every page at once instead of laying the
//! whole book out. One small file per (book, settings); the key covers the file's size and
//! modification time, every layout setting, the font files and the MuPDF version, so a changed
//! book or font simply misses. Off until `set_page_cache_dir` names a folder.

use crate::Reflow;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

static DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

/// What the counts depend on beyond the inputs below: bump when the shim's pagination changes.
const FORMAT: &str = "rosie-pages 1 mupdf 1.26.7";
/// Entries kept; the oldest go first.
const KEEP: usize = 400;

/// Where page counts are kept (created when first needed); `None` turns the cache off.
pub fn set_page_cache_dir(dir: Option<PathBuf>) {
    if let Ok(mut d) = DIR.lock() {
        *d = dir;
    }
}

fn fnv64(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &x| (h ^ x as u64).wrapping_mul(0x0100_0000_01b3))
}

fn stamp(p: &Path) -> String {
    match std::fs::metadata(p) {
        Ok(m) => {
            let t = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
            format!("{} {} {}", p.display(), m.len(), t)
        }
        Err(_) => format!("{} missing", p.display()),
    }
}

/// The cache file for `book` laid out with `r`, or None when the cache is off.
pub(crate) fn entry(book: &Path, r: &Reflow) -> Option<PathBuf> {
    let dir = DIR.lock().ok()?.clone()?;
    std::fs::metadata(book).ok()?;
    let mut key = format!(
        "{FORMAT}\n{}\n{}x{} {} {} {}\n{}",
        stamp(book),
        r.width,
        r.height,
        r.dpi,
        r.font_size,
        r.hyphenate,
        crate::css::user_css(r)
    );
    for f in [&r.font, &r.font_bold, &r.font_italic, &r.font_bold_italic].into_iter().flatten() {
        key.push('\n');
        key.push_str(&stamp(f));
    }
    Some(dir.join(format!("{:016x}", fnv64(key.as_bytes()))))
}

/// Saved counts, one per chapter; None if there are none (or the file is not ours).
pub(crate) fn read(path: &Path) -> Option<Vec<i32>> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut lines = text.lines();
    if lines.next()? != FORMAT {
        return None;
    }
    let v: Vec<i32> = lines.next()?.split_whitespace().map(|n| n.parse().ok().filter(|&n: &i32| n > 0)).collect::<Option<_>>()?;
    if v.is_empty() { None } else { Some(v) }
}

/// Saves the counts (best effort: a failure only means no cache next time).
pub(crate) fn write(path: &Path, counts: &[i32]) {
    let Some(dir) = path.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let body = format!("{FORMAT}\n{}\n", counts.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(" "));
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, body).is_ok() && std::fs::rename(&tmp, path).is_ok() {
        prune(dir);
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
}

fn prune(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> =
        rd.flatten().filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    if files.len() <= KEEP {
        return;
    }
    files.sort();
    for (_, p) in &files[..files.len() - KEEP] {
        let _ = std::fs::remove_file(p);
    }
}
