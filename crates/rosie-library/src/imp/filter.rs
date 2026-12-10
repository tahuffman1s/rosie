//! The automatic not-a-book filter. A phone-style card holds more than books: app data,
//! photos, music, READMEs and licences of software, logs, exported web pages. Listing
//! them would bury the library, so the listing judges every file it already stats (path,
//! name, format, size, and how many HTML files sit next to it; no extra I/O) and flags
//! the obvious non-books. Flagged files stay in the database (`books.junk = 1`) and are
//! listed by `Library::hidden` as `HiddenWhy::Filtered`; showing one keeps it shown.
//!
//! Two outputs:
//!  * `prune_dir`: folders that cannot hold user books are not entered at all (system and
//!    recycle folders, `Android/data`, `Android/obb`, eros's crash logs in `eros-log/` at a
//!    root, `node_modules`, ...).
//!  * `judge`: a per-file verdict. It errs strongly towards keeping.
//!
//! Rules of `judge` (score; `Filtered` when it is `<= -5`, so one weak hint never drops a file):
//!  * empty file: filtered, whatever it is.
//!  * strong book formats (epub, mobi/azw/prc, fb2/fbz, cbz, cbr, djvu): always kept.
//!  * weak formats (txt, html, rtf, docx, odt, pdf) start at 0 and move by:
//!    - name is a software/boilerplate file (README, LICENSE/LICENCE, COPYING, CHANGELOG,
//!      CHANGES, HISTORY, NEWS, AUTHORS, CONTRIBUTORS, CREDITS, INSTALL, TODO, EULA,
//!      NOTICE, privacy/terms files, with a `-en`/`_mit`/`.first` suffix allowed but not a
//!      space, so "License to Kill" is a title), a log (`*.log.txt`, date-stamped names),
//!      an Office lock file (`~$x.docx`): -10.
//!    - smaller than 1 KiB: -10. A `.txt` under 2 KiB: -5.
//!    - under a media, app or system folder (DCIM, Pictures, Music, Movies, Podcasts,
//!      Ringtones, Alarms, Notifications, Recordings, Screenshots, Android, cache, tmp,
//!      logs, site-packages, firmware, ...), or one whose name has a log/cache/tmp/crash/dump
//!      word in it (`eros-log`, `app_logs`, `Reader.Cache`): -6. Under docs/software/src-like
//!      folders: -3.
//!    - `index.html` and friends: -5. An HTML file among 6 or more HTML files in its
//!      folder (a saved web page or a documentation dump): -8.
//!    - folders named Books, eBooks, Library, Calibre, Kindle, Comics, Manga, Novels, ...: +3.
//!    - Calibre-style naming (`Author/Title - Author.ext`, or `Author - Title`): +2 / +1.
//!    - size: `.txt` >= 100 KiB +1, >= 1 MiB +3 (a long text is a book even among
//!      music); `.pdf` >= 1 MiB +1.
//!
//! Decisions on the cases the owner asked about: a 300 KB `Documents/notes.txt` is kept (a
//! text that long may be a book; hide it by hand); `Download/War and Peace.txt` (3 MB) is
//! kept; a `.pdf` manual in Download is kept; `Music/Artist/booklet.pdf` is filtered (a
//! small PDF among music is not a book; a 3 MB `.txt` there would stay); a short
//! `Books/story.txt` of 1.5 KiB is kept (the Books folder outweighs the size), the same
//! file in Download is filtered.
//!
//! The verdict is re-evaluated at every scan, so a file that grows past a threshold or a
//! rule that changes with a new Rosie takes effect without the user doing anything.
use crate::Format;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Book,
    Filtered,
}

/// What `judge` needs to know about the folder of a file.
pub struct DirInfo<'a> {
    /// Names of the folders from the library root to this folder, lower case.
    pub rel: &'a [String],
    /// HTML files (.html, .htm, .xhtml) in this folder.
    pub html: usize,
}

/// Folders (by name, below the root or anywhere) never entered.
const PRUNE_ANYWHERE: [&str; 11] = [
    "system volume information",
    "$recycle.bin",
    "lost.dir",
    "lost+found",
    "recycled",
    "recycler",
    "found.000",
    "node_modules",
    "__pycache__",
    "site-packages",
    "dist-packages",
];

/// True for a folder that cannot hold user books: `name` (lower case) in the folder `rel`
/// (lower case names from the root). Hidden folders (leading dot) and KOReader's `.sdr`
/// folders are handled by the walk itself.
pub fn prune_dir(rel: &[String], name: &str) -> bool {
    PRUNE_ANYWHERE.contains(&name)
        || name == "__macosx"
        || (rel.len() == 1 && rel[0] == "android" && (name == "data" || name == "obb"))
        // eros writes its crash logs (small .txt files) here on the card and internal storage.
        || (rel.is_empty() && name == "eros-log")
}

/// Folders of media, apps and the system: nothing there is a book unless its format says so.
const JUNK_DIRS: [&str; 33] = [
    "dcim", "pictures", "picture", "photos", "camera", "music", "movies", "videos", "video", "podcasts", "ringtones",
    "alarms", "notifications", "recordings", "screenshots", "android", "cache", "caches", "tmp", "temp", "logs", "log",
    "site-packages", "dist-packages", "node_modules", "lost+found", "firmware", "drivers", "sdk", "apps", "windows",
    "program files", "thumbnails",
];

/// Words that make a folder a log, cache or scratch folder wherever they appear in its
/// name (split on `-`, `_`, `.` and space): `eros-log`, `app_logs`, `crash.dumps`, `My Cache`.
const JUNK_WORDS: [&str; 11] = ["log", "logs", "cache", "caches", "tmp", "temp", "crash", "crashes", "crashlogs", "dump", "dumps"];

fn junk_dir(d: &str) -> bool {
    JUNK_DIRS.contains(&d) || d.split(['-', '_', '.', ' ']).any(|w| JUNK_WORDS.contains(&w))
}

/// Folders of software and its documentation.
const DOC_DIRS: [&str; 9] = ["doc", "docs", "documentation", "software", "src", "source", "include", "man", "manual"];

/// Folders people keep books in.
const BOOK_DIRS: [&str; 20] = [
    "books", "book", "ebooks", "ebook", "e-books", "e-book", "library", "calibre", "calibre library", "kindle",
    "comics", "manga", "novels", "reading", "my books", "libros", "livres", "bücher", "livros", "audiobooks",
];

/// Names (without extension) of boilerplate files shipped with software and projects.
const BOILERPLATE: [&str; 28] = [
    "readme", "license", "licence", "copying", "changelog", "changes", "history", "news", "authors", "contributors",
    "credits", "install", "installation", "todo", "eula", "notice", "version", "release-notes", "releasenotes",
    "privacy", "privacy-policy", "privacypolicy", "terms", "terms-of-service", "terms-and-conditions", "tos",
    "robots", "sitemap",
];

/// Prefix match with a separator (but not a space): `readme-en`, `LICENSE_MIT`, `README.first`.
fn boilerplate(stem: &str) -> bool {
    BOILERPLATE.iter().any(|w| {
        stem == *w || stem.strip_prefix(w).is_some_and(|r| r.starts_with(['-', '_', '.']))
    })
}

/// `2024-03-05`, `20240305_101500`, `log_2024-03-05`, `crash 2024.03.05 10.15`: a stamp
/// with at most a log-ish word before it.
fn stamped(stem: &str) -> bool {
    let rest = stem.trim_start_matches(|c: char| c.is_ascii_alphabetic());
    let word = &stem[..stem.len() - rest.len()];
    if !word.is_empty() && !["log", "crash", "debug", "trace", "output", "out", "error", "errors", "report"].contains(&word) {
        return false;
    }
    let rest = rest.trim_start_matches(['-', '_', ' ']);
    rest.chars().filter(|c| c.is_ascii_digit()).count() >= 8
        && rest.chars().all(|c| c.is_ascii_digit() || matches!(c, '-' | '_' | '.' | ':' | ' ' | 't'))
}

fn strong(f: Format) -> bool {
    matches!(f, Format::Epub | Format::Mobi | Format::Azw3 | Format::Fb2 | Format::Fbz | Format::Cbz | Format::Cbr | Format::Djvu)
}

const KIB: u64 = 1024;

/// The verdict for one file. `name` is the file name with extension (any case).
pub fn judge(dir: &DirInfo, name: &str, format: Format, size: u64) -> Verdict {
    if size == 0 {
        return Verdict::Filtered;
    }
    if strong(format) {
        return Verdict::Book;
    }
    let lname = name.to_lowercase();
    let stem = lname.rsplit_once('.').map_or(lname.as_str(), |(s, _)| s);
    let mut score: i32 = 0;
    if lname.starts_with("~$") || boilerplate(stem) || lname.ends_with(".log.txt") || stem.ends_with(".log") || stamped(stem) {
        score -= 10;
    }
    if size < KIB {
        score -= 10;
    } else if format == Format::Txt && size < 2 * KIB {
        score -= 5;
    }
    if matches!(stem, "index" | "default" | "home") && format == Format::Html {
        score -= 5;
    }
    if format == Format::Html && dir.html >= 6 {
        score -= 8;
    }
    if dir.rel.iter().any(|d| junk_dir(d)) {
        score -= 6;
    } else if dir.rel.iter().any(|d| DOC_DIRS.contains(&d.as_str())) {
        score -= 3;
    }
    if dir.rel.iter().any(|d| BOOK_DIRS.contains(&d.as_str())) {
        score += 3;
    }
    // Calibre's layouts: "Author/Title - Author.ext" and "Author/Title/Title - Author.ext".
    if let Some((_, author)) = stem.rsplit_once(" - ") {
        if dir.rel.iter().rev().take(2).any(|d| d == author) {
            score += 2;
        } else {
            score += 1;
        }
    }
    match format {
        Format::Txt if size >= 1024 * KIB => score += 3,
        Format::Txt if size >= 100 * KIB => score += 1,
        Format::Pdf if size >= 1024 * KIB => score += 1,
        _ => {}
    }
    if score <= -5 { Verdict::Filtered } else { Verdict::Book }
}

#[cfg(test)]
mod tests {
    use super::*;

    const K: u64 = 1024;
    const M: u64 = 1024 * 1024;

    fn verdict(path: &str, size: u64, html: usize) -> Verdict {
        let comps: Vec<String> = path.split('/').map(|s| s.to_lowercase()).collect();
        let dirs = &comps[..comps.len() - 1];
        let name = path.rsplit('/').next().unwrap();
        let f = Format::from_path(std::path::Path::new(name)).unwrap();
        judge(&DirInfo { rel: dirs, html }, name, f, size)
    }

    /// (path from the library root, size, html files in the folder, kept?)
    const TABLE: &[(&str, u64, usize, bool)] = &[
        // strong formats stay
        ("Books/The Hobbit.epub", 800 * K, 0, true),
        ("DCIM/scan.djvu", 2 * M, 0, true),
        ("Music/odd/Novel.mobi", 400 * K, 0, true),
        ("Software/tool/doc/manual.epub", 100 * K, 0, true),
        ("tiny.epub", 9, 0, true),
        ("Comics/X-Men 001.cbz", 20 * M, 0, true),
        ("a.fb2", 300 * K, 0, true),
        ("empty.epub", 0, 0, false),
        ("zero.txt", 0, 0, false),
        // titles that look like boilerplate but are not
        ("Books/License to Kill.epub", 500 * K, 0, true),
        ("Books/License to Kill.txt", 300 * K, 0, true),
        ("Download/Readme Before You Die.pdf", 3 * M, 0, true),
        ("Books/Fleming, Ian - Readme.txt", 90 * K, 0, true),
        ("Books/News from Nowhere.txt", 400 * K, 0, true),
        ("Books/Credits.txt", 20 * K, 0, false),
        ("History of Rome.pdf", 8 * M, 0, true),
        ("Download/The History.txt", 2 * M, 0, true),
        // boilerplate
        ("Software/tool/README.txt", 4 * K, 0, false),
        ("Download/readme.txt", 4 * K, 0, false),
        ("Books/README.txt", 4 * K, 0, false),
        ("Download/LICENSE.txt", 12 * K, 0, false),
        ("Download/COPYING.txt", 12 * K, 0, false),
        ("proj/CHANGELOG.txt", 30 * K, 0, false),
        ("proj/README-en.txt", 3 * K, 0, false),
        ("proj/LICENSE_MIT.txt", 3 * K, 0, false),
        ("proj/AUTHORS.txt", 3 * K, 0, false),
        ("proj/EULA.txt", 30 * K, 0, false),
        ("proj/privacy-policy.html", 30 * K, 0, false),
        ("proj/Terms.pdf", 90 * K, 0, false),
        ("proj/TODO.txt", 3 * K, 0, false),
        // logs and lock files
        ("Documents/app.log.txt", 50 * K, 0, false),
        ("Documents/2024-03-05.txt", 50 * K, 0, false),
        ("Documents/log_20240305_101500.txt", 50 * K, 0, false),
        ("Documents/~$Report.docx", 2 * K, 0, false),
        ("Documents/Report.docx", 40 * K, 0, true),
        // media, app and system folders
        ("DCIM/Camera/notes.txt", 300 * K, 0, false),
        ("Music/Artist/booklet.pdf", 800 * K, 0, false),
        ("Music/Artist/lyrics.txt", 3 * K, 0, false),
        ("Music/Liner Notes/Great Essays.txt", 3 * M, 0, true),
        ("Pictures/receipt.pdf", 120 * K, 0, false),
        ("Podcasts/show/notes.html", 20 * K, 0, false),
        ("Ringtones/info.txt", 5 * K, 0, false),
        ("Android/media/com.app/readme.txt", 5 * K, 0, false),
        ("Notifications/x.txt", 3 * K, 0, false),
        ("Download/cache/page.html", 40 * K, 0, false),
        ("Software/tool/doc/guide.pdf", 400 * K, 0, true),
        // size
        ("Download/note.txt", 300, 0, false),
        ("Download/short.txt", 1500, 0, false),
        ("Books/short story.txt", 1500, 0, true),
        ("Download/story.txt", 5 * K, 0, true),
        ("Documents/notes.txt", 300 * K, 0, true),
        ("Download/War and Peace.txt", 3 * M, 0, true),
        ("Download/manual.pdf", 2 * M, 0, true),
        ("Download/tiny.pdf", 600, 0, false),
        ("Documents/Books/Dune.pdf", 5 * M, 0, true),
        // web pages
        ("Download/saved page/index.html", 30 * K, 1, false),
        ("Download/site/chapter1.html", 30 * K, 12, false),
        ("Books/Some Site/page3.html", 30 * K, 12, false),
        ("Books/My Novel/index.html", 300 * K, 1, true),
        ("Download/Alice.html", 150 * K, 1, true),
        ("Books/Frankenstein.html", 400 * K, 3, true),
        // calibre style and positive folders
        ("Ann Lee/Moon Garden/Moon Garden - Ann Lee.txt", 1500, 0, true),
        ("Ann Lee/Moon Garden - Ann Lee.rtf", 40 * K, 0, true),
        ("Calibre/x/notes.txt", 1500, 0, true),
        ("eBooks/readme.txt", 4 * K, 0, false),
        ("Kindle/My Clippings.txt", 80 * K, 0, true),
        // eros crash logs (also never entered at the root, see `pruned_folders`), and log,
        // cache and scratch folders by a word of their name
        ("eros-log/crash-20261209-101500.txt", 2 * K, 0, false),
        ("eros-log/rosie.txt", 11 * K, 0, false),
        ("eros-log/kernel panic.txt", 6 * K, 0, false),
        ("backup/eros-log/boot.txt", 8 * K, 0, false),
        ("myapp_logs/out.txt", 40 * K, 0, false),
        ("Reader.Cache/page.html", 20 * K, 0, false),
        ("crash dumps/report.txt", 9 * K, 0, false),
        ("Books/Captain's Log/Stardate.txt", 300 * K, 0, true),
        ("Logan/Wolverine.txt", 300 * K, 0, true),
        ("Catalog/Seeds 2026.pdf", 3 * M, 0, true),
        ("eros-log/stray.epub", 300 * K, 0, true),
    ];

    #[test]
    fn table() {
        for &(path, size, html, keep) in TABLE {
            let got = verdict(path, size, html) == Verdict::Book;
            assert_eq!(got, keep, "{path} ({size} bytes, {html} html siblings): kept={got}, expected {keep}");
        }
        assert!(TABLE.len() >= 40);
    }

    #[test]
    fn pruned_folders() {
        let p = |rel: &[&str], n: &str| prune_dir(&rel.iter().map(|s| s.to_string()).collect::<Vec<_>>(), n);
        assert!(p(&["android"], "data"));
        assert!(p(&["android"], "obb"));
        assert!(p(&[], "lost.dir"));
        assert!(p(&[], "system volume information"));
        assert!(p(&[], "$recycle.bin"));
        assert!(p(&["proj"], "node_modules"));
        assert!(p(&["proj", "x"], "__pycache__"));
        assert!(p(&[], "eros-log"));
        // Elsewhere an `eros-log` folder is entered (its text files are filtered by `judge`).
        assert!(!p(&["backup"], "eros-log"));
        // Folders that may hold books are entered.
        assert!(!p(&["android"], "media"));
        assert!(!p(&["books"], "data"));
        for n in ["music", "dcim", "documents", "download", "books", "pictures"] {
            assert!(!p(&[], n), "{n}");
        }
    }
}
