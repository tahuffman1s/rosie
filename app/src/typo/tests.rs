//! Typography settings: saved, applied to the open book, kept across restarts.
use super::{Msg, Page, UiSize, Weight};
use crate::app::{App, Screen};
use crate::mock;
use rosie_platform::sim::{self, SimHandle};
use rosie_platform::Platform;
use rosie_ui::refresh::Change;

struct Rig {
    _root: mock::TempRoot,
    p: Platform,
    _st: SimHandle,
    app: App,
}

impl Rig {
    fn new() -> Rig {
        let root = mock::TempRoot::new("typo");
        let (mut p, st) = sim::headless_in(root.path());
        mock::write_demo_library(&p.system.paths().books).unwrap();
        let mut app = App::new(&p, true);
        mock::apply_demo_state(&mut app.lib, false).unwrap();
        app.changed();
        app.redraw(&mut p, Change::Screen).unwrap();
        Rig { _root: root, p, _st: st, app }
    }
    fn send(&mut self, m: Msg) {
        crate::typo::update(&mut self.app, &mut self.p, m).unwrap();
    }
    fn open_book(&mut self) {
        let id = self.app.current().expect("a book is being read").id;
        self.app.show(Screen::Reader(id));
        assert!(self.app.reader.as_ref().unwrap().doc.is_some());
    }
    /// Page 1 of the current book in the saved settings.
    fn page_img(&self) -> rosie_ui::canvas::GreyImage {
        let b = self.app.current().unwrap();
        let rf = crate::typo::reflow(&self.app, 825, 1200);
        let d = rosie_reader::Document::open(&b.path, &rf).unwrap();
        let g = d.render(1.min(d.page_count() - 1), 825, 1200).unwrap();
        rosie_ui::canvas::GreyImage { width: g.width, height: g.height, pixels: g.pixels }
    }
    fn restart(&self) -> App {
        App::new(&self.p, true)
    }
}

#[test]
fn settings_persist_across_restart() {
    let mut r = Rig::new();
    r.send(Msg::Family("Bitter".into()));
    r.send(Msg::Weight(Weight::Bold));
    r.send(Msg::Spacing(2));
    r.send(Msg::MarginH(3));
    r.send(Msg::MarginV(0));
    r.send(Msg::Justify(false));
    r.send(Msg::ToggleHyphens);
    r.send(Msg::Size(2));
    r.send(Msg::Ui(UiSize::Large));
    let a = r.restart();
    let t = &a.typo;
    assert_eq!(t.family, "Bitter");
    assert_eq!(t.weight, Weight::Bold);
    assert_eq!(t.spacing, 1.6);
    assert_eq!((t.margin_h, t.margin_v), (44.0, 8.0));
    assert!(!t.justify && t.hyphenate);
    assert_eq!(t.ui, UiSize::Large);
    assert_eq!(a.font_pt, r.app.font_pt);
    assert_eq!(a.text.scale(), 1.15, "the UI scale is applied at start");
    // The reader gets all of it.
    let rf = crate::typo::reflow(&a, 825, 1200);
    assert!(rf.font.unwrap().ends_with("Bitter-Regular.ttf") || rf.bold);
    assert!(rf.bold && !rf.justify && rf.hyphenate);
    assert_eq!(rf.margin, 44.0);
    assert_eq!(rf.margin_v, Some(8.0));
    assert_eq!(rf.line_spacing, 1.6);
}

#[test]
fn relayout_keeps_the_place() {
    let mut r = Rig::new();
    r.open_book();
    let pages = r.app.reader.as_ref().unwrap().pages;
    let mid = pages / 2;
    crate::screens::reader::goto(&mut r.app, mid);
    let loc = r.app.reader.as_ref().unwrap().location_text();
    let chapter = loc.split(':').next().unwrap().to_string();
    r.send(Msg::Size(2));
    r.send(Msg::MarginH(3));
    r.send(Msg::Spacing(3));
    let rd = r.app.reader.as_ref().unwrap();
    assert!(rd.pages > pages, "{} -> {}", rd.pages, pages);
    assert_eq!(rd.location_text().split(':').next().unwrap(), chapter, "same chapter");
    // Back to the old settings: the same page again.
    r.send(Msg::Size(-2));
    r.send(Msg::MarginH(1));
    r.send(Msg::Spacing(1));
    let rd = r.app.reader.as_ref().unwrap();
    assert!(rd.pages.abs_diff(pages) <= 1, "{} vs {pages}", rd.pages);
}

#[test]
fn each_family_and_weight_gives_a_different_page() {
    let mut r = Rig::new();
    r.open_book();
    let mut seen: Vec<(String, Vec<u8>)> = vec![];
    for fam in ["Literata", "Bitter", "Noto Serif", "Atkinson Hyperlegible"] {
        r.send(Msg::Family(fam.into()));
        let img = r.page_img();
        seen.push((fam.into(), img.pixels.clone()));
    }
    for i in 0..seen.len() {
        for j in i + 1..seen.len() {
            assert!(seen[i].1 != seen[j].1, "{} and {} look the same", seen[i].0, seen[j].0);
        }
    }
    r.send(Msg::Family("Literata".into()));
    let normal = r.page_img();
    r.send(Msg::Weight(Weight::Medium));
    let medium = r.page_img();
    r.send(Msg::Weight(Weight::Bold));
    let bold = r.page_img();
    let ink = |i: &rosie_ui::canvas::GreyImage| i.pixels.iter().map(|&p| 255 - p as u64).sum::<u64>();
    assert!(ink(&medium) > ink(&normal) && ink(&bold) > ink(&medium), "{} {} {}", ink(&normal), ink(&medium), ink(&bold));
}

#[test]
fn medium_only_where_the_family_has_it() {
    let mut r = Rig::new();
    assert!(r.app.typo.weights().contains(&Weight::Medium));
    r.send(Msg::Weight(Weight::Medium));
    r.send(Msg::Family("Bitter".into()));
    assert!(!r.app.typo.weights().contains(&Weight::Medium));
    assert_eq!(r.app.typo.weight_in_effect(), Weight::Normal);
}

#[test]
fn user_fonts_are_listed_and_used() {
    let mut r = Rig::new();
    let dir = r.app.typo.fonts_dir().to_path_buf();
    std::fs::create_dir_all(&dir).unwrap();
    let data = rosie_ui::text::bundled_font("Bitter-Regular.ttf").unwrap();
    std::fs::write(dir.join("Mine-Regular.ttf"), data).unwrap();
    std::fs::write(dir.join("Mine-Bold.ttf"), rosie_ui::text::bundled_font("Bitter-Bold.ttf").unwrap()).unwrap();
    r.send(Msg::Open(Page::Fonts));
    let f = r.app.typo.families.iter().find(|f| f.user).expect("a user family");
    assert_eq!(f.name, "Mine");
    assert!(f.bold.is_some());
    r.send(Msg::Family("user:Mine".into()));
    let rf = crate::typo::reflow(&r.app, 825, 1200);
    assert!(rf.font.unwrap().starts_with(&dir));
    assert!(rf.font_bold.is_some() && rf.font_italic.is_none());
    // The page lists it.
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
}

#[test]
fn ui_text_size_scales_and_pages_draw() {
    let mut r = Rig::new();
    r.send(Msg::Ui(UiSize::Large));
    assert_eq!(r.app.text.scale(), 1.15);
    r.send(Msg::Ui(UiSize::Small));
    assert_eq!(r.app.text.scale(), 0.9);
    r.send(Msg::Ui(UiSize::Normal));
    for pg in [Page::Main, Page::Fonts, Page::Layout] {
        r.send(Msg::Open(pg));
        r.app.redraw(&mut r.p, Change::Screen).unwrap();
    }
    // The Settings tab links to the page.
    r.app.show(Screen::Root(crate::app::Tab::Settings));
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
}

#[test]
fn font_list_fills_its_pages() {
    let mut r = Rig::new();
    r.send(Msg::Open(Page::Fonts));
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    let pages = crate::screens::check_fill(&mut r.app, &mut r.p);
    assert!(pages >= 1);
}

#[test]
fn removed_user_font_falls_back_after_an_app() {
    let mut r = Rig::new();
    let dir = r.app.typo.fonts_dir().to_path_buf();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Mine-Regular.ttf"), rosie_ui::text::bundled_font("Bitter-Regular.ttf").unwrap()).unwrap();
    std::fs::write(dir.join("Mine-Bold.ttf"), rosie_ui::text::bundled_font("Bitter-Bold.ttf").unwrap()).unwrap();
    // Added while Rosie was not looking (an app ran): listed without opening the Font page.
    crate::typo::fonts_folder_changed(&mut r.app);
    assert!(r.app.typo.families.iter().any(|f| f.id == "user:Mine"));
    r.send(Msg::Family("user:Mine".into()));
    r.open_book();
    // The Fonts app removes it while the book is open.
    std::fs::remove_file(dir.join("Mine-Regular.ttf")).unwrap();
    std::fs::remove_file(dir.join("Mine-Bold.ttf")).unwrap();
    crate::typo::fonts_folder_changed(&mut r.app);
    assert_eq!(r.app.typo.family, "Literata");
    assert_eq!(r.app.prefs.str("reader.font_family"), Some("user:Mine"), "the saved choice stays");
    let rf = crate::typo::reflow(&r.app, 825, 1200);
    assert!(rf.font.unwrap().ends_with("Literata-Regular.ttf"));
    let rd = r.app.reader.as_ref().unwrap();
    assert!(rd.error.is_none() && rd.doc.is_some());
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
}
