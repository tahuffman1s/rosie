//! `rosie --sim`: one PNG per settings page.
use super::images::{Kind, Msg as IMsg};
use super::{dev, search, wifi, Msg, Page};
use crate::app::{App, Screen, Tab};
use rosie_platform::sim::SimHandle;
use rosie_platform::{BootTarget, Platform};
use rosie_ui::refresh::Change;
use rosie_ui::widget::KeyPress;
use std::io;
use std::path::Path;

/// Sample pictures for the image lists: a portrait, a landscape and a photo-like ramp.
fn samples(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mk = |name: &str, w: u32, h: u32, f: &dyn Fn(u32, u32) -> u8| -> io::Result<()> {
        let path = dir.join(name);
        let img = image::GrayImage::from_fn(w, h, |x, y| image::Luma([f(x, y)]));
        img.save(&path).map_err(io::Error::other)
    };
    mk("lighthouse.png", 600, 900, &|x, y| {
        let (dx, dy) = (x as f32 - 300.0, y as f32 - 520.0);
        let r = (dx * dx + dy * dy).sqrt();
        if (x as i32 - 300).abs() < 60 + (y as i32 - 200) / 12 && y > 200 && y < 700 {
            if (y / 60) % 2 == 0 {
                30
            } else {
                235
            }
        } else if r < 150.0 {
            (r * 1.2) as u8
        } else {
            (180.0 + y as f32 * 0.06) as u8
        }
    })?;
    mk("horizon.png", 1200, 700, &|x, y| {
        let sun = ((x as f32 - 800.0).powi(2) + (y as f32 - 320.0).powi(2)).sqrt();
        if y > 420 {
            (60 + (y - 420) / 4 + ((x / 24 + y / 12) % 2) * 20) as u8
        } else if sun < 90.0 {
            250
        } else {
            (110.0 + y as f32 * 0.3) as u8
        }
    })?;
    mk("ramp.png", 825, 1200, &|x, _| (x * 255 / 824) as u8)?;
    Ok(())
}

fn shot(
    app: &mut App,
    p: &mut Platform,
    state: &SimHandle,
    out: &Path,
    name: &str,
) -> io::Result<()> {
    app.redraw(p, Change::Screen)?;
    let path = out.join(format!("settings-{name}.png"));
    state.borrow().save_png(&path)?;
    println!("{}", path.display());
    Ok(())
}

fn go(app: &mut App, p: &mut Platform, pg: Page) -> io::Result<()> {
    super::update(app, p, Msg::Open(pg)).map(|_| ())
}

pub fn run(app: &mut App, p: &mut Platform, state: &SimHandle, out: &Path) -> io::Result<()> {
    let paths = p.system.paths();
    samples(&paths.logos)?;
    app.screen = Screen::Root(Tab::Settings);
    super::refresh(app, p);
    shot(app, p, state, out, "root")?;
    for g in super::Group::ALL {
        let name: String = g.title().chars().filter(|c| c.is_ascii_alphanumeric() || *c == ' ').collect::<String>().split_whitespace().collect::<Vec<_>>().join("-").to_lowercase();
        go(app, p, Page::Group(g))?;
        shot(app, p, state, out, &format!("group-{name}"))?;
        app.show(Screen::Root(Tab::Settings));
    }

    go(app, p, Page::Search)?;
    shot(app, p, state, out, "search")?;
    for c in "time".chars() {
        super::update(app, p, Msg::Search(search::Msg::Key(KeyPress::Char(c))))?;
    }
    shot(app, p, state, out, "search-time")?;
    app.show(Screen::Root(Tab::Settings));

    go(app, p, Page::Frontlight)?;
    shot(app, p, state, out, "frontlight")?;

    go(app, p, Page::Wifi)?;
    shot(app, p, state, out, "wifi")?;
    go(app, p, Page::WifiNetwork("Hearth".into()))?;
    shot(app, p, state, out, "wifi-detail")?;
    go(app, p, Page::WifiPassword("Meridian 5G".into()))?;
    for c in "Hunter2".chars() {
        super::update(app, p, Msg::Wifi(wifi::Msg::Key(KeyPress::Char(c))))?;
    }
    shot(app, p, state, out, "wifi-password")?;

    go(app, p, Page::Images(Kind::Logo))?;
    shot(app, p, state, out, "logo-list")?;
    super::update(app, p, Msg::Img(IMsg::Pick(1)))?;
    shot(app, p, state, out, "logo-preview")?;
    super::update(app, p, Msg::Img(IMsg::SetFit(1)))?;
    shot(app, p, state, out, "logo-preview-fill")?;
    go(app, p, Page::Images(Kind::Sleep))?;
    shot(app, p, state, out, "sleep")?;
    app.screen = Screen::Setting(Page::Sleeping);
    shot(app, p, state, out, "sleep-screen")?;

    go(app, p, Page::Developer)?;
    shot(app, p, state, out, "developer")?;
    super::update(app, p, Msg::Dev(dev::Msg::Ask(BootTarget::Fel)))?;
    shot(app, p, state, out, "confirm")?;
    app.sort_open = false;
    go(app, p, Page::Logs)?;
    shot(app, p, state, out, "logs")?;
    go(app, p, Page::Version)?;
    shot(app, p, state, out, "version")?;
    go(app, p, Page::ScreenTest)?;
    for n in 0..dev::TEST_PAGES {
        app.page = n;
        shot(app, p, state, out, &format!("screentest-{n}"))?;
    }
    go(app, p, Page::DeviceInfo)?;
    // The free space comes from a worker thread; a still waits for it.
    crate::sd::settle_space(app, p);
    shot(app, p, state, out, "device-info")?;
    app.page = 1;
    shot(app, p, state, out, "device-info-2")?;
    app.page = 0;
    Ok(())
}
