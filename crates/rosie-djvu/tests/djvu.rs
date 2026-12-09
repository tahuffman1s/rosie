//! Fixtures are generated at test time (see `rosie_djvu::fixture`).

use rosie_djvu::{fixture::make_book, Djvu, Error};

struct Fixture {
    path: std::path::PathBuf,
}

fn make_fixture(name: &str) -> Option<Fixture> {
    make_book(name).map(|path| Fixture { path })
}

#[test]
fn open_and_count() {
    let Some(f) = make_fixture("count") else { return };
    let d = Djvu::open(&f.path).unwrap();
    assert_eq!(d.page_count(), 3);
    assert_eq!(d.page_size(0).unwrap(), (400, 300, 150));
    assert!(matches!(d.page_size(3), Err(Error::NoSuchPage(3))));
}

#[test]
fn render_fits_and_has_ink() {
    let Some(f) = make_fixture("render") else { return };
    let d = Djvu::open(&f.path).unwrap();
    let g = d.render(0, 200, 200).unwrap();
    assert_eq!((g.width, g.height), (200, 150));
    assert_eq!(g.pixels.len(), 200 * 150);
    let dark = g.pixels.iter().filter(|&&v| v < 100).count();
    let light = g.pixels.iter().filter(|&&v| v > 200).count();
    assert!(dark > 500, "dark {dark}");
    assert!(light > 500, "light {light}");
    // Scaling up, tall box: width-limited.
    let g = d.render(1, 800, 2000).unwrap();
    assert_eq!((g.width, g.height), (800, 600));
    // Frame: the top-left corner pixel is black (top row first).
    assert!(g.pixels[0] < 100);
    assert!(d.render(0, 0, 10).is_err());
    assert!(d.render(9, 10, 10).is_err());
}

#[test]
fn outline_metadata_text() {
    let Some(f) = make_fixture("meta") else { return };
    let d = Djvu::open(&f.path).unwrap();
    let o = d.outline();
    let got: Vec<_> = o.iter().map(|e| (e.level, e.title.as_str(), e.page)).collect();
    assert_eq!(got, vec![(0, "Intro", Some(0)), (0, "Part Two", Some(1)), (1, "Detail", Some(2))]);
    let (t, a) = d.metadata();
    assert_eq!(t.as_deref(), Some("Test Book"));
    assert_eq!(a.as_deref(), Some("A. Writer"));
    assert_eq!(d.page_text(0).as_deref(), Some("Hello DjVu world"));
    assert_eq!(d.page_text(1), None);
}

#[test]
fn bad_files() {
    let dir = std::env::temp_dir().join(format!("rosie-djvu-bad-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    assert!(matches!(Djvu::open(&dir.join("missing.djvu")), Err(Error::Open(_))));
    let junk = dir.join("junk.djvu");
    std::fs::write(&junk, b"this is not a djvu file at all").unwrap();
    assert!(matches!(Djvu::open(&junk), Err(Error::Open(_))));
}
