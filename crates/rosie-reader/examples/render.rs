//! `render <book> <page> <out.pgm>`: renders one page to a binary PGM.
use rosie_reader::{Document, Reflow};
use std::io::Write;
use std::path::Path;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() != 4 {
        eprintln!("usage: render <book> <page> <out.pgm>");
        std::process::exit(2);
    }
    if let Err(e) = run(&a[1], &a[2], &a[3]) {
        eprintln!("render: {e}");
        std::process::exit(1);
    }
}

fn run(book: &str, page: &str, out: &str) -> Result<(), Box<dyn std::error::Error>> {
    let page: usize = page.parse()?;
    let reflow = Reflow::default();
    let doc = Document::open(Path::new(book), &reflow)?;
    eprintln!("{} pages, reflowable: {}", doc.page_count(), doc.is_reflowable());
    let img = doc.render(page, reflow.width, reflow.height)?;
    let mut f = std::fs::File::create(out)?;
    write!(f, "P5\n{} {}\n255\n", img.width, img.height)?;
    f.write_all(&img.pixels)?;
    Ok(())
}
