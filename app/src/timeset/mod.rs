//! Date and time: NTP, time zone, 12/24 h, manual set, RTC.
//!
//! Saved in `app.prefs` as `time.auto`, `time.h24`, `time.zone`, `time.last_sync`.
//! The zone is applied to the platform clock as a UTC offset (`Clock::set_utc_offset`),
//! re-evaluated about once a minute for daylight saving. Automatic time asks an NTP
//! server (`rosie_platform::ntp`) on a background thread when Wi-Fi is connected, and
//! every 12 hours; the answer goes to `Clock::set_unix` (eros also writes the RTC there).
//!
//! Seam contract (called from app.rs / settings / main.rs; keep these signatures):
//! `State::new`, `Page`, `Msg`, `view`, `update`, `wants_tick`, `tick`,
//! `settings_rows`, `sim_shots`.
use crate::app::{App, Msg as AppMsg, Screen};
use crate::prefs::Prefs;
use crate::settings::parts::{gap, nav_row, note, section};
use rosie_platform::ntp;
use rosie_platform::sim::SimHandle;
use rosie_platform::tz;
use rosie_platform::{LocalTime, Platform, WifiState};
use rosie_ui::icons::Icon;
use rosie_ui::refresh::Change;
use rosie_ui::theme::*;
use rosie_ui::widget::*;
use std::io;
use std::path::Path;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::{Duration, Instant};

#[cfg(test)]
mod tests;

type E = El<AppMsg>;

const PER_PAGE: usize = 10;
/// Regions per page (the Search row takes one slot).
const REGIONS_PER_PAGE: usize = 8;
/// Results per page beside the keyboard.
const SEARCH_PER_PAGE: usize = 6;
/// Between automatic syncs after a good one.
const SYNC_EVERY: Duration = Duration::from_secs(12 * 3600);
/// Look for Wi-Fi again after finding it down.
const PROBE_EVERY: Duration = Duration::from_secs(30);
/// Try again after a failed sync.
const RETRY_AFTER: Duration = Duration::from_secs(300);
/// Re-evaluate daylight saving.
const ZONE_EVERY: Duration = Duration::from_secs(60);
/// A difference below this many seconds is not worth stepping the clock for.
const MIN_STEP_S: i64 = 1;

type SyncResult = (Result<ntp::Reply, String>, Instant);

/// The date and time being typed on the manual page (local time).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Draft {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
}

impl Draft {
    fn from_local(t: LocalTime) -> Draft {
        Draft { year: t.year, month: t.month, day: t.day, hour: t.hour, minute: t.minute }
    }
    /// Seconds since the epoch of this wall-clock time as if it were UTC.
    fn naive(&self) -> i64 {
        tz::days_from_civil(self.year as i64, self.month as i64, self.day as i64) * 86_400
            + self.hour as i64 * 3600
            + self.minute as i64 * 60
    }
    fn clamp_day(&mut self) {
        self.day = self.day.min(tz::days_in_month(self.year as i64, self.month as i64) as u8).max(1);
    }
}

/// This feature's state, kept in `App`.
pub struct State {
    pub auto: bool,
    pub h24: bool,
    /// IANA name; `None` keeps whatever offset the platform has.
    pub zone: Option<String>,
    /// Unix time of the last good sync.
    pub last_ok: Option<i64>,
    /// What went wrong the last time, if it did.
    pub last_err: Option<String>,
    pub syncing: bool,
    /// The UTC offset in use, as of the last `apply_zone`.
    pub offset: i32,
    pub draft: Draft,
    /// The zone search: text and keyboard.
    pub query: String,
    pub kb: KeyboardState,
    /// Servers as "host:port"; empty: no automatic sync (the sim).
    pub servers: Vec<String>,
    /// Where the zone rules come from (`None`: the bundled table only).
    pub zoneinfo: Option<std::path::PathBuf>,
    rx: Option<Receiver<SyncResult>>,
    next_probe: Instant,
    next_zone: Instant,
}

impl State {
    pub fn new(p: &Platform, prefs: &Prefs) -> State {
        let now = Instant::now();
        let servers = if p.name == "sim" { vec![] } else { ntp::DEFAULT_SERVERS.iter().map(|s| s.to_string()).collect() };
        State {
            auto: prefs.bool("time.auto", true),
            h24: prefs.bool("time.h24", true),
            zone: prefs.str("time.zone").filter(|z| tz::rule_of(z).is_some()).map(str::to_string),
            last_ok: prefs.get("time.last_sync"),
            last_err: None,
            syncing: false,
            offset: p.clock.utc_offset(),
            draft: Draft::from_local(p.clock.local()),
            query: String::new(),
            kb: KeyboardState::default(),
            servers,
            zoneinfo: tz::system_dir().map(Path::to_path_buf),
            rx: None,
            next_probe: now,
            next_zone: now,
        }
    }

    fn offset_for(&self, zone: &str, unix: i64) -> Option<i32> {
        tz::offset_at(zone, unix, self.zoneinfo.as_deref())
    }
}

/// Full screens of this feature (`Screen::Timeset(Page)`).
#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    Main,
    /// The regions.
    Zones,
    /// The zones of one region.
    Region(String),
    /// Search all zones by name, with the keyboard.
    Search,
    Manual,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Year,
    Month,
    Day,
    Hour,
    Minute,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Open(Page),
    ToggleAuto,
    Toggle24,
    SyncNow,
    /// Choose this zone and go back to the main page.
    Pick(String),
    /// A key of the search keyboard.
    Key(KeyPress),
    Step(Field, i32),
    /// Set the clock to the draft.
    SetManual,
}

fn m(msg: Msg) -> AppMsg {
    AppMsg::Timeset(msg)
}

// ---------------------------------------------------------------- formatting

/// "9:41" or "9:41 PM": the one clock formatter (`rosie_platform::fmt_clock`); every
/// place that shows a time of day goes through it with `State::h24`.
pub fn format_clock(hour: u8, minute: u8, h24: bool) -> String {
    rosie_platform::fmt_clock(hour, minute, h24)
}

/// The status bar clock.
pub fn clock_text(s: &State, p: &Platform) -> String {
    let t = p.clock.local();
    format_clock(t.hour, t.minute, s.h24)
}

const WEEKDAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
const MONTHS: [&str; 12] =
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

fn date_text(t: &LocalTime) -> String {
    format!("{}, {} {} {}", WEEKDAYS[t.weekday as usize % 7], t.day, MONTHS[(t.month as usize).clamp(1, 12) - 1], t.year)
}

fn stamp(t: &LocalTime, h24: bool) -> String {
    format!("{}-{:02}-{:02} {}", t.year, t.month, t.day, format_clock(t.hour, t.minute, h24))
}

/// "Berlin \u{b7} UTC+01:00": the zone's city and the offset in use.
fn zone_label(s: &State) -> String {
    let off = tz::offset_text(s.offset);
    match &s.zone {
        Some(z) => {
            let city = tz::city_name(z);
            format!("{} \u{b7} {off}", city.rsplit('/').next().unwrap_or(&city))
        }
        None => off,
    }
}

fn local_time(app: &App) -> LocalTime {
    LocalTime::from_unix(app.now, app.timeset.offset)
}

// ---------------------------------------------------------------- views

pub fn view(app: &mut App, page: Page) -> E {
    match page {
        Page::Main => main_view(app),
        Page::Zones => zones_view(app),
        Page::Region(r) => region_view(app, &r),
        Page::Search => search_view(app),
        Page::Manual => manual_view(app),
    }
}

fn main_view(app: &mut App) -> E {
    let s = &app.timeset;
    let t = local_time(app);
    let mut col = column(vec![header("Date & time").back(AppMsg::Back).el(), gap(S as u32)]);
    col = col.push(
        padding(
            (S, MARGIN, M, MARGIN),
            column(vec![
                label(format_clock(t.hour, t.minute, s.h24), DISPLAY).el(),
                label(date_text(&t), BODY.color(INK_2)).el(),
            ])
            .gap(XS)
            .el(),
        )
        .el(),
    );
    col = col.push(list_row("Automatic time").trailing(Trailing::Toggle(s.auto)).on_tap(m(Msg::ToggleAuto)).el());
    if s.auto {
        let line = if s.syncing {
            "Syncing\u{2026}".to_string()
        } else if let Some(e) = &s.last_err {
            format!("Last sync failed: {e}")
        } else if let Some(u) = s.last_ok {
            format!("Last synced {}", stamp(&LocalTime::from_unix(u, app.timeset.offset), s.h24))
        } else if s.servers.is_empty() {
            "No time server on this device.".to_string()
        } else {
            "Waits for Wi-Fi, then syncs every 12 hours.".to_string()
        };
        col = col.push(note(line, BODY.color(INK_2)));
        if !s.servers.is_empty() {
            col = col.push(padding((S, MARGIN, M, MARGIN), secondary("Sync now", m(Msg::SyncNow)).icon(Icon::Refresh).el()).el());
        }
    }
    col = col.push(nav_row("Time zone", Some(zone_label(&app.timeset)), m(Msg::Open(Page::Zones)), false));
    col = col.push(list_row("24-hour clock").trailing(Trailing::Toggle(app.timeset.h24)).on_tap(m(Msg::Toggle24)).el());
    let manual = if app.timeset.auto {
        list_row("Set date and time")
            .title_style(BODY.color(INK_3))
            .subtitle("Turn off automatic time first")
            .no_divider()
            .el()
    } else {
        nav_row("Set date and time", None, m(Msg::Open(Page::Manual)), true)
    };
    col = col.push(manual);
    crate::screens::frame(app, col.el(), None, false)
}

/// A paged list body with a pager row at the foot.
fn paged(app: &mut App, title: &str, intro: Option<String>, rows: Vec<E>, pages: usize) -> E {
    app.pages = pages;
    app.page = app.page.min(pages - 1);
    let mut col = column(vec![header(title).back(AppMsg::Back).el()]);
    if let Some(i) = intro {
        col = col.push(note(i, BODY.color(INK_2)));
    }
    for r in rows {
        col = col.push(r);
    }
    let mut body = column(vec![]).flex(1, col.el());
    if pages > 1 {
        body = body.push(padding((0, MARGIN, S, MARGIN), pager(app.page, pages, AppMsg::PagePrev, AppMsg::PageNext).el()).el());
    }
    crate::screens::frame(app, body.el(), None, false)
}

/// Zone rows of a list: city, offset now, a check on the chosen one.
fn zone_rows(app: &App, zones: &[&'static str], start: usize, with_region: bool) -> Vec<E> {
    let now = app.now;
    let chosen = app.timeset.zone.as_deref();
    zones
        .iter()
        .enumerate()
        .map(|(i, z)| {
            let off = app.timeset.offset_for(z, now).map(tz::offset_text).unwrap_or_default();
            let mut trail: Vec<E> = vec![label(off, BODY.color(INK_2)).lines(1).el()];
            if chosen == Some(*z) {
                trail.push(icon(Icon::Check).size(32).grey(INK).el());
            }
            let mut r = list_row(tz::city_name(z)).trailing(Trailing::El(row(trail).gap(S).el())).on_tap(m(Msg::Pick(z.to_string())));
            if with_region {
                r = r.subtitle(tz::region_of(z).replace("Other", "UTC"));
            }
            if start + i + 1 == start + zones.len() {
                r = r.no_divider();
            }
            r.el()
        })
        .collect()
}

fn zones_view(app: &mut App) -> E {
    let regions = tz::regions();
    let (range, pages) = page_range(regions.len(), REGIONS_PER_PAGE, app.page);
    let mut rows: Vec<E> = vec![nav_row("Search cities", Some("by name".into()), m(Msg::Open(Page::Search)), false)];
    rows.extend(regions[range.clone()].iter().enumerate().map(|(i, r)| {
        let name = if *r == "Other" { "UTC" } else { r };
        nav_row(name, None, m(Msg::Open(Page::Region(r.to_string()))), range.start + i + 1 == regions.len())
    }));
    let intro = format!("Now: {}. Choose a region, then a city.", zone_label(&app.timeset));
    paged(app, "Time zone", Some(intro), rows, pages)
}

fn region_view(app: &mut App, region: &str) -> E {
    let zones = tz::in_region(region);
    let (range, pages) = page_range(zones.len(), PER_PAGE, app.page);
    let rows = zone_rows(app, &zones[range.clone()], range.start, false);
    let title = if region == "Other" { "UTC".to_string() } else { region.to_string() };
    let intro = format!("Now: {}.", zone_label(&app.timeset));
    paged(app, &title, Some(intro), rows, pages)
}

/// The zones whose name contains every word of `query` (case-insensitive; "_" and "/" count as
/// spaces, so "new york" and "america ny" both work).
pub fn search_zones(query: &str) -> Vec<&'static str> {
    let words: Vec<String> = query.to_lowercase().replace(['_', '/'], " ").split_whitespace().map(str::to_string).collect();
    if words.is_empty() {
        return vec![];
    }
    tz::zones()
        .iter()
        .map(|(n, _)| *n)
        .filter(|n| {
            let hay = n.to_lowercase().replace(['_', '/'], " ");
            words.iter().all(|w| hay.contains(w.as_str()))
        })
        .collect()
}

fn search_view(app: &mut App) -> E {
    let hits = search_zones(&app.timeset.query);
    let (range, pages) = page_range(hits.len(), SEARCH_PER_PAGE, app.page);
    app.pages = pages;
    app.page = app.page.min(pages - 1);
    let mut col = column(vec![
        header("Search cities").back(AppMsg::Back).el(),
        padding((S, MARGIN, S, MARGIN), text_field(&app.timeset.query, "City, region or zone").focused(true).el()).el(),
    ]);
    if app.timeset.query.trim().is_empty() {
        col = col.push(note("Type part of a name, for example \"new y\" or \"tokyo\".", BODY.color(INK_2)));
    } else if hits.is_empty() {
        col = col.push(note("No zone matches.", BODY.color(INK_2)));
    }
    for r in zone_rows(app, &hits[range.clone()], range.start, true) {
        col = col.push(r);
    }
    let mut body = column(vec![]).flex(1, col.el());
    if pages > 1 {
        body = body.push(padding((0, MARGIN, S, MARGIN), pager(app.page, pages, AppMsg::PagePrev, AppMsg::PageNext).el()).el());
    }
    body = body.push(keyboard(app.timeset.kb, |k| m(Msg::Key(k))).enter_label("Done").el());
    crate::screens::frame(app, body.el(), None, false)
}

fn stepper(name: &str, value: String, field: Field, big: Option<i32>) -> E {
    let step = |label_: &str, icon_: Option<Icon>, d: i32| -> E {
        let mut b = secondary(label_.to_string(), m(Msg::Step(field, d)));
        if let Some(i) = icon_ {
            b = b.icon(i);
        }
        b.el()
    };
    let mut r = row(vec![sized(Some(120), None, label(name, BODY).el()).el()]).gap(S).cross(Cross::Center).spacer();
    if let Some(b) = big {
        r = r.push(step(&format!("\u{2212}{b}"), None, -b));
    }
    r = r.push(step("", Some(Icon::Minus), -1));
    r = r.push(sized(Some(130), None, label(value, HEADLINE).center().el()).el());
    r = r.push(step("", Some(Icon::Plus), 1));
    if let Some(b) = big {
        r = r.push(step(&format!("+{b}"), None, b));
    }
    padding((S, MARGIN, S, MARGIN), r.el()).el()
}

fn manual_hour_text(app: &App) -> String {
    let d = app.timeset.draft;
    if app.timeset.h24 { format!("{:02}", d.hour) } else { format_clock(d.hour, 0, false).replace(":00", "") }
}

fn manual_view(app: &mut App) -> E {
    let d = app.timeset.draft;
    let hour = manual_hour_text(app);
    let col = column(vec![
        header("Set date and time").back(AppMsg::Back).el(),
        note(format!("Local time ({}).", zone_label(&app.timeset)), BODY.color(INK_2)),
        stepper("Year", d.year.to_string(), Field::Year, None),
        stepper("Month", MONTHS[d.month as usize - 1][..3].to_string(), Field::Month, None),
        stepper("Day", d.day.to_string(), Field::Day, None),
        stepper("Hour", hour, Field::Hour, None),
        stepper("Minute", format!("{:02}", d.minute), Field::Minute, Some(10)),
        gap(L as u32),
        padding((0, MARGIN, 0, MARGIN), primary("Set", m(Msg::SetManual)).el()).el(),
    ]);
    crate::screens::frame(app, col.el(), None, false)
}

// ---------------------------------------------------------------- update

pub fn update(app: &mut App, p: &mut Platform, msg: Msg) -> io::Result<Change> {
    match msg {
        Msg::Open(pg) => {
            if pg == Page::Manual {
                app.timeset.draft = Draft::from_local(p.clock.local());
            }
            if pg == Page::Search {
                app.timeset.query.clear();
                app.timeset.kb = KeyboardState::default();
            }
            app.push(Screen::Timeset(pg));
            Ok(Change::Screen)
        }
        Msg::ToggleAuto => {
            let on = !app.timeset.auto;
            app.timeset.auto = on;
            app.prefs.set("time.auto", if on { 1 } else { 0 });
            app.timeset.next_probe = Instant::now();
            app.timeset.last_err = None;
            Ok(Change::Content)
        }
        Msg::Toggle24 => {
            let on = !app.timeset.h24;
            app.timeset.h24 = on;
            app.prefs.set("time.h24", if on { 1 } else { 0 });
            let _ = p.clock.set_hour24(on);
            // The status bar text is made on every redraw.
            Ok(Change::Content)
        }
        Msg::SyncNow => {
            app.timeset.last_err = None;
            if !start_sync(app, p) && app.timeset.last_err.is_none() {
                app.timeset.last_err = Some("Wi-Fi is not connected".into());
            }
            Ok(Change::Content)
        }
        Msg::Pick(z) => {
            app.prefs.set("time.zone", &z);
            app.timeset.zone = Some(z);
            apply_zone(app, p);
            save_system_zone(app);
            // Back out of the region / city / search lists to where the picker was opened.
            while matches!(app.screen, Screen::Timeset(Page::Zones | Page::Region(_) | Page::Search)) {
                app.update(AppMsg::Back);
            }
            Ok(Change::Screen)
        }
        Msg::Key(k) => {
            let s = &mut app.timeset;
            let before = s.query.clone();
            // Enter ("Done") and Hide keep the results as they are.
            let _ = s.kb.apply(k, &mut s.query);
            if s.query != before {
                app.page = 0;
            }
            Ok(Change::Content)
        }
        Msg::Step(f, d) => {
            let dr = &mut app.timeset.draft;
            let wrap = |v: i32, lo: i32, hi: i32| (v - lo + d).rem_euclid(hi - lo + 1) + lo;
            match f {
                Field::Year => dr.year = (dr.year + d).clamp(2020, 2099),
                Field::Month => dr.month = wrap(dr.month as i32, 1, 12) as u8,
                Field::Day => {
                    let n = tz::days_in_month(dr.year as i64, dr.month as i64) as i32;
                    dr.day = wrap(dr.day as i32, 1, n) as u8;
                }
                Field::Hour => dr.hour = wrap(dr.hour as i32, 0, 23) as u8,
                Field::Minute => dr.minute = wrap(dr.minute as i32, 0, 59) as u8,
            }
            dr.clamp_day();
            Ok(Change::Content)
        }
        Msg::SetManual => {
            let naive = app.timeset.draft.naive();
            // The zone's offset at that moment (look it up with the current one first,
            // then again with the result, so a change of rule near the time is right).
            let mut unix = naive - p.clock.utc_offset() as i64;
            if let Some(z) = app.timeset.zone.clone() {
                if let Some(o) = app.timeset.offset_for(&z, unix) {
                    unix = naive - o as i64;
                    if let Some(o2) = app.timeset.offset_for(&z, unix) {
                        unix = naive - o2 as i64;
                    }
                }
            }
            match p.clock.set_unix(unix) {
                Ok(()) => {
                    apply_zone(app, p);
                    app.update(AppMsg::Back);
                    Ok(Change::Screen)
                }
                Err(e) => {
                    eprintln!("rosie: set clock: {e}");
                    app.timeset.last_err = Some(format!("could not set the clock ({e})"));
                    app.update(AppMsg::Back);
                    Ok(Change::Screen)
                }
            }
        }
    }
}


// ---------------------------------------------------------------- start-up, system zone

/// Once before the first redraw: the saved zone's offset for now (daylight saving may have
/// changed since the offset was saved), the 12/24 h choice for apps, and the zone files.
pub fn start(app: &mut App, p: &mut Platform) {
    apply_zone(app, p);
    let _ = p.clock.set_hour24(app.timeset.h24);
    save_system_zone(app);
}

/// Where the system-wide zone is kept: next to Rosie's data folder (eros: `/mnt/ext1/eros/`).
pub fn system_dir(app: &App) -> Option<std::path::PathBuf> {
    app.data_dir.parent().map(Path::to_path_buf)
}

/// Write `timezone` (IANA name) and `localtime` (the POSIX TZ rule, one line) in
/// [`system_dir`]; eros's `rc.sys` reads `localtime` at boot (docs/streams/eros-time-interface.md).
fn save_system_zone(app: &App) {
    let (Some(dir), Some(z)) = (system_dir(app), app.timeset.zone.as_deref()) else { return };
    let Some(rule) = tz::rule_of(z) else { return };
    let w = |name: &str, text: String| -> io::Result<()> {
        std::fs::create_dir_all(&dir)?;
        let tmp = dir.join(format!(".{name}.tmp"));
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, dir.join(name))
    };
    if let Err(e) = w("timezone", format!("{z}\n")).and_then(|_| w("localtime", format!("{rule}\n"))) {
        eprintln!("rosie: system zone: {e}");
    }
}

// ---------------------------------------------------------------- background work

/// Put the zone's UTC offset for now on the platform clock when it differs.
/// `true` when it changed.
fn apply_zone(app: &mut App, p: &mut Platform) -> bool {
    let s = &mut app.timeset;
    let cur = p.clock.utc_offset();
    s.offset = cur;
    let Some(z) = s.zone.clone() else { return false };
    let Some(off) = s.offset_for(&z, p.clock.unix()) else { return false };
    if off == cur {
        return false;
    }
    match p.clock.set_utc_offset(off) {
        Ok(()) => {
            s.offset = off;
            true
        }
        Err(e) => {
            eprintln!("rosie: utc offset: {e}");
            false
        }
    }
}

fn wifi_connected(p: &mut Platform) -> bool {
    p.wifi.as_mut().and_then(|w| w.status().ok()).is_some_and(|st| st.state == WifiState::Connected)
}

/// Ask a server on a thread. `false`: not started (busy, no servers, no Wi-Fi).
fn start_sync(app: &mut App, p: &mut Platform) -> bool {
    let s = &mut app.timeset;
    if s.rx.is_some() || s.servers.is_empty() || !wifi_connected(p) {
        return false;
    }
    let servers = s.servers.clone();
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let refs: Vec<&str> = servers.iter().map(String::as_str).collect();
        let r = ntp::sync(&refs, Duration::from_secs(4)).map_err(|e| e.to_string());
        let _ = tx.send((r, Instant::now()));
    });
    s.rx = Some(rx);
    s.syncing = true;
    s.next_probe = Instant::now() + RETRY_AFTER;
    true
}

/// A sync finished: set the clock.
fn finish_sync(app: &mut App, p: &mut Platform, r: SyncResult) {
    let s = &mut app.timeset;
    s.syncing = false;
    match r.0 {
        Ok(reply) => {
            let unix = reply.unix + r.1.elapsed().as_secs() as i64;
            let r = if (unix - p.clock.unix()).abs() >= MIN_STEP_S { p.clock.set_unix(unix) } else { Ok(()) };
            match r {
                Ok(()) => {
                    s.last_err = None;
                    s.last_ok = Some(unix);
                    s.next_probe = Instant::now() + SYNC_EVERY;
                    app.prefs.set("time.last_sync", unix);
                    apply_zone(app, p);
                }
                Err(e) => s.last_err = Some(format!("could not set the clock ({e})")),
            }
        }
        Err(e) => s.last_err = Some(e),
    }
}

/// True while this feature needs `tick` (a sync running, a Wi-Fi check or the daylight
/// saving check due): never more than every 30 s when idle.
pub fn wants_tick(app: &App) -> bool {
    let s = &app.timeset;
    let now = Instant::now();
    s.rx.is_some() || now >= s.next_zone || (s.auto && !s.servers.is_empty() && now >= s.next_probe)
}

/// Called about once a second while `wants_tick`, and after each input batch.
/// `Some(change)`: redraw.
pub fn tick(app: &mut App, p: &mut Platform) -> io::Result<Option<Change>> {
    let now = Instant::now();
    let mut changed = false;
    let got = match app.timeset.rx.as_ref().map(|rx| rx.try_recv()) {
        Some(Ok(r)) => Some(r),
        Some(Err(TryRecvError::Disconnected)) => Some((Err("the sync stopped".to_string()), now)),
        _ => None,
    };
    if let Some(r) = got {
        app.timeset.rx = None;
        finish_sync(app, p, r);
        changed = true;
    }
    if now >= app.timeset.next_zone {
        app.timeset.next_zone = now + ZONE_EVERY;
        changed |= apply_zone(app, p);
    }
    let s = &app.timeset;
    if s.auto && s.rx.is_none() && !s.servers.is_empty() && now >= s.next_probe {
        if start_sync(app, p) {
            changed = true;
        } else {
            app.timeset.next_probe = now + PROBE_EVERY;
        }
    }
    // Do not redraw over a book.
    let quiet = matches!(app.screen, Screen::Reader(_) | Screen::Contents(_));
    Ok((changed && !quiet).then_some(Change::Content))
}

/// Rows this feature adds to the Settings tab (a section title and nav rows).
pub fn settings_rows(app: &App) -> Vec<E> {
    let s = &app.timeset;
    let t = local_time(app);
    vec![
        section("Clock"),
        nav_row(
            "Date & time",
            Some(format!("{} \u{b7} {}", if s.auto { "Automatic" } else { "Manual" }, format_clock(t.hour, t.minute, s.h24))),
            m(Msg::Open(Page::Main)),
            true,
        ),
    ]
}

/// PNGs of this feature's screens for `rosie --sim`.
pub fn sim_shots(app: &mut App, p: &mut Platform, state: &SimHandle, out: &Path) -> io::Result<()> {
    let keep = (app.timeset.auto, app.timeset.zone.clone(), app.timeset.last_ok, app.timeset.draft, app.timeset.servers.clone());
    app.timeset.zone = Some("Europe/Berlin".into());
    app.timeset.last_ok = Some(rosie_platform::sim::SIM_UNIX - 3 * 3600);
    app.timeset.servers = vec!["unused:123".into()];
    app.timeset.auto = true;
    apply_zone(app, p);
    app.screen = Screen::Root(crate::app::Tab::Settings);
    app.page = 0;
    app.redraw(p, Change::Screen)?;
    let path = out.join("time-settings.png");
    state.borrow().save_png(&path)?;
    println!("{}", path.display());
    let mut shot = |app: &mut App, pg: Page, name: &str| -> io::Result<()> {
        app.show(Screen::Timeset(pg));
        app.redraw(p, Change::Screen)?;
        let path = out.join(format!("time-{name}.png"));
        state.borrow().save_png(&path)?;
        println!("{}", path.display());
        Ok(())
    };
    shot(app, Page::Main, "main")?;
    shot(app, Page::Zones, "regions")?;
    shot(app, Page::Region("America".into()), "cities")?;
    app.page = 1;
    shot(app, Page::Region("America".into()), "cities-2")?;
    app.page = 0;
    app.timeset.query = "ber".into();
    shot(app, Page::Search, "search")?;
    app.timeset.query.clear();
    app.timeset.h24 = false;
    shot(app, Page::Main, "main-12h")?;
    app.timeset.h24 = true;
    app.timeset.auto = false;
    app.timeset.draft = Draft::from_local(LocalTime::from_unix(rosie_platform::sim::SIM_UNIX, app.timeset.offset));
    shot(app, Page::Manual, "manual")?;
    (app.timeset.auto, app.timeset.zone, app.timeset.last_ok, app.timeset.draft, app.timeset.servers) = keep;
    p.clock.set_utc_offset(0)?;
    app.timeset.offset = 0;
    Ok(())
}
