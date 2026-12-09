//! Whole-UI rotation by 180 degrees (`display.rotation` 0 or 180). The app always draws,
//! plans and hit-tests in upright coordinates; the frame and refresh rects are turned just
//! before `present`, and touch positions are turned just after the input is read.
use rosie_platform::{Event, Frame, Platform, Rect, Refresh};
use rosie_ui::canvas::Canvas;
use std::io;

/// A rect of a `w` x `h` screen seen from the other side.
pub fn rect(r: Rect, w: u32, h: u32) -> Rect {
    Rect::new(w as i32 - r.x - r.w as i32, h as i32 - r.y - r.h as i32, r.w, r.h)
}

/// A touch event as the upright UI sees it.
pub fn event(rotated: bool, w: u32, h: u32, ev: Event) -> Event {
    match ev {
        Event::Touch { id, phase, x, y, time_ms } if rotated => {
            Event::Touch { id, phase, x: w as i32 - 1 - x, y: h as i32 - 1 - y, time_ms }
        }
        e => e,
    }
}

/// `display.present`, turned when `rotated`.
pub fn present(p: &mut Platform, rotated: bool, c: &Canvas, plan: &[Refresh]) -> io::Result<()> {
    if !rotated {
        return p.display.present(&c.frame(), plan);
    }
    let px: Vec<u8> = c.pixels.iter().rev().copied().collect();
    let frame = Frame { width: c.width, height: c.height, pixels: &px };
    let plan: Vec<Refresh> = plan.iter().map(|r| Refresh { rect: rect(r.rect, c.width, c.height), ..*r }).collect();
    p.display.present(&frame, &plan)
}
