//! Test fixtures: a 3-page DjVu book (outline "Intro"/"Part Two"/"Detail", title "Test Book",
//! author "A. Writer", text "Hello DjVu world" on the first page) generated with cjb2/djvm/djvused
//! built from the djvulibre tarball by build.rs. Host builds only; `None` when cross-compiled.

use std::path::{Path, PathBuf};
use std::process::Command;

fn tools() -> Option<PathBuf> {
    option_env!("ROSIE_DJVU_TOOLS").map(PathBuf::from)
}

fn run(tools: &Path, name: &str, args: &[&std::ffi::OsStr]) {
    let st = Command::new(tools.join(name)).args(args).status().unwrap();
    assert!(st.success(), "{name} failed");
}

/// A 1-bit PBM (P4) with a black frame and a few filled blocks that look like text lines.
fn pbm(w: usize, h: usize, seed: usize) -> Vec<u8> {
    let stride = w.div_ceil(8);
    let mut bits = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let frame = x < 4 || y < 4 || x >= w - 4 || y >= h - 4;
            let line = (y / 12) % 2 == 0 && y > 20 && y < h - 20 && x > 20 && x < w - 20 && (x / (7 + seed)) % 3 != 2;
            bits[y * w + x] = frame || line;
        }
    }
    let mut out = format!("P4\n{w} {h}\n").into_bytes();
    for y in 0..h {
        let mut row = vec![0u8; stride];
        for x in 0..w {
            if bits[y * w + x] {
                row[x / 8] |= 0x80 >> (x % 8);
            }
        }
        out.extend(row);
    }
    out
}


/// Builds the fixture in a fresh temp directory; `name` keeps parallel tests apart.
pub fn make_book(name: &str) -> Option<PathBuf> {
    let t = tools()?;
    let dir = std::env::temp_dir().join(format!("rosie-djvu-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut pages = Vec::new();
    for i in 0..3 {
        let pbm_path = dir.join(format!("p{i}.pbm"));
        std::fs::write(&pbm_path, pbm(400, 300, i)).unwrap();
        let dj = dir.join(format!("p{i}.djvu"));
        run(&t, "cjb2", &["-dpi".as_ref(), "150".as_ref(), pbm_path.as_os_str(), dj.as_os_str()]);
        pages.push(dj);
    }
    let book = dir.join("book.djvu");
    let mut args: Vec<&std::ffi::OsStr> = vec!["-c".as_ref(), book.as_os_str()];
    args.extend(pages.iter().map(|p| p.as_os_str()));
    run(&t, "djvm", &args);

    std::fs::write(dir.join("outline.txt"), "(bookmarks (\"Intro\" \"#1\") (\"Part Two\" \"#2\" (\"Detail\" \"#3\")))\n").unwrap();
    std::fs::write(dir.join("meta.txt"), "title\t\"Test Book\"\nauthor\t\"A. Writer\"\n").unwrap();
    std::fs::write(dir.join("text.txt"), "(page 0 0 400 300 \"Hello DjVu world\")\n").unwrap();
    let script = format!(
        "set-outline {}; set-meta {}; select 1; set-txt {}",
        dir.join("outline.txt").display(),
        dir.join("meta.txt").display(),
        dir.join("text.txt").display()
    );
    run(&t, "djvused", &[book.as_os_str(), "-e".as_ref(), script.as_ref(), "-s".as_ref()]);
    Some(book)
}

