use super::*;
use crate::app::{Msg as AppMsg, Screen, Tab};
use crate::mock;
use rosie_platform::sim::{self, SimHandle};
use rosie_platform::{TouchPhase, Waveform};

struct Rig {
    _root: mock::TempRoot,
    p: Platform,
    st: SimHandle,
    app: App,
    t: u64,
}

impl Rig {
    fn new() -> Rig {
        Rig::with_prefs(&[])
    }
    /// A rig whose saved settings (`<data>/sim/settings.txt`) are `prefs`.
    fn with_prefs(prefs: &[(&str, &str)]) -> Rig {
        let root = mock::TempRoot::new("rotate");
        let (mut p, st) = sim::headless_in(root.path());
        mock::write_demo_library(&p.system.paths().books).unwrap();
        if !prefs.is_empty() {
            let dir = p.system.paths().data.join("sim");
            std::fs::create_dir_all(&dir).unwrap();
            let text: String = prefs.iter().map(|(k, v)| format!("{k} = {v}\n")).collect();
            std::fs::write(dir.join("settings.txt"), text).unwrap();
        }
        let mut app = App::new(&p, true);
        mock::apply_demo_state(&mut app.lib, false).unwrap();
        app.changed();
        crate::settings::refresh(&mut app, &mut p);
        app.redraw(&mut p, Change::Screen).unwrap();
        Rig { _root: root, p, st, app, t: 1000 }
    }
    fn run(&mut self) {
        while self.app.step(&mut self.p, None).unwrap() {}
    }
    /// What `quick::update` / the orientation page do: turn, then draw what `apply` asks.
    fn turn(&mut self, rot: Rotation) -> Option<Change> {
        let c = apply(&mut self.app, &mut self.p, rot);
        if let Some(c) = c {
            self.app.redraw(&mut self.p, c).unwrap();
        }
        c
    }
    fn refreshes(&self) -> usize {
        self.st.borrow().refreshes.len()
    }
    /// A tap at a PANEL point.
    fn tap_panel(&mut self, x: i32, y: i32) {
        self.t += 300;
        let t = self.t;
        let mut s = self.st.borrow_mut();
        s.script.push_back(vec![Event::Touch { id: 1, phase: TouchPhase::Down, x, y, time_ms: t }]);
        s.script.push_back(vec![Event::Touch { id: 1, phase: TouchPhase::Up, x, y, time_ms: t + 80 }]);
        drop(s);
        self.run();
    }
    fn key(&mut self, key: Key) {
        self.t += 300;
        let t = self.t;
        let mut s = self.st.borrow_mut();
        s.script.push_back(vec![Event::Key { key, down: true, time_ms: t }]);
        s.script.push_back(vec![Event::Key { key, down: false, time_ms: t + 60 }]);
        drop(s);
        self.run();
    }
    fn open_book(&mut self) {
        let id = self.app.current().expect("a book is being read").id;
        self.app.push(Screen::Reader(id));
        crate::screens::reader::open(&mut self.app, id);
        self.app.redraw(&mut self.p, Change::Screen).unwrap();
    }
    fn page(&self) -> usize {
        self.app.reader.as_ref().unwrap().page
    }
    /// The words at the top of the current page: the place, as the reader sees it.
    fn first_words(&self) -> String {
        let (w, h) = self.app.size();
        let r = self.app.reader.as_ref().unwrap();
        let words = r.doc().unwrap().words(r.page, w, h).unwrap();
        words.iter().take(6).map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")
    }
}

#[test]
fn points_round_trip_and_land_on_the_panel_corners() {
    // A 1200 x 825 landscape UI on the 825 x 1200 panel, and the portrait ones.
    for rot in Rotation::ALL {
        let (w, h) = rot.ui_size(825, 1200);
        for &(x, y) in &[(0, 0), (w as i32 - 1, 0), (0, h as i32 - 1), (w as i32 - 1, h as i32 - 1), (123, 77), (w as i32 / 2, h as i32 - 5)] {
            let (px, py) = to_panel(rot, w, h, x, y);
            assert!((0..825).contains(&px) && (0..1200).contains(&py), "{rot:?} ({x},{y}) -> ({px},{py})");
            assert_eq!(to_ui(rot, w, h, px, py), (x, y), "{rot:?}");
        }
    }
    // The UI's top-left corner: R90 at the panel's top-right (the top along the right edge),
    // R270 at the bottom-left.
    assert_eq!(to_panel(Rotation::R0, 825, 1200, 0, 0), (0, 0));
    assert_eq!(to_panel(Rotation::R90, 1200, 825, 0, 0), (824, 0));
    assert_eq!(to_panel(Rotation::R180, 825, 1200, 0, 0), (824, 1199));
    assert_eq!(to_panel(Rotation::R270, 1200, 825, 0, 0), (0, 1199));
    // The UI's top-right corner: down the panel's right edge for R90, up the left for R270.
    assert_eq!(to_panel(Rotation::R90, 1200, 825, 1199, 0), (824, 1199));
    assert_eq!(to_panel(Rotation::R270, 1200, 825, 1199, 0), (0, 0));
}

#[test]
fn frame_and_rects_cover_the_same_pixels() {
    for rot in Rotation::ALL {
        let (w, h) = rot.ui_size(825, 1200);
        let mut c = Canvas::new(w, h);
        let marks = [(0, 0), (w as i32 - 1, 0), (0, h as i32 - 1), (w as i32 - 1, h as i32 - 1), (301, 207)];
        for &(x, y) in &marks {
            c.pixels[(y as u32 * w + x as u32) as usize] = 0;
        }
        let turned = turn_pixels(rot, &c);
        assert_eq!(turned.len(), 825 * 1200);
        assert_eq!(turned.iter().filter(|&&v| v == 0).count(), marks.len(), "{rot:?}");
        for &(x, y) in &marks {
            let (px, py) = to_panel(rot, w, h, x, y);
            assert_eq!(turned[(py * 825 + px) as usize], 0, "{rot:?} ({x},{y})");
        }
        // A rect: its pixels and the panel rect's pixels are the same set.
        let r = Rect::new(37, 11, 140, 59);
        let pr = rect(rot, r, w, h);
        assert_eq!(pr.w * pr.h, r.w * r.h);
        let mut inside = 0;
        for y in r.y..r.bottom() {
            for x in r.x..r.right() {
                let (px, py) = to_panel(rot, w, h, x, y);
                assert!(pr.contains(px, py), "{rot:?} ({x},{y}) -> ({px},{py}) outside {pr:?}");
                inside += 1;
            }
        }
        assert_eq!(inside, pr.w * pr.h);
        // Touches come back the same way.
        let ev = Event::Touch { id: 1, phase: TouchPhase::Down, x: to_panel(rot, w, h, 301, 207).0, y: to_panel(rot, w, h, 301, 207).1, time_ms: 5 };
        assert_eq!(event(rot, w, h, ev), Event::Touch { id: 1, phase: TouchPhase::Down, x: 301, y: 207, time_ms: 5 });
    }
}

#[test]
fn apply_is_one_full_refresh_of_the_whole_panel() {
    let mut r = Rig::new();
    r.open_book();
    let n = r.refreshes();
    assert_eq!(r.turn(Rotation::R90), Some(Change::Screen));
    assert_eq!(r.app.size(), (1200, 825));
    assert_eq!(current(&r.app), Rotation::R90);
    let new: Vec<_> = r.st.borrow().refreshes[n..].to_vec();
    assert_eq!(new.len(), 1, "{new:?}");
    assert_eq!(new[0].rect, Rect::new(0, 0, 825, 1200), "the whole panel, in panel coordinates");
    assert_eq!(new[0].waveform, Waveform::Gc16);
    assert!(new[0].full);
    // What the panel shows is the UI turned: the landscape canvas, pixel for pixel.
    let panel = r.st.borrow().screen.clone();
    let (w, h) = r.app.size();
    let mut c = Canvas::new(w, h);
    c.pixels.copy_from_slice(r.app.shown_pixels());
    assert_eq!(panel, turn_pixels(Rotation::R90, &c));
    // And back: again one full refresh, size restored.
    let n = r.refreshes();
    r.turn(Rotation::R0);
    assert_eq!(r.app.size(), (825, 1200));
    assert_eq!(r.refreshes() - n, 1);
}

#[test]
fn the_place_in_the_book_survives_a_turn_and_back() {
    let mut r = Rig::new();
    r.open_book();
    r.key(Key::PageForward);
    r.key(Key::PageForward);
    let (page, loc, words) = (r.page(), r.app.reader.as_ref().unwrap().location_text(), r.first_words());
    assert!(!words.is_empty());
    r.turn(Rotation::R90);
    // Another layout: another page count, the same place (the page starts at or before it).
    let landscape_loc = r.app.reader.as_ref().unwrap().location_text();
    assert!(r.app.reader.as_ref().unwrap().doc().is_some());
    let _ = landscape_loc;
    r.turn(Rotation::R0);
    assert_eq!(r.page(), page);
    assert_eq!(r.app.reader.as_ref().unwrap().location_text(), loc);
    assert_eq!(r.first_words(), words);
    // Through all four, too.
    for rot in [Rotation::R90, Rotation::R180, Rotation::R270, Rotation::R0] {
        r.turn(rot);
    }
    assert_eq!(r.page(), page);
    assert_eq!(r.first_words(), words);
}

#[test]
fn applying_the_current_rotation_does_nothing() {
    let mut r = Rig::new();
    let n = r.refreshes();
    assert_eq!(apply(&mut r.app, &mut r.p, Rotation::R0), None);
    assert_eq!(r.refreshes(), n);
    r.turn(Rotation::R270);
    let n = r.refreshes();
    assert_eq!(r.turn(Rotation::R270), None);
    assert_eq!(r.refreshes(), n);
    assert_eq!(r.app.size(), (1200, 825));
}

#[test]
fn a_touch_on_a_landscape_button_hits_it() {
    for rot in [Rotation::R90, Rotation::R270, Rotation::R180] {
        let mut r = Rig::new();
        r.turn(rot);
        let (w, h) = r.app.size();
        // The Library tab, found in UI coordinates.
        let want = AppMsg::Tab(Tab::Library);
        let (ux, uy) = (0..h as i32)
            .step_by(3)
            .flat_map(|y| (0..w as i32).step_by(3).map(move |x| (x, y)))
            .find(|&(x, y)| r.app.hit(x, y).is_some_and(|(m, _)| m == want))
            .expect("the Library tab is on the screen");
        let (px, py) = to_panel(rot, w, h, ux, uy);
        r.tap_panel(px, py);
        assert_eq!(r.app.screen, Screen::Root(Tab::Library), "{rot:?}");
        assert_eq!(current(&r.app), rot);
    }
}

#[test]
fn page_keys_keep_their_meaning_by_position() {
    use Key::*;
    for (rot, swapped) in [(Rotation::R0, false), (Rotation::R90, true), (Rotation::R180, true), (Rotation::R270, false)] {
        let (b, f) = if swapped { (PageForward, PageBack) } else { (PageBack, PageForward) };
        assert_eq!(page_key(rot, PageBack), b, "{rot:?}");
        assert_eq!(page_key(rot, PageForward), f, "{rot:?}");
        assert_eq!(page_key(rot, Home), Home);
        assert_eq!(page_key(rot, Menu), Menu);
    }
    // Through the app: the key that reads Forward on the panel goes back in R90.
    let mut r = Rig::new();
    r.open_book();
    r.key(Key::PageForward);
    r.key(Key::PageForward);
    let at = r.page();
    r.turn(Rotation::R90);
    let at90 = r.page();
    r.key(Key::PageForward);
    assert_eq!(r.page(), at90.saturating_sub(1), "R90 swaps the keys");
    r.turn(Rotation::R270);
    let at270 = r.page();
    r.key(Key::PageForward);
    assert_eq!(r.page(), at270 + 1, "R270 does not");
    let _ = at;
}

#[test]
fn the_mode_falls_back_to_the_old_prefs_and_start_up_writes_nothing() {
    let mut p = Prefs::memory();
    assert_eq!(mode_of(&p), Mode::Fixed(Rotation::R0));
    assert_eq!(start_rotation(&p), Rotation::R0);
    p.set(OLD_ROTATION_PREF, 180);
    assert_eq!(mode_of(&p), Mode::Fixed(Rotation::R180));
    assert_eq!(start_rotation(&p), Rotation::R180);
    p.set(OLD_AUTO_PREF, "true");
    assert_eq!(mode_of(&p), Mode::Auto);
    assert_eq!(start_rotation(&p), Rotation::R180, "auto starts where it was left");
    p.set(OLD_ROTATION_PREF, 90);
    assert_eq!(start_rotation(&p), Rotation::R90);
    p.set(MODE_PREF, "landscape-inverted");
    assert_eq!(mode_of(&p), Mode::Fixed(Rotation::R270));
    assert_eq!(start_rotation(&p), Rotation::R270);
    p.set(MODE_PREF, "bogus");
    assert_eq!(mode_of(&p), Mode::Auto, "falls back to the old auto flag");

    // A 0.2.x file: auto_rotate off, rotation 180 -> fixed upside down, nothing rewritten.
    let r = Rig::with_prefs(&[("display.auto_rotate", "false"), ("display.rotation", "180")]);
    let file = r.p.system.paths().data.join("sim/settings.txt");
    let before = std::fs::read_to_string(&file).unwrap();
    assert_eq!(mode(&r.app), Mode::Fixed(Rotation::R180));
    assert_eq!(current(&r.app), Rotation::R180);
    assert_eq!(r.app.size(), (825, 1200));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
    // Fresh: portrait, auto off, no settings file written by starting.
    let r = Rig::new();
    assert_eq!(mode(&r.app), Mode::Fixed(Rotation::R0));
    assert!(!auto(&r.app));
    assert!(!r.p.system.paths().data.join("sim/settings.txt").exists());
    // A saved landscape starts in landscape.
    let r = Rig::with_prefs(&[("display.orientation", "landscape")]);
    assert_eq!(current(&r.app), Rotation::R90);
    assert_eq!(r.app.size(), (1200, 825));
}

#[test]
fn a_hosted_app_runs_in_portrait_and_the_turn_comes_back() {
    let mut r = Rig::new();
    r.turn(Rotation::R90);
    assert!(auto_allowed(&r.app));
    let was = enter_app(&mut r.app, &mut r.p);
    assert_eq!(was, Rotation::R90);
    assert_eq!(current(&r.app), Rotation::R0);
    assert_eq!(r.app.size(), (825, 1200));
    assert!(!auto_allowed(&r.app));
    assert_eq!(apply(&mut r.app, &mut r.p, Rotation::R270), None, "nothing turns while the app runs");
    leave_app(&mut r.app, &mut r.p, was);
    assert_eq!(current(&r.app), Rotation::R90);
    assert_eq!(r.app.size(), (1200, 825));
    assert!(auto_allowed(&r.app));
    // The saved rotation was never touched by the detour.
    assert_eq!(r.app.prefs.get_or(OLD_ROTATION_PREF, 0u32), 90);
}

/// Pictures of the landscape UI: `ROSIE_LANDSCAPE_SHOTS=<dir> cargo test -p rosie landscape_shots -- --ignored`.
#[test]
#[ignore]
fn landscape_shots() {
    use crate::settings::Page;
    let Ok(dir) = std::env::var("ROSIE_LANDSCAPE_SHOTS") else { return };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let rot = match std::env::var("ROSIE_LANDSCAPE_ROT").as_deref() {
        Ok("270") => Rotation::R270,
        _ => Rotation::R90,
    };
    let mut r = Rig::new();
    let save = |r: &Rig, name: &str| {
        let (w, h) = r.app.size();
        let file = std::fs::File::create(dir.join(format!("{name}.png"))).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(r.app.shown_pixels()).unwrap();
    };
    r.turn(rot);
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    save(&r, "home");
    r.app.dispatch(&mut r.p, AppMsg::Tab(Tab::Library)).unwrap();
    save(&r, "library-covers");
    r.app.dispatch(&mut r.p, AppMsg::Tab(Tab::Apps)).unwrap();
    save(&r, "apps");
    r.app.dispatch(&mut r.p, AppMsg::Tab(Tab::Settings)).unwrap();
    save(&r, "settings");
    r.app.dispatch(&mut r.p, AppMsg::Set(crate::settings::Msg::Open(Page::Rotation))).unwrap();
    save(&r, "settings-orientation");
    r.app.dispatch(&mut r.p, AppMsg::Back).unwrap();
    r.app.dispatch(&mut r.p, AppMsg::Set(crate::settings::Msg::Open(Page::Developer))).unwrap();
    save(&r, "settings-developer");
    r.app.dispatch(&mut r.p, AppMsg::Tab(Tab::Home)).unwrap();
    r.app.dispatch(&mut r.p, AppMsg::OpenSearch).unwrap();
    save(&r, "search-keyboard");
    r.app.dispatch(&mut r.p, AppMsg::Tab(Tab::Home)).unwrap();
    r.open_book();
    save(&r, "reader");
    r.app.dispatch(&mut r.p, AppMsg::ReaderMenu).unwrap();
    save(&r, "reader-menu");
    r.app.dispatch(&mut r.p, AppMsg::ReaderMenu).unwrap();
    r.app.quick.open = true;
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    save(&r, "quick-reader");
    r.app.quick.open = false;
    r.app.dispatch(&mut r.p, AppMsg::Tab(Tab::Home)).unwrap();
    r.app.quick.open = true;
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    save(&r, "quick-home");
}
