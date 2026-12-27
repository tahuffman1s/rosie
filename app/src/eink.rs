//! The app side of the panel refresh policy (`rosie_ui::refresh`): the user's choices
//! (Settings > Screen), the hint a message gives the planner, the deferred clean-up of
//! fast-mode areas, and the decision log.
//!
//! The policy itself is pure and lives in `rosie_ui::refresh::Planner`; screens only say
//! what kind of change they made (`Change`). Set `ROSIE_REFRESH_LOG=1` to get one line per
//! refresh on stderr: mode, area and the reason it was chosen.
use std::io;

use crate::app::{App, Msg as AppMsg};
use rosie_platform::{Platform, Refresh};
use rosie_ui::refresh::{Bias, Change, Decision};

/// Settings keys (the SDK's: apps refresh the panel as the user chose too).
pub use rosie_app::prefs::{
    dots, foresee, quick_greys, refresh_policy as policy, REFRESH_DOTS as DOTS, REFRESH_FORESEE as FORESEE, REFRESH_BIAS as BIAS, REFRESH_DIRECT as DIRECT, REFRESH_DU as DU, REFRESH_FAST as FAST, REFRESH_GHOST as GHOST,
    REFRESH_GREYS as GREYS,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Msg {
    CycleBias,
    ToggleFast,
    ToggleDu,
    ToggleGhost,
    ToggleDirect,
    ToggleGreys,
    ToggleDots,
    ToggleForesee,
}

pub fn bias_label(b: Bias) -> &'static str {
    match b {
        Bias::Speed => "Speed",
        Bias::Balanced => "Balanced",
        Bias::Quality => "Quality",
    }
}

fn bias_key(b: Bias) -> &'static str {
    match b {
        Bias::Speed => "speed",
        Bias::Balanced => "balanced",
        Bias::Quality => "quality",
    }
}

pub fn on_off(b: bool) -> &'static str {
    if b {
        "On"
    } else {
        "Off"
    }
}

/// Settings > Screen rows' message handler.
pub fn update(app: &mut App, _p: &mut Platform, msg: Msg) -> io::Result<Change> {
    let pol = policy(&app.prefs);
    match msg {
        Msg::CycleBias => {
            let next = match pol.bias {
                Bias::Speed => Bias::Balanced,
                Bias::Balanced => Bias::Quality,
                Bias::Quality => Bias::Speed,
            };
            app.prefs.set(BIAS, bias_key(next));
        }
        Msg::ToggleFast => app.prefs.set(FAST, if pol.fast { "off" } else { "on" }),
        Msg::ToggleDu => app.prefs.set(DU, if pol.du { "off" } else { "on" }),
        Msg::ToggleGhost => app.prefs.set(GHOST, if pol.flash_promote { "off" } else { "on" }),
        Msg::ToggleDirect => app.prefs.set(DIRECT, if pol.direct { "off" } else { "on" }),
        Msg::ToggleGreys => app.prefs.set(GREYS, if quick_greys(&app.prefs) { "off" } else { "on" }),
        Msg::ToggleDots => app.prefs.set(DOTS, if dots(&app.prefs) { "off" } else { "on" }),
        Msg::ToggleForesee => app.prefs.set(FORESEE, if foresee(&app.prefs).is_some() { "off" } else { "on" }),
    }
    let pol = policy(&app.prefs);
    app.set_refresh_policy(pol);
    app.set_refresh_foresee(foresee(&app.prefs));
    Ok(Change::Content)
}

/// What a message is, as far as the panel is concerned. Applied only when the update
/// reports plain `Content`: navigation, page turns and the rest keep their own kind.
pub fn hint(msg: &AppMsg) -> Option<Change> {
    match msg {
        AppMsg::Key(_) => Some(Change::Typing),
        AppMsg::ReaderMenu | AppMsg::OpenOptions | AppMsg::Dismiss | AppMsg::ShowKeyboard | AppMsg::Quick(_) => {
            Some(Change::Menu)
        }
        AppMsg::Brightness(_) | AppMsg::Warmth(_) => Some(Change::Drag),
        // A list's next or previous page (a book's own page turn reports `Book` and keeps it).
        AppMsg::PagePrev | AppMsg::PageNext => Some(Change::Scroll),
        _ => None,
    }
}

pub fn apply(hint: Option<Change>, change: Change) -> Change {
    match (hint, change) {
        (Some(h), Change::Content) => h,
        _ => change,
    }
}

fn log_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("ROSIE_REFRESH_LOG").is_some_and(|v| v != "0"))
}

/// With shadow tracking on and `ROSIE_REFRESH_LOG` set: what was foreseen on each area of
/// a clean-up (hundredths of a 255th a pixel; the bound is `ui.refresh.foresee_flash`).
pub fn log_foreseen(seen: &[(rosie_platform::Rect, u32)]) {
    if !log_on() {
        return;
    }
    for (r, v) in seen {
        eprintln!("rosie: refresh foreseen: {v} on {}x{}+{}+{}", r.w, r.h, r.x, r.y);
    }
}

/// One line per decision when `ROSIE_REFRESH_LOG` is set.
pub fn log(what: &str, decisions: &[Decision]) {
    if !log_on() {
        return;
    }
    for d in decisions {
        let r = d.rect;
        eprintln!(
            "rosie: refresh {what}: {:?}{} {}x{}+{}+{} ({})",
            d.waveform,
            if d.full { " full" } else { "" },
            r.w,
            r.h,
            r.x,
            r.y,
            d.reason
        );
    }
}

/// The deferred refreshes that are due (fast-mode clean-ups): presented at once.
pub fn tick(app: &mut App, p: &mut Platform) -> io::Result<bool> {
    let now = app.now_ms();
    let Some(plan) = app.planner_tick(now) else { return Ok(false) };
    log("cleanup", app.refresh_decisions());
    log_foreseen(app.refresh_foreseen());
    present_shown(app, p, &plan)?;
    Ok(true)
}

fn present_shown(app: &mut App, p: &mut Platform, plan: &[Refresh]) -> io::Result<()> {
    if plan.is_empty() {
        return Ok(());
    }
    app.present_canvas(p, plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Msg as AppMsg;
    use crate::mock;
    use rosie_platform::sim::{self, SimHandle};
    use rosie_platform::Waveform;
    use rosie_ui::widget::KeyPress;

    struct Rig {
        _root: mock::TempRoot,
        p: Platform,
        st: SimHandle,
        app: App,
    }

    fn rig(name: &str) -> Rig {
        let root = mock::TempRoot::new(name);
        let (mut p, st) = sim::headless_in(root.path());
        mock::write_demo_library(&p.system.paths().books).unwrap();
        let mut app = App::new(&p, true);
        mock::apply_demo_state(&mut app.lib, false).unwrap();
        app.changed();
        app.redraw(&mut p, Change::Screen).unwrap();
        Rig { _root: root, p, st, app }
    }

    impl Rig {
        fn send(&mut self, m: AppMsg) {
            self.app.dispatch(&mut self.p, m).unwrap();
        }
        /// Lets time pass until nothing is pending (deferred clean-ups run here).
        fn settle(&mut self) {
            while self.app.step(&mut self.p, None).unwrap() {}
        }
        fn mark(&self) -> usize {
            self.st.borrow().refreshes.len()
        }
        fn since(&self, n: usize) -> Vec<rosie_platform::Refresh> {
            self.st.borrow().refreshes[n..].to_vec()
        }
        fn typing(&mut self, s: &str) {
            for c in s.chars() {
                self.send(AppMsg::Key(KeyPress::Char(c)));
            }
            self.send(AppMsg::Key(KeyPress::Backspace));
        }
    }

    /// Every fast area is later covered by a quality refresh, and the screen then holds
    /// exactly what the app drew (no thresholded pixel left).
    fn cleaned(r: &Rig, from: usize) {
        let rs = r.since(from);
        for (i, f) in rs.iter().enumerate().filter(|(_, f)| f.waveform == Waveform::Fast) {
            let a = f.rect;
            let covered = rs[i + 1..].iter().filter(|q| !matches!(q.waveform, Waveform::Fast | Waveform::A2)).any(|q| {
                let b = q.rect;
                b.x <= a.x && b.y <= a.y && b.right() >= a.right() && b.bottom() >= a.bottom()
            });
            assert!(covered, "fast area {a:?} never cleaned: {rs:?}");
        }
        let st = r.st.borrow();
        assert_eq!(st.fast_pixels(), 0, "thresholded pixels left on the screen");
        assert_eq!(st.screen, r.app.shown_pixels(), "the panel does not show what the app drew");
    }

    #[test]
    fn typing_is_fast_then_cleaned() {
        let mut r = rig("eink-typing");
        r.send(AppMsg::OpenSearch);
        r.settle();
        let n = r.mark();
        r.typing("dragon");
        let rs = r.since(n);
        assert!(rs.iter().any(|f| f.waveform == Waveform::Fast), "typing used no fast mode: {rs:?}");
        assert!(r.app.cleanup_pending());
        r.settle();
        assert!(!r.app.cleanup_pending());
        cleaned(&r, n);
    }

    /// A page of a list is on the panel in the fast mode at once, whatever its size, and
    /// several in a row are cleaned once, when the paging has stopped.
    #[test]
    fn list_pages_are_fast_then_cleaned_once() {
        use crate::app::{Screen, Tab};
        let mut r = rig("eink-paging");
        r.app.show(Screen::Root(Tab::Library));
        r.app.redraw(&mut r.p, Change::Screen).unwrap();
        r.settle();
        assert!(r.app.pages > 1, "the demo library fits one page");
        let n = r.mark();
        r.send(AppMsg::PageNext);
        let rs = r.since(n);
        assert!(!rs.is_empty() && rs.iter().all(|f| f.waveform == Waveform::Fast), "{rs:?}");
        r.send(AppMsg::PagePrev);
        r.send(AppMsg::PageNext);
        assert!(r.since(n).iter().all(|f| f.waveform == Waveform::Fast));
        assert!(r.app.cleanup_pending());
        r.settle();
        cleaned(&r, n);
        // Nothing was cleaned between the pages: every quality refresh comes after the last fast one.
        let rs = r.since(n);
        let last_fast = rs.iter().rposition(|f| f.waveform == Waveform::Fast).unwrap();
        assert!(rs[..last_fast].iter().all(|f| f.waveform == Waveform::Fast), "{rs:?}");
        // With "Quality" chosen, a page is drawn in greys at once, as before.
        r.send(AppMsg::Eink(Msg::CycleBias));
        r.settle();
        let n = r.mark();
        r.send(AppMsg::PagePrev);
        assert!(r.since(n).iter().all(|f| f.waveform != Waveform::Fast));
    }

    /// A new screen is on the panel in the fast mode, then in greys; and once it stands
    /// the next page of its list is made ready without anything changing.
    #[test]
    fn a_new_screen_is_fast_then_cleaned_and_the_next_page_is_made_ready() {
        use crate::app::{Screen, Tab};
        let mut r = rig("eink-screen");
        let n = r.mark();
        r.send(AppMsg::Tab(Tab::Library));
        assert_eq!(r.app.screen, Screen::Root(Tab::Library));
        let rs = r.since(n);
        assert!(!rs.is_empty() && rs.iter().all(|f| f.waveform == Waveform::Fast), "{rs:?}");
        let (page, pages, held) = (r.app.page, r.app.pages, r.app.covers.borrow().len());
        assert!(pages > 1);
        r.settle();
        cleaned(&r, n);
        assert!(r.app.covers.borrow().len() > held, "the next page's covers were not made ready");
        assert_eq!((r.app.page, r.app.pages), (page, pages));
        // Turning to it draws what was made ready: nothing more is decoded.
        let held = r.app.covers.borrow().len();
        r.send(AppMsg::PageNext);
        assert_eq!((r.app.page, r.app.covers.borrow().len()), (page + 1, held));
    }

    /// While a page of the library is shown fast, its covers are dots of black and white
    /// (the panel shows the frame cut at half: a cover was a blot), and what the app keeps
    /// as shown is its own picture, so the clean-up brings the greys. Switched off, the
    /// panel is given the greys as before. With `ROSIE_DOTS_OUT=<folder>` the panel's
    /// picture of both is saved there.
    #[test]
    fn covers_are_dots_while_a_page_is_shown_fast() {
        use crate::app::{Screen, Tab};
        let mut shown: Vec<Vec<u8>> = Vec::new();
        for on in [true, false] {
            let mut r = rig(if on { "eink-dots" } else { "eink-blots" });
            if !on {
                r.send(AppMsg::Eink(Msg::ToggleDots));
                assert!(!dots(&r.app.prefs));
            }
            r.app.show(Screen::Root(Tab::Library));
            r.app.redraw(&mut r.p, Change::Screen).unwrap();
            r.settle();
            let n = r.mark();
            r.send(AppMsg::PageNext);
            assert!(r.since(n).iter().all(|f| f.waveform == Waveform::Fast));
            let panel = r.st.borrow().screen.clone();
            if let Some(dir) = std::env::var_os("ROSIE_DOTS_OUT") {
                r.st.borrow().save_png(&std::path::Path::new(&dir).join(if on { "dots.png" } else { "blots.png" })).unwrap();
            }
            // The app's own picture has the greys.
            assert!(r.app.shown_pixels().iter().any(|v| *v != 0 && *v != 255));
            shown.push(panel);
            r.settle();
            cleaned(&r, n);
        }
        // Dots carry the greys: where the two differ, the dotted one is mixed.
        let differ = shown[0].iter().zip(&shown[1]).filter(|(a, b)| a != b).count();
        assert!(differ > 2000, "{differ} pixels differ");
    }

    /// "Shadow tracking" (Settings, Screen): off as it comes; on, the clean-up of a fast
    /// area is decided by the shadows foreseen, and what was foreseen can be asked for.
    #[test]
    fn shadow_tracking_is_off_until_switched_on() {
        use crate::app::{Screen, Tab};
        let mut r = rig("eink-foresee");
        assert!(foresee(&r.app.prefs).is_none());
        r.app.show(Screen::Root(Tab::Library));
        r.app.redraw(&mut r.p, Change::Screen).unwrap();
        r.settle();
        r.send(AppMsg::PageNext);
        r.settle();
        assert!(r.app.refresh_foreseen().is_empty(), "nothing is counted while it is off");
        r.send(AppMsg::Eink(Msg::ToggleForesee));
        assert!(foresee(&r.app.prefs).is_some());
        r.settle();
        let n = r.mark();
        r.send(AppMsg::PageNext);
        assert!(r.app.cleanup_pending());
        r.settle();
        cleaned(&r, n);
        assert!(!r.app.refresh_foreseen().is_empty(), "the clean-up says what was foreseen");
        // Kept over a restart of the planner's settings, and switched off again.
        r.send(AppMsg::Eink(Msg::ToggleForesee));
        assert!(foresee(&r.app.prefs).is_none() && r.app.refresh_foreseen().is_empty());
    }

    #[test]
    fn direct_and_quick_greys_settings() {
        let mut r = rig("eink-direct");
        assert!(policy(&r.app.prefs).direct && !quick_greys(&r.app.prefs));
        r.send(AppMsg::Eink(Msg::ToggleDirect));
        r.send(AppMsg::Eink(Msg::ToggleGreys));
        assert!(!policy(&r.app.prefs).direct && quick_greys(&r.app.prefs));
        r.send(AppMsg::Eink(Msg::ToggleGreys));
        assert!(!quick_greys(&r.app.prefs));
    }

    #[test]
    fn fast_off_setting_and_unavailable_panel() {
        let mut r = rig("eink-off");
        r.send(AppMsg::Eink(Msg::ToggleFast));
        assert!(!policy(&r.app.prefs).fast);
        r.send(AppMsg::OpenSearch);
        let n = r.mark();
        r.typing("abc");
        r.settle();
        assert!(r.since(n).iter().all(|f| f.waveform != Waveform::Fast));
        r.send(AppMsg::Eink(Msg::ToggleFast));
        r.st.borrow_mut().fast_unavailable = true;
        let n = r.mark();
        r.typing("abc");
        r.settle();
        assert!(r.since(n).iter().all(|f| f.waveform != Waveform::Fast));
        cleaned(&r, n);
    }

    #[test]
    fn menu_and_settings_rows() {
        let mut r = rig("eink-menu");
        let before = policy(&r.app.prefs);
        assert_eq!(before.bias, Bias::Balanced);
        r.send(AppMsg::Eink(Msg::CycleBias));
        assert_eq!(policy(&r.app.prefs).bias, Bias::Quality);
        r.send(AppMsg::Eink(Msg::CycleBias));
        assert_eq!(policy(&r.app.prefs).bias, Bias::Speed);
        let n = r.mark();
        r.send(AppMsg::Quick(crate::quick::Msg::Toggle));
        r.send(AppMsg::Quick(crate::quick::Msg::Close));
        r.settle();
        cleaned(&r, n);
    }

    #[test]
    fn hints_only_refine_plain_content() {
        assert_eq!(apply(hint(&AppMsg::Key(KeyPress::Enter)), Change::Content), Change::Typing);
        assert_eq!(apply(hint(&AppMsg::Key(KeyPress::Enter)), Change::Screen), Change::Screen);
        assert_eq!(apply(hint(&AppMsg::ReaderMenu), Change::Content), Change::Menu);
        assert_eq!(apply(hint(&AppMsg::Brightness(3)), Change::Content), Change::Drag);
        assert_eq!(apply(hint(&AppMsg::PageNext), Change::Book), Change::Book);
        assert_eq!(apply(hint(&AppMsg::PageNext), Change::Content), Change::Scroll);
    }
}
