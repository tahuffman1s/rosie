//! Turns touch events into gestures (tap, long press, swipe).

use rosie_platform::{Event, TouchPhase};

const SLOP: i32 = 24;
const LONG_PRESS_MS: u64 = 500;
const SWIPE_MIN: i32 = 80;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
    Down { x: i32, y: i32 },
    Tap { x: i32, y: i32 },
    LongPress { x: i32, y: i32 },
    /// `x`, `y` are the start point.
    Swipe { dir: Dir, x: i32, y: i32 },
    /// The finger left the tap slop: undo pressed feedback.
    Cancel,
}

#[derive(Clone, Copy)]
struct Track {
    id: u32,
    x0: i32,
    y0: i32,
    t0: u64,
    moved: bool,
    long: bool,
}

#[derive(Default)]
pub struct Recognizer {
    track: Option<Track>,
}

impl Recognizer {
    pub fn new() -> Self {
        Self::default()
    }

    fn check_long(t: &mut Track, now: u64, out: &mut Vec<Gesture>) {
        if !t.moved && !t.long && now >= t.t0 + LONG_PRESS_MS {
            t.long = true;
            out.push(Gesture::LongPress { x: t.x0, y: t.y0 });
        }
    }

    /// A finger is down (a gesture is being tracked).
    pub fn is_down(&self) -> bool {
        self.track.is_some()
    }

    pub fn feed(&mut self, ev: &Event) -> Vec<Gesture> {
        let mut out = Vec::new();
        let Event::Touch { id, phase, x, y, time_ms } = *ev else {
            return out;
        };
        match phase {
            TouchPhase::Down => {
                if self.track.is_none() {
                    self.track = Some(Track { id, x0: x, y0: y, t0: time_ms, moved: false, long: false });
                    out.push(Gesture::Down { x, y });
                }
            }
            TouchPhase::Move | TouchPhase::Up => {
                let Some(mut t) = self.track.filter(|t| t.id == id) else {
                    return out;
                };
                let (dx, dy) = (x - t.x0, y - t.y0);
                let outside = dx.abs() > SLOP || dy.abs() > SLOP;
                if !outside {
                    Self::check_long(&mut t, time_ms, &mut out);
                } else if !t.moved && !t.long {
                    t.moved = true;
                    out.push(Gesture::Cancel);
                }
                if phase == TouchPhase::Up {
                    self.track = None;
                    if t.long {
                        return out;
                    }
                    if !t.moved && !outside && time_ms < t.t0 + LONG_PRESS_MS {
                        out.push(Gesture::Tap { x: t.x0, y: t.y0 });
                    } else if let Some(dir) = swipe_dir(dx, dy) {
                        out.push(Gesture::Swipe { dir, x: t.x0, y: t.y0 });
                    }
                } else {
                    self.track = Some(t);
                }
            }
        }
        out
    }

    pub fn tick(&mut self, now_ms: u64) -> Vec<Gesture> {
        let mut out = Vec::new();
        if let Some(t) = self.track.as_mut() {
            Self::check_long(t, now_ms, &mut out);
        }
        out
    }

    pub fn next_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        let t = self.track.as_ref()?;
        if t.moved || t.long {
            // Nothing time-based is pending.
            return None;
        }
        Some((t.t0 + LONG_PRESS_MS).saturating_sub(now_ms))
    }
}

fn swipe_dir(dx: i32, dy: i32) -> Option<Dir> {
    let (ax, ay) = (dx.abs(), dy.abs());
    if ax >= SWIPE_MIN && 2 * ax >= 3 * ay {
        Some(if dx < 0 { Dir::Left } else { Dir::Right })
    } else if ay >= SWIPE_MIN && 2 * ay >= 3 * ax {
        Some(if dy < 0 { Dir::Up } else { Dir::Down })
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: u32, phase: TouchPhase, x: i32, y: i32, time_ms: u64) -> Event {
        Event::Touch { id, phase, x, y, time_ms }
    }

    #[test]
    fn tap() {
        let mut r = Recognizer::new();
        assert_eq!(r.feed(&t(1, TouchPhase::Down, 100, 100, 0)), vec![Gesture::Down { x: 100, y: 100 }]);
        assert!(r.feed(&t(1, TouchPhase::Move, 105, 102, 50)).is_empty());
        assert_eq!(r.feed(&t(1, TouchPhase::Up, 105, 102, 100)), vec![Gesture::Tap { x: 100, y: 100 }]);
        assert_eq!(r.next_deadline_ms(100), None);
    }

    #[test]
    fn long_press_via_tick() {
        let mut r = Recognizer::new();
        r.feed(&t(1, TouchPhase::Down, 10, 20, 1000));
        assert_eq!(r.next_deadline_ms(1100), Some(400));
        assert!(r.tick(1400).is_empty());
        assert_eq!(r.tick(1500), vec![Gesture::LongPress { x: 10, y: 20 }]);
        assert!(r.tick(1600).is_empty());
        assert!(r.feed(&t(1, TouchPhase::Up, 10, 20, 1700)).is_empty());
    }

    #[test]
    fn long_press_via_late_up() {
        let mut r = Recognizer::new();
        r.feed(&t(1, TouchPhase::Down, 10, 20, 0));
        assert_eq!(r.feed(&t(1, TouchPhase::Up, 11, 20, 600)), vec![Gesture::LongPress { x: 10, y: 20 }]);
    }

    #[test]
    fn swipes() {
        let cases = [
            (-150, 10, Dir::Left),
            (150, -10, Dir::Right),
            (10, -150, Dir::Up),
            (-10, 150, Dir::Down),
        ];
        for (dx, dy, dir) in cases {
            let mut r = Recognizer::new();
            r.feed(&t(1, TouchPhase::Down, 300, 300, 0));
            assert_eq!(r.feed(&t(1, TouchPhase::Move, 300 + dx / 2, 300 + dy / 2, 50)), vec![Gesture::Cancel]);
            let out = r.feed(&t(1, TouchPhase::Up, 300 + dx, 300 + dy, 100));
            assert_eq!(out, vec![Gesture::Swipe { dir, x: 300, y: 300 }]);
        }
    }

    #[test]
    fn diagonal_ignored() {
        let mut r = Recognizer::new();
        r.feed(&t(1, TouchPhase::Down, 300, 300, 0));
        let out = r.feed(&t(1, TouchPhase::Up, 400, 400, 100));
        assert_eq!(out, vec![Gesture::Cancel]);
    }

    #[test]
    fn second_finger_ignored() {
        let mut r = Recognizer::new();
        r.feed(&t(1, TouchPhase::Down, 100, 100, 0));
        assert!(r.feed(&t(2, TouchPhase::Down, 500, 500, 10)).is_empty());
        assert!(r.feed(&t(2, TouchPhase::Move, 900, 500, 20)).is_empty());
        assert!(r.feed(&t(2, TouchPhase::Up, 900, 500, 30)).is_empty());
        assert_eq!(r.feed(&t(1, TouchPhase::Up, 100, 100, 40)), vec![Gesture::Tap { x: 100, y: 100 }]);
    }

    #[test]
    fn cancel_once_on_slop_exit() {
        let mut r = Recognizer::new();
        r.feed(&t(1, TouchPhase::Down, 100, 100, 0));
        assert_eq!(r.feed(&t(1, TouchPhase::Move, 140, 100, 20)), vec![Gesture::Cancel]);
        assert!(r.feed(&t(1, TouchPhase::Move, 160, 100, 40)).is_empty());
        assert!(r.tick(900).is_empty());
    }

    #[test]
    fn keys_ignored() {
        let mut r = Recognizer::new();
        assert!(r.feed(&Event::Key { key: rosie_platform::Key::Home, down: true, time_ms: 0 }).is_empty());
    }
}
