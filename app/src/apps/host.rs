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
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use rosie_platform::eros::input::canonical_code as canonical_key_code;
use rosie_platform::{nav_key, AppInput, Event, Frame, Key, Platform, Rect, Refresh, Waveform};
use rosie_ui::gesture::{Dir, Gesture, Recognizer};
use rosie_ui::pointer::{self as ptr, Out, Pointer};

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

pub struct Host {
    input: Box<dyn AppInput>,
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
        Some(Host::with(input, p, translate_keys))
    }

    pub fn with(input: Box<dyn AppInput>, p: &mut Platform, translate_keys: bool) -> Host {
        let (w, h) = p.display.size();
        if translate_keys {
            p.input.grab_keyboards(true);
        }
        Host { input, ptr: Pointer::new(w, h), w, h, scratch: vec![255; (w * h) as usize], drawn: None, keys: translate_keys, start: Instant::now(), rec: Recognizer::new() }
    }

    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    /// How long Rosie may wait for input before [`tick`](Self::tick) is due.
    pub fn timeout(&self) -> Duration {
        let now = self.now();
        let ms = self.ptr.next_deadline_ms(now).map_or(250, |d| d.saturating_sub(now).clamp(10, 250));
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
        let outs = self.ptr.tick(self.now());
        self.run(p, outs)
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
