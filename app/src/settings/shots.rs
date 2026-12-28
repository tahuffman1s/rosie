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
    // VPN: two tunnels as the system would report them, one up (nothing is run: the
    // simulator has no eros-vpn)
    app.vpn.available = true;
    app.vpn.tunnels = vec!["Home".into(), "Office".into()];
    app.vpn.up = Some(crate::vpn::Up { name: "Home".into(), handshake: i64::MAX / 2, ..Default::default() });
    app.vpn.auto = Some("Home".into());
    app.screen = Screen::Setting(Page::Vpn);
    shot(app, p, state, out, "vpn")?;
    app.screen = Screen::Setting(Page::Group(super::Group::Connections));
    shot(app, p, state, out, "group-connections-vpn")?;
    app.vpn.kill = true;
    app.vpn.up = None;
    app.screen = Screen::Setting(Page::Vpn);
    shot(app, p, state, out, "vpn-blocked")?;
    app.vpn.kill = false;
    // Firewall: as the system would report it (nothing is run in the simulator)
    app.firewall.available = true;
    app.firewall.enabled = true;
    app.firewall.active = true;
    app.firewall.rules = ["1 in tcp 22 any", "2 in tcp 8080 lan", "3 out both 25 any"].iter().filter_map(|l| crate::firewall::parse_rule(l)).collect();
    app.firewall.pending = Some(3);
    app.screen = Screen::Setting(Page::Firewall);
    shot(app, p, state, out, "firewall")?;
    app.firewall.pending = None;
    app.firewall.draft = crate::firewall::Draft { port: "8080".into(), lan: true, ..Default::default() };
    app.screen = Screen::Setting(Page::FirewallAdd);
    shot(app, p, state, out, "firewall-add")?;
    app.firewall.available = false;
    app.vpn.available = false;
    app.vpn.up = None;
    app.vpn.auto = None;
    app.screen = Screen::Setting(Page::Wifi);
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

    go(app, p, Page::Storage)?;
    crate::sd::settle_space(app, p);
    shot(app, p, state, out, "storage")?;
    go(app, p, Page::BooksFolder)?;
    shot(app, p, state, out, "books-folder")?;
    if let Some(d) = app.folder_first() {
        super::update(app, p, Msg::Folder(crate::folder::Msg::Enter(d)))?;
        shot(app, p, state, out, "books-folder-inside")?;
    }
    app.show(Screen::Root(Tab::Settings));

    // Printers: as a system that can print would report (the simulator cannot; nothing is run)
    app.printers.available = true;
    app.printers.st = crate::printers::parse_status("state=on\ndefault=Office\nprinter=Office\tidle\tipp://192.168.1.20/ipp/print\nprinter=Den\tprinting\tsocket://192.168.1.50:9100\njob=Den-12\tDen\n");
    app.screen = Screen::Setting(Page::Printers);
    shot(app, p, state, out, "printers")?;
    app.printers.draft = crate::printers::Draft { name: "Office".into(), addr: "ipp://192.168.1.20/ipp/print".into(), focus: crate::printers::Field::Addr, ..Default::default() };
    app.screen = Screen::Setting(Page::PrinterAdd);
    shot(app, p, state, out, "printer-add")?;
    let found = |name: &str, place: &str, host: [u8; 4], addr: &str, driverless| crate::mdns::Found { name: name.into(), place: place.into(), host: host.into(), addr: addr.into(), driverless };
    app.printers.found = vec![
        found("Brother HL-L2350DW", "Hall", [192, 168, 1, 31], "ipp://192.168.1.31/ipp/print", true),
        found("EPSON ET-2750 Series", "", [192, 168, 1, 20], "ipp://192.168.1.20/ipp/print", true),
        found("LaserJet 4200", "Den", [192, 168, 1, 50], "socket://192.168.1.50:9100", false),
    ];
    app.screen = Screen::Setting(Page::PrinterFind);
    shot(app, p, state, out, "printer-find")?;
    app.printers.found.clear();
    shot(app, p, state, out, "printer-find-none")?;
    app.printers.models = ["Epson ET-2750", "Epson ET-4750", "Epson Stylus C88", "Canon MX420", "Canon PIXMA iP4300"].iter().map(|n| (format!("gutenprint.5.3://{n}/expert"), format!("{n} - CUPS+Gutenprint v5.3.4"))).collect();
    app.printers.query = "epson".into();
    app.screen = Screen::Setting(Page::PrinterModels);
    shot(app, p, state, out, "printer-models")?;
    app.printers.available = false;
    app.printers.st = Default::default();
    app.show(Screen::Root(Tab::Settings));

    // Sound: as a device with it would report (the simulator has none; nothing is run)
    app.audio.st = crate::audio::Status {
        ready: true,
        running: true,
        absent: false,
        volume: 45,
        muted: false,
        outputs: vec![
            crate::audio::Output { id: "51".into(), name: "Headphones".into(), in_use: true },
            crate::audio::Output { id: "62".into(), name: "Bluetooth speaker".into(), in_use: false },
        ],
    };
    let had = std::mem::replace(&mut app.audio.available, true);
    app.audio.bt.adapter = true;
    app.audio.bt.on = true;
    app.audio.bt.devices = vec![
        crate::bluetooth::Device { addr: "AA:BB:CC:00:00:01".into(), name: "Bluetooth speaker".into(), paired: true, connected: true },
        crate::bluetooth::Device { addr: "AA:BB:CC:00:00:02".into(), name: "Travel earbuds".into(), paired: true, connected: false },
        crate::bluetooth::Device { addr: "AA:BB:CC:00:00:03".into(), name: "Living room soundbar".into(), paired: false, connected: false },
    ];
    app.screen = Screen::Setting(Page::Sound);
    shot(app, p, state, out, "sound")?;
    app.screen = Screen::Setting(Page::Bluetooth);
    shot(app, p, state, out, "bluetooth")?;
    crate::player::on_open(app, p);
    app.screen = Screen::Setting(Page::Player);
    shot(app, p, state, out, "player")?;
    app.audio.bt = Default::default();
    app.show(Screen::Root(Tab::Settings));
    shot(app, p, state, out, "root-sound")?;
    app.quick.open = true;
    shot(app, p, state, out, "quick-sound")?;
    app.quick.open = false;
    app.audio.available = had;
    app.audio.st = Default::default();
    app.show(Screen::Root(Tab::Settings));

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
