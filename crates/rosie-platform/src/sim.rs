//! The computer standing in for the device: a screen kept in memory (written out as
//! PNG on request), and input from a script. Used by tests and by `rosie --sim`.

use crate::{Display, Event, Frame, Input, Platform, Refresh};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::io;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

/// The PB970 in portrait.
pub const WIDTH: u32 = 825;
pub const HEIGHT: u32 = 1200;
pub const DPI: u32 = 150;

/// What a test can look at and drive while the app runs.
#[derive(Default)]
pub struct SimState {
    /// The screen as the panel would show it after every update so far.
    pub screen: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// Every refresh asked for, in order.
    pub refreshes: Vec<Refresh>,
    /// Batches of events still to be delivered; each `poll` hands out one batch.
    pub script: VecDeque<Vec<Event>>,
}

impl SimState {
    /// Write the screen as an 8-bit grey PNG.
    pub fn save_png(&self, path: &Path) -> io::Result<()> {
        let file = std::fs::File::create(path)?;
        let mut enc = png::Encoder::new(io::BufWriter::new(file), self.width, self.height);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().map_err(io::Error::other)?;
        w.write_image_data(&self.screen).map_err(io::Error::other)
    }
}

pub type SimHandle = Rc<RefCell<SimState>>;

struct SimDisplay(SimHandle);

impl Display for SimDisplay {
    fn size(&self) -> (u32, u32) {
        let s = self.0.borrow();
        (s.width, s.height)
    }
    fn dpi(&self) -> u32 {
        DPI
    }
    fn present(&mut self, frame: &Frame, refresh: &[Refresh]) -> io::Result<()> {
        let mut s = self.0.borrow_mut();
        let full = crate::Rect::new(0, 0, s.width, s.height);
        for r in refresh {
            let a = r.rect.intersect(&full);
            for y in a.y..a.bottom() {
                let start = (y as u32 * s.width + a.x as u32) as usize;
                let end = start + a.w as usize;
                s.screen[start..end].copy_from_slice(&frame.pixels[start..end]);
            }
            s.refreshes.push(*r);
        }
        Ok(())
    }
    fn wait_idle(&mut self, _timeout: Duration) -> io::Result<()> {
        Ok(())
    }
}

struct SimInput(SimHandle);

impl Input for SimInput {
    fn poll(&mut self, _timeout: Option<Duration>) -> io::Result<Vec<Event>> {
        Ok(self.0.borrow_mut().script.pop_front().unwrap_or_default())
    }
}

/// A headless device: white screen, no light, battery or power control.
pub fn headless() -> (Platform, SimHandle) {
    let state = Rc::new(RefCell::new(SimState {
        screen: vec![255; (WIDTH * HEIGHT) as usize],
        width: WIDTH,
        height: HEIGHT,
        ..Default::default()
    }));
    let platform = Platform {
        name: "sim",
        display: Box::new(SimDisplay(state.clone())),
        input: Box::new(SimInput(state.clone())),
        light: None,
        battery: None,
        power: None,
    };
    (platform, state)
}
