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
