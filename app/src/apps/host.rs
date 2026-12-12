//! While an app process runs: the mouse and the keyboard for it.
//!
//! An app opens the input devices itself and draws on the panel itself, so Rosie's own
//! pointer layer (`crate::pointer`) never sees it. Rosie keeps reading its input while it
//! waits for the app and translates for it, so this works with every app, also builds made
//! before the SDK knew about mice and keyboards:
//!
//! - **Mouse**: the same state machine as on Rosie's screens ([`rosie_ui::pointer`]). Its
//!   touches go to the app through [`AppInput`] (a click is a tap, a drag a swipe, the right
//!   button a long press), the wheel as the page keys, the middle and side buttons as Back.
//!   The cursor is drawn over the app's picture: what is under it is read back from the
//!   panel, and put back when it moves on unless the app has drawn there meanwhile.
//! - **Quick settings**: a swipe down from the top edge or a tap on the status bar (finger
//!   or mouse) is reported to the caller ([`Host::event`] returns true), which shows Rosie's
//!   panel over the app ([`super::quick_over`]). The app sees that touch too; a tap on its
//!   status bar does nothing there.
//! - **Keyboard**: an app built with an SDK that has [`rosie_app::RosieApp::typed`] (its
//!   binary carries [`rosie_app::SDK_INPUT_MARK`]) reads the keyboard itself, and Rosie
//!   leaves it alone. An older app would only see raw key codes, some of them meaning the
//!   wrong thing to it (Page Up is "page forward" in its table); for it Rosie takes the
//!   keyboards ([`rosie_platform::Input::grab_keyboards`]) and sends the keys it knows:
//!   arrows, Page Up/Down and Space as page keys, Enter, Esc as Back, Home, Menu.
//! - **On-screen keyboard**: Rosie's own, in every app ([`SoftKeyboard`]). An app asks for it
//!   through `ROSIE_KEYBOARD` and leaves a band of the screen free
//!   ([`rosie_app::keyboard`]); Rosie draws the keyboard there, shows the pressed key, keeps
//!   Shift and the symbol pages, and sends the keys through [`AppInput::soft_key`]. The app
//!   sees the touches on the band too and ignores them.
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rosie_platform::eros::input::canonical_code as canonical_key_code;
use rosie_app::keyboard::Request;
use rosie_platform::{nav_key, AppInput, Event, Frame, Key, Platform, Rect, Refresh, SoftKey, TouchPhase, Waveform};
use rosie_ui::canvas::Canvas;
use rosie_ui::gesture::{Dir, Gesture, Recognizer};
use rosie_ui::pointer::{self as ptr, Out, Pointer};
use rosie_ui::text::Text;
use rosie_ui::theme::PAPER;
use rosie_ui::widget::{self, keyboard, El, ElExt, KeyPress, KeyboardState, KEYBOARD_H};

/// Does the app at `exec` read USB keyboards itself (new SDK)?
pub fn reads_keyboard(exec: &Path) -> bool {
    let Ok(bytes) = std::fs::read(exec) else { return false };
    let mark = rosie_app::SDK_INPUT_MARK;
    bytes.windows(mark.len()).any(|w| w == mark)
}

/// The cursor as drawn over the app.
struct Drawn {
    rect: Rect,
    /// The app's pixels under it.
    under: Vec<u8>,
    /// What we put there (to see whether the app drew over it since).
    ours: Vec<u8>,
}

/// How far (px) a finger may move on a key and still press it.
const KEY_SLOP: i32 = 36;
/// After input, the app may ask for the keyboard: look for its request this often (ms)...
const ASK_FAST_MS: u64 = 30;
/// ...for this long (ms). Otherwise every [`Host::timeout`].
const ASK_FAST_FOR_MS: u64 = 1500;

/// What the app asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Asked {
    top: i32,
    cursor_keys: bool,
    enter_label: Option<String>,
}

/// The key under a finger.
struct Pressed {
    id: u32,
    key: KeyPress,
    rect: Rect,
    at: (i32, i32),
}

/// Rosie's on-screen keyboard over the app (see the module text).
pub struct SoftKeyboard {
    path: PathBuf,
    /// The app's requests arrive here.
    fifo: File,
    partial: Vec<u8>,
    asked: Option<Asked>,
    state: KeyboardState,
    /// Made when the keyboard is first drawn.
    text: Option<Text>,
    /// The keyboard as drawn, in a picture of the whole screen, and its keys.
    picture: Option<(Canvas, El<KeyPress>)>,
    pressed: Option<Pressed>,
}

impl SoftKeyboard {
    /// A place for the app's requests. Fails where FIFOs cannot be made.
    pub fn create(dir: &Path) -> io::Result<SoftKeyboard> {
        let path = dir.join(format!("rosie-keyboard-{}", std::process::id()));
        let fifo = rosie_platform::read_fifo(&path)?;
        Ok(SoftKeyboard { path, fifo, partial: Vec::new(), asked: None, state: KeyboardState::default(), text: None, picture: None, pressed: None })
    }

    /// What `ROSIE_KEYBOARD` is for the app.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn band(&self, w: u32) -> Option<Rect> {
        self.asked.as_ref().map(|a| Rect::new(0, a.top, w, KEYBOARD_H))
    }

    /// The requests the app wrote since the last call.
    fn requests(&mut self) -> Vec<Request> {
        let mut chunk = [0u8; 512];
        loop {
            match self.fifo.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => self.partial.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break, // nothing there (WouldBlock)
            }
        }
        let mut out = Vec::new();
        while let Some(end) = self.partial.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.partial.drain(..=end).collect();
            if let Some(r) = Request::parse(&String::from_utf8_lossy(&line)) {
                out.push(r);
            }
        }
        // A writer that never ends its line does not get to fill the memory.
        if self.partial.len() > 4096 {
            self.partial.clear();
        }
        out
    }

    /// Draw the keyboard as asked for into a picture of the screen.
    fn render(&mut self, w: u32, h: u32) {
        let Some(a) = self.asked.clone() else {
            self.picture = None;
            return;
        };
        let mut kb = keyboard(self.state, |k: KeyPress| k).cursor_keys(a.cursor_keys);
        if let Some(l) = &a.enter_label {
            kb = kb.enter_label(l.clone());
        }
        let mut el: El<KeyPress> = kb.el();
        let band = Rect::new(0, a.top, w, KEYBOARD_H);
        let mut c = Canvas::new(w, h);
        c.fill_rect(band, PAPER);
        let mut cx = widget::Ctx { text: self.text.get_or_insert_with(Text::new) };
        el.layout(&mut cx, band);
        el.draw(&mut cx, &mut c);
        self.picture = Some((c, el));
    }
}

impl Drop for SoftKeyboard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

pub struct Host {
    input: Box<dyn AppInput>,
    /// Rosie's keyboard for the app; `None` where it cannot be offered (the app then draws
    /// the keyboard its SDK has).
    kb: Option<SoftKeyboard>,
    /// Look for keyboard requests often until then (ms).
    ask_fast_until: u64,
    ptr: Pointer,
    w: u32,
    h: u32,
    /// A screen-size scratch frame (only the cursor's area is ever shown from it).
    scratch: Vec<u8>,
    drawn: Option<Drawn>,
    /// Keyboards are translated (old app); else the app reads them itself.
    keys: bool,
    start: Instant,
    /// Watches the touches (the app reads them itself) for the quick settings gesture.
    rec: Recognizer,
}

impl Host {
    /// Before the app starts (its input bridge must exist when the app opens its devices).
    /// `None` when the platform cannot feed an app (the sim).
    pub fn start(p: &mut Platform, translate_keys: bool) -> Option<Host> {
        let input = match p.input.app_input() {
            Ok(Some(i)) => i,
            Ok(None) => return None,
            Err(e) => {
                eprintln!("rosie: app input bridge: {e}");
                return None;
            }
        };
        let mut h = Host::with(input, p, translate_keys);
        match SoftKeyboard::create(&std::env::temp_dir()) {
            Ok(kb) => h.kb = Some(kb),
            Err(e) => eprintln!("rosie: keyboard for the app: {e}"),
        }
        Some(h)
    }

    /// What `ROSIE_KEYBOARD` is for the app (`None`: Rosie's keyboard is not on offer).
    pub fn keyboard_path(&self) -> Option<&Path> {
        self.kb.as_ref().map(|k| k.path())
    }

    pub fn with(input: Box<dyn AppInput>, p: &mut Platform, translate_keys: bool) -> Host {
        let (w, h) = p.display.size();
        if translate_keys {
            p.input.grab_keyboards(true);
        }
        Host { input, kb: None, ask_fast_until: 0, ptr: Pointer::new(w, h), w, h, scratch: vec![255; (w * h) as usize], drawn: None, keys: translate_keys, start: Instant::now(), rec: Recognizer::new() }
    }

    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    /// How long Rosie may wait for input before [`tick`](Self::tick) is due.
    pub fn timeout(&self) -> Duration {
        let now = self.now();
        let ms = self.ptr.next_deadline_ms(now).map_or(250, |d| d.saturating_sub(now).clamp(10, 250));
        let ms = if self.kb.is_some() && now < self.ask_fast_until { ms.min(ASK_FAST_MS) } else { ms };
        Duration::from_millis(ms)
    }

    /// Does this touch end the gesture that opens the quick settings?
    fn opens_quick(&mut self, ev: &Event) -> bool {
        self.rec.feed(ev).iter().any(|g| match *g {
            Gesture::Tap { y, .. } => y < rosie_ui::theme::STATUS_H as i32,
            Gesture::Swipe { dir: Dir::Down, y, .. } => y < crate::app::QUICK_EDGE,
            _ => false,
        })
    }

    /// `true`: the user asked for the quick settings.
    pub fn event(&mut self, p: &mut Platform, ev: Event) -> bool {
        // What the app does with this may be to ask for the keyboard, or to put it away.
        self.ask_fast_until = self.now() + ASK_FAST_FOR_MS;
        if let Event::Touch { id, phase, x, y, .. } = ev {
            self.key_touch(p, id, phase, x, y);
        }
        match ev {
            Event::Pointer { ev, .. } => {
                let outs = self.ptr.feed(ev, self.now(), false);
                return self.run(p, outs);
            }
            Event::Touch { .. } => return self.opens_quick(&ev),
            Event::Typed { code, down: true, mods, .. } if self.keys => {
                if let Some(c) = nav_key(code, mods).and_then(canonical_key_code) {
                    self.send_key(c);
                }
            }
            // Bezel keys, keyboards of new apps: the app reads those itself.
            _ => {}
        }
        false
    }

    /// `true`: as for [`event`](Self::event).
    pub fn tick(&mut self, p: &mut Platform) -> bool {
        self.keyboard_requests(p);
        let outs = self.ptr.tick(self.now());
        self.run(p, outs)
    }

    /// Do what the app asked of the keyboard since the last look.
    fn keyboard_requests(&mut self, p: &mut Platform) {
        let Some(kb) = self.kb.as_mut() else { return };
        let mut redraw = false;
        for r in kb.requests() {
            match r {
                Request::Show { top, cursor_keys, enter_label } => {
                    let a = Asked { top: top.clamp(0, self.h.saturating_sub(KEYBOARD_H) as i32), cursor_keys, enter_label };
                    if kb.asked.is_none() {
                        // A keyboard that comes up starts on its letters.
                        kb.state = KeyboardState::default();
                    }
                    if kb.asked.as_ref() != Some(&a) {
                        kb.asked = Some(a);
                        kb.pressed = None;
                        redraw = true;
                    }
                }
                // The app draws those rows itself now.
                Request::Hide => {
                    kb.asked = None;
                    kb.picture = None;
                    kb.pressed = None;
                    redraw = false;
                }
            }
        }
        if redraw {
            self.show_keyboard(p);
        }
    }

    /// Draw the whole keyboard on the panel.
    fn show_keyboard(&mut self, p: &mut Platform) {
        let (w, h) = (self.w, self.h);
        let Some(kb) = self.kb.as_mut() else { return };
        kb.render(w, h);
        let (Some((c, _)), Some(band)) = (&kb.picture, kb.band(w)) else { return };
        if let Err(e) = p.display.present(&c.frame(), &[Refresh { rect: band, waveform: Waveform::Gl16, full: false }]) {
            eprintln!("rosie: keyboard over app: {e}");
        }
    }

    /// A finger (or the mouse as one) on the screen: does it press a key of the keyboard?
    fn key_touch(&mut self, p: &mut Platform, id: u32, phase: TouchPhase, x: i32, y: i32) {
        let w = self.w;
        let Some(kb) = self.kb.as_mut() else { return };
        let Some(band) = kb.band(w) else { return };
        match phase {
            TouchPhase::Down => {
                if kb.pressed.is_some() || !band.contains(x, y) {
                    return;
                }
                let Some((c, el)) = &kb.picture else { return };
                let Some((key, rect)) = el.tap(x, y) else { return };
                // The pressed key shows at once, as on Rosie's own screens.
                let mut inv = Canvas::new(c.width, c.height);
                inv.pixels.copy_from_slice(&c.pixels);
                inv.invert_rect(rect);
                let wf = if p.display.caps().fast { Waveform::Fast } else { Waveform::Du };
                if let Err(e) = p.display.present(&inv.frame(), &[Refresh { rect, waveform: wf, full: false }]) {
                    eprintln!("rosie: keyboard over app: {e}");
                }
                kb.pressed = Some(Pressed { id, key, rect, at: (x, y) });
            }
            TouchPhase::Move => {
                let Some(pr) = &kb.pressed else { return };
                if pr.id == id && ((x - pr.at.0).abs() > KEY_SLOP || (y - pr.at.1).abs() > KEY_SLOP) {
                    // Slid off: nothing was typed.
                    let rect = pr.rect;
                    kb.pressed = None;
                    self.release_key(p, rect);
                }
            }
            TouchPhase::Up => {
                let Some(pr) = kb.pressed.take_if(|pr| pr.id == id) else { return };
                if !self.type_key(pr.key) {
                    self.release_key(p, pr.rect);
                } else {
                    // Shift or the page changed: the whole keyboard is drawn anew.
                    self.show_keyboard(p);
                }
            }
        }
    }

    /// The key is no longer pressed: its picture again, in full greys.
    fn release_key(&mut self, p: &mut Platform, rect: Rect) {
        let Some((c, _)) = self.kb.as_ref().and_then(|k| k.picture.as_ref()) else { return };
        if let Err(e) = p.display.present(&c.frame(), &[Refresh { rect, waveform: Waveform::Gl16, full: false }]) {
            eprintln!("rosie: keyboard over app: {e}");
        }
    }

    /// Act on a key of the keyboard. `true`: the keyboard looks different now.
    fn type_key(&mut self, key: KeyPress) -> bool {
        let Some(kb) = self.kb.as_mut() else { return false };
        let before = kb.state;
        let mut send = Vec::new();
        match key {
            KeyPress::Char(_) | KeyPress::Literal(_) | KeyPress::Space | KeyPress::Shift | KeyPress::Symbols | KeyPress::Letters => {
                // The keyboard's own rules: Shift for one capital, twice for caps lock.
                let mut typed = String::new();
                kb.state.apply(key, &mut typed);
                send.extend(typed.chars().map(SoftKey::Char));
            }
            KeyPress::Backspace => send.push(SoftKey::Backspace),
            KeyPress::Enter => send.push(SoftKey::Enter),
            KeyPress::Left => send.push(SoftKey::Left),
            KeyPress::Right => send.push(SoftKey::Right),
            KeyPress::Hide => send.push(SoftKey::Hide),
        }
        let changed = kb.state != before;
        for k in send {
            if let Err(e) = self.input.soft_key(k) {
                eprintln!("rosie: app input: {e}");
            }
        }
        changed
    }

    /// Before Rosie draws over the app: the cursor comes off its picture.
    pub fn hide_cursor(&mut self, p: &mut Platform) {
        if let Err(e) = self.erase(p) {
            eprintln!("rosie: cursor over app: {e}");
        }
    }

    /// The quick settings have closed: what was touched meanwhile was not a gesture here.
    pub fn resume(&mut self) {
        self.rec = Recognizer::new();
        if let Some(kb) = self.kb.as_mut() {
            kb.pressed = None;
        }
    }

    fn send_key(&mut self, code: u16) {
        if let Err(e) = self.input.key(code) {
            eprintln!("rosie: app input: {e}");
        }
    }

    fn run(&mut self, p: &mut Platform, outs: Vec<Out>) -> bool {
        let mut quick = false;
        for o in outs {
            match o {
                Out::Cursor { to, .. } => {
                    if let Err(e) = self.cursor(p, to) {
                        eprintln!("rosie: cursor over app: {e}");
                    }
                }
                Out::Touch { phase, x, y, time_ms } => {
                    if let Err(e) = self.input.touch(phase, x, y) {
                        eprintln!("rosie: app input: {e}");
                    }
                    self.key_touch(p, ptr::TOUCH_ID, phase, x, y);
                    quick |= self.opens_quick(&Event::Touch { id: ptr::TOUCH_ID, phase, x, y, time_ms });
                }
                Out::Back => {
                    if let Some(c) = canonical_key_code(Key::Back) {
                        self.send_key(c);
                    }
                }
                Out::Page(d) => {
                    if let Some(c) = canonical_key_code(if d > 0 { Key::PageForward } else { Key::PageBack }) {
                        self.send_key(c);
                    }
                }
            }
        }
        quick
    }

    /// Take the cursor off (if the app has not drawn over it) and draw it at `to`.
    fn cursor(&mut self, p: &mut Platform, to: Option<(i32, i32)>) -> io::Result<()> {
        self.erase(p)?;
        let Some((x, y)) = to else { return Ok(()) };
        let rect = ptr::sprite_rect(x, y, self.w, self.h);
        if rect.is_empty() {
            return Ok(());
        }
        let mut under = vec![0u8; (rect.w * rect.h) as usize];
        if !p.display.read_rect(rect, &mut under)? {
            return Ok(());
        }
        self.put(rect, &under);
        ptr::draw(&mut self.scratch, self.w, self.h, x, y);
        let ours = self.take(rect);
        let wf = if p.display.caps().fast { Waveform::Fast } else { Waveform::Du };
        self.show(p, rect, wf)?;
        self.drawn = Some(Drawn { rect, under, ours });
        Ok(())
    }

    fn erase(&mut self, p: &mut Platform) -> io::Result<()> {
        let Some(d) = self.drawn.take() else { return Ok(()) };
        let mut now = vec![0u8; d.ours.len()];
        if !p.display.read_rect(d.rect, &mut now)? || !same_picture(&now, &d.ours) {
            // The app drew there since: its picture already replaced the cursor.
            return Ok(());
        }
        self.put(d.rect, &d.under);
        self.show(p, d.rect, Waveform::Gl16)
    }

    fn put(&mut self, r: Rect, px: &[u8]) {
        let (w, rw) = (self.w as usize, r.w as usize);
        for (i, y) in (r.y as usize..r.bottom() as usize).enumerate() {
            self.scratch[y * w + r.x as usize..y * w + r.x as usize + rw].copy_from_slice(&px[i * rw..(i + 1) * rw]);
        }
    }

    fn take(&self, r: Rect) -> Vec<u8> {
        let (w, rw) = (self.w as usize, r.w as usize);
        let mut out = Vec::with_capacity(rw * r.h as usize);
        for y in r.y as usize..r.bottom() as usize {
            out.extend_from_slice(&self.scratch[y * w + r.x as usize..y * w + r.x as usize + rw]);
        }
        out
    }

    fn show(&mut self, p: &mut Platform, rect: Rect, waveform: Waveform) -> io::Result<()> {
        let frame = Frame { width: self.w, height: self.h, pixels: &self.scratch };
        p.display.present(&frame, &[Refresh { rect, waveform, full: false }])
    }

    /// The app has ended: give the keyboards back, release a held button. The cursor is
    /// not erased: Rosie redraws the whole screen next.
    pub fn finish(mut self, p: &mut Platform) {
        if self.keys {
            p.input.grab_keyboards(false);
        }
        self.drawn = None;
    }
}

/// The panel still shows `ours`. A panel that keeps what a two-level (Fast) update showed
/// rather than what it was given reads back black and white: those count as the same.
fn same_picture(now: &[u8], ours: &[u8]) -> bool {
    now.len() == ours.len() && now.iter().zip(ours).all(|(&n, &o)| n == o || (n == 0 && o < 128) || (n == 255 && o >= 128))
}

#[cfg(test)]
#[path = "host_tests.rs"]
mod tests;
