//! `relayout <book> [start fraction]`: times what the reader does on open and on each settings
//! change, the way the app does it (open_at / relayout_at, then render; background counting
//! taken in with refine), and checks the results against a full layout (`Document::open`):
//! same page count, same page image at the same place, bold on and off back to the same page.
use rosie_reader::{Document, Reflow};
use std::path::Path;
use std::time::{Duration, Instant};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 2 {
        eprintln!("usage: relayout <book> [start fraction 0..1]");
        std::process::exit(2);
    }
    let path = Path::new(&a[1]);
    let frac: f64 = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(0.5);
    let mut r = Reflow::default();
    let mut ok = true;

    // Reference: everything laid out at once (the old way).
    let t = Instant::now();
    let full = Document::open(path, &r).expect("open");
    let full_pages = full.page_count();
    println!("full layout     {:>7.0} ms  {full_pages} pages", ms(t));
    let start_page = ((full_pages as f64 * frac) as usize).min(full_pages - 1);
    let place = full.location(start_page).expect("location");
    let cache = std::env::temp_dir().join(format!("rosie-pagecache-bench-{}", std::process::id()));
    rosie_reader::set_page_cache_dir(Some(cache.clone()));

    let t = Instant::now();
    let (mut doc, mut page) = Document::open_at(path, &r, Some(&place)).expect("open_at");
    page = doc.settle(page, false);
    let first = doc.render(page, r.width, r.height).expect("render");
    println!("open, 1st page  {:>7.0} ms  page {page} of ~{}", ms(t), doc.page_count());
    settle_counts(&mut doc, &mut page);
    if doc.page_count() != full_pages || page != start_page {
        println!("  MISMATCH: {} pages (full: {full_pages}), page {page} (full: {start_page})", doc.page_count());
        ok = false;
    }
    let want = full.render(start_page, r.width, r.height).expect("render");
    if first.pixels != want.pixels {
        println!("  MISMATCH: first page image differs from the full layout's");
        ok = false;
    }

    let mut place = doc.location(page).expect("location");
    let step = |name: &str, r: &Reflow, doc: &mut Document, page: &mut usize| {
        let t = Instant::now();
        *page = doc.relayout_at(r, &place).expect("relayout");
        *page = doc.settle(*page, false);
        let img = doc.render(*page, r.width, r.height).expect("render");
        println!("{name:<15} {:>7.0} ms  page {} of ~{}", ms(t), *page, doc.page_count());
        settle_counts(doc, page);
        img
    };
    r.font_size += 1.0;
    step("font size +1", &r, &mut doc, &mut page);
    r.font_size -= 1.0;
    step("font size -1", &r, &mut doc, &mut page);
    r.bold = true;
    step("bold on", &r, &mut doc, &mut page);
    r.bold = false;
    let back = step("bold off", &r, &mut doc, &mut page);
    if page != start_page || back.pixels != first.pixels {
        println!("  MISMATCH: bold on/off came back to page {page}, not {start_page} (same image: {})", back.pixels == first.pixels);
        ok = false;
    }
    place = doc.location(page).expect("location");
    let _ = place;

    let t = Instant::now();
    let p = doc.settle(page + 1, false);
    let _ = doc.render(p, r.width, r.height);
    println!("next page       {:>7.0} ms", ms(t));
    let t = Instant::now();
    let (mut again, p) = Document::open_at(path, &r, Some(&doc.location(page).unwrap())).expect("open_at");
    let p = again.settle(p, false);
    let _ = again.render(p, r.width, r.height);
    println!("reopen          {:>7.0} ms  page {p} of {} (cached counts: {})", ms(t), again.page_count(), !again.pending());
    let _ = std::fs::remove_dir_all(&cache);
    println!("{}", if ok { "OK" } else { "FAILED" });
    if !ok {
        std::process::exit(1);
    }
}

/// Waits for the background counts and takes them in, as the app's tick does.
fn settle_counts(doc: &mut Document, page: &mut usize) {
    let t = Instant::now();
    while doc.pending() {
        if let Some(p) = doc.refine(*page) {
            *page = p;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    println!("  counted in background {:>7.0} ms: {} pages, now page {}", ms(t), doc.page_count(), *page);
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}
