//! Settings pages below the Settings tab: frontlight, Wi-Fi, boot logo and sleep image,
//! developer tools, device info. Own state and messages; `app.rs` only routes to here.
mod dev;
mod display;
mod images;
mod keyboard;
pub mod parts;
mod search;
mod shots;
pub(crate) mod storage;
#[cfg(test)]
mod tests;
pub(crate) mod update;
pub(crate) mod wifi;

use crate::app::{App, Msg as AppMsg, Screen};
use parts::*;
use rosie_platform::sim::SimHandle;
use rosie_platform::Platform;
use rosie_ui::icons::Icon;
use rosie_ui::refresh::Change;
use rosie_ui::theme::*;
use rosie_ui::widget::*;
use std::io;
use std::path::Path;
use std::time::Duration;

pub use images::Kind;

type E = El<AppMsg>;

#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    Frontlight,
    Wifi,
    /// Password entry for this network.
    WifiPassword(String),
    /// Details of this network: disconnect, forget.
    WifiNetwork(String),
    /// Choose a boot logo or sleep image.
    Images(Kind),
    /// Full-screen preview of the chosen image, with Save and Cancel.
    Preview(Kind),
    Developer,
    Logs,
    ScreenTest,
    /// Live accelerometer reading and auto-rotate calibration.
    Orientation,
    /// Shows each button press with its evdev code.
    KeyTest,
    Version,
    DeviceInfo,
    /// Internal storage and the SD card.
    Storage,
    /// WireGuard tunnels.
    Vpn,
    /// The packet filter: switch and rules.
    Firewall,
    /// Make a firewall rule.
    FirewallAdd,
    /// What the status light shows.
    StatusLight,
    /// Look for, download and install a new eros.
    Update,
    /// What the panel shows while the device sleeps (drawn by the power key only).
    Sleeping,
    /// Search the settings by name.
    Search,
    /// Layout of USB keyboards.
    Keyboard,
    /// Auto, portrait or landscape (`display`).
    Rotation,
    /// One category of the Settings tab, with its rows.
    Group(Group),
    /// Choose the app for one role (`crate::defaults`).
    DefaultApp(crate::defaults::Role),
    /// Choose the folder the library keeps its books in (`crate::folder`).
    BooksFolder,
    /// Volume, mute and output (`crate::audio`); only where the system has sound.
    Sound,
    /// Bluetooth headphones and speakers (`crate::bluetooth`).
    Bluetooth,
    /// Play a sound file (`crate::player`).
    Player,
    /// The printers that are set up (`crate::printers`).
    Printers,
    /// Set a printer up.
    PrinterAdd,
    /// Look for printers on the network.
    PrinterFind,
    /// Choose a printer's driver.
    PrinterModels,
}

/// The categories of the Settings tab that open a page of rows. (Light, Date & time and
/// Storage open their own pages straight from the tab.)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Connections,
    Reading,
    Screen,
    Power,
    /// Which app opens books, links, mail and music (`crate::defaults`).
    Defaults,
    Device,
}

impl Group {
    pub const ALL: [Group; 6] = [Group::Connections, Group::Reading, Group::Screen, Group::Power, Group::Defaults, Group::Device];

    pub fn title(self) -> &'static str {
        match self {
            Group::Connections => "Wi-Fi & connections",
            Group::Reading => "Reading",
            Group::Screen => "Screen",
            Group::Power => "Sleep & power",
            Group::Defaults => "Default apps",
            Group::Device => "Device & updates",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Open(Page),
    Wifi(wifi::Msg),
    Img(images::Msg),
    Dev(dev::Msg),
    Update(update::Msg),
    Search(search::Msg),
    Keyboard(keyboard::Msg),
    Display(display::Msg),
    Storage(storage::Msg),
    /// USB drive mode (`crate::usb`).
    Usb(crate::usb::Msg),
    /// Cycle the overnight-tasks setting (`crate::overnight`).
    Overnight,
    PowerOffAfter,
    /// USB accessories (`crate::usbhost`).
    UsbHost(crate::usbhost::Msg),
    Vpn(crate::vpn::Msg),
    Firewall(crate::firewall::Msg),
    /// Default apps (`crate::defaults`).
    Default(crate::defaults::Msg),
    /// The books folder (`crate::folder`).
    Folder(crate::folder::Msg),
    /// Sound (`crate::audio`).
    Audio(crate::audio::Msg),
    /// Printers (`crate::printers`).
    Printers(crate::printers::Msg),
}

pub struct State {
    pub wifi: wifi::Model,
    pub img: images::Model,
    pub dev: dev::Model,
    pub upd: update::Model,
    pub search: search::Model,
}

/// The power key is ignored this long after `suspend` returns (`App::last_wake`):
/// the press that woke the device arrives right after the thaw.
pub const WAKE_IGNORE: Duration = Duration::from_secs(2);

impl State {
    pub fn new(p: &Platform) -> State {
        State {
            wifi: wifi::Model::new(p),
            img: images::Model::new(p),
            dev: dev::Model::new(p),
            upd: update::Model::new(p),
            search: search::Model::default(),
        }
    }
}

/// A key for the settings search field (`crate::hwkeys`).
pub(crate) fn search_key(k: KeyPress) -> AppMsg {
    AppMsg::Set(Msg::Search(search::Msg::Key(k)))
}

/// A key for the Wi-Fi password field (`crate::hwkeys`).
pub(crate) fn wifi_key(k: KeyPress) -> AppMsg {
    AppMsg::Set(Msg::Wifi(wifi::Msg::Key(k)))
}

/// Background work of the settings pages (Wi-Fi waiting for the radio).
pub use wifi::{busy as wifi_busy, FAST as WIFI_FAST, POLL as WIFI_POLL, PROBE as WIFI_PROBE};

/// Wi-Fi is missing and still being looked for (see `wifi::detect`).
pub fn wants_probe(app: &App) -> bool {
    wifi::wants_probe(app)
}

/// Look for a missing Wi-Fi interface now (settings page or quick settings opened).
/// `true` when the screen should be redrawn.
pub fn detect_wifi(app: &mut App, p: &mut Platform) -> bool {
    wifi::detect(app, p, true)
}

pub fn wants_tick(app: &App) -> bool {
    // Fast ticks only while Wi-Fi is changing; the slow status poll is App::run's idle timeout.
    wifi::busy(app) || update::wants_tick(app) || crate::orient::on_orientation_page(app)
}

pub fn tick(app: &mut App, p: &mut Platform) -> io::Result<Option<Change>> {
    let busy = wifi::tick(app, p) | wifi::probe_tick(app, p);
    let polled = wifi::poll(app, p);
    let upd = update::tick(app, p);
    // The Orientation page shows the live reading (once a second via `wants_tick`).
    let ori = crate::orient::on_orientation_page(app).then(|| crate::orient::refresh(app, p)).filter(|c| *c).map(|_| Change::Content);
    Ok(if busy || polled { Some(Change::Content) } else { upd.or(ori) })
}

/// Applies the saved Wi-Fi on/off (`wifi.on`; airplane mode wins); once before the first redraw.
pub fn start(app: &mut App, p: &mut Platform) {
    update::start(app, p);
    wifi::start_probe(app, p);
    apply_saved(app, p);
}

fn apply_saved(app: &mut App, p: &mut Platform) {
    if app.quick.airplane {
        return;
    }
    if let Some(on) = app.prefs.str("wifi.on").and_then(|v| v.parse::<bool>().ok()) {
        if p.wifi.as_ref().is_some_and(|w| w.enabled() != on) {
            wifi_set_enabled(app, p, on);
        }
    }
}
/// Switch Wi-Fi on or off (for quick settings and airplane mode).
pub fn wifi_set_enabled(app: &mut App, p: &mut Platform, on: bool) {
    wifi::set_enabled(app, p, on)
}

/// Re-read what the Settings tab shows from the platform (the Wi-Fi network name).
pub fn refresh(app: &mut App, p: &mut Platform) {
    wifi::reload(app, p);
}

// ---------------------------------------------------------------- views

/// A row of the Settings tab: icon, name, what is inside, the current state and a chevron.
fn category(ic: Icon, title: &str, inside: &str, value: Option<String>, on_tap: AppMsg) -> E {
    let mut items: Vec<E> = vec![];
    if let Some(v) = value {
        items.push(label(v, BODY.color(INK_2)).lines(1).el());
    }
    items.push(icon(Icon::ChevronRight).size(32).grey(INK_2).el());
    list_row(title)
        .leading(icon(ic).size(44).el())
        .subtitle(inside)
        .trailing(Trailing::El(row(items).gap(S).el()))
        .on_tap(on_tap)
        .el()
}

/// The Settings tab: one screen of categories. Each opens a page with its settings; the
/// search field above finds any setting by name.
pub fn root_view(app: &mut App) -> E {
    let m = &app.settings;
    let light = if app.light_on { format!("{} %", app.brightness) } else { "Off".to_string() };
    let open = |p: Page| set(Msg::Open(p));
    let group = |g: Group| set(Msg::Open(Page::Group(g)));
    let ic = |name: &str, or: Icon| Icon::named(name).unwrap_or(or);
    let mut rows = vec![
        category(Icon::Wifi, Group::Connections.title(), "Wi-Fi, VPN, firewall, Calibre, USB", Some(m.wifi.summary()), group(Group::Connections)),
        category(Icon::Sun, "Light", "Brightness and warmth", Some(light), open(Page::Frontlight)),
        category(Icon::Book, Group::Reading.title(), "Font, tap zones, dictionary, statistics", None, group(Group::Reading)),
        category(Icon::Contrast, Group::Screen.title(), "Rotation, refresh and speed", Some(display::label(app)), group(Group::Screen)),
        category(Icon::Moon, Group::Power.title(), "Auto sleep, power off, sleep image", Some(crate::idle::label(app)), group(Group::Power)),
        category(Icon::Clock, "Date & time", "Clock, time zone, 12 or 24 hours", Some(crate::timeset::row_value(app)), AppMsg::Timeset(crate::timeset::Msg::Open(crate::timeset::Page::Main))),
        category(Icon::Apps, Group::Defaults.title(), "Reader, web browser, email, music", None, group(Group::Defaults)),
        category(ic("circle-stack", Icon::Download), "Storage", "Free space and the SD card", storage::row_value(app), open(Page::Storage)),
        category(ic("device-tablet", Icon::Settings), Group::Device.title(), "System update, device info, keyboard", update::row_value(app), group(Group::Device)),
    ];
    // Sound, after Light, on a device that has it.
    if let Some((ic, title, inside, value, on_tap)) = crate::audio::settings_row(app) {
        rows.insert(2, category(ic, title, inside, Some(value), on_tap));
    }
    let list = crate::screens::paged_list(app).items(rows);
    let body = column(vec![header("Settings").el(), search::root_field()]).flex(1, list.el());
    crate::screens::frame(app, body.el(), Some(crate::app::Tab::Settings), false)
}

/// A row that steps through its choices when tapped, with a line saying what it does.
fn choice(title: &str, what: &str, value: String, on_tap: AppMsg) -> E {
    list_row(title).subtitle(what).trailing(Trailing::Text(value)).on_tap(on_tap).el()
}

/// The rows of one category.
fn group_rows(app: &App, g: Group) -> Vec<E> {
    let m = &app.settings;
    let open = |p: Page| set(Msg::Open(p));
    // Feature rows: drop the module's own section title.
    let tail = |v: Vec<E>| -> Vec<E> { v.into_iter().skip(1).collect() };
    match g {
        Group::Connections => {
            let mut v = vec![nav_row("Wi-Fi", Some(m.wifi.summary()), open(Page::Wifi), false)];
            v.extend(crate::quick::settings_rows(app));
            v.push(crate::vpn::settings_row(app));
            v.push(crate::firewall::settings_row(app));
            v.extend(crate::printers::settings_row(app));
            v.extend(tail(crate::cal::settings_rows(app)));
            v.push(crate::usb::settings_row(app));
            v.push(crate::usbhost::settings_row(app));
            v
        }
        Group::Reading => {
            let mut v = crate::typo::settings_rows(app);
            v.extend(tail(crate::readx::settings_rows(app)));
            v.push(crate::defaults::reader_row(app));
            v
        }
        Group::Screen => {
            let pol = crate::eink::policy(&app.prefs);
            let refresh = match app.full_every() {
                0 => "never".to_string(),
                n => format!("{n} pages"),
            };
            let on_off = |b: bool| crate::eink::on_off(b).to_string();
            vec![
                nav_row("Orientation", Some(display::label(app)), open(Page::Rotation), false),
                choice("Full refresh every", "A flash that clears leftover shadows while reading", refresh, AppMsg::CycleFull),
                choice("Screen speed", "Faster page turns or cleaner pages", crate::eink::bias_label(pol.bias).into(), AppMsg::Eink(crate::eink::Msg::CycleBias)),
                choice("Fast mode", "Quick, rougher updates for typing and menus", on_off(pol.fast), AppMsg::Eink(crate::eink::Msg::ToggleFast)),
                choice("Black/white mode", "Sharper, faster updates where there are no greys", on_off(pol.du), AppMsg::Eink(crate::eink::Msg::ToggleDu)),
                choice("Direct mode", "Quicker still than fast mode, where the screen can do it", on_off(pol.direct), AppMsg::Eink(crate::eink::Msg::ToggleDirect)),
                choice("Pictures as dots", "Covers stay pictures while a screen is shown fast", on_off(crate::eink::dots(&app.prefs)), AppMsg::Eink(crate::eink::Msg::ToggleDots)),
                choice("Quick greys", "Grey updates in half the time; may leave faint shadows", on_off(crate::eink::quick_greys(&app.prefs)), AppMsg::Eink(crate::eink::Msg::ToggleGreys)),
                choice("Shadow tracking", "Experimental: flashes a fast area only where shadows are expected", on_off(crate::eink::foresee(&app.prefs).is_some()), AppMsg::Eink(crate::eink::Msg::ToggleForesee)),
                choice("Auto clear ghosting", "Flashes by itself when shadows have built up", on_off(pol.flash_promote), AppMsg::Eink(crate::eink::Msg::ToggleGhost)),
            ]
        }
        Group::Power => vec![
            choice("Sleep after", "Sleeps when left untouched this long", crate::idle::label(app), AppMsg::CycleSleep),
            crate::overnight::off_row(app, set(Msg::PowerOffAfter)),
            nav_row("Sleep image", Some(custom(m.img.has(Kind::Sleep))), open(Page::Images(Kind::Sleep)), false),
            nav_row("Boot logo", Some(custom(m.img.has(Kind::Logo))), open(Page::Images(Kind::Logo)), false),
            crate::overnight::settings_row(app, set(Msg::Overnight)),
            nav_row("Status light", Some(app.sd.light.label().to_string()), open(Page::StatusLight), true),
        ],
        Group::Defaults => crate::defaults::settings_rows(app),
        Group::Device => vec![
            nav_row("System update", update::row_value(app), open(Page::Update), false),
            nav_row("Device info", None, open(Page::DeviceInfo), false),
            nav_row("Keyboard", Some(crate::hwkeys::layout().label().to_string()), open(Page::Keyboard), false),
            nav_row("Developer", None, open(Page::Developer), true),
        ]
        .into_iter()
        // Rows that apps add (none today).
        .chain(tail(crate::apps::settings_rows(app)))
        .collect(),
    }
}

/// The page of one category: its rows under a header with Back.
fn group_view(app: &mut App, g: Group) -> E {
    let rows = group_rows(app, g);
    let list = crate::screens::paged_list(app).items(rows);
    let body = column(vec![header(g.title()).back(AppMsg::Back).el()]).flex(1, list.el());
    crate::screens::frame(app, body.el(), None, false)
}

fn custom(has: bool) -> String {
    if has { "Custom" } else { "Default" }.to_string()
}

fn slider_block(name: &str, value: u8, ic: Icon, mk: fn(u8) -> AppMsg) -> E {
    let head = row(vec![label(name, BODY).el()])
        .spacer()
        .push(label(format!("{value} %"), BODY.color(INK_2)).el());
    column(vec![head.el(), slider(value, 5, mk).icons(ic, ic).el()])
        .gap(S)
        .padding((M, MARGIN, S, MARGIN))
        .el()
}

fn frontlight_view(app: &mut App) -> E {
    let body = column(vec![
        header("Frontlight").back(AppMsg::Back).el(),
        gap(S as u32),
        list_row("Light")
            .trailing(Trailing::Toggle(app.light_on))
            .on_tap(AppMsg::ToggleLight)
            .el(),
        slider_block("Brightness", app.brightness, Icon::Sun, AppMsg::Brightness),
        slider_block("Warmth", app.warmth, Icon::Warmth, AppMsg::Warmth),
    ]);
    crate::screens::frame(app, body.el(), None, false)
}

pub fn view(app: &mut App, page: Page) -> E {
    match page {
        Page::Frontlight => frontlight_view(app),
        Page::Wifi => wifi::view(app),
        Page::WifiPassword(s) => wifi::password_view(app, &s),
        Page::WifiNetwork(s) => wifi::detail_view(app, &s),
        Page::Images(k) => images::list_view(app, k),
        Page::Preview(k) => images::preview_view(app, k),
        Page::Developer => dev::developer_view(app),
        Page::Logs => dev::logs_view(app),
        Page::ScreenTest => dev::test_view(app),
        Page::Orientation => dev::orientation_view(app),
        Page::KeyTest => dev::key_test_view(app),
        Page::Version => dev::version_view(app),
        Page::DeviceInfo => dev::info_view(app),
        Page::Update => update::view(app),
        Page::Storage => storage::storage_view(app),
        Page::Vpn => crate::vpn::view(app),
        Page::Firewall => crate::firewall::view(app),
        Page::FirewallAdd => crate::firewall::add_view(app),
        Page::StatusLight => storage::light_view(app),
        Page::Sleeping => sleeping_view(app),
        Page::Search => search::view(app),
        Page::Keyboard => keyboard::view(app),
        Page::Rotation => display::view(app),
        Page::Group(g) => group_view(app, g),
        Page::DefaultApp(r) => crate::defaults::view(app, r),
        Page::BooksFolder => crate::folder::view(app),
        Page::Sound => crate::audio::view(app),
        Page::Bluetooth => crate::bluetooth::view(app),
        Page::Player => crate::player::view(app),
        Page::Printers => crate::printers::view(app),
        Page::PrinterAdd => crate::printers::add_view(app),
        Page::PrinterFind => crate::printers::find_view(app),
        Page::PrinterModels => crate::printers::models_view(app),
    }
}

/// The sleep image, or the current book's cover and "Sleeping".
fn sleeping_view(app: &mut App) -> E {
    if let Some(pix) = app.settings.img.sleep.clone() {
        return raw(pix, images::W, images::H).el();
    }
    still_view(app, "Sleeping")
}

/// A picture for the panel to keep: the current book's cover over `caption`.
pub(crate) fn still_view(app: &mut App, caption: &str) -> E {
    let (cw, ch) = (420u32, 630u32);
    let mut items: Vec<E> = vec![];
    if let Some(b) = app.current() {
        let cover = app.cover(&b, cw, ch);
        items.push(sized(Some(cw), Some(ch), image(cover).el()).el());
    }
    items.push(sized(None, Some(90), label(caption, DISPLAY).center().el()).el());
    let col = column(items)
        .gap(XXL)
        .cross(Cross::Center)
        .justify(Justify::Center);
    padding((0, MARGIN, 0, MARGIN), col.el()).el()
}

// ---------------------------------------------------------------- update

pub fn update(app: &mut App, p: &mut Platform, msg: Msg) -> io::Result<Change> {
    match msg {
        Msg::Open(pg) => open(app, p, pg),
        Msg::Wifi(m) => wifi::update(app, p, m),
        Msg::Img(m) => images::update(app, p, m),
        Msg::Dev(m) => dev::update(app, p, m),
        Msg::Update(m) => update::update(app, p, m),
        Msg::Search(m) => search::update(app, p, m),
        Msg::Keyboard(m) => keyboard::update(app, p, m),
        Msg::Display(m) => display::update(app, p, m),
        Msg::Storage(m) => storage::update(app, p, m),
        Msg::Usb(m) => crate::usb::update(app, p, m),
        Msg::UsbHost(m) => crate::usbhost::update(app, p, m),
        Msg::Vpn(m) => crate::vpn::update(app, p, m),
        Msg::Firewall(m) => crate::firewall::update(app, p, m),
        Msg::Default(m) => Ok(crate::defaults::update(app, m)),
        Msg::Folder(m) => Ok(crate::folder::update(app, p, m)),
        Msg::Audio(m) => crate::audio::update(app, p, m),
        Msg::Printers(m) => crate::printers::update(app, p, m),
        Msg::Overnight => {
            crate::overnight::cycle(app);
            Ok(Change::Content)
        }
        Msg::PowerOffAfter => {
            crate::overnight::off_cycle(app);
            Ok(Change::Content)
        }
    }
}

fn open(app: &mut App, p: &mut Platform, pg: Page) -> io::Result<Change> {
    app.sort_open = false;
    app.shelf.close();
    let mut change = Change::Screen;
    match &pg {
        Page::Wifi => {
            wifi::detect(app, p, true);
            wifi::reload(app, p)
        }
        Page::WifiPassword(s) => {
            wifi::open_password(app, s.clone());
            return Ok(Change::Screen);
        }
        Page::Images(k) => app.settings.img.open(*k),
        Page::Developer => {
            app.settings.dev.load_developer(p);
            wifi::refresh_status(app, p);
        }
        Page::Update => app.settings.upd.on_open(),
        Page::Storage => storage::on_open(app, p),
        Page::Vpn => crate::vpn::on_open(app),
        Page::Firewall => crate::firewall::on_open(app),
        Page::FirewallAdd => crate::firewall::on_open_add(app),
        Page::StatusLight => app.sd.note = None,
        Page::Search => search::on_open(app),
        Page::Logs => app.settings.dev.load_logs(p),
        Page::Version | Page::DeviceInfo => {
            app.settings.dev.load_info(p);
            if pg == Page::DeviceInfo {
                crate::sd::load_space(app, p);
            }
        }
        Page::ScreenTest => change = Change::LeaveBook,
        Page::Orientation => {
            app.orient.note = None;
            crate::orient::refresh(app, p);
        }
        Page::KeyTest => crate::orient::key_test_open(app),
        Page::Group(Group::Defaults) | Page::DefaultApp(_) => crate::defaults::on_open(app),
        Page::BooksFolder => crate::folder::on_open(app, p),
        Page::Sound => crate::audio::on_open(app),
        Page::Bluetooth => crate::bluetooth::on_open(app),
        Page::Player => crate::player::on_open(app, p),
        Page::Printers => crate::printers::on_open(app),
        Page::PrinterAdd => crate::printers::on_open_add(app),
        Page::PrinterFind => crate::printers::on_open_find(app, p),
        Page::PrinterModels => crate::printers::on_open_models(app),
        _ => {}
    }
    app.push(Screen::Setting(pg.clone()));
    if pg == Page::Logs {
        // Newest lines first on screen: the last page.
        app.page = usize::MAX / 2;
    }
    Ok(change)
}

/// The power key: draw the sleep image, wait for the panel, suspend, redraw on waking.
pub fn power_key(app: &mut App, p: &mut Platform) -> io::Result<()> {
    // The key press that woke the device is delivered right after the thaw: without this it
    // would put the device straight back to sleep.
    if app.last_wake.is_some_and(|t| t.elapsed() < WAKE_IGNORE) {
        return Ok(());
    }
    // Exported to a computer: sleeping would pull the drives out from under it.
    if app.usb.locked() {
        return Ok(());
    }
    sleep_now(app, p)
}

/// Sleep as the power key does (also when the auto-sleep delay has passed).
pub fn sleep_now(app: &mut App, p: &mut Platform) -> io::Result<()> {
    app.settings.img.sleep = images::load_sleep(&app.settings.img.paths);
    app.overnight.place = Some(crate::session::capture(app));
    let back = std::mem::replace(&mut app.screen, Screen::Setting(Page::Sleeping));
    let shown = app.redraw(p, Change::LeaveBook);
    let slept = shown
        .and_then(|_| p.display.wait_idle(Duration::from_secs(10)))
        .and_then(|_| match p.power.as_mut() {
            Some(_) => {
                crate::orient::pause(app);
                let r = crate::overnight::sleep(app, p);
                app.last_wake = Some(std::time::Instant::now());
                // The network may have come or gone while asleep.
                wifi::refresh_status(app, p);
                r
            }
            None => Err(io::Error::from(io::ErrorKind::Unsupported)),
        });
    // The idle countdown restarts at waking (the monotonic clock stood still while asleep),
    // also after a refused sleep so it is not retried at once.
    app.idle_from = app.now_ms();
    app.overnight.place = None;
    app.screen = back;
    app.settings.img.sleep = None;
    app.redraw(p, Change::Screen)?;
    // A refused sleep (still EBUSY after the retries) must not end Rosie: stay awake.
    if let Err(e) = slept {
        if e.kind() != io::ErrorKind::Unsupported {
            eprintln!("rosie: suspend: {e}");
        }
    }
    Ok(())
}

/// Write one PNG per settings page into `out` (for `rosie --sim`).
pub fn sim_shots(app: &mut App, p: &mut Platform, state: &SimHandle, out: &Path) -> io::Result<()> {
    shots::run(app, p, state, out)
}
