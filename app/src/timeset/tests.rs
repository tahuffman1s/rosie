//! Date and time on the simulated device.
use super::*;
use crate::app::{Msg as AppMsg, Tab};
use rosie_platform::sim::{self, SIM_UNIX};
use std::net::UdpSocket;

struct Rig {
    p: Platform,
    app: App,
    _dir: tempfile::TempDir,
}

impl Rig {
    fn new() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let (p, _st) = sim::headless_in(dir.path());
        let mut app = App::new(&p, true);
        app.screen = Screen::Root(Tab::Settings);
        let mut r = Rig { p, app, _dir: dir };
        r.app.redraw(&mut r.p, Change::Screen).unwrap();
        r
    }
    fn send(&mut self, msg: Msg) {
        self.app.dispatch(&mut self.p, AppMsg::Timeset(msg)).unwrap();
    }
}

/// A fake NTP server answering once with the real time plus `skew_s`.
fn fake_ntp(skew_s: i64) -> (String, std::thread::JoinHandle<()>) {
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = sock.local_addr().unwrap().to_string();
    let h = std::thread::spawn(move || {
        let mut buf = [0u8; 128];
        let (_, from) = sock.recv_from(&mut buf).unwrap();
        let mut r = [0u8; 48];
        r[0] = (4 << 3) | 4;
        r[1] = 1;
        r[24..32].copy_from_slice(&buf[40..48]);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
        let ntp = (((now.as_secs() as i64 + skew_s) as u64 + 2_208_988_800) << 32) | ((now.subsec_nanos() as u64) << 32) / 1_000_000_000;
        r[32..40].copy_from_slice(&ntp.to_be_bytes());
        r[40..48].copy_from_slice(&ntp.to_be_bytes());
        sock.send_to(&r, from).unwrap();
    });
    (addr, h)
}

#[test]
fn clock_text_12_and_24_hours() {
    assert_eq!(format_clock(0, 5, true), "0:05");
    assert_eq!(format_clock(0, 5, false), "12:05 AM");
    assert_eq!(format_clock(9, 41, false), "9:41 AM");
    assert_eq!(format_clock(12, 0, false), "12:00 PM");
    assert_eq!(format_clock(21, 41, false), "9:41 PM");
    let mut r = Rig::new();
    assert_eq!(r.app.time(), "9:41");
    r.send(Msg::Toggle24);
    assert_eq!(r.app.time(), "9:41 AM");
    assert!(!r.app.prefs.bool("time.h24", true));
    r.send(Msg::Toggle24);
    assert_eq!(r.app.time(), "9:41");
}

#[test]
fn picking_a_zone_sets_the_offset_and_dst_follows_the_date() {
    let mut r = Rig::new();
    r.send(Msg::Open(Page::Zones));
    r.send(Msg::Open(Page::Region("Europe".into())));
    r.send(Msg::Pick("Europe/Berlin".into()));
    assert_eq!(r.app.screen, Screen::Root(Tab::Settings));
    // 2026-12-08: winter time.
    assert_eq!(r.p.clock.utc_offset(), 3600);
    assert_eq!(r.app.time(), "10:41");
    assert_eq!(r.app.prefs.str("time.zone"), Some("Europe/Berlin"));
    // A summer date: the next tick moves the offset.
    r.p.clock.set_unix(SIM_UNIX + 200 * 86_400).unwrap();
    r.app.timeset.next_zone = Instant::now();
    assert!(wants_tick(&r.app));
    assert!(tick(&mut r.app, &mut r.p).unwrap().is_some());
    assert_eq!(r.p.clock.utc_offset(), 7200);
    // And nothing to do a second later.
    assert!(!wants_tick(&r.app));
    r.send(Msg::Pick("Asia/Kolkata".into()));
    assert_eq!(r.p.clock.utc_offset(), 19_800);
}

#[test]
fn settings_row_opens_the_page_and_manual_is_disabled_while_automatic() {
    let mut r = Rig::new();
    r.send(Msg::Open(Page::Main));
    assert_eq!(r.app.screen, Screen::Timeset(Page::Main));
    assert!(r.app.timeset.auto);
    // The manual row has no tap target while automatic.
    let hits = |r: &Rig| {
        let mut found = false;
        for y in (0..1200).step_by(4) {
            for x in (0..825).step_by(8) {
                found |= r.app.hit(x, y).is_some_and(|(m, _)| m == AppMsg::Timeset(Msg::Open(Page::Manual)));
            }
        }
        found
    };
    assert!(!hits(&r));
    r.send(Msg::ToggleAuto);
    assert!(!r.app.timeset.auto && !r.app.prefs.bool("time.auto", true));
    assert!(hits(&r));
}

#[test]
fn manual_set_reaches_the_clock_in_the_zone() {
    let mut r = Rig::new();
    r.send(Msg::ToggleAuto);
    r.send(Msg::Pick("America/New_York".into()));
    assert_eq!(r.p.clock.utc_offset(), -18_000);
    r.send(Msg::Open(Page::Manual));
    // The draft starts at the local time now: 2026-12-08 04:41.
    assert_eq!(r.app.timeset.draft, Draft { year: 2026, month: 12, day: 8, hour: 4, minute: 41 });
    r.send(Msg::Step(Field::Month, 1)); // wraps to January
    assert_eq!(r.app.timeset.draft.month, 1);
    r.send(Msg::Step(Field::Month, -1));
    for _ in 0..24 {
        r.send(Msg::Step(Field::Day, 1)); // 8 + 24 wraps in a 31-day month
    }
    assert_eq!(r.app.timeset.draft.day, 1);
    r.send(Msg::Step(Field::Hour, 1));
    r.send(Msg::Step(Field::Minute, 10));
    r.send(Msg::Step(Field::Year, 1));
    r.send(Msg::SetManual);
    // 2027-12-01 05:51 EST = 10:51 UTC.
    let want = tz::days_from_civil(2027, 12, 1) * 86_400 + 10 * 3600 + 51 * 60;
    assert_eq!(r.p.clock.unix(), want);
    assert_eq!(r.app.screen, Screen::Root(Tab::Settings));
    assert_eq!(r.app.time(), "5:51");
}

#[test]
fn day_follows_the_month_length() {
    let mut r = Rig::new();
    r.send(Msg::Open(Page::Manual));
    r.app.timeset.draft = Draft { year: 2027, month: 1, day: 31, hour: 0, minute: 0 };
    r.send(Msg::Step(Field::Month, 1));
    assert_eq!(r.app.timeset.draft.day, 28);
}

#[test]
fn automatic_sync_sets_the_clock_from_a_server_when_connected() {
    let mut r = Rig::new();
    let (addr, h) = fake_ntp(0);
    r.app.timeset.servers = vec![addr];
    r.app.timeset.next_probe = Instant::now();
    assert!(wants_tick(&r.app));
    tick(&mut r.app, &mut r.p).unwrap();
    assert!(r.app.timeset.syncing);
    let t0 = Instant::now();
    while r.app.timeset.rx.is_some() && t0.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(20));
        tick(&mut r.app, &mut r.p).unwrap();
    }
    h.join().unwrap();
    assert_eq!(r.app.timeset.last_err, None);
    let real = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    assert!((r.p.clock.unix() - real).abs() <= 2, "{} vs {real}", r.p.clock.unix());
    assert_eq!(r.app.timeset.last_ok, Some(r.p.clock.unix()));
    assert!(r.app.prefs.get::<i64>("time.last_sync").is_some());
    // The next one is 12 hours away.
    assert!(!wants_tick(&r.app) || Instant::now() >= r.app.timeset.next_zone);
}

#[test]
fn no_sync_without_wifi_or_when_manual() {
    let mut r = Rig::new();
    let (addr, _h) = fake_ntp(0);
    r.app.timeset.servers = vec![addr];
    r.p.wifi.as_mut().unwrap().disconnect().unwrap();
    r.app.timeset.next_probe = Instant::now();
    tick(&mut r.app, &mut r.p).unwrap();
    assert!(r.app.timeset.rx.is_none());
    assert!(r.app.timeset.next_probe > Instant::now());
    r.send(Msg::SyncNow);
    assert!(r.app.timeset.last_err.is_some());
    // Manual mode never starts one.
    r.send(Msg::ToggleAuto);
    r.app.timeset.next_probe = Instant::now();
    r.app.timeset.next_zone = Instant::now() + Duration::from_secs(60);
    assert!(wants_tick(&r.app) == (r.app.timeset.auto));
}

#[test]
fn a_failed_sync_shows_the_reason_and_keeps_the_clock() {
    let mut r = Rig::new();
    let dead = UdpSocket::bind("127.0.0.1:0").unwrap();
    r.app.timeset.servers = vec![dead.local_addr().unwrap().to_string()];
    r.app.timeset.next_probe = Instant::now();
    tick(&mut r.app, &mut r.p).unwrap();
    let t0 = Instant::now();
    while r.app.timeset.rx.is_some() && t0.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(50));
        tick(&mut r.app, &mut r.p).unwrap();
    }
    assert!(r.app.timeset.last_err.is_some());
    assert_eq!(r.p.clock.unix(), SIM_UNIX);
    assert!(r.app.timeset.next_probe > Instant::now() + Duration::from_secs(200));
}

fn keys(r: &mut Rig, text: &str) {
    for c in text.chars() {
        r.send(Msg::Key(if c == ' ' { KeyPress::Space } else { KeyPress::Char(c) }));
    }
}

#[test]
fn twelve_hour_edge_cases() {
    assert_eq!(format_clock(0, 0, false), "12:00 AM");
    assert_eq!(format_clock(0, 59, false), "12:59 AM");
    assert_eq!(format_clock(11, 59, false), "11:59 AM");
    assert_eq!(format_clock(12, 0, false), "12:00 PM");
    assert_eq!(format_clock(12, 30, false), "12:30 PM");
    assert_eq!(format_clock(13, 5, false), "1:05 PM");
    assert_eq!(format_clock(23, 59, false), "11:59 PM");
    assert_eq!(format_clock(23, 59, true), "23:59");
}

#[test]
fn every_place_follows_the_choice_status_bar_settings_row_apps_and_manual() {
    let mut r = Rig::new();
    r.send(Msg::Toggle24);
    // The status bar widget gets the AM/PM text; the platform clock (apps) agrees.
    assert_eq!(r.app.time(), "9:41 AM");
    assert_eq!(r.p.clock.time_text(), "9:41 AM");
    assert!(!r.p.clock.hour24());
    let sub = |r: &Rig| {
        assert!(row_value(&r.app).ends_with("9:41 AM"), "{}", row_value(&r.app));
        r.app.timeset.h24
    };
    assert!(!sub(&r));
    r.p.clock.set_unix(SIM_UNIX + 6 * 3600).unwrap(); // 15:41 UTC
    r.app.redraw(&mut r.p, Change::Content).unwrap();
    assert_eq!(r.app.time(), "3:41 PM");
    r.send(Msg::Open(Page::Manual));
    r.app.timeset.draft.hour = 0;
    assert_eq!(manual_hour_text(&r.app), "12 AM");
    r.app.timeset.draft.hour = 12;
    assert_eq!(manual_hour_text(&r.app), "12 PM");
}

#[test]
fn zone_picker_region_then_city_with_paging() {
    let mut r = Rig::new();
    r.send(Msg::Open(Page::Zones));
    assert_eq!(r.app.screen, Screen::Timeset(Page::Zones));
    r.send(Msg::Open(Page::Region("America".into())));
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    // America has far more than one page of cities.
    assert!(r.app.pages > 1);
    assert_eq!(r.app.page, 0);
    r.app.dispatch(&mut r.p, AppMsg::PageNext).unwrap();
    assert_eq!(r.app.page, 1);
    r.app.dispatch(&mut r.p, AppMsg::PagePrev).unwrap();
    assert_eq!(r.app.page, 0);
    r.send(Msg::Pick("America/Chicago".into()));
    assert_eq!(r.app.screen, Screen::Root(Tab::Settings));
    assert_eq!(r.app.timeset.zone.as_deref(), Some("America/Chicago"));
    assert_eq!(r.p.clock.utc_offset(), -21_600);
}

fn first(q: &str) -> &'static str {
    search_zones(q).first().copied().unwrap_or_else(|| panic!("no hit for {q:?}"))
}

fn top3(q: &str) -> Vec<&'static str> {
    search_zones(q).into_iter().take(3).collect()
}

#[test]
fn search_finds_names_abbreviations_and_countries() {
    assert!(search_zones("").is_empty());
    assert!(search_zones("zzzq").is_empty());
    for (q, want) in [
        ("chicago", "America/Chicago"),
        ("Chicago", "America/Chicago"),
        ("central", "America/Chicago"),
        ("CST", "America/Chicago"),
        ("cdt", "America/Chicago"),
        ("new york", "America/New_York"),
        ("NEW_YORK", "America/New_York"),
        ("eastern", "America/New_York"),
        ("EST", "America/New_York"),
        ("EDT", "America/New_York"),
        ("pacific", "America/Los_Angeles"),
        ("PST", "America/Los_Angeles"),
        ("london", "Europe/London"),
        ("GMT", "Europe/London"),
        ("BST", "Europe/London"),
        ("uk", "Europe/London"),
        ("britain", "Europe/London"),
        ("united kingdom", "Europe/London"),
        ("india", "Asia/Kolkata"),
        ("IST", "Asia/Kolkata"),
        ("kolkata", "Asia/Kolkata"),
        ("calcutta", "Asia/Kolkata"),
        ("germany", "Europe/Berlin"),
        ("CET", "Europe/Berlin"),
        ("japan", "Asia/Tokyo"),
        ("JST", "Asia/Tokyo"),
        ("buenos", "America/Argentina/Buenos_Aires"),
        ("sao paulo", "America/Sao_Paulo"),
        ("tokyo", "Asia/Tokyo"),
        ("europe ber", "Europe/Berlin"),
    ] {
        assert_eq!(first(q), want, "{q}");
    }
    assert!(top3("mountain").contains(&"America/Denver") && top3("mountain").contains(&"America/Phoenix"));
    assert!(top3("MST").contains(&"America/Denver") && top3("MST").contains(&"America/Phoenix"));
    let ar = search_zones("argentina");
    assert!(ar.len() > 5 && ar.iter().take(5).all(|z| z.contains("Argentina/")), "{ar:?}");
    // Accents do not matter.
    assert_eq!(first("S\u{e3}o Paulo"), "America/Sao_Paulo");
    assert_eq!(first("cura\u{e7}ao"), "America/Curacao");
}

#[test]
fn search_ranks_exact_before_prefix_before_substring() {
    // "paris": the city, then nothing weaker ahead of it.
    assert_eq!(first("paris"), "Europe/Paris");
    let hits = search_zones("ber");
    let berlin = hits.iter().position(|z| *z == "Europe/Berlin").unwrap();
    // A name that only contains "ber" comes after the ones that start with it.
    let contain = hits.iter().position(|z| z.to_lowercase().contains("cambridge_bay") || z.contains("Gibraltar")).unwrap_or(usize::MAX);
    assert!(berlin < contain);
}

#[test]
fn display_names_drop_the_path() {
    assert_eq!(zones::city_title("America/Argentina/Buenos_Aires"), "Buenos Aires");
    assert_eq!(zones::place("America/Argentina/Buenos_Aires"), "Argentina \u{b7} America");
    assert_eq!(zones::city_title("America/Indiana/Knox"), "Knox, Indiana");
    assert_eq!(zones::city_title("America/Kentucky/Louisville"), "Louisville, Kentucky");
    assert_eq!(zones::city_title("America/Chicago"), "Chicago");
    assert_eq!(zones::place("America/Chicago"), "United States \u{b7} America");
    assert_eq!(zones::city_title("UTC"), "UTC");
    assert_eq!(zones::fmt_offset(-21_600), "UTC\u{2212}06:00");
    assert_eq!(zones::fmt_offset(19_800), "UTC+05:30");
}

#[test]
fn dst_text_follows_the_zone_rules() {
    // Winter in Chicago: the summer offset is announced.
    assert_eq!(zones::dst_note("America/Chicago", -21_600).as_deref(), Some("CDT \u{2212}05:00 in summer"));
    assert_eq!(zones::dst_note("America/Chicago", -18_000).as_deref(), Some("CST \u{2212}06:00 in winter"));
    assert_eq!(zones::dst_note("Asia/Kolkata", 19_800), None);
    assert_eq!(zones::dst_note("America/Phoenix", -25_200), None);
}

#[test]
fn picker_opens_with_search_common_and_regions() {
    let mut r = Rig::new();
    r.send(Msg::Open(Page::Zones));
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    // A tap on the search field brings up the keyboard.
    assert!(!r.app.timeset.typing);
    let rows = |r: &mut Rig| -> Vec<AppMsg> {
        let mut found: Vec<AppMsg> = vec![];
        for y in (0..1200).step_by(6) {
            if let Some((m, _)) = r.app.hit(100, y) {
                if !found.contains(&m) {
                    found.push(m);
                }
            }
        }
        found
    };
    let hits = rows(&mut r);
    assert!(hits.contains(&AppMsg::Timeset(Msg::FocusSearch)));
    assert!(hits.contains(&AppMsg::Timeset(Msg::Pick("America/Chicago".into()))));
    // The regions follow the common zones (on this or a later page).
    let mut regions = false;
    for _ in 0..r.app.pages {
        regions |= rows(&mut r).contains(&AppMsg::Timeset(Msg::Open(Page::Region("Europe".into()))));
        r.app.dispatch(&mut r.p, AppMsg::PageNext).unwrap();
    }
    assert!(regions);
    r.app.page = 0;
    r.send(Msg::FocusSearch);
    assert!(r.app.timeset.typing);
    keys(&mut r, "central");
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    let h = rows(&mut r);
    assert_eq!(h.iter().find(|m| matches!(m, AppMsg::Timeset(Msg::Pick(_)))), Some(&AppMsg::Timeset(Msg::Pick("America/Chicago".into()))));
    // Live filtering; Done closes the keyboard and keeps the query.
    r.send(Msg::Key(KeyPress::Backspace));
    assert_eq!(r.app.timeset.query, "centra");
    r.send(Msg::Key(KeyPress::Enter));
    assert!(!r.app.timeset.typing);
    assert_eq!(r.app.timeset.query, "centra");
    r.send(Msg::ClearSearch);
    assert_eq!(r.app.timeset.query, "");
    // Picking from the results.
    keys(&mut r, "Ber");
    r.send(Msg::Pick("Europe/Berlin".into()));
    assert_eq!(r.app.screen, Screen::Root(Tab::Settings));
    assert_eq!(r.p.clock.utc_offset(), 3600);
    // Reopening starts with an empty field.
    r.send(Msg::Open(Page::Zones));
    assert_eq!(r.app.timeset.query, "");
}

#[test]
fn zone_lists_fill_their_pages() {
    let mut r = Rig::new();
    r.send(Msg::Open(Page::Zones));
    assert!(crate::screens::check_fill(&mut r.app, &mut r.p) >= 2);
    r.send(Msg::Open(Page::Region("America".into())));
    assert!(crate::screens::check_fill(&mut r.app, &mut r.p) >= 2);
    r.app.timeset.query = "a".into();
    r.app.screen = Screen::Timeset(Page::Zones);
    assert!(crate::screens::check_fill(&mut r.app, &mut r.p) >= 2);
    r.app.timeset.typing = true;
    assert!(crate::screens::check_fill(&mut r.app, &mut r.p) >= 2);
}

#[test]
fn zone_and_clock_format_survive_a_restart_and_dst_is_applied_at_start() {
    let dir = tempfile::tempdir().unwrap();
    let (mut p, _st) = sim::headless_in(dir.path());
    let mut app = App::new(&p, true);
    app.dispatch(&mut p, AppMsg::Timeset(Msg::Pick("Europe/Berlin".into()))).unwrap();
    app.dispatch(&mut p, AppMsg::Timeset(Msg::Toggle24)).unwrap();
    // The system-wide files next to Rosie's data folder.
    let sys = system_dir(&app).unwrap();
    assert_eq!(std::fs::read_to_string(sys.join("timezone")).unwrap(), "Europe/Berlin\n");
    assert_eq!(std::fs::read_to_string(sys.join("localtime")).unwrap(), format!("{}\n", tz::rule_of("Europe/Berlin").unwrap()));
    drop(app);
    // A new process: the platform offset is stale (saved in winter, now it is summer).
    let (mut p2, _st2) = sim::headless_in(dir.path());
    p2.clock.set_unix(SIM_UNIX + 200 * 86_400).unwrap();
    p2.clock.set_utc_offset(3600).unwrap();
    let mut app2 = App::new(&p2, true);
    assert_eq!(app2.timeset.zone.as_deref(), Some("Europe/Berlin"));
    assert!(!app2.timeset.h24);
    start(&mut app2, &mut p2);
    assert_eq!(p2.clock.utc_offset(), 7200);
    assert!(!p2.clock.hour24());
    app2.redraw(&mut p2, Change::Screen).unwrap();
    assert!(app2.time().ends_with("AM") || app2.time().ends_with("PM"));
}

#[test]
fn quick_settings_has_a_date_and_time_tile() {
    let mut r = Rig::new();
    r.app.dispatch(&mut r.p, AppMsg::Quick(crate::quick::Msg::Toggle)).unwrap();
    assert!(r.app.quick.open);
    r.app.dispatch(&mut r.p, AppMsg::Quick(crate::quick::Msg::DateTime)).unwrap();
    assert!(!r.app.quick.open);
    assert_eq!(r.app.screen, Screen::Timeset(Page::Main));
}
