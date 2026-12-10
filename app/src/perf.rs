//! Timing of the Library with thousands of books. Ignored by default:
//! `ROSIE_PERF_N=5000 cargo test --release -p rosie perf -- --ignored --nocapture`
use crate::app::{App, Layout, Msg, Screen, Tab, View};
use crate::mock;
use rosie_platform::sim;
use rosie_platform::Platform;
use rosie_ui::refresh::Change;
use rosie_ui::widget::KeyPress;
use std::path::Path;
use std::time::{Duration, Instant};

/// `n` tiny book files in folders of 40 with a `metadata.calibre` each (authors, series
/// every 5 books, a collection every 25 books). Phase 2 cannot parse them (no covers, so
/// every cell is a placeholder: the worst case for drawing).
pub fn write_big_library(dir: &Path, n: usize) {
    let per = 40;
    for f in 0..n.div_ceil(per) {
        let folder = dir.join(format!("Author {f:03}"));
        std::fs::create_dir_all(&folder).unwrap();
        let mut list: Vec<String> = vec![];
        for k in 0..per.min(n - f * per) {
            let i = f * per + k;
            let lpath = format!("Book number {i:05} about things.epub");
            std::fs::write(folder.join(&lpath), format!("tiny {i}")).unwrap();
            let series = if k % 5 < 3 { format!("\"Series {f}-{}\"", k / 5) } else { "null".to_string() };
            list.push(format!(
                r#"{{"lpath":"{lpath}","title":"Book number {i:05} about things","title_sort":"Book number {i:05} about things","authors":["Author {f:03}"],"series":{series},"series_index":{},"tags":["Shelf {}"],"uuid":"u{i}"}}"#,
                k % 5 + 1,
                i / 25
            ));
        }
        std::fs::write(folder.join("metadata.calibre"), format!("[{}]", list.join(",")).into_bytes()).unwrap();
    }
}

fn time(f: impl FnOnce()) -> Duration {
    let t = Instant::now();
    f();
    t.elapsed()
}

fn ms(d: Duration) -> String {
    format!("{:8.1} ms", d.as_secs_f64() * 1000.0)
}

fn redraw(app: &mut App, p: &mut Platform, c: Change) {
    app.redraw(p, c).unwrap();
}

#[test]
#[ignore]
fn perf_big_library() {
    let n: usize = std::env::var("ROSIE_PERF_N").ok().and_then(|s| s.parse().ok()).unwrap_or(3000);
    let root = mock::TempRoot::new("perf");
    let (mut p, _st) = sim::headless_in(root.path());
    let books = p.system.paths().books;
    write_big_library(&books, n);
    let mut app = None;
    let t_new = time(|| app = Some(App::new(&p, true)));
    let mut app = app.unwrap();
    println!("PERF books requested {n}, in library {}", app.all(rosie_library::Sort::Title).len());
    println!("PERF App::new (open + scan)            {}", ms(t_new));
    app.show(Screen::Root(Tab::Library));
    println!("PERF first Library redraw              {}", ms(time(|| redraw(&mut app, &mut p, Change::Screen))));
    println!("PERF second Library redraw (warm)      {}", ms(time(|| redraw(&mut app, &mut p, Change::Content))));
    let t = time(|| {
        for _ in 0..5 {
            app.update(Msg::PageNext);
            redraw(&mut app, &mut p, Change::Content);
        }
    });
    println!("PERF page turn (avg of 5)              {}", ms(t / 5));
    println!("PERF switch to list     (first draw)    {}", ms(time(|| {
        app.update(Msg::SetLayout(Layout::List));
        redraw(&mut app, &mut p, Change::Content);
    })));
    println!("PERF list     page turn                {}", ms(time(|| {
        app.update(Msg::PageNext);
        redraw(&mut app, &mut p, Change::Content);
    })));
    for (name, v) in [("authors", View::Authors), ("series", View::Series), ("sets", View::Collections), ("folders", View::Folders), ("books", View::Books)] {
        println!("PERF switch to {name:<8} (first draw)    {}", ms(time(|| {
            app.update(Msg::SetView(v));
            redraw(&mut app, &mut p, Change::Content);
        })));
        println!("PERF {name:<8} page turn                {}", ms(time(|| {
            app.update(Msg::PageNext);
            redraw(&mut app, &mut p, Change::Content);
        })));
    }
    app.update(Msg::SetLayout(Layout::Covers));
    println!("PERF switch to covers   (first draw)    {}", ms(time(|| redraw(&mut app, &mut p, Change::Content))));
    println!("PERF covers   page turn                {}", ms(time(|| {
        app.update(Msg::PageNext);
        redraw(&mut app, &mut p, Change::Content);
    })));
    app.show(Screen::Search);
    redraw(&mut app, &mut p, Change::Screen);
    let mut tot = Duration::ZERO;
    for (k, c) in "book 00".chars().enumerate() {
        let d = time(|| {
            app.update(Msg::Key(KeyPress::Char(c)));
            redraw(&mut app, &mut p, Change::Content);
        });
        tot += d;
        println!("PERF search keystroke {} {c:?}            {}", k + 1, ms(d));
    }
    println!("PERF search keystroke avg              {}", ms(tot / 7));
}
