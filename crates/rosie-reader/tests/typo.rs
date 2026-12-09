//! Each typography setting changes the layout (page count) or the rendered pixels.
use rosie_reader::{Document, GreyImage, Reflow};
use std::path::PathBuf;

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rosie-typo-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

fn font(file: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts").join(file)
}

fn small() -> Reflow {
    Reflow { width: 400, height: 600, ..Reflow::default() }
}

const WORDS: &str = "The extraordinarily responsible administrators communicated internationally about \
    uncomfortable circumstances, notwithstanding the straightforwardness of the unconventional \
    recommendations, while characteristically understanding misunderstandings.";

fn book(name: &str) -> PathBuf {
    let mut s = String::from("<html lang=\"en\"><head><title>T</title></head><body>");
    for i in 0..40 {
        s.push_str(&format!("<p>Paragraph {i}. {WORDS} <b>Bold words here.</b> <i>Italic words there.</i></p>"));
    }
    s.push_str("</body></html>");
    let p = tmp(&format!("{name}.html"));
    std::fs::write(&p, s).unwrap();
    p
}

fn ink(img: &GreyImage) -> u64 {
    img.pixels.iter().map(|&p| 255 - p as u64).sum()
}

fn page0(doc: &Document, r: &Reflow) -> GreyImage {
    doc.render(0, r.width, r.height).unwrap()
}

#[test]
fn vertical_margin_changes_page_count() {
    let mut doc = Document::open(&book("vm"), &small()).unwrap();
    let base = doc.page_count();
    doc.relayout(&Reflow { margin_v: Some(70.0), ..small() }).unwrap();
    assert!(doc.page_count() > base, "{} vs {base}", doc.page_count());
    // The sides alone do not matter to a tall margin change: back to the default.
    doc.relayout(&small()).unwrap();
    assert_eq!(doc.page_count(), base);
}

#[test]
fn justification_changes_pixels_not_pages() {
    let mut doc = Document::open(&book("just"), &small()).unwrap();
    let j = page0(&doc, &small());
    let left = Reflow { justify: false, ..small() };
    doc.relayout(&left).unwrap();
    let l = page0(&doc, &left);
    assert!(j.pixels != l.pixels, "ragged and justified pages look the same");
    // Back to justified: identical to the first render.
    doc.relayout(&small()).unwrap();
    assert!(page0(&doc, &small()).pixels == j.pixels);
}

#[test]
fn hyphenation_changes_layout() {
    let narrow = Reflow { width: 300, height: 500, margin: 14.0, ..Reflow::default() };
    let mut doc = Document::open(&book("hyph"), &narrow).unwrap();
    let plain = page0(&doc, &narrow);
    let pages_plain = doc.page_count();
    let hy = Reflow { hyphenate: true, ..narrow.clone() };
    doc.relayout(&hy).unwrap();
    let hyph = page0(&doc, &hy);
    assert!(plain.pixels != hyph.pixels, "hyphenation changed nothing");
    // Words split across lines save room.
    assert!(doc.page_count() <= pages_plain, "{} vs {pages_plain}", doc.page_count());
    doc.relayout(&narrow).unwrap();
    assert_eq!(doc.page_count(), pages_plain);
}

#[test]
fn bold_weight_adds_ink() {
    let mut doc = Document::open(&book("bold"), &small()).unwrap();
    let normal = ink(&page0(&doc, &small()));
    let bold = Reflow { bold: true, ..small() };
    doc.relayout(&bold).unwrap();
    let heavy = ink(&page0(&doc, &bold));
    assert!(heavy > normal, "{heavy} vs {normal}");
}

#[test]
fn bundled_families_look_different() {
    let fams = [
        ("Literata", "Literata-Regular.ttf", "Literata-Bold.ttf", "Literata-Italic.ttf"),
        ("Bitter", "Bitter-Regular.ttf", "Bitter-Bold.ttf", "Bitter-Italic.ttf"),
        ("NotoSerif", "NotoSerif-Regular.ttf", "NotoSerif-Bold.ttf", "NotoSerif-Italic.ttf"),
        ("AtkinsonHyperlegible", "AtkinsonHyperlegible-Regular.ttf", "AtkinsonHyperlegible-Bold.ttf", "AtkinsonHyperlegible-Italic.ttf"),
    ];
    let mut doc = Document::open(&book("fam"), &small()).unwrap();
    let mut shots: Vec<(String, Vec<u8>)> = vec![("builtin".into(), page0(&doc, &small()).pixels)];
    for (name, r, b, i) in fams {
        let re = Reflow { font: Some(font(r)), font_bold: Some(font(b)), font_italic: Some(font(i)), ..small() };
        doc.relayout(&re).unwrap();
        shots.push((name.into(), page0(&doc, &re).pixels));
    }
    for a in 0..shots.len() {
        for b in a + 1..shots.len() {
            assert!(shots[a].1 != shots[b].1, "{} and {} render the same", shots[a].0, shots[b].0);
        }
    }
}

#[test]
fn bold_file_is_used_for_bold_text() {
    let reg = Reflow { font: Some(font("Bitter-Regular.ttf")), ..small() };
    let mut doc = Document::open(&book("boldfile"), &reg).unwrap();
    let before = page0(&doc, &reg).pixels;
    let with_bold = Reflow { font_bold: Some(font("Bitter-Bold.ttf")), ..reg.clone() };
    doc.relayout(&with_bold).unwrap();
    assert!(page0(&doc, &with_bold).pixels != before);
}
