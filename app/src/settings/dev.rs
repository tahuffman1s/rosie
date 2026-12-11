//! Developer tools, logs, screen test, version and device info.
use super::parts::*;
use super::{Msg as SMsg, Page, E};
use crate::app::{App, Msg as AppMsg};
use rosie_platform::{BootTarget, DeviceInfo, Platform};
use rosie_ui::canvas::{dither16, Canvas};
use rosie_ui::refresh::Change;
use rosie_ui::theme::*;
use rosie_ui::widget::*;
use rosie_ui::Rect;
use std::io;

pub const TEST_PAGES: usize = 5;
// Pattern order: steps, black, checkerboard, white, text. A tap shows the pressed
// (inverted) screen first, so no pattern may follow its own inverse.

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    /// Ask before rebooting into `target` (opens the confirm sheet).
    Ask(BootTarget),
    /// The sheet's confirm button.
    Reboot,
    /// SSH over Wi-Fi (key login only; refused without a key file).
    ToggleSshWifi,
    /// Next screen-test pattern.
    TestNext,
    /// Orientation page: forget the learned axis mapping.
    ForgetMapping,
}

pub struct Model {
    pub confirm: Option<BootTarget>,
    pub ssh_wifi: rosie_platform::SshWifi,
    pub ip: Option<String>,
    pub note: Option<String>,
    pub logs: Vec<String>,
    pub info: DeviceInfo,
    pub battery: Option<rosie_platform::BatteryState>,
}

impl Model {
    pub fn new(p: &Platform) -> Model {
        Model {
            confirm: None,
            ssh_wifi: p.system.ssh_wifi(),
            ip: None,
            note: None,
            logs: vec![],
            info: DeviceInfo::default(),
            battery: None,
        }
    }

    pub fn load_developer(&mut self, p: &mut Platform) {
        self.ssh_wifi = p.system.ssh_wifi();
        self.ip = p
            .wifi
            .as_mut()
            .and_then(|w| w.status().ok())
            .and_then(|s| s.ip);
        self.note = None;
    }

    pub fn load_logs(&mut self, p: &Platform) {
        self.logs = p.system.logs(400);
    }

    pub fn load_info(&mut self, p: &Platform) {
        self.info = p.system.info();
        self.battery = p.battery.as_ref().and_then(|b| b.state());
    }
}

fn target_name(t: BootTarget) -> &'static str {
    match t {
        BootTarget::Normal => "Restart",
        BootTarget::Recovery => "recovery",
        BootTarget::Fel => "USB download mode",
    }
}

pub fn update(app: &mut App, p: &mut Platform, msg: Msg) -> io::Result<Change> {
    match msg {
        Msg::Ask(t) => {
            app.settings.dev.confirm = Some(t);
            app.sort_open = true;
            Ok(Change::Content)
        }
        Msg::Reboot => {
            app.sort_open = false;
            let Some(t) = app.settings.dev.confirm.take() else {
                return Ok(Change::Content);
            };
            let r = match p.power.as_mut() {
                Some(pw) => pw.reboot_to(t),
                None => Err(io::Error::from(io::ErrorKind::Unsupported)),
            };
            app.settings.dev.note = Some(match r {
                Ok(()) => format!("Rebooting into {}\u{2026}", target_name(t)),
                Err(e) if e.kind() == io::ErrorKind::Unsupported => match t {
                    // TODO(A2): the boot stage still has to define the recovery flag.
                    BootTarget::Recovery => {
                        "Not available yet: the boot stage does not start recovery on request."
                            .to_string()
                    }
                    _ => "This device cannot do that from here.".to_string(),
                },
                Err(e) => format!("Could not reboot: {e}"),
            });
            Ok(Change::Content)
        }
        Msg::ToggleSshWifi => {
            let on = !app.settings.dev.ssh_wifi.on;
            let r = if on && !p.system.ssh_wifi().keys {
                Err(io::Error::other(rosie_platform::SSH_NO_KEYS))
            } else {
                p.system.set_ssh_wifi(on)
            };
            app.settings.dev.load_developer(p);
            if let Err(e) = r {
                app.settings.dev.note = Some(format!("Could not change SSH over Wi-Fi: {e}"));
            }
            Ok(Change::Content)
        }
        Msg::ForgetMapping => {
            crate::orient::forget_mapping(app);
            Ok(Change::Content)
        }
        Msg::TestNext => {
            app.page = (app.page + 1) % TEST_PAGES;
            // Every pattern is drawn with a full GC16 refresh.
            Ok(Change::LeaveBook)
        }
    }
}

fn d(m: Msg) -> AppMsg {
    set(SMsg::Dev(m))
}

// ---------------------------------------------------------------- developer

pub fn developer_view(app: &mut App) -> E {
    let m = &app.settings.dev;
    let mut col = column(vec![
        header("Developer").back(AppMsg::Back).el(),
        section("Restart"),
        list_row("Reboot to recovery")
            .subtitle("Starts the recovery system")
            .trailing(Trailing::Chevron)
            .on_tap(d(Msg::Ask(BootTarget::Recovery)))
            .el(),
        list_row("Reboot to USB download mode")
            .subtitle("FEL: for sunxi-fel on a computer")
            .trailing(Trailing::Chevron)
            .on_tap(d(Msg::Ask(BootTarget::Fel)))
            .no_divider()
            .el(),
    ]);
    if let Some(n) = &m.note {
        col = col.push(note(n.clone(), BODY));
    }
    col = col.push(section("Remote access"));
    let w = m.ssh_wifi;
    let wifi_sub = match (w.on, w.keys) {
        (true, _) => "On \u{b7} key login only".to_string(),
        (false, true) => "Off".to_string(),
        (false, false) => "Off \u{b7} needs a key file".to_string(),
    };
    col = col.push(
        list_row("SSH over Wi-Fi")
            .subtitle(wifi_sub)
            .trailing(Trailing::Toggle(w.on))
            .on_tap(d(Msg::ToggleSshWifi))
            .no_divider()
            .el(),
    );
    let addr = match &m.ip {
        Some(ip) => format!("Wi-Fi address: {ip}"),
        None => "Wi-Fi address: not connected".to_string(),
    };
    col = col.push(note(addr, BODY));
    if !w.keys {
        col = col.push(note(
            "Warning: no authorized_keys file, so this stays off. Put your public key in eros/ssh/authorized_keys on the device storage.",
            BODY,
        ));
    } else {
        col = col.push(note(
            "Key login only. Put your public key in eros/ssh/authorized_keys on the device storage.",
            BODY,
        ));
    }
    col = col.push(section("Tools"));
    col = col.push(nav_row(
        "Show logs",
        None,
        set(SMsg::Open(Page::Logs)),
        false,
    ));
    col = col.push(nav_row(
        "Screen test",
        None,
        set(SMsg::Open(Page::ScreenTest)),
        false,
    ));
    col = col.push(nav_row(
        "Orientation",
        None,
        set(SMsg::Open(Page::Orientation)),
        false,
    ));
    col = col.push(nav_row(
        "Key test",
        None,
        set(SMsg::Open(Page::KeyTest)),
        false,
    ));
    col = col.push(nav_row(
        "Version info",
        None,
        set(SMsg::Open(Page::Version)),
        true,
    ));
    let page = crate::screens::frame(app, col.el(), None, false);
    match app.settings.dev.confirm {
        Some(t) if app.sort_open => with_confirm(page, t),
        _ => page,
    }
}

/// The confirm sheet over the lower part of the screen; tapping outside closes it.
fn with_confirm(page: E, t: BootTarget) -> E {
    let (title, text, go) = match t {
        BootTarget::Recovery => (
            "Reboot to recovery?",
            "The device restarts into the recovery system, which can repair or reinstall eros. Rosie closes. Unsaved settings are kept.",
            "Reboot",
        ),
        BootTarget::Fel => (
            "Reboot to USB download mode?",
            "The device restarts into the SoC's USB download mode (FEL) and stays there, with a blank screen, until a computer running sunxi-fel talks to it.",
            "Reboot",
        ),
        BootTarget::Normal => ("Restart?", "The device restarts.", "Restart"),
    };
    let btns = row(vec![])
        .gap(M)
        .flex(1, secondary("Cancel", AppMsg::Dismiss).el())
        .flex(1, primary(go, d(Msg::Reboot)).el());
    let body = column(vec![
        label(title, TITLE).el(),
        label(text, BODY).el(),
        btns.el(),
    ])
    .gap(M)
    .padding((L, MARGIN, L, MARGIN));
    let sheet = crate::widgets::panel(body.el(), AppMsg::Swallow).el();
    let backdrop = column(vec![])
        .flex(1, tappable(spacer_el(), AppMsg::Dismiss).el())
        .push(sheet)
        .el();
    overlay(vec![page, backdrop]).el()
}

// ---------------------------------------------------------------- logs

pub fn logs_view(app: &mut App) -> E {
    let mut list = crate::screens::paged_list(app);
    let m = &app.settings.dev;
    if m.logs.is_empty() {
        list = list.item(note("The log is empty.", BODY.color(INK_2)));
    }
    for line in &m.logs {
        list = list.item(
            padding(
                (0, MARGIN, 0, MARGIN),
                sized(None, Some(36), label(line.clone(), CAPTION.color(INK)).lines(1).el()).el(),
            )
            .el(),
        );
    }
    let body = column(vec![header("Logs").back(AppMsg::Back).el(), gap(S as u32)]).flex(1, list.el());
    crate::screens::frame(app, body.el(), None, false)
}

// ---------------------------------------------------------------- orientation and key test

pub fn orientation_view(app: &mut App) -> E {
    use crate::orient as o;
    let mut col = column(vec![header("Orientation").back(AppMsg::Back).el(), gap(S as u32)]);
    if !app.orient.has_accel {
        col = col.push(note("No accelerometer found (needs an eros kernel with the SC7A20 driver)", BODY));
        return crate::screens::frame(app, col.el(), None, false);
    }
    let v = app.orient.view.clone();
    let tenths = |c: i32| format!("{:+.1} m/s\u{b2}", c as f32 / 10.0);
    match (&v.raw, &v.err) {
        (Some(r), _) => {
            for (n, c) in ["x", "y", "z"].iter().zip(r) {
                col = col.push(kv(&format!("Sensor {n}"), &tenths(*c)));
            }
        }
        (None, Some(e)) => col = col.push(note(format!("Could not read the sensor: {e}"), BODY)),
        (None, None) => col = col.push(note("No reading yet.", BODY)),
    }
    if let Some(s) = &v.screen {
        for (n, c) in ["x", "y", "z"].iter().zip(s) {
            col = col.push(kv(&format!("Screen {n}"), &tenths(*c)));
        }
    }
    let (map, source) = o::resolve(app);
    col = col.push(kv("Reading says", v.verdict.map_or("-", |d| d.name())));
    col = col.push(kv("Settled on", v.stable.map_or("-", o::rotation_name)));
    col = col.push(kv("Axis mapping", source.name()));
    col = col.push(kv("Auto-rotate", if crate::rotate::auto(app) { "on" } else { "off" }));
    if map.is_none() {
        let n = if v.learned > 0 { format!(" ({} of {})", v.learned, o::LEARN_SAMPLES) } else { String::new() };
        col = col.push(note(format!("learning: read a few pages in portrait{n}"), BODY));
        if !crate::rotate::auto(app) {
            col = col.push(note("Turn auto-rotate on to learn it.", BODY));
        }
    }
    if let Some(n) = &app.orient.note {
        col = col.push(note(n.clone(), BODY));
    }
    if source == o::Source::Learned {
        col = col.push(padding((M, MARGIN, M, MARGIN), secondary("Forget learned mapping", d(Msg::ForgetMapping)).el()).el());
    }
    crate::screens::frame(app, col.el(), None, false)
}

pub fn key_test_view(app: &mut App) -> E {
    let mut col = column(vec![
        header("Key test").back(AppMsg::Back).el(),
        gap(S as u32),
        note("Press each button once. Expected: page back 109, page forward 104, home 114, power 116. A USB keyboard shows its key, character and modifiers.", BODY),
    ]);
    if app.orient.keys.is_empty() && app.orient.typed.is_empty() {
        col = col.push(note("No key pressed yet.", BODY.color(INK_2)));
    }
    for t in app.orient.typed.iter().take(6) {
        col = col.push(padding((0, MARGIN, 0, MARGIN), sized(None, Some(44), label(t.clone(), BODY).lines(1).el()).el()).el());
    }
    for k in &app.orient.keys {
        col = col.push(padding((0, MARGIN, 0, MARGIN), sized(None, Some(44), label(k.text(), BODY).lines(1).el()).el()).el());
    }
    crate::screens::frame(app, col.el(), None, false)
}

// ---------------------------------------------------------------- screen test

struct Pattern {
    n: usize,
    r: Rect,
}

impl<M> Widget<M> for Pattern {
    fn measure(&mut self, _: &mut Ctx, max_w: u32, max_h: u32) -> (u32, u32) {
        (max_w, max_h)
    }
    fn layout(&mut self, _: &mut Ctx, r: Rect) {
        self.r = r;
    }
    fn draw(&self, cx: &mut Ctx, c: &mut Canvas) {
        let r = self.r;
        match self.n {
            0 => {
                // 16 steps, black at the top, with the level in each band.
                let bh = r.h / 16;
                for i in 0..16u32 {
                    let g = (i * 17) as u8;
                    let band = Rect::new(r.x, r.y + (i * bh) as i32, r.w, bh);
                    c.fill_rect(band, g);
                    let ink = if g < 120 { PAPER } else { INK };
                    cx.text.draw(
                        c,
                        &format!("{i:2}  ({g})"),
                        &CAPTION.color(ink),
                        Rect::new(r.x + 24, band.y + 12, 200, bh.saturating_sub(12)),
                        rosie_ui::widget::TextAlign::Left,
                        Some(1),
                    );
                }
            }
            1 => c.fill_rect(r, INK),
            3 => c.fill_rect(r, PAPER),
            2 => {
                // 16 px checkerboard.
                for y in 0..r.h as i32 {
                    for x in 0..r.w as i32 {
                        let on = ((x / 16) + (y / 16)) % 2 == 0;
                        c.pixels[((r.y + y) as usize) * c.width as usize + (r.x + x) as usize] =
                            if on { INK } else { PAPER };
                    }
                }
            }
            _ => {
                // A ramp, dithered the way images are.
                for y in 0..r.h as i32 {
                    for x in 0..r.w as i32 {
                        let v = (x * 255 / (r.w as i32 - 1).max(1)) as u8;
                        c.pixels[((r.y + y) as usize) * c.width as usize + (r.x + x) as usize] =
                            dither16(v, x as u32, y as u32);
                    }
                }
            }
        }
    }
    fn rect(&self) -> Rect {
        self.r
    }
}

pub fn test_view(app: &mut App) -> E {
    app.pages = TEST_PAGES;
    app.page = app.page.min(TEST_PAGES - 1);
    let n = app.page;
    let content: E = if n == 4 {
        let line = |t: &str, st: TextStyle| -> E {
            sized(
                None,
                Some((st.px() * 1.5) as u32),
                label(t, st).lines(1).el(),
            )
            .el()
        };
        let fox = "The quick brown fox jumps over";
        let sample = column(vec![
            gap(XXL as u32),
            line("Screen test", DISPLAY),
            line("Inter and Literata at reading sizes", BODY),
            line(fox, HEADLINE),
            line(fox, BOOK_TITLE),
            line(fox, BODY_SERIF),
            line(fox, BODY),
            line(fox, CAPTION),
            line(
                "0123456789 \u{201c}quotes\u{201d} \u{2014} \u{2026} \u{e9}\u{e8}\u{fc}\u{f1}",
                BODY,
            ),
            line("Secondary text (68)", BODY.color(INK_2)),
            line("Disabled text (119)", BODY.color(INK_3)),
            line("Rule (170)", BODY.color(LINE)),
        ])
        .gap(S)
        .padding((0, MARGIN, 0, MARGIN));
        column(vec![sample.el()])
            .flex(1, spacer_el())
            .push(
                sized(
                    None,
                    Some(300),
                    Pattern {
                        n: 4,
                        r: Rect::default(),
                    }
                    .el(),
                )
                .el(),
            )
            .el()
    } else {
        Pattern {
            n,
            r: Rect::default(),
        }
        .el()
    };
    tappable(content, d(Msg::TestNext)).el()
}

// ---------------------------------------------------------------- version and device info

pub fn version_view(app: &mut App) -> E {
    let i = app.settings.dev.info.clone();
    let col = column(vec![
        header("Version info").back(AppMsg::Back).el(),
        gap(S as u32),
        kv("Rosie", env!("CARGO_PKG_VERSION")),
        kv("eros", &i.os),
        kv("Kernel", &i.kernel),
        kv("Licence", "AGPL-3.0-or-later"),
        kv("Source code", "https://github.com/tahuffman1s/rosie"),
        kv("Other licences", "/usr/share/licenses"),
    ]);
    crate::screens::frame(app, col.el(), None, false)
}

pub fn info_view(app: &mut App) -> E {
    let m = &app.settings.dev;
    let i = &m.info;
    let mut rows: Vec<(String, String)> = vec![
        ("Model".into(), i.model.clone()),
        ("SoC".into(), i.soc.clone()),
        ("CPU".into(), i.cpu.clone()),
    ];
    if let Some(t) = i.ram_total_kb {
        let free = i
            .ram_free_kb
            .map(|f| format!(", {} free", size(f * 1024)))
            .unwrap_or_default();
        rows.push(("Memory".into(), format!("{}{free}", size(t * 1024))));
    }
    for (n, (name, total, free)) in i.storage.iter().enumerate() {
        rows.push((
            name.clone(),
            format!("{} free of {}", size(*free), size(*total)),
        ));
        // The card sits after the internal storage; its number comes from a worker thread.
        if n == 0 && app.sd.root.is_some() && app.sd.mounted() {
            let v = match app.sd.sd_space {
                Some((t, f)) => format!("{} free of {}", size(f), size(t)),
                None if app.sd.sd_checking() => "Checking\u{2026}".to_string(),
                None => "Unknown".to_string(),
            };
            rows.push(("SD card".into(), v));
        }
    }
    rows.push(("Screen".into(), i.screen.clone()));
    if let Some(mac) = &i.wifi_mac {
        rows.push(("Wi-Fi address".into(), mac.clone()));
    }
    rows.push(("eros".into(), i.os.clone()));
    rows.push(("Kernel".into(), i.kernel.clone()));
    if let Some(u) = i.uptime_s {
        rows.push(("Uptime".into(), duration(u)));
    }
    if let Some(b) = m.battery {
        rows.push((
            "Battery".into(),
            format!(
                "{} %{}",
                b.percent,
                if b.charging { ", charging" } else { "" }
            ),
        ));
    }
    rows.push(("Rosie".into(), env!("CARGO_PKG_VERSION").into()));
    if let Some(s) = &i.serial {
        rows.push(("Serial".into(), s.clone()));
    }
    rows.retain(|r| !r.1.is_empty());
    let list = crate::screens::paged_list(app).items(rows.iter().map(|(k, v)| kv(k, v)));
    let body = column(vec![header("Device info").back(AppMsg::Back).el(), gap(S as u32)]).flex(1, list.el());
    crate::screens::frame(app, body.el(), None, false)
}
