//! What differs between the device and the computer. Everything above this crate sees
//! a portrait screen of 8-bit grey (0 black .. 255 white), touch in the same
//! coordinates, named keys, and small traits for the light, battery, power and clock.
//!
//! Implementations: `eros` (the PocketBook InkPad Lite running eros) and `sim` (the
//! computer: headless PNG frames and scripted events). Wi-Fi and storage are added by
//! the platform workstream in their own modules, following the same pattern.
//!
//! This file is the contract between the workstreams: change it only in agreement.

use std::io;
use std::time::Duration;

pub mod eros;
pub mod sim;

/// A rectangle in portrait screen coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: u32, h: u32) -> Self {
        Rect { x, y, w, h }
    }
    pub fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0
    }
    pub fn right(&self) -> i32 {
        self.x + self.w as i32
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h as i32
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }
    /// The smallest rectangle holding both (an empty one is ignored).
    pub fn union(&self, o: &Rect) -> Rect {
        if self.is_empty() {
            return *o;
        }
        if o.is_empty() {
            return *self;
        }
        let x = self.x.min(o.x);
        let y = self.y.min(o.y);
        Rect::new(x, y, (self.right().max(o.right()) - x) as u32, (self.bottom().max(o.bottom()) - y) as u32)
    }
    pub fn intersect(&self, o: &Rect) -> Rect {
        let x = self.x.max(o.x);
        let y = self.y.max(o.y);
        let r = self.right().min(o.right());
        let b = self.bottom().min(o.bottom());
        if r <= x || b <= y {
            Rect::default()
        } else {
            Rect::new(x, y, (r - x) as u32, (b - y) as u32)
        }
    }
}

/// The panel's update modes (eros driver: `EROS_WF_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waveform {
    /// Flash the area to white from any state.
    Init,
    /// Fast, to pure black or white only.
    Du,
    /// 16 greys, flashing: clears ghosting.
    Gc16,
    /// 16 greys, less flashing.
    Gl16,
    /// Fastest, black and white only (pressed buttons, dragging).
    A2,
    /// Fast, 4 greys.
    Du4,
}

/// One area to show, and how.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refresh {
    pub rect: Rect,
    pub waveform: Waveform,
    /// Drive every pixel of the area, changed or not (clears ghosting).
    pub full: bool,
}

/// A whole screen of grey, portrait, row-major, `width * height` bytes.
#[derive(Clone, Copy, Debug)]
pub struct Frame<'a> {
    pub width: u32,
    pub height: u32,
    pub pixels: &'a [u8],
}

pub trait Display {
    /// Portrait size in pixels (825 x 1200 on the PB970).
    fn size(&self) -> (u32, u32);
    /// Pixels per inch (150 on the PB970).
    fn dpi(&self) -> u32;
    /// Copy the given areas of `frame` to the panel and start their updates. Must not
    /// wait for the panel.
    fn present(&mut self, frame: &Frame, refresh: &[Refresh]) -> io::Result<()>;
    /// Wait until every update started so far has finished (or the timeout passes).
    fn wait_idle(&mut self, timeout: Duration) -> io::Result<()>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchPhase {
    Down,
    Move,
    Up,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    PageBack,
    PageForward,
    Home,
    Menu,
    Back,
    Enter,
    Power,
    Other(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// One finger (`id` tells fingers apart), in portrait screen coordinates.
    Touch { id: u32, phase: TouchPhase, x: i32, y: i32, time_ms: u64 },
    Key { key: Key, down: bool, time_ms: u64 },
}

pub trait Input {
    /// Events that have arrived, waiting up to `timeout` for the first one (`None`:
    /// wait as long as it takes). An empty list means the timeout passed.
    fn poll(&mut self, timeout: Option<Duration>) -> io::Result<Vec<Event>>;
}

pub trait Light {
    /// Brightness 0..=100 (0 off) and warmth 0..=100 (0 coldest).
    fn set(&mut self, brightness: u8, warmth: u8) -> io::Result<()>;
    fn get(&self) -> (u8, u8);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatteryState {
    pub percent: u8,
    pub charging: bool,
}

pub trait Battery {
    fn state(&self) -> Option<BatteryState>;
}

pub trait Power {
    fn power_off(&mut self) -> io::Result<()>;
    fn reboot(&mut self) -> io::Result<()>;
}

/// Everything Rosie talks to, for one run.
pub struct Platform {
    pub name: &'static str,
    pub display: Box<dyn Display>,
    pub input: Box<dyn Input>,
    pub light: Option<Box<dyn Light>>,
    pub battery: Option<Box<dyn Battery>>,
    pub power: Option<Box<dyn Power>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_union_and_intersect() {
        let a = Rect::new(0, 0, 10, 10);
        let b = Rect::new(5, 5, 10, 10);
        assert_eq!(a.union(&b), Rect::new(0, 0, 15, 15));
        assert_eq!(a.intersect(&b), Rect::new(5, 5, 5, 5));
        assert!(a.intersect(&Rect::new(20, 20, 1, 1)).is_empty());
        assert_eq!(Rect::default().union(&b), b);
    }
}
