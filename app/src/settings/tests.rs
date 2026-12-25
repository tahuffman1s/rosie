//! Settings pages driven by scripted taps on the simulated device (files in a temp dir).
use super::images::{self, Kind};
use super::{dev, wifi, Msg, Page};
use crate::app::{App, Msg as AppMsg, Screen, Tab};
use rosie_platform::sim::{self, SimHandle};
use rosie_platform::{BootTarget, Event, Key, Platform, TouchPhase, Waveform, WifiState};
use rosie_ui::refresh::Change;
use rosie_ui::widget::KeyPress;
use rosie_ui::Rect;
use std::path::PathBuf;
use std::time::{Duration, Instant};

struct Rig {
    p: Platform,
    st: SimHandle,
    app: App,
    t: u64,
    dir: tempfile::TempDir,
}

fn touch(phase: TouchPhase, x: i32, y: i32, t: u64) -> Event {
    Event::Touch {
        id: 1,
        phase,
        x,
        y,
        time_ms: t,
    }
}

impl Rig {
    fn new() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let (p, st) = sim::headless_in(dir.path());
        let mut app = App::new(&p, true);
        app.screen = Screen::Root(Tab::Settings);
        let mut r = Rig {
            p,
            st,
            app,
            t: 1000,
            dir,
        };
        r.app.redraw(&mut r.p, Change::Screen).unwrap();
        r
    }
    fn paths(&self) -> rosie_platform::Paths {
        self.p.system.paths()
    }
    fn run(&mut self) {
        while self.app.step(&mut self.p, None).unwrap() {}
    }
    fn tap(&mut self, x: i32, y: i32) {
        self.t += 300;
        let t = self.t;
        self.st
            .borrow_mut()
            .script
            .push_back(vec![touch(TouchPhase::Down, x, y, t)]);
        self.app.step(&mut self.p, None).unwrap();
        self.st
            .borrow_mut()
            .script
            .push_back(vec![touch(TouchPhase::Up, x, y, t + 80)]);
        self.app.step(&mut self.p, None).unwrap();
    }
    fn key(&mut self, key: Key) {
        self.t += 300;
        // Down and up: the power key acts when it is let go (holding it is the power menu).
        for (down, dt) in [(true, 0), (false, 80)] {
            self.st.borrow_mut().script.push_back(vec![Event::Key {
                key,
                down,
                time_ms: self.t + dt,
            }]);
            self.app.step(&mut self.p, None).unwrap();
        }
        self.run();
    }
    fn find(&self, want: &AppMsg) -> Rect {
        for y in (0..1200).step_by(3) {
            for x in (0..825).step_by(3) {
                if let Some((m, r)) = self.app.hit(x, y) {
                    if &m == want {
                        return r;
                    }
                }
            }
        }
        panic!("no control sends {want:?} on {:?}", self.app.screen);
    }
    /// On the Settings tab: go to where `want` is, the tab itself or the page of one of its
    /// categories (and the page of that list). Stays on the tab if nothing has it.
    fn page_to(&mut self, want: &AppMsg) {
        // On a category's page without it: start from the tab again.
        if matches!(self.app.screen, Screen::Setting(Page::Group(_))) && !self.turn_to(want) {
            self.app.dispatch(&mut self.p, AppMsg::Back).unwrap();
            self.app.redraw(&mut self.p, Change::Screen).unwrap();
        }
        if self.app.screen != Screen::Root(Tab::Settings) {
            return;
        }
        if self.turn_to(want) {
            return;
        }
        for g in super::Group::ALL {
            self.app.dispatch(&mut self.p, AppMsg::Set(Msg::Open(Page::Group(g)))).unwrap();
            self.app.redraw(&mut self.p, Change::Screen).unwrap();
            if self.turn_to(want) {
                return;
            }
            self.app.dispatch(&mut self.p, AppMsg::Back).unwrap();
            self.app.redraw(&mut self.p, Change::Screen).unwrap();
        }
    }
    /// Turn the pages of the list on screen until one has `want`; back to the first if none.
    fn turn_to(&mut self, want: &AppMsg) -> bool {
        let has = |app: &App| (0..1200).step_by(3).any(|y| (0..825).step_by(3).any(|x| app.hit(x, y).is_some_and(|(m, _)| &m == want)));
        for pg in 0..self.app.pages.max(1) {
            if has(&self.app) {
                return true;
            }
            self.app.page = pg + 1;
            self.app.redraw(&mut self.p, Change::Content).unwrap();
        }
        self.app.page = 0;
        self.app.redraw(&mut self.p, Change::Content).unwrap();
        false
    }
    fn tap_msg(&mut self, want: &AppMsg) {
        self.page_to(want);
        let r = self.find(want);
        self.tap(r.x + r.w as i32 / 2, r.y + r.h as i32 / 2);
    }
    fn tap_set(&mut self, m: Msg) {
        self.tap_msg(&AppMsg::Set(m));
    }
    fn open(&mut self, pg: Page) {
        self.tap_set(Msg::Open(pg.clone()));
        assert_eq!(self.app.screen, Screen::Setting(pg));
    }
    fn type_text(&mut self, s: &str) {
        for c in s.chars() {
            self.tap_set(Msg::Wifi(wifi::Msg::Key(KeyPress::Char(c))));
        }
    }
    fn power_log(&self) -> Vec<String> {
        self.st.borrow().power_log.clone()
    }
}

#[test]
fn every_page_opens_from_the_tab_and_back_returns() {
    let mut r = Rig::new();
    for pg in [
        Page::Frontlight,
        Page::Wifi,
        Page::Images(Kind::Logo),
        Page::Images(Kind::Sleep),
        Page::DeviceInfo,
        Page::Developer,
    ] {
        r.open(pg);
        r.key(Key::Back);
        // Back to where its row is: the tab, or the page of its category.
        assert!(matches!(r.app.screen, Screen::Root(Tab::Settings) | Screen::Setting(Page::Group(_))), "{:?}", r.app.screen);
    }
    r.open(Page::Developer);
    for pg in [Page::Logs, Page::ScreenTest, Page::Version] {
        r.open(pg);
        r.key(Key::Back);
        assert_eq!(r.app.screen, Screen::Setting(Page::Developer));
    }
    // The root shows the state of the light and of Wi-Fi.
    assert_eq!(r.app.settings.wifi.summary(), "Hearth");
}

#[test]
fn frontlight_sliders_reach_the_light() {
    let mut r = Rig::new();
    r.open(Page::Frontlight);
    r.tap_msg(&AppMsg::ToggleLight);
    assert_eq!(r.p.light.as_ref().unwrap().get().0, 0);
    r.tap_msg(&AppMsg::ToggleLight);
    assert_eq!(r.p.light.as_ref().unwrap().get().0, 60);
}

#[test]
fn wifi_password_wrong_then_right_then_forget() {
    let mut r = Rig::new();
    r.open(Page::Wifi);
    assert_eq!(r.app.settings.wifi.connected(), Some("Hearth"));
    // Secured, not saved: asks for the password.
    r.tap_set(Msg::Wifi(wifi::Msg::Tap("Meridian 5G".into())));
    assert_eq!(
        r.app.screen,
        Screen::Setting(Page::WifiPassword("Meridian 5G".into()))
    );
    r.type_text("wrong");
    assert_eq!(r.app.settings.wifi.pw, "wrong");
    r.tap_set(Msg::Wifi(wifi::Msg::Key(KeyPress::Enter)));
    assert_eq!(
        r.app.screen,
        Screen::Setting(Page::WifiPassword("Meridian 5G".into()))
    );
    assert_eq!(
        r.app.settings.wifi.pw_err.as_deref(),
        Some("Wrong password")
    );
    assert!(matches!(r.st.borrow().wifi.state, WifiState::Failed(_)));
    for _ in 0..5 {
        r.tap_set(Msg::Wifi(wifi::Msg::Key(KeyPress::Backspace)));
    }
    assert_eq!(r.app.settings.wifi.pw, "");
    // The eye shows the text.
    r.tap_set(Msg::Wifi(wifi::Msg::ToggleMask));
    assert!(!r.app.settings.wifi.masked);
    r.type_text("password");
    r.tap_set(Msg::Wifi(wifi::Msg::Key(KeyPress::Enter)));
    assert_eq!(r.app.screen, Screen::Setting(Page::Wifi));
    assert_eq!(r.app.settings.wifi.connected(), Some("Meridian 5G"));
    assert!(r
        .st
        .borrow()
        .wifi
        .saved
        .contains(&"Meridian 5G".to_string()));
    // Tapping the connected network opens its page; Forget removes it.
    r.tap_set(Msg::Wifi(wifi::Msg::Tap("Meridian 5G".into())));
    assert_eq!(
        r.app.screen,
        Screen::Setting(Page::WifiNetwork("Meridian 5G".into()))
    );
    r.tap_set(Msg::Wifi(wifi::Msg::Forget("Meridian 5G".into())));
    assert_eq!(r.app.screen, Screen::Setting(Page::Wifi));
    assert!(!r
        .st
        .borrow()
        .wifi
        .saved
        .contains(&"Meridian 5G".to_string()));
    assert_eq!(r.app.settings.wifi.connected(), None);
}

#[test]
fn wifi_open_network_joins_and_switch_turns_it_off() {
    let mut r = Rig::new();
    r.open(Page::Wifi);
    r.tap_set(Msg::Wifi(wifi::Msg::Tap("Library Guest".into())));
    assert_eq!(r.app.settings.wifi.connected(), Some("Library Guest"));
    r.tap_set(Msg::Wifi(wifi::Msg::Toggle));
    assert!(!r.st.borrow().wifi.enabled);
    assert_eq!(r.app.settings.wifi.summary(), "Off");
}

fn sample_image(dir: &PathBuf, name: &str) {
    std::fs::create_dir_all(dir).unwrap();
    let img = image::RgbImage::from_fn(300, 500, |x, y| {
        image::Rgb([(x * 255 / 299) as u8, (y * 255 / 499) as u8, 90])
    });
    img.save(dir.join(name)).unwrap();
}

#[test]
fn saving_a_boot_logo_writes_a_valid_grey_png_and_raw() {
    let mut r = Rig::new();
    let paths = r.paths();
    sample_image(&paths.logos, "pic.png");
    r.open(Page::Images(Kind::Logo));
    assert_eq!(r.app.settings.img.entries.len(), 1);
    r.tap_set(Msg::Img(images::Msg::Pick(0)));
    assert_eq!(r.app.screen, Screen::Setting(Page::Preview(Kind::Logo)));
    r.tap_set(Msg::Img(images::Msg::SetFit(1)));
    r.tap_set(Msg::Img(images::Msg::Save));
    assert_eq!(r.app.screen, Screen::Setting(Page::Images(Kind::Logo)));

    let png = std::fs::read(paths.boot_assets.join("logo.png")).unwrap();
    // IHDR: 8-bit, greyscale, non-interlaced.
    assert_eq!((png[24], png[25], png[28]), (8, 0, 0));
    let img = image::load_from_memory(&png).unwrap();
    assert_eq!((img.width(), img.height()), (825, 1200));
    let grey = img.to_luma8();
    assert!(grey.as_raw().iter().all(|v| v % 17 == 0));
    assert!(
        grey.as_raw().iter().any(|&v| v != grey.as_raw()[0]),
        "not a flat picture"
    );
    let raw = std::fs::read(paths.boot_assets.join("logo.gray")).unwrap();
    assert_eq!(raw.len(), 990_000);
    assert_eq!(&raw, grey.as_raw());
    let names: Vec<_> = std::fs::read_dir(&paths.boot_assets)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 2, "no temp files left: {names:?}");

    // Default deletes both again.
    r.tap_set(Msg::Img(images::Msg::Default));
    assert!(
        !paths.boot_assets.join("logo.png").exists()
            && !paths.boot_assets.join("logo.gray").exists()
    );
}

#[test]
fn fit_leaves_white_bars_and_fill_does_not() {
    let g = rosie_ui::canvas::GreyImage {
        width: 300,
        height: 300,
        pixels: vec![0; 90_000],
    };
    let fit = images::render(&g, images::Fit::Fit);
    assert_eq!(fit[0], 255);
    assert_eq!(fit[600 * 825 + 400], 0);
    let fill = images::render(&g, images::Fit::Fill);
    assert_eq!(fill[0], 0);
    assert!(fill.iter().all(|&v| v == 0));
}

#[test]
fn power_key_shows_the_sleep_image_then_suspends() {
    let mut r = Rig::new();
    // These look at the sleep alone: no power-off alarm in the log.
    r.app.prefs.set(crate::overnight::PREF_OFF, 0u32);
    let paths = r.paths();
    let pix: Vec<u8> = (0..825 * 1200)
        .map(|i| ((i % 825) / 52 * 17) as u8)
        .collect();
    images::save(&paths, Kind::Sleep, &pix).unwrap();
    let before = r.st.borrow().refreshes.len();
    r.key(Key::Power);
    assert_eq!(r.power_log(), vec!["suspend".to_string()]);
    let s = r.st.borrow();
    let full = Rect::new(0, 0, 825, 1200);
    assert!(s.refreshes[before..]
        .iter()
        .any(|f| f.waveform == Waveform::Gc16 && f.full && f.rect == full));
    drop(s);
    // The screen is back afterwards.
    assert_eq!(r.app.screen, Screen::Root(Tab::Settings));
    assert_ne!(r.st.borrow().screen, pix);
}

#[test]
fn power_key_without_an_image_still_sleeps() {
    let mut r = Rig::new();
    // These look at the sleep alone: no power-off alarm in the log.
    r.app.prefs.set(crate::overnight::PREF_OFF, 0u32);
    r.key(Key::Power);
    assert_eq!(r.power_log(), vec!["suspend".to_string()]);
    assert_eq!(r.app.screen, Screen::Root(Tab::Settings));
}

#[test]
fn reboot_to_fel_needs_the_confirm_sheet() {
    let mut r = Rig::new();
    r.open(Page::Developer);
    r.tap_set(Msg::Dev(dev::Msg::Ask(BootTarget::Fel)));
    assert!(r.power_log().is_empty());
    assert!(r.app.sort_open);
    // Cancel closes the sheet and does nothing.
    r.tap_msg(&AppMsg::Dismiss);
    assert!(!r.app.sort_open && r.power_log().is_empty());
    r.tap_set(Msg::Dev(dev::Msg::Ask(BootTarget::Fel)));
    r.tap_set(Msg::Dev(dev::Msg::Reboot));
    assert_eq!(r.power_log(), vec!["reboot_to Fel".to_string()]);
    r.tap_set(Msg::Dev(dev::Msg::Ask(BootTarget::Recovery)));
    r.tap_set(Msg::Dev(dev::Msg::Reboot));
    assert_eq!(
        r.power_log(),
        vec![
            "reboot_to Fel".to_string(),
            "reboot_to Recovery".to_string()
        ]
    );
}

#[test]
fn ssh_switch_and_screen_test() {
    let mut r = Rig::new();
    r.open(Page::Developer);
    r.tap_set(Msg::Dev(dev::Msg::ToggleSshWifi));
    assert_eq!(r.app.settings.dev.ip.as_deref(), Some("192.168.1.42"));
    r.key(Key::Back);
    r.open(Page::Developer);
    r.open(Page::ScreenTest);
    for want in 1..=dev::TEST_PAGES {
        let before = r.st.borrow().refreshes.len();
        r.tap(400, 600);
        assert_eq!(r.app.page, want % dev::TEST_PAGES);
        assert!(r.st.borrow().refreshes[before..]
            .iter()
            .any(|f| f.waveform == Waveform::Gc16 && f.full));
    }
}

#[test]
fn logs_and_device_info_show_the_system_facts() {
    let mut r = Rig::new();
    r.open(Page::Developer);
    r.open(Page::Logs);
    assert!(!r.app.settings.dev.logs.is_empty());
    assert!(r.app.pages >= 1);
    r.key(Key::Back);
    r.key(Key::Back);
    r.open(Page::DeviceInfo);
    assert_eq!(r.app.settings.dev.info.soc, "Allwinner B288");
    assert!(r.app.pages >= 1);
    let pages = crate::screens::check_fill(&mut r.app, &mut r.p);
    assert!(pages >= 1);
    let _ = r.dir.path();
}

#[test]
fn suspend_retries_ebusy_three_times() {
    // Two refusals: the third attempt sleeps.
    let mut r = Rig::new();
    // These look at the sleep alone: no power-off alarm in the log.
    r.app.prefs.set(crate::overnight::PREF_OFF, 0u32);
    r.st.borrow_mut().suspend_busy = 2;
    r.key(Key::Power);
    assert_eq!(r.power_log(), vec!["suspend busy", "suspend busy", "suspend"]);
    assert_eq!(r.app.screen, Screen::Root(Tab::Settings));
    // Four refusals: gives up after three retries, and the screen comes back.
    let mut r = Rig::new();
    // These look at the sleep alone: no power-off alarm in the log.
    r.app.prefs.set(crate::overnight::PREF_OFF, 0u32);
    r.st.borrow_mut().suspend_busy = 4;
    r.key(Key::Power);
    assert_eq!(r.power_log(), vec!["suspend busy"; 4]);
    assert_eq!(r.st.borrow().suspend_busy, 0);
    assert_eq!(r.app.screen, Screen::Root(Tab::Settings));
}

#[test]
fn boot_assets_folder_is_created_at_start() {
    let r = Rig::new();
    assert!(r.paths().boot_assets.is_dir());
}

#[test]
fn wifi_on_off_is_remembered_across_restarts() {
    let mut r = Rig::new();
    assert!(r.p.wifi.as_ref().unwrap().enabled());
    super::wifi_set_enabled(&mut r.app, &mut r.p, false);
    assert_eq!(r.app.prefs.str("wifi.on"), Some("false"));
    // New App (reboot) with the radio up again: the saved "off" is applied at start.
    r.p.wifi.as_mut().unwrap().set_enabled(true).unwrap();
    let mut app2 = App::new(&r.p, true);
    super::start(&mut app2, &mut r.p);
    assert!(!r.p.wifi.as_ref().unwrap().enabled());
    // Switched on: remembered as on.
    super::wifi_set_enabled(&mut app2, &mut r.p, true);
    r.p.wifi.as_mut().unwrap().set_enabled(false).unwrap();
    let mut app3 = App::new(&r.p, true);
    super::start(&mut app3, &mut r.p);
    assert!(r.p.wifi.as_ref().unwrap().enabled());
    // Airplane mode wins and does not overwrite the saved choice.
    app3.quick.airplane = true;
    crate::quick::start(&mut app3, &mut r.p);
    assert!(!r.p.wifi.as_ref().unwrap().enabled());
    assert_eq!(app3.prefs.str("wifi.on"), Some("true"));
}

#[test]
fn ssh_over_wifi_toggle_states() {
    let mut r = Rig::new();
    r.open(Page::Developer);
    // Default off, no key file: the toggle is refused with the reason, nothing is saved.
    assert!(!r.app.settings.dev.ssh_wifi.on && !r.app.settings.dev.ssh_wifi.keys);
    r.tap_set(Msg::Dev(dev::Msg::ToggleSshWifi));
    assert!(!r.p.system.ssh_wifi().on);
    assert!(r.app.settings.dev.note.as_deref().unwrap().contains("authorized_keys"));
    // A key file appears (comments do not count), then the toggle turns it on and off.
    let keys = r.dir.path().join("books/eros/ssh");
    std::fs::create_dir_all(&keys).unwrap();
    std::fs::write(keys.join("authorized_keys"), "# nothing\n").unwrap();
    r.tap_set(Msg::Dev(dev::Msg::ToggleSshWifi));
    assert!(!r.p.system.ssh_wifi().on);
    std::fs::write(keys.join("authorized_keys"), "ssh-ed25519 AAAA me@pc\n").unwrap();
    r.tap_set(Msg::Dev(dev::Msg::ToggleSshWifi));
    assert!(r.p.system.ssh_wifi().on && r.app.settings.dev.ssh_wifi.on);
    assert_eq!(std::fs::read_to_string(r.dir.path().join("books/eros/ssh-wifi")).unwrap(), "on\n");
    assert!(r.st.borrow().led_log.contains(&"ssh-wifi on".to_string()));
    r.tap_set(Msg::Dev(dev::Msg::ToggleSshWifi));
    assert!(!r.p.system.ssh_wifi().on);
    // Search finds it.
    assert!(super::search::search("ssh over").iter().any(|&i| super::search::TABLE[i].name == "SSH over Wi-Fi"));
}

#[test]
fn wifi_status_and_ssh_address_follow_the_platform() {
    let mut r = Rig::new();
    wifi::reload(&mut r.app, &mut r.p);
    assert!(r.app.wifi_on);
    r.open(Page::Developer);
    assert_eq!(r.app.settings.dev.ip.as_deref(), Some("192.168.1.42"));
    // Wi-Fi drops and comes back with another address outside Rosie: the periodic poll sees it.
    r.st.borrow_mut().wifi.state = WifiState::Disconnected;
    r.app.settings.wifi.polled = Some(Instant::now() - wifi::POLL);
    assert!(wifi::poll(&mut r.app, &mut r.p));
    assert!(!r.app.wifi_on);
    assert_eq!(r.app.settings.dev.ip, None);
    // Not yet due: no read.
    r.st.borrow_mut().wifi.state = WifiState::Connected;
    r.st.borrow_mut().wifi.ip = "10.0.0.7".into();
    assert!(!wifi::poll(&mut r.app, &mut r.p));
    assert!(!r.app.wifi_on);
    r.app.settings.wifi.polled = Some(Instant::now() - wifi::POLL);
    assert!(r.app.tick(&mut r.p).is_ok());
    assert!(r.app.wifi_on);
    assert_eq!(r.app.settings.dev.ip.as_deref(), Some("10.0.0.7"));
    // After a sleep.
    r.st.borrow_mut().wifi.state = WifiState::Disconnected;
    r.key(Key::Power);
    assert!(!r.app.wifi_on);
    // Opening the Developer page reads it fresh.
    r.st.borrow_mut().wifi.state = WifiState::Connected;
    r.st.borrow_mut().wifi.ip = "10.0.0.8".into();
    r.key(Key::Back);
    r.open(Page::Developer);
    assert_eq!(r.app.settings.dev.ip.as_deref(), Some("10.0.0.8"));
    assert!(r.app.wifi_on);
}

fn late_rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let (p, st) = sim::headless_late_wifi_in(dir.path());
    let mut app = App::new(&p, true);
    app.screen = Screen::Root(Tab::Settings);
    let mut r = Rig { p, st, app, t: 1000, dir };
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    r
}

#[test]
fn wifi_that_appears_late_is_found_and_set_up_as_at_start() {
    let mut r = late_rig();
    r.app.prefs.set("wifi.on", "false");
    super::start(&mut r.app, &mut r.p);
    assert!(!r.app.settings.wifi.available);
    assert!(super::wants_probe(&r.app));
    // Not there yet: nothing changes, the next look waits for the interval.
    r.app.settings.wifi.probed = Some(Instant::now() - wifi::PROBE);
    assert!(!wifi::probe_tick(&mut r.app, &mut r.p));
    assert!(!r.app.settings.wifi.available);
    // Not due: no look even though the interface is there now.
    r.st.borrow_mut().wifi_present = true;
    assert!(!wifi::probe_tick(&mut r.app, &mut r.p));
    assert!(r.p.wifi.is_none());
    // Due: found, the saved "off" is applied, the model is available.
    r.app.settings.wifi.probed = Some(Instant::now() - wifi::PROBE);
    assert!(r.app.tick(&mut r.p).is_ok());
    assert!(r.app.settings.wifi.available);
    assert!(r.p.wifi.is_some());
    assert!(!r.p.wifi.as_ref().unwrap().enabled());
    assert!(!r.app.settings.wifi.enabled);
    // Found: the loop is idle again (no probe wake-ups).
    assert!(!super::wants_probe(&r.app));
}

#[test]
fn wifi_probe_window_ends_but_opening_the_page_or_quick_settings_looks_again() {
    let mut r = late_rig();
    super::start(&mut r.app, &mut r.p);
    r.app.settings.wifi.probe_until = Some(Instant::now() - Duration::from_secs(1));
    assert!(!super::wants_probe(&r.app));
    r.app.settings.wifi.probed = Some(Instant::now() - wifi::PROBE);
    r.st.borrow_mut().wifi_present = true;
    // Periodic ticking no longer looks.
    assert!(!wifi::probe_tick(&mut r.app, &mut r.p));
    assert!(r.p.wifi.is_none());
    // The Wi-Fi page does.
    r.open(Page::Wifi);
    assert!(r.app.settings.wifi.available);
    // Quick settings do too.
    let mut q = late_rig();
    super::start(&mut q.app, &mut q.p);
    q.app.settings.wifi.probe_until = None;
    q.st.borrow_mut().wifi_present = true;
    q.app.dispatch(&mut q.p, AppMsg::Quick(crate::quick::Msg::Toggle)).unwrap();
    assert!(q.app.settings.wifi.available);
    assert!(q.p.wifi.is_some());
}

#[test]
fn settings_root_fills_its_pages() {
    let mut r = Rig::new();
    let pages = crate::screens::check_fill(&mut r.app, &mut r.p);
    assert_eq!(pages, 1, "the categories fit one page");
}

#[test]
fn wifi_connect_shows_connected_within_a_poll_after_the_address_arrives() {
    use crate::settings::wifi::Busy;
    let mut r = Rig::new();
    wifi::reload(&mut r.app, &mut r.p);
    // Joined but no address yet, right after switching on.
    r.st.borrow_mut().wifi.state = WifiState::GettingAddress;
    r.app.settings.wifi.busy = Some((Busy::TurningOn, Instant::now() + Duration::from_secs(20)));
    assert!(r.app.settings.wifi.enabled);
    assert!(wifi::busy(&r.app));
    r.app.tick(&mut r.p).unwrap();
    // Still waiting: keeps the fast re-poll, and says so.
    assert!(wifi::busy(&r.app));
    assert_eq!(r.app.settings.wifi.status.as_ref().unwrap().state, WifiState::GettingAddress);
    assert!(r.app.settings.wifi.status_line().starts_with("Connected, getting address"));
    // The address arrives: the next fast poll (no input) shows Connected and stops ticking.
    r.st.borrow_mut().wifi.state = WifiState::Connected;
    r.app.tick(&mut r.p).unwrap();
    assert_eq!(r.app.settings.wifi.status.as_ref().unwrap().state, WifiState::Connected);
    assert!(!wifi::busy(&r.app));
}

#[test]
fn image_list_and_wifi_list_fill_their_pages() {
    let mut r = Rig::new();
    r.open(Page::Wifi);
    let pages = crate::screens::check_fill(&mut r.app, &mut r.p);
    assert!(pages >= 1);
    r.key(Key::Back);
    r.open(Page::Images(Kind::Logo));
    // Plenty of pictures: the list needs more than one page.
    let dir = r.paths().logos;
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..30 {
        image::GrayImage::from_pixel(8, 8, image::Luma([i as u8 * 8])).save(dir.join(format!("pic{i:02}.png"))).unwrap();
    }
    r.app.settings.img.open(Kind::Logo);
    let pages = crate::screens::check_fill(&mut r.app, &mut r.p);
    assert!(pages >= 2, "30 pictures on {pages} page(s)");
}

#[test]
fn search_finds_settings_by_name_section_and_keyword() {
    use super::search::{search, TABLE};
    let first = |q: &str| TABLE[*search(q).first().unwrap_or_else(|| panic!("no hit for {q:?}"))].name;
    assert_eq!(first("wifi"), "Wi-Fi");
    assert_eq!(first("Wi-Fi"), "Wi-Fi");
    assert_eq!(first("time"), "Date & time");
    assert_eq!(first("clock"), "Date & time");
    assert_eq!(first("zone"), "Time zone");
    assert!(search("zone").iter().any(|&i| TABLE[i].name == "Date & time"));
    assert_eq!(first("font"), "Font and layout");
    assert_eq!(first("frontlight"), "Frontlight");
    assert_eq!(first("brightness"), "Frontlight");
    // "light" is a word of "Status light" too.
    assert!(search("light").iter().any(|&i| TABLE[i].name == "Frontlight"));
    assert_eq!(first("storage"), "Storage");
    assert_eq!(first("eject"), "Eject SD card");
    assert_eq!(first("update"), "System update");
    assert_eq!(first("logo"), "Boot logo");
    assert_eq!(first("sleep"), "Sleep image");
    assert_eq!(first("refresh"), "Full refresh every");
    assert_eq!(first("dictionary"), "Dictionary");
    assert_eq!(first("developer"), "Developer");
    assert_eq!(first("WIFI"), "Wi-Fi");
    assert!(search("device").iter().any(|&i| TABLE[i].name == "Keyboard"));
    assert!(search("").is_empty());
    assert!(search("qqqq").is_empty());
}

#[test]
fn every_row_of_the_settings_root_is_searchable() {
    use super::search::TABLE;
    let mut r = Rig::new();
    let targets: Vec<AppMsg> = TABLE.iter().map(|it| (it.target)()).collect();
    let mut seen: Vec<AppMsg> = vec![];
    // The tab, then the page of every category.
    let mut screens = vec![None];
    screens.extend(super::Group::ALL.map(Some));
    for g in screens {
        if let Some(g) = g {
            r.app.dispatch(&mut r.p, AppMsg::Set(Msg::Open(Page::Group(g)))).unwrap();
        }
        for pg in 0..4 {
            r.app.page = pg;
            r.app.redraw(&mut r.p, Change::Screen).unwrap();
            for y in (0..1200).step_by(3) {
                for x in (0..825).step_by(3) {
                    if let Some((m, _)) = r.app.hit(x, y) {
                        if !seen.contains(&m) {
                            seen.push(m);
                        }
                    }
                }
            }
        }
        r.app.page = 0;
        if g.is_some() {
            r.app.dispatch(&mut r.p, AppMsg::Back).unwrap();
        }
    }
    assert_eq!(r.app.screen, Screen::Root(Tab::Settings));
    for m in &seen {
        let known = matches!(m, AppMsg::Tab(_) | AppMsg::Quick(crate::quick::Msg::Toggle) | AppMsg::PagePrev | AppMsg::PageNext | AppMsg::Swallow | AppMsg::Dismiss | AppMsg::Back)
            || matches!(m, AppMsg::Set(Msg::Open(Page::Search | Page::Group(_))))
            || targets.contains(m);
        assert!(known, "a Settings row is missing from the search table: {m:?}");
    }
    for it in TABLE.iter().filter(|i| i.root) {
        assert!(seen.contains(&(it.target)()), "{} is in the table as a Settings row but on no Settings page", it.name);
    }
}

#[test]
fn the_settings_tab_is_one_page_of_categories() {
    let mut r = Rig::new();
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    assert_eq!(r.app.pages.max(1), 1, "the categories fit one page");
    for g in super::Group::ALL {
        r.open(Page::Group(g));
        assert_eq!(r.app.pages.max(1), 1, "{g:?} fits one page");
        r.key(Key::Back);
        assert_eq!(r.app.screen, Screen::Root(Tab::Settings));
    }
}

#[test]
fn search_opens_the_page_of_a_result() {
    use super::search::{self, TABLE};
    let mut r = Rig::new();
    r.tap_set(Msg::Open(Page::Search));
    assert_eq!(r.app.screen, Screen::Setting(Page::Search));
    for c in "wifi".chars() {
        r.tap_set(Msg::Search(search::Msg::Key(KeyPress::Char(c))));
    }
    assert_eq!(r.app.settings.search.query, "wifi");
    let i = TABLE.iter().position(|t| t.name == "Wi-Fi").unwrap();
    r.tap_set(Msg::Search(search::Msg::Go(i)));
    assert_eq!(r.app.screen, Screen::Setting(Page::Wifi));
    r.key(Key::Back);
    assert_eq!(r.app.screen, Screen::Root(Tab::Settings));
    // A deeper target and a time one.
    r.tap_set(Msg::Open(Page::Search));
    for c in "time".chars() {
        r.tap_set(Msg::Search(search::Msg::Key(KeyPress::Char(c))));
    }
    let i = TABLE.iter().position(|t| t.name == "Time zone").unwrap();
    r.tap_set(Msg::Search(search::Msg::Go(i)));
    assert_eq!(r.app.screen, Screen::Timeset(crate::timeset::Page::Zones));
}

#[test]
fn search_results_fill_their_pages() {
    use super::search;
    let mut r = Rig::new();
    r.tap_set(Msg::Open(Page::Search));
    r.app.settings.search.typing = false;
    r.app.settings.search.query = "e".into();
    let pages = crate::screens::check_fill(&mut r.app, &mut r.p);
    assert!(pages >= 1);
    let _ = search::TABLE.len();
}
