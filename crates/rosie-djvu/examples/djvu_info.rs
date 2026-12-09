use std::path::Path;

fn main() {
    let path = std::env::args().nth(1).expect("usage: djvu_info FILE.djvu");
    let d = rosie_djvu::Djvu::open(Path::new(&path)).expect("open");
    println!("pages: {}", d.page_count());
    println!("meta: {:?}", d.metadata());
    for e in d.outline() {
        println!("{}{} -> {:?}", "  ".repeat(e.level as usize), e.title, e.page);
    }
    let p = d.render(0, 825, 1200).expect("render");
    let dark = p.pixels.iter().filter(|&&v| v < 128).count();
    println!("page 0: {}x{}, {} dark pixels", p.width, p.height, dark);
}
