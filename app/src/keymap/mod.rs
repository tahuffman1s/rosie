//! The button map: `<books>/eros/keymap.toml` (the file the Buttons app writes, format in
//! rosie-apps `docs/keymap.md`). Parsing, validation and the press resolver (short, long,
//! double) live here; `app.rs` feeds raw key events in and runs the actions that come out.

use crate::app::{App, Msg, Screen, Tab};
use crate::screens::reader;
use rosie_platform::{Key, Platform};
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;

pub const SCHEMA: i64 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Context {
    Reader,
    Ui,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Logical {
    PageBack,
    PageForward,
    Home,
    Menu,
    Back,
    Enter,
    Power,
}

impl Logical {
    const ALL: [(&'static str, Logical); 7] = [
        ("page_back", Logical::PageBack),
        ("page_forward", Logical::PageForward),
        ("home", Logical::Home),
        ("menu", Logical::Menu),
        ("back", Logical::Back),
        ("enter", Logical::Enter),
        ("power", Logical::Power),
    ];

    pub fn from_key(k: Key) -> Option<Logical> {
        Some(match k {
            Key::PageBack => Logical::PageBack,
            Key::PageForward => Logical::PageForward,
            Key::Home => Logical::Home,
            Key::Menu => Logical::Menu,
            Key::Back => Logical::Back,
            Key::Enter => Logical::Enter,
            Key::Power => Logical::Power,
            Key::Other(_) => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Press {
    Short,
    Long,
    Double,
}

impl Press {
    const ALL: [(&'static str, Press); 3] = [("short", Press::Short), ("long", Press::Long), ("double", Press::Double)];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    NextPage,
    PrevPage,
    NextChapter,
    PrevChapter,
    Home,
    Menu,
    Back,
    Select,
    ToggleFrontlight,
    RefreshScreen,
    Sleep,
    OpenLibrary,
    /// The power menu: sleep, restart, power off (`crate::power`).
    PowerMenu,
    /// Sound, where the device has it (`crate::audio`); nothing elsewhere.
    VolumeUp,
    VolumeDown,
    ToggleMute,
}

impl Action {
    const ALL: [(&'static str, Action); 17] = [
        ("none", Action::None),
        ("next_page", Action::NextPage),
        ("prev_page", Action::PrevPage),
        ("next_chapter", Action::NextChapter),
        ("prev_chapter", Action::PrevChapter),
        ("home", Action::Home),
        ("menu", Action::Menu),
        ("back", Action::Back),
        ("select", Action::Select),
        ("toggle_frontlight", Action::ToggleFrontlight),
        ("refresh_screen", Action::RefreshScreen),
        ("sleep", Action::Sleep),
        ("open_library", Action::OpenLibrary),
        ("power_menu", Action::PowerMenu),
        ("volume_up", Action::VolumeUp),
        ("volume_down", Action::VolumeDown),
        ("toggle_mute", Action::ToggleMute),
    ];
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keymap {
    pub long_press_ms: u32,
    pub double_press_ms: u32,
    bind: HashMap<(Context, Logical, Press), Action>,
}

impl Default for Keymap {
    fn default() -> Self {
        let mut bind = HashMap::new();
        for ctx in [Context::Reader, Context::Ui] {
            for (k, a) in [
                (Logical::PageBack, Action::PrevPage),
                (Logical::PageForward, Action::NextPage),
                (Logical::Home, Action::Home),
                (Logical::Menu, Action::Menu),
                (Logical::Back, Action::Back),
                (Logical::Enter, Action::Select),
                (Logical::Power, Action::Sleep),
            ] {
                bind.insert((ctx, k, Press::Short), a);
            }
            // Holding the power key opens the power menu. (With a long press bound, the
            // short press acts when the key is let go.)
            bind.insert((ctx, Logical::Power, Press::Long), Action::PowerMenu);
        }
        Keymap { long_press_ms: 600, double_press_ms: 0, bind }
    }
}

impl Keymap {
    pub fn action(&self, ctx: Context, key: Logical, press: Press) -> Action {
        self.bind.get(&(ctx, key, press)).copied().unwrap_or(Action::None)
    }

    /// A `double` action is bound and the window is on: shorts of this key are delayed.
    fn double_bound(&self, ctx: Context, key: Logical) -> bool {
        self.double_press_ms > 0 && self.action(ctx, key, Press::Double) != Action::None
    }

    /// Parse and validate. `Err`: the whole file is rejected (message with line number where
    /// known). `Ok`: the map and the warnings for things ignored.
    pub fn parse(text: &str) -> Result<(Keymap, Vec<String>), String> {
        let doc: toml::Table = text.parse().map_err(|e: toml::de::Error| e.to_string().lines().next().unwrap_or("syntax error").to_string())?;
        let line = |needle: &str| -> String {
            text.lines().position(|l| l.trim_start().starts_with(needle) || l.trim() == format!("[{needle}]")).map(|i| format!("line {}: ", i + 1)).unwrap_or_default()
        };
        match doc.get("version") {
            Some(toml::Value::Integer(v)) if *v <= SCHEMA && *v >= 1 => {}
            Some(toml::Value::Integer(v)) => return Err(format!("{}unsupported version {v}", line("version"))),
            Some(_) => return Err(format!("{}version must be an integer", line("version"))),
            None => return Err("missing version".into()),
        }
        let mut map = Keymap::default();
        let mut warn = Vec::new();
        for (name, val) in &doc {
            match (name.as_str(), val) {
                ("version", _) => {}
                ("settings", toml::Value::Table(t)) => {
                    for (k, v) in t {
                        let n = match v {
                            toml::Value::Integer(n) => *n,
                            _ => return Err(format!("{}{k} must be an integer", line(k))),
                        };
                        match k.as_str() {
                            "long_press_ms" if (200..=3000).contains(&n) => map.long_press_ms = n as u32,
                            "double_press_ms" if n == 0 || (100..=1000).contains(&n) => map.double_press_ms = n as u32,
                            "long_press_ms" | "double_press_ms" => return Err(format!("{}{k} = {n} out of range", line(k))),
                            _ => warn.push(format!("{}unknown setting \"{k}\" ignored", line(k))),
                        }
                    }
                }
                ("reader" | "ui", toml::Value::Table(t)) => {
                    let ctx = if name == "reader" { Context::Reader } else { Context::Ui };
                    for (kname, kv) in t {
                        let Some(&(_, key)) = Logical::ALL.iter().find(|(n, _)| n == kname) else {
                            warn.push(format!("{}unknown key \"{kname}\" in [{name}] ignored", line(kname)));
                            continue;
                        };
                        let toml::Value::Table(presses) = kv else {
                            return Err(format!("{}{kname} needs .short/.long/.double bindings", line(kname)));
                        };
                        for (pname, pv) in presses {
                            let toml::Value::String(a) = pv else {
                                return Err(format!("{}{kname}.{pname} must be a string", line(kname)));
                            };
                            let Some(&(_, press)) = Press::ALL.iter().find(|(n, _)| n == pname) else {
                                warn.push(format!("{}unknown press \"{pname}\" for {kname} ignored", line(kname)));
                                continue;
                            };
                            match Action::ALL.iter().find(|(n, _)| n == a) {
                                Some(&(_, act)) => {
                                    map.bind.insert((ctx, key, press), act);
                                }
                                None => warn.push(format!("{}unknown action \"{a}\" for {kname}.{pname} ignored", line(kname))),
                            }
                        }
                    }
                }
                ("settings" | "reader" | "ui", _) => return Err(format!("{}[{name}] must be a section", line(name))),
                _ => warn.push(format!("{}unknown section or key \"{name}\" ignored", line(name))),
            }
        }
        Ok((map, warn))
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct KeyState {
    down_at: Option<u64>,
    /// The long press already ran.
    done: bool,
    second: bool,
    pending_short: Option<u64>,
}

/// The map plus the press state machine. Times are the input's `time_ms`.
pub struct Keys {
    pub map: Keymap,
    state: HashMap<Logical, KeyState>,
}

impl Default for Keys {
    fn default() -> Self {
        Keys { map: Keymap::default(), state: HashMap::new() }
    }
}

pub fn file(p: &Platform) -> PathBuf {
    file_in(&p.system.paths())
}

pub fn file_in(paths: &rosie_platform::Paths) -> PathBuf {
    let data = paths.data.clone();
    data.parent().map(|d| d.to_path_buf()).unwrap_or(data).join("keymap.toml")
}

/// Read the file: missing means defaults; a bad file is logged and means defaults.
pub fn load_map(path: &std::path::Path) -> Keymap {
    let Ok(text) = std::fs::read_to_string(path) else { return Keymap::default() };
    match Keymap::parse(&text) {
        Ok((m, warn)) => {
            for w in warn {
                eprintln!("rosie: keymap: {w}");
            }
            m
        }
        Err(e) => {
            eprintln!("rosie: keymap: {}: {e}; using defaults", path.display());
            Keymap::default()
        }
    }
}

/// Load at start (`App::new`) and again when an app exits.
pub fn reload(app: &mut App, p: &Platform) {
    app.keys.map = load_map(&file(p));
    app.keys.state.clear();
}

pub fn context(screen: &Screen) -> Context {
    if matches!(screen, Screen::Reader(_)) {
        Context::Reader
    } else {
        Context::Ui
    }
}

impl Keys {
    pub fn with_map(map: Keymap) -> Keys {
        Keys { map, state: HashMap::new() }
    }

    /// One key event; returns the actions that are due.
    pub fn feed(&mut self, key: Key, down: bool, t: u64, ctx: Context) -> Vec<Action> {
        let Some(k) = Logical::from_key(key) else { return vec![] };
        let mut out = self.tick(t, ctx);
        let act = |s: &Keymap, pr| s.action(ctx, k, pr);
        let long_b = act(&self.map, Press::Long) != Action::None;
        let dbl_b = self.map.double_bound(ctx, k);
        let window = self.map.double_press_ms as u64;
        let long_ms = self.map.long_press_ms as u64;
        let short = act(&self.map, Press::Short);
        let long = act(&self.map, Press::Long);
        let dbl = act(&self.map, Press::Double);
        let st = self.state.entry(k).or_default();
        if down {
            if st.down_at.is_some() {
                return out; // auto-repeat of a held key
            }
            st.done = false;
            st.second = dbl_b && st.pending_short.is_some_and(|p| t.saturating_sub(p) <= window);
            if st.second {
                st.pending_short = None;
                st.down_at = Some(t);
            } else if !long_b && !dbl_b {
                // Nothing else is bound: act at once, as before (key repeat repeats).
                out.push(short);
            } else {
                st.down_at = Some(t);
            }
        } else if let Some(t0) = st.down_at.take() {
            let held = t.saturating_sub(t0);
            let second = std::mem::take(&mut st.second);
            if st.done {
            } else if second {
                out.push(dbl);
            } else if long_b && held >= long_ms {
                out.push(long);
            } else if dbl_b {
                st.pending_short = Some(t);
            } else {
                out.push(short);
            }
        }
        out.retain(|a| *a != Action::None);
        out
    }

    /// Actions that became due at `now` (long press while held, delayed short).
    pub fn tick(&mut self, now: u64, ctx: Context) -> Vec<Action> {
        let long_ms = self.map.long_press_ms as u64;
        let window = self.map.double_press_ms as u64;
        let mut due: Vec<(u64, Logical, Action)> = Vec::new();
        for (&k, st) in self.state.iter_mut() {
            if let Some(t0) = st.down_at {
                let long = self.map.action(ctx, k, Press::Long);
                if !st.done && !st.second && long != Action::None && now.saturating_sub(t0) >= long_ms {
                    st.done = true;
                    due.push((t0 + long_ms, k, long));
                }
            }
            if let Some(t) = st.pending_short {
                if st.down_at.is_none() && now.saturating_sub(t) > window {
                    st.pending_short = None;
                    due.push((t + window, k, self.map.action(ctx, k, Press::Short)));
                }
            }
        }
        due.sort_by_key(|d| (d.0, d.1));
        due.into_iter().map(|d| d.2).filter(|a| *a != Action::None).collect()
    }

    /// Milliseconds from `now` until `tick` will produce something, if anything is pending.
    pub fn next_deadline_ms(&self, now: u64, ctx: Context) -> Option<u64> {
        let long_ms = self.map.long_press_ms as u64;
        let window = self.map.double_press_ms as u64;
        self.state
            .iter()
            .flat_map(|(&k, st)| {
                let a = st.down_at.filter(|_| !st.done && !st.second && self.map.action(ctx, k, Press::Long) != Action::None).map(|t| t + long_ms);
                let b = st.pending_short.filter(|_| st.down_at.is_none()).map(|t| t + window + 1);
                [a, b]
            })
            .flatten()
            .min()
            .map(|d| d.saturating_sub(now))
    }
}

/// Run one action (the one place that maps actions to Rosie's messages).
pub fn run(app: &mut App, p: &mut Platform, action: Action) -> io::Result<()> {
    let reading = context(&app.screen) == Context::Reader;
    // Over the power menu the keys only work the menu: power again or anything else puts
    // it away.
    if app.power.open {
        return match action {
            Action::None | Action::Select => Ok(()),
            _ => app.dispatch(p, Msg::Power(crate::power::Msg::Close)),
        };
    }
    let msg = match action {
        Action::None | Action::Select => return Ok(()),
        Action::NextPage | Action::PrevPage if reading && app.readx.zones.swap_keys => {
            if action == Action::NextPage { Msg::PagePrev } else { Msg::PageNext }
        }
        Action::NextPage => Msg::PageNext,
        Action::PrevPage => Msg::PagePrev,
        Action::NextChapter | Action::PrevChapter if reading => {
            let d = if action == Action::NextChapter { 1 } else { -1 };
            let c = reader::chapter(app, d);
            return app.redraw(p, c).map(|_| ());
        }
        Action::NextChapter => Msg::PageNext,
        Action::PrevChapter => Msg::PagePrev,
        Action::Home => Msg::Tab(Tab::Home),
        Action::Menu if reading => Msg::ReaderMenu,
        Action::Menu => Msg::Quick(crate::quick::Msg::Toggle),
        Action::Back => Msg::Back,
        Action::ToggleFrontlight => Msg::ToggleLight,
        Action::RefreshScreen => {
            app.force_full();
            return app.redraw(p, rosie_ui::refresh::Change::Content).map(|_| ());
        }
        Action::Sleep => return crate::settings::power_key(app, p),
        Action::OpenLibrary => Msg::Tab(Tab::Library),
        Action::PowerMenu => Msg::Power(crate::power::Msg::Open),
        Action::VolumeUp | Action::VolumeDown | Action::ToggleMute if !app.audio.ready() => return Ok(()),
        Action::VolumeUp => crate::audio::step_msg(crate::audio::KEY_STEP),
        Action::VolumeDown => crate::audio::step_msg(-crate::audio::KEY_STEP),
        Action::ToggleMute => crate::audio::mute_msg(),
    };
    app.dispatch(p, msg)
}

#[cfg(test)]
mod tests;
