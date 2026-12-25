//! Quick settings panel (KOReader-like, over any screen), airplane mode, display rotation.
//!
//! Seam contract (called from app.rs / settings / main.rs; keep these signatures):
//! `State::new`, `Page`, `Msg`, `view`, `update`, `wants_tick`, `tick`,
//! `settings_rows`, `sim_shots`. Saved values go through `app.prefs` (crate::prefs).
use crate::app::{App, Msg as AppMsg};
use crate::prefs::Prefs;
use rosie_platform::sim::SimHandle;
use rosie_platform::Platform;
use rosie_ui::canvas::Canvas;
use rosie_ui::icons::{self, Icon};
use rosie_ui::refresh::Change;
use rosie_ui::theme::*;
use rosie_ui::Rect;
use rosie_ui::widget::*;
use std::io;
use std::path::Path;

type E = El<AppMsg>;

/// This feature's state, kept in `App`.
pub struct State {
    /// The panel is shown over the current screen.
    pub open: bool,
    /// Airplane mode (`airplane` in the prefs): Wi-Fi stays off.
    pub airplane: bool,
    /// The rotation the UI is drawn in (`crate::rotate`).
    pub rotation: crate::rotate::Rotation,
    /// A hosted store app owns the panel (`crate::rotate::enter_app`).
    pub in_app: bool,
    /// A line under the tiles (why a switch was refused).
    pub note: Option<String>,
}

impl State {
    pub fn new(_p: &Platform, prefs: &Prefs) -> State {
        State {
            open: false,
            airplane: prefs.bool("airplane", false),
            rotation: crate::rotate::start_rotation(prefs),
            in_app: false,
            note: None,
        }
    }
}

/// Full screens of this feature (`Screen::Quick(Page)`); the panel itself is an overlay.
#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    Main,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Open(Page),
    /// Show or hide the panel (Menu key, swipe down from the top, status bar tap).
    Toggle,
    Close,
    Wifi,
    Airplane,
    /// Full GC16 refresh of the whole screen.
    Refresh,
    /// Turn the UI a quarter turn clockwise and keep it there (this also turns auto-rotate
    /// off: the lock).
    Rotate,
    /// Auto-rotate on, or off and locked in the current rotation (`display.orientation`).
    AutoRotate,
    /// Reader text size, in points.
    Font(i32),
    Sleep,
    /// Close the panel and open Settings, Date & time.
    DateTime,
}

pub fn view(app: &mut App, _page: Page) -> E {
    crate::screens::frame(app, spacer_el(), None, false)
}

pub fn update(app: &mut App, p: &mut Platform, msg: Msg) -> io::Result<Change> {
    match msg {
        Msg::Open(pg) => {
            app.push(crate::app::Screen::Quick(pg));
            Ok(Change::Screen)
        }
        Msg::Toggle => {
            app.quick.open = !app.quick.open;
            app.quick.note = None;
            if app.quick.open {
                crate::settings::detect_wifi(app, p);
                crate::audio::refresh(app);
            }
            Ok(Change::Content)
        }
        Msg::Close => {
            app.quick.open = false;
            app.quick.note = None;
            Ok(Change::Content)
        }
        Msg::DateTime => {
            app.quick.open = false;
            app.quick.note = None;
            crate::timeset::update(app, p, crate::timeset::Msg::Open(crate::timeset::Page::Main))
        }
        Msg::Wifi => {
            app.quick.note = None;
            if app.quick.airplane {
                app.quick.note = Some("Airplane mode is on: turn it off to use Wi-Fi".into());
            } else {
                let on = !app.settings.wifi.enabled;
                crate::settings::wifi_set_enabled(app, p, on);
                app.quick.note = app.settings.wifi.err.clone().filter(|_| on).map(|e| format!("Wi-Fi: {e}"));
            }
            Ok(Change::Content)
        }
        Msg::Airplane => {
            app.quick.note = None;
            app.quick.airplane = !app.quick.airplane;
            app.prefs.set("airplane", app.quick.airplane);
            if app.quick.airplane {
                crate::settings::wifi_set_enabled(app, p, false);
            }
            Ok(Change::Content)
        }
        Msg::Refresh => {
            app.force_full();
            Ok(Change::Content)
        }
        Msg::Rotate => {
            // A quarter turn clockwise, fixed there (this is also the rotation lock).
            let next = crate::rotate::current(app).next();
            app.prefs.set(crate::rotate::MODE_PREF, crate::rotate::Mode::Fixed(next).pref_value());
            Ok(crate::rotate::apply(app, p, next).unwrap_or(Change::Content))
        }
        Msg::AutoRotate => {
            app.quick.note = None;
            // Auto on, or off and locked where the UI is now.
            let m = match crate::rotate::mode(app) {
                crate::rotate::Mode::Auto => crate::rotate::Mode::Fixed(crate::rotate::current(app)),
                crate::rotate::Mode::Fixed(_) => crate::rotate::Mode::Auto,
            };
            app.prefs.set(crate::rotate::MODE_PREF, m.pref_value());
            Ok(Change::Content)
        }
        // TODO: send `AppMsg::Typo(crate::typo::Msg::Size(d))` once the typo module has it.
        Msg::Font(d) => Ok(crate::screens::reader::text_size(app, d)),
        Msg::Sleep => {
            app.quick.open = false;
            crate::settings::power_key(app, p)?;
            Ok(Change::Content)
        }
    }
}

/// Applies the saved airplane mode (Wi-Fi off); called once before the first redraw.
pub fn start(app: &mut App, p: &mut Platform) {
    if app.quick.airplane && p.wifi.as_ref().is_some_and(|w| w.enabled()) {
        crate::settings::wifi_set_enabled(app, p, false);
    }
}

/// True while this feature needs `tick` about once a second (background work).
pub fn wants_tick(_app: &App) -> bool {
    false
}

/// Called about once a second while `wants_tick`, and after each input batch.
/// `Some(change)`: redraw.
pub fn tick(_app: &mut App, _p: &mut Platform) -> io::Result<Option<Change>> {
    Ok(None)
}

/// Rows this feature adds to the Settings tab.
pub fn settings_rows(app: &App) -> Vec<E> {
    vec![list_row("Airplane mode")
        .trailing(Trailing::Toggle(app.quick.airplane))
        .on_tap(AppMsg::Quick(Msg::Airplane))
        .el()]
}

/// PNGs of this feature's screens for `rosie --sim`.
pub fn sim_shots(app: &mut App, p: &mut Platform, state: &SimHandle, out: &Path) -> io::Result<()> {
    let shot = |app: &mut App, p: &mut Platform, name: &str| -> io::Result<()> {
        app.redraw(p, Change::Screen)?;
        let path = out.join(format!("quick-{name}.png"));
        state.borrow().save_png(&path)?;
        println!("{}", path.display());
        Ok(())
    };
    let was = (app.quick.airplane, crate::rotate::current(app));
    let reading = app.current().map(|b| b.id);
    app.show(crate::app::Screen::Root(crate::app::Tab::Home));
    app.quick.open = true;
    shot(app, p, "home")?;
    if let Some(id) = reading {
        app.show(crate::app::Screen::Reader(id));
        app.quick.open = true;
        shot(app, p, "reader")?;
    }
    app.show(crate::app::Screen::Root(crate::app::Tab::Home));
    app.quick.airplane = true;
    app.quick.open = true;
    app.quick.note = Some("Airplane mode is on: turn it off to use Wi-Fi".into());
    shot(app, p, "airplane")?;
    // Over a running app: only what applies there.
    app.quick.in_app = true;
    app.quick.note = None;
    shot(app, p, "in-app")?;
    app.quick.in_app = false;
    app.quick.open = false;
    shot(app, p, "airplane-bar")?;
    app.quick.airplane = false;
    crate::rotate::apply(app, p, crate::rotate::Rotation::R180);
    shot(app, p, "rotated-home")?;
    crate::rotate::apply(app, p, was.1);
    app.quick.airplane = was.0;
    app.redraw(p, Change::Screen)?;
    Ok(())
}

// ---------------------------------------------------------------- panel

const TILE_H: u32 = 112;

/// `root` with the panel over it when it is open.
pub fn overlay(app: &mut App, root: E) -> E {
    let q = &app.quick;
    let tile = |ic: Icon, name: &str, on: bool, m: Msg| -> E { Tile { icon: ic, label: name.to_string(), on, msg: AppMsg::Quick(m), r: Rect::default() }.el() };
    let slider_row = |ic: Icon, v: u8, mk: fn(u8) -> AppMsg| -> E {
        padding((0, MARGIN, 0, MARGIN), slider(v, 5, mk).icons(ic, ic).el()).el()
    };
    let wifi_on = app.settings.wifi.enabled && !q.airplane;
    let r1 = row(vec![])
        .gap(M)
        .flex(1, tile(Icon::Wifi, "Wi-Fi", wifi_on, Msg::Wifi))
        .flex(1, tile(Icon::Airplane, "Airplane", q.airplane, Msg::Airplane))
        .flex(1, tile(Icon::Refresh, "Refresh", false, Msg::Refresh))
        .flex(1, tile(Icon::Rotate, "Rotate", q.rotation != crate::rotate::Rotation::R0, Msg::Rotate));
    let r2 = row(vec![])
        .gap(M)
        .flex(1, tile(Icon::TextSmaller, "Text \u{2212}", false, Msg::Font(-1)))
        .flex(1, tile(Icon::TextLarger, "Text +", false, Msg::Font(1)))
        .flex(1, tile(Icon::Moon, "Sleep", false, Msg::Sleep))
        .flex(1, tile(Icon::Clock, "Date & time", false, Msg::DateTime));
    let r3 = row(vec![])
        .gap(M)
        .flex(1, tile(Icon::Rotate, "Auto-rotate", crate::rotate::auto(app), Msg::AutoRotate))
        .flex(1, spacer_el())
        .flex(1, spacer_el())
        .flex(1, spacer_el());
    // Over a running app: no rotation (apps are upright), no reader text size, and nothing
    // that opens a screen of Rosie.
    let in_app = q.in_app;
    let r_app = row(vec![])
        .gap(M)
        .flex(1, tile(Icon::Wifi, "Wi-Fi", wifi_on, Msg::Wifi))
        .flex(1, tile(Icon::Airplane, "Airplane", q.airplane, Msg::Airplane))
        .flex(1, tile(Icon::Refresh, "Refresh", false, Msg::Refresh))
        .flex(1, tile(Icon::Moon, "Sleep", false, Msg::Sleep));
    let mut col = column(vec![
        gap_px(S as u32),
        list_row("Frontlight")
            .trailing(Trailing::Toggle(app.light_on))
            .on_tap(AppMsg::ToggleLight)
            .el(),
        slider_row(Icon::Sun, app.brightness, AppMsg::Brightness),
        slider_row(Icon::Warmth, app.warmth, AppMsg::Warmth),
    ]);
    // Volume, on a device with sound that has something to play through.
    if let Some(v) = crate::audio::quick_row(app) {
        col = col.push(v);
    }
    col = col.push(gap_px(M as u32));
    if in_app {
        col = col.push(padding((0, MARGIN, 0, MARGIN), r_app.el()).el());
    } else {
        col = col.push(padding((0, MARGIN, 0, MARGIN), r1.el()).el()).push(gap_px(M as u32)).push(padding((0, MARGIN, 0, MARGIN), r2.el()).el());
    }
    if app.orient.has_accel && !in_app {
        col = col.push(gap_px(M as u32)).push(padding((0, MARGIN, 0, MARGIN), r3.el()).el());
    }
    if let Some(n) = &q.note {
        col = col.push(padding((M, MARGIN, 0, MARGIN), label(n.clone(), BODY.color(INK_2)).el()).el());
    }
    col = col.push(gap_px(M as u32));
    let card = Card { child: col.el(), r: Rect::default() }.el();
    let panel = column(vec![card]).flex(1, Scrim { r: Rect::default() }.el());
    overlay_items(vec![root, panel.el()])
}

fn gap_px(px: u32) -> E {
    sized(None, Some(px), spacer_el()).el()
}

fn overlay_items(items: Vec<E>) -> E {
    rosie_ui::widget::overlay(items).el()
}

/// White card with a 2 px INK bottom edge; taps that hit no control are swallowed.
struct Card {
    child: E,
    r: Rect,
}
impl Widget<AppMsg> for Card {
    fn measure(&mut self, cx: &mut Ctx, max_w: u32, max_h: u32) -> (u32, u32) {
        let (_, h) = self.child.measure(cx, max_w, max_h);
        (max_w, h + 2)
    }
    fn layout(&mut self, cx: &mut Ctx, r: Rect) {
        self.r = r;
        self.child.layout(cx, Rect::new(r.x, r.y, r.w, r.h.saturating_sub(2)));
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        let r = self.r;
        c.fill_rect(r, PAPER);
        self.child.draw(cx, c);
        c.fill_rect(Rect::new(r.x, r.bottom() - 2, r.w, 2), INK);
    }
    fn rect(&self) -> Rect {
        self.r
    }
    fn tap(&self, x: i32, y: i32) -> Option<(AppMsg, Rect)> {
        self.child.tap(x, y).or_else(|| self.r.contains(x, y).then(|| (AppMsg::Swallow, Rect::new(x, y, 0, 0))))
    }
    fn long_press(&self, x: i32, y: i32) -> Option<AppMsg> {
        self.child.long_press(x, y)
    }
}

/// The rest of the screen under the card: a tap closes the panel, nothing is drawn.
struct Scrim {
    r: Rect,
}
impl Widget<AppMsg> for Scrim {
    fn measure(&mut self, _: &mut Ctx, max_w: u32, max_h: u32) -> (u32, u32) {
        (max_w, max_h)
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = r;
    }
    fn draw(&self, _: &mut Ctx, _: &mut Canvas) {}
    fn rect(&self) -> Rect {
        self.r
    }
    fn tap(&self, x: i32, y: i32) -> Option<(AppMsg, Rect)> {
        self.r.contains(x, y).then(|| (AppMsg::Quick(Msg::Close), Rect::new(x, y, 0, 0)))
    }
}

/// A square-ish toggle tile: icon over a caption; inverted when on.
struct Tile {
    icon: Icon,
    label: String,
    on: bool,
    msg: AppMsg,
    r: Rect,
}
impl Widget<AppMsg> for Tile {
    fn measure(&mut self, _: &mut Ctx, max_w: u32, _: u32) -> (u32, u32) {
        (max_w, TILE_H)
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = r;
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        let r = self.r;
        let fg = if self.on {
            c.fill_rounded(r, RADIUS, INK);
            PAPER
        } else {
            c.stroke_rounded(Rect::new(r.x + 1, r.y + 1, r.w.saturating_sub(2), r.h.saturating_sub(2)), RADIUS - 1.0, 2.0, INK);
            INK
        };
        let style = if self.on { icons::Style::Solid } else { icons::Style::Outline };
        icons::draw_style(c, self.icon, style, Rect::new(r.x + (r.w as i32 - ICON as i32) / 2, r.y + 16, ICON, ICON), fg);
        let st = LABEL.color(fg);
        cx.text.draw(c, &self.label, &st, Rect::new(r.x, r.y + 16 + ICON as i32 + 10, r.w, 36), rosie_ui::widget::TextAlign::Center, Some(1));
    }
    fn rect(&self) -> Rect {
        self.r
    }
    fn tap(&self, x: i32, y: i32) -> Option<(AppMsg, Rect)> {
        self.r.contains(x, y).then(|| (self.msg.clone(), self.r))
    }
}

#[cfg(test)]
#[path = "quick_tests.rs"]
mod tests;
