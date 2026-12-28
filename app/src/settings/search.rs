//! Settings search: a field and keyboard over a paged list of the settings that match.
//! `TABLE` is the one list of searchable settings; the Settings root test checks that
//! every row of the tab and of its category pages is in it.
use super::parts::*;
use super::{Msg as SMsg, Page, E};
use crate::app::{App, Msg as AppMsg};
use crate::settings::images::Kind;
use rosie_platform::Platform;
use rosie_ui::icons::Icon;
use rosie_ui::refresh::Change;
use rosie_ui::theme::*;
use rosie_ui::widget::*;
use std::io;

#[derive(Default)]
pub struct Model {
    pub query: String,
    pub kb: KeyboardState,
    pub typing: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Key(KeyPress),
    Focus,
    Clear,
    /// Open result number `n` of the current query (index into `TABLE`).
    Go(usize),
}

fn s(m: Msg) -> AppMsg {
    AppMsg::Set(SMsg::Search(m))
}

/// One searchable setting. `root`: it is a row of the Settings tab or of one of its
/// category pages (`Group`).
pub struct Item {
    pub name: &'static str,
    pub section: &'static str,
    /// Extra words (space separated) that find it.
    pub keywords: &'static str,
    pub root: bool,
    /// What the root row does.
    pub target: fn() -> AppMsg,
}

fn open(p: Page) -> AppMsg {
    AppMsg::Set(SMsg::Open(p))
}

/// Every setting that can be searched for, in the order of the Settings root.
pub const TABLE: &[Item] = &[
    Item { name: "Date & time", section: "Date & time", keywords: "clock time date hour 24 12 automatic manual ntp sync zone timezone", root: true, target: || AppMsg::Timeset(crate::timeset::Msg::Open(crate::timeset::Page::Main)) },
    Item { name: "Time zone", section: "Date & time", keywords: "zone timezone region city country clock", root: false, target: || AppMsg::Timeset(crate::timeset::Msg::Open(crate::timeset::Page::Zones)) },
    Item { name: "Font and layout", section: "Reading", keywords: "typeface typography text size margins justify hyphenation serif", root: true, target: || AppMsg::Typo(crate::typo::Msg::Open(crate::typo::Page::Main)) },
    Item { name: "Tap zones", section: "Reading", keywords: "touch page turn gestures keys", root: true, target: || crate::readx::msg(crate::readx::Msg::Open(crate::readx::Page::Zones)) },
    Item { name: "Dictionary", section: "Reading", keywords: "lookup words definitions stardict", root: true, target: || crate::readx::msg(crate::readx::Msg::Open(crate::readx::Page::Dict)) },
    Item { name: "Reading statistics", section: "Reading", keywords: "stats time pages speed goals", root: true, target: || crate::readx::msg(crate::readx::Msg::Open(crate::readx::Page::Stats)) },
    Item { name: "Frontlight", section: "Light", keywords: "light brightness warmth backlight lamp", root: true, target: || open(Page::Frontlight) },
    Item { name: "Sound", section: "Sound", keywords: "audio volume mute loud quiet speaker headphones output bluetooth pipewire music", root: false, target: || open(Page::Sound) },
    Item { name: "Bluetooth", section: "Sound", keywords: "bluetooth headphones earbuds speaker pair wireless audio connect", root: false, target: || open(Page::Bluetooth) },
    Item { name: "Play a file", section: "Sound", keywords: "music audiobook player play song track mp3 listen audio", root: false, target: || open(Page::Player) },
    Item { name: "Printers", section: "Wi-Fi & connections", keywords: "printer print cups gutenprint ipp airprint paper driver add find search network remove default", root: false, target: || open(Page::Printers) },
    Item { name: "Wi-Fi", section: "Wi-Fi & connections", keywords: "wifi wireless network internet", root: true, target: || open(Page::Wifi) },
    Item { name: "Airplane mode", section: "Wi-Fi & connections", keywords: "flight offline radio", root: true, target: || AppMsg::Quick(crate::quick::Msg::Airplane) },
    Item { name: "Calibre", section: "Wi-Fi & connections", keywords: "wireless device library sync books", root: true, target: || AppMsg::Cal(crate::cal::Msg::Open(crate::cal::Page::Main)) },
    Item { name: "Orientation", section: "Screen", keywords: "rotate rotation portrait landscape auto turn upside down screen", root: true, target: || open(Page::Rotation) },
    Item { name: "Full refresh every", section: "Screen", keywords: "refresh ghosting flash pages screen", root: true, target: || AppMsg::CycleFull },
    Item { name: "Screen speed", section: "Screen", keywords: "refresh speed quality balanced waveform e-ink fast", root: true, target: || AppMsg::Eink(crate::eink::Msg::CycleBias) },
    Item { name: "Fast mode", section: "Screen", keywords: "refresh fast typing keyboard e-ink black white", root: true, target: || AppMsg::Eink(crate::eink::Msg::ToggleFast) },
    Item { name: "Black/white mode", section: "Screen", keywords: "refresh du black white e-ink", root: true, target: || AppMsg::Eink(crate::eink::Msg::ToggleDu) },
    Item { name: "Direct mode", section: "Screen", keywords: "refresh direct drive fast quick e-ink speed", root: true, target: || AppMsg::Eink(crate::eink::Msg::ToggleDirect) },
    Item { name: "Pictures as dots", section: "Screen", keywords: "refresh covers pictures dots halftone dither fast e-ink grey gray", root: true, target: || AppMsg::Eink(crate::eink::Msg::ToggleDots) },
    Item { name: "Quick greys", section: "Screen", keywords: "refresh grey gray gl16 speed shadows ghosting e-ink", root: true, target: || AppMsg::Eink(crate::eink::Msg::ToggleGreys) },
    Item { name: "Shadow tracking", section: "Screen", keywords: "refresh ghosting shadows flash foresee tusche experimental e-ink", root: true, target: || AppMsg::Eink(crate::eink::Msg::ToggleForesee) },
    Item { name: "Auto clear ghosting", section: "Screen", keywords: "refresh ghosting flash automatic e-ink", root: true, target: || AppMsg::Eink(crate::eink::Msg::ToggleGhost) },
    Item { name: "Boot logo", section: "Sleep & power", keywords: "startup image splash picture", root: true, target: || open(Page::Images(Kind::Logo)) },
    Item { name: "Sleep image", section: "Sleep & power", keywords: "standby screensaver picture cover", root: true, target: || open(Page::Images(Kind::Sleep)) },
    Item { name: "Sleep after", section: "Sleep & power", keywords: "auto sleep idle minutes timeout power screen off", root: true, target: || AppMsg::CycleSleep },
    Item { name: "Power off after", section: "Sleep & power", keywords: "auto power off shutdown sleep hours battery switch off", root: true, target: || AppMsg::Set(SMsg::PowerOffAfter) },
    Item { name: "Default reader", section: "Default apps", keywords: "default app reader books open with koreader program reading", root: true, target: || open(Page::DefaultApp(crate::defaults::Role::Reader)) },
    Item { name: "Web browser", section: "Default apps", keywords: "default app browser links web internet pages open with", root: true, target: || open(Page::DefaultApp(crate::defaults::Role::Browser)) },
    Item { name: "Email", section: "Default apps", keywords: "default app mail e-mail mailto messages open with", root: true, target: || open(Page::DefaultApp(crate::defaults::Role::Email)) },
    Item { name: "Music", section: "Default apps", keywords: "default app music audio sound player songs audiobooks mp3 open with", root: true, target: || open(Page::DefaultApp(crate::defaults::Role::Music)) },
    Item { name: "Storage", section: "Storage", keywords: "sd card microsd eject unmount internal memory space free disk", root: true, target: || open(Page::Storage) },
    Item { name: "USB connection", section: "Wi-Fi & connections", keywords: "usb drive computer cable connect charge only mass storage pc books transfer", root: true, target: || AppMsg::Set(SMsg::Usb(crate::usb::Msg::CycleMode)) },
    Item { name: "Overnight tasks", section: "Sleep & power", keywords: "night wake alarm update check calibre sync scheduled automatic maintenance", root: true, target: || AppMsg::Set(SMsg::Overnight) },
    Item { name: "VPN", section: "Wi-Fi & connections", keywords: "wireguard tunnel private network secure proxy kill switch killswitch block traffic", root: true, target: || open(Page::Vpn) },
    Item { name: "Firewall", section: "Wi-Fi & connections", keywords: "firewall rules ports block allow incoming outgoing ufw nftables security", root: true, target: || open(Page::Firewall) },
    Item { name: "USB accessories", section: "Wi-Fi & connections", keywords: "usb keyboard mouse pedal page turner presenter otg host peripheral power", root: true, target: || AppMsg::Set(SMsg::UsbHost(crate::usbhost::Msg::Toggle)) },
    Item { name: "Keyboard", section: "Device & updates", keywords: "layout usb hardware typing us uk de fr german french english qwerty qwertz azerty", root: true, target: || open(Page::Keyboard) },
    Item { name: "Books folder", section: "Storage", keywords: "default books folder library directory location path where books are kept saved calibre downloads", root: false, target: || open(Page::BooksFolder) },
    Item { name: "Eject SD card", section: "Storage", keywords: "sd microsd unmount remove safely storage", root: false, target: || open(Page::Storage) },
    Item { name: "Status light", section: "Sleep & power", keywords: "led charging indicator storage activity blink off", root: true, target: || open(Page::StatusLight) },
    Item { name: "Device info", section: "Device & updates", keywords: "about model serial memory storage battery version kernel", root: true, target: || open(Page::DeviceInfo) },
    Item { name: "System update", section: "Device & updates", keywords: "upgrade eros release install firmware", root: true, target: || open(Page::Update) },
    Item { name: "SSH over Wi-Fi", section: "Device & updates", keywords: "ssh remote access wireless key login authorized_keys developer", root: false, target: || open(Page::Developer) },
    Item { name: "Developer", section: "Device & updates", keywords: "dev tools logs screen test reboot recovery fel", root: true, target: || open(Page::Developer) },
];

/// Lowercase letters and digits only: "Wi-Fi" and "wifi" compare equal.
fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(|w| w.to_lowercase()).collect()
}

/// How well `term` (normalised) matches one setting; lower is better, `None` no match.
fn score_term(it: &Item, term: &str) -> Option<u32> {
    let name = norm(it.name);
    if name == term {
        return Some(0);
    }
    if words(it.name).iter().any(|w| w.starts_with(term)) {
        return Some(1);
    }
    if name.contains(term) {
        return Some(2);
    }
    if words(it.keywords).iter().any(|w| w.starts_with(term)) || (term.len() > 3 && norm(it.keywords).contains(term)) {
        return Some(3);
    }
    if norm(it.section).starts_with(term) {
        return Some(4);
    }
    None
}

/// Indexes into `TABLE` of the settings matching every word of `query`, best first.
pub fn search(query: &str) -> Vec<usize> {
    let terms: Vec<String> = query.split_whitespace().map(norm).filter(|t| !t.is_empty()).collect();
    if terms.is_empty() {
        return vec![];
    }
    let mut hits: Vec<(u32, usize)> = vec![];
    for (i, it) in TABLE.iter().enumerate() {
        let mut total = 0;
        let mut ok = true;
        for t in &terms {
            match score_term(it, t) {
                Some(sc) => total += sc,
                None => ok = false,
            }
        }
        if ok {
            hits.push((total, i));
        }
    }
    hits.sort();
    hits.into_iter().map(|(_, i)| i).collect()
}

/// The field on the Settings root: tapping it opens the search.
pub fn root_field() -> E {
    let f = text_field::<AppMsg>("", "Search settings").on_tap(open(Page::Search));
    padding((S, MARGIN, S, MARGIN), f.el()).el()
}

pub fn view(app: &mut App) -> E {
    let m = &app.settings.search;
    let (typing, query, kb) = (m.typing, m.query.clone(), m.kb);
    let mut field = text_field(&query, "Search settings").focused(typing).on_tap(s(Msg::Focus));
    if !query.is_empty() {
        field = field.trailing_icon(Icon::Close, s(Msg::Clear));
    }
    let mut list = crate::screens::paged_list(app);
    let hits = search(&query);
    if query.trim().is_empty() {
        list = list.item(note("Type a setting's name, for example wifi, time zone, font or update.", BODY.color(INK_2)));
    } else if hits.is_empty() {
        list = list.item(note("No setting matches.", BODY.color(INK_2)));
    }
    let n = hits.len();
    list = list.items(hits.into_iter().enumerate().map(|(k, i)| {
        let it = &TABLE[i];
        let mut r = list_row(it.name)
            .subtitle(it.section)
            .trailing(Trailing::El(icon(Icon::ChevronRight).size(32).grey(INK_2).el()))
            .on_tap(s(Msg::Go(i)));
        if k + 1 == n {
            r = r.no_divider();
        }
        r.el()
    }));
    let head = column(vec![header("Search").back(AppMsg::Back).el(), padding((S, MARGIN, S, MARGIN), field.el()).el()]);
    let mut body = column(vec![head.el()]).flex(1, list.el());
    if typing && crate::hwkeys::osk(app) {
        body = body.push(keyboard(kb, |k| s(Msg::Key(k))).enter_label("Done").el());
    }
    crate::screens::frame(app, body.el(), None, false)
}

/// Fresh search: empty field, keyboard up.
pub fn on_open(app: &mut App) {
    app.settings.search = Model { query: String::new(), kb: KeyboardState::default(), typing: true };
}

pub fn update(app: &mut App, p: &mut Platform, msg: Msg) -> io::Result<Change> {
    match msg {
        Msg::Key(k) => {
            let m = &mut app.settings.search;
            let before = m.query.clone();
            if m.kb.apply(k, &mut m.query).is_some() {
                m.typing = false;
            }
            if m.query != before {
                app.page = 0;
            }
            Ok(Change::Screen)
        }
        Msg::Focus => {
            app.settings.search.typing = true;
            Ok(Change::Screen)
        }
        Msg::Clear => {
            app.settings.search.query.clear();
            app.page = 0;
            Ok(Change::Screen)
        }
        Msg::Go(i) => {
            let Some(it) = TABLE.get(i) else { return Ok(Change::Content) };
            // Leave the search, then do what the row on the Settings root does.
            app.update(AppMsg::Back);
            app.dispatch(p, (it.target)())?;
            Ok(Change::Screen)
        }
    }
}
