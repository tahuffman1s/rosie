//! Vector line icons (docs/streams/B-design.md, "Icons"): 24-unit grid, 2-unit stroke,
//! round caps and joins, drawn centred in the largest square that fits the rect.
use crate::canvas::Canvas;
use crate::Rect;
use tiny_skia::{Path, PathBuilder};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Home, Library, Settings, Search, Back, Forward, ChevronRight, Close, More, Sort,
    Filter, Grid, List, Author, Series, Sun, Warmth, Wifi, WifiOff,
    /// Battery outline filled to the given percent.
    Battery(u8),
    Charging, Check, Bookmark, Book, Plus, Minus,
    Backspace, Shift, ShiftLock, Enter, Eye, EyeOff, ChevronDown,
    Airplane, Rotate, Refresh, Moon, Font, Apps, Store, Download, Trash, Link, Clock, Globe,
    Note, Highlight, Dictionary, ZoomIn, ZoomOut, Crop, Columns, Contrast, Export, Stats, Star,
    Power, Lock,
}

/// Path builder in 24-unit icon coordinates.
struct B {
    pb: PathBuilder,
    ox: f32,
    oy: f32,
    s: f32,
}

impl B {
    fn x(&self, v: f32) -> f32 {
        self.ox + v * self.s
    }
    fn y(&self, v: f32) -> f32 {
        self.oy + v * self.s
    }
    fn m(&mut self, x: f32, y: f32) -> &mut Self {
        let (x, y) = (self.x(x), self.y(y));
        self.pb.move_to(x, y);
        self
    }
    fn l(&mut self, x: f32, y: f32) -> &mut Self {
        let (x, y) = (self.x(x), self.y(y));
        self.pb.line_to(x, y);
        self
    }
    fn c(&mut self, a: f32, b: f32, c: f32, d: f32, e: f32, f: f32) -> &mut Self {
        let v = [self.x(a), self.y(b), self.x(c), self.y(d), self.x(e), self.y(f)];
        self.pb.cubic_to(v[0], v[1], v[2], v[3], v[4], v[5]);
        self
    }
    fn z(&mut self) -> &mut Self {
        self.pb.close();
        self
    }
    fn poly(&mut self, pts: &[(f32, f32)], close: bool) -> &mut Self {
        for (i, &(x, y)) in pts.iter().enumerate() {
            if i == 0 {
                self.m(x, y);
            } else {
                self.l(x, y);
            }
        }
        if close {
            self.z();
        }
        self
    }
    /// Arc as a polyline; angles in degrees, 0 = right, -90 = up (y down).
    fn arc(&mut self, cx: f32, cy: f32, r: f32, a0: f32, a1: f32) -> &mut Self {
        let n = 24;
        for i in 0..=n {
            let a = (a0 + (a1 - a0) * i as f32 / n as f32).to_radians();
            let (x, y) = (cx + r * a.cos(), cy + r * a.sin());
            if i == 0 {
                self.m(x, y);
            } else {
                self.l(x, y);
            }
        }
        self
    }
    fn rrect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32) -> &mut Self {
        let k = r * (1.0 - 0.552_284_75);
        self.m(x + r, y);
        self.l(x + w - r, y);
        self.c(x + w - k, y, x + w, y + k, x + w, y + r);
        self.l(x + w, y + h - r);
        self.c(x + w, y + h - k, x + w - k, y + h, x + w - r, y + h);
        self.l(x + r, y + h);
        self.c(x + k, y + h, x, y + h - k, x, y + h - r);
        self.l(x, y + r);
        self.c(x, y + k, x + k, y, x + r, y);
        self.z()
    }
    fn done(self) -> Option<Path> {
        self.pb.finish()
    }
}

/// Draw `icon` centred in `r` (square side = min(w, h)) in `grey`.
pub fn draw(c: &mut Canvas, icon: Icon, r: Rect, grey: u8) {
    let side = r.w.min(r.h) as f32;
    if side < 1.0 {
        return;
    }
    let s = side / 24.0;
    let ox = r.x as f32 + (r.w as f32 - side) / 2.0;
    let oy = r.y as f32 + (r.h as f32 - side) / 2.0;
    let sw = 2.0 * s;
    let new = || B { pb: PathBuilder::new(), ox, oy, s };
    // Stroke one path built by `f`.
    let stroke = |c: &mut Canvas, f: &dyn Fn(&mut B)| {
        let mut b = new();
        f(&mut b);
        if let Some(p) = b.done() {
            c.stroke_path(&p, sw, grey);
        }
    };
    let dot = |c: &mut Canvas, x: f32, y: f32, rad: f32| {
        c.fill_circle(ox + x * s, oy + y * s, rad * s, grey);
    };

    match icon {
        Icon::Home => {
            stroke(c, &|b| {
                b.poly(&[(3.0, 11.0), (12.0, 3.5), (21.0, 11.0)], false);
                b.poly(&[(5.5, 9.5), (5.5, 20.5), (18.5, 20.5), (18.5, 9.5)], false);
                b.poly(&[(10.0, 20.5), (10.0, 14.5), (14.0, 14.5), (14.0, 20.5)], false);
            });
        }
        Icon::Library => {
            stroke(c, &|b| {
                b.rrect(3.5, 4.0, 5.0, 17.0, 1.0);
                b.rrect(10.0, 6.5, 4.5, 14.5, 1.0);
                b.poly(&[(16.0, 21.0), (20.0, 21.0), (21.5, 7.5), (17.5, 7.0)], true);
            });
        }
        Icon::Settings => {
            stroke(c, &|b| {
                let mut pts = Vec::new();
                for i in 0..8 {
                    let a = i as f32 * 45.0;
                    for (da, rad) in [(-14.0f32, 7.6f32), (-8.0, 9.8), (8.0, 9.8), (14.0, 7.6)] {
                        let t = (a + da).to_radians();
                        pts.push((12.0 + rad * t.cos(), 12.0 + rad * t.sin()));
                    }
                }
                b.poly(&pts, true);
            });
            c.stroke_circle(ox + 12.0 * s, oy + 12.0 * s, 3.0 * s, sw, grey);
        }
        Icon::Search => {
            c.stroke_circle(ox + 10.5 * s, oy + 10.5 * s, 7.0 * s, sw, grey);
            c.line(ox + 15.7 * s, oy + 15.7 * s, ox + 21.0 * s, oy + 21.0 * s, sw, grey);
        }
        Icon::Back => stroke(c, &|b| {
            b.poly(&[(15.0, 4.0), (7.0, 12.0), (15.0, 20.0)], false);
        }),
        Icon::Forward => stroke(c, &|b| {
            b.poly(&[(7.5, 2.5), (17.0, 12.0), (7.5, 21.5)], false);
        }),
        Icon::ChevronRight => stroke(c, &|b| {
            b.poly(&[(9.0, 6.0), (15.0, 12.0), (9.0, 18.0)], false);
        }),
        Icon::Close => {
            c.line(ox + 5.0 * s, oy + 5.0 * s, ox + 19.0 * s, oy + 19.0 * s, sw, grey);
            c.line(ox + 19.0 * s, oy + 5.0 * s, ox + 5.0 * s, oy + 19.0 * s, sw, grey);
        }
        Icon::More => {
            for x in [5.0, 12.0, 19.0] {
                dot(c, x, 12.0, 1.9);
            }
        }
        Icon::Sort => stroke(c, &|b| {
            b.poly(&[(7.0, 20.0), (7.0, 4.0)], false);
            b.poly(&[(3.0, 8.0), (7.0, 4.0), (11.0, 8.0)], false);
            b.poly(&[(17.0, 4.0), (17.0, 20.0)], false);
            b.poly(&[(13.0, 16.0), (17.0, 20.0), (21.0, 16.0)], false);
        }),
        Icon::Filter => stroke(c, &|b| {
            b.poly(&[(3.0, 4.5), (21.0, 4.5), (14.0, 12.5), (14.0, 19.5), (10.0, 17.5), (10.0, 12.5)], true);
        }),
        Icon::Grid => stroke(c, &|b| {
            for (x, y) in [(4.0, 4.0), (14.0, 4.0), (4.0, 14.0), (14.0, 14.0)] {
                b.rrect(x, y, 6.0, 6.0, 1.5);
            }
        }),
        Icon::List => {
            stroke(c, &|b| {
                for y in [6.0, 12.0, 18.0] {
                    b.poly(&[(9.5, y), (20.0, y)], false);
                }
            });
            for y in [6.0, 12.0, 18.0] {
                dot(c, 4.5, y, 1.4);
            }
        }
        Icon::Author => stroke(c, &|b| {
            b.arc(12.0, 8.0, 4.0, 0.0, 360.0).z();
            b.m(4.5, 21.0);
            b.c(4.5, 16.5, 7.5, 14.5, 12.0, 14.5);
            b.c(16.5, 14.5, 19.5, 16.5, 19.5, 21.0);
        }),
        Icon::Series => stroke(c, &|b| {
            b.poly(&[(12.0, 3.0), (3.0, 7.5), (12.0, 12.0), (21.0, 7.5)], true);
            b.poly(&[(3.0, 12.0), (12.0, 16.5), (21.0, 12.0)], false);
            b.poly(&[(3.0, 16.5), (12.0, 21.0), (21.0, 16.5)], false);
        }),
        Icon::Sun => {
            c.stroke_circle(ox + 12.0 * s, oy + 12.0 * s, 4.5 * s, sw, grey);
            for i in 0..8 {
                let t = (i as f32 * 45.0).to_radians();
                let (co, si) = (t.cos(), t.sin());
                c.line(
                    ox + (12.0 + 8.0 * co) * s,
                    oy + (12.0 + 8.0 * si) * s,
                    ox + (12.0 + 10.0 * co) * s,
                    oy + (12.0 + 10.0 * si) * s,
                    sw,
                    grey,
                );
            }
        }
        Icon::Warmth => stroke(c, &|b| {
            b.m(12.0, 3.0);
            b.c(12.0, 3.0, 5.5, 9.0, 5.5, 14.5);
            b.c(5.5, 18.5, 8.3, 21.0, 12.0, 21.0);
            b.c(15.7, 21.0, 18.5, 18.5, 18.5, 14.5);
            b.c(18.5, 11.5, 17.0, 9.5, 15.5, 8.0);
            b.c(15.3, 10.0, 14.5, 11.0, 13.5, 11.5);
            b.c(13.5, 8.0, 12.0, 5.0, 12.0, 3.0);
            b.z();
            b.m(12.0, 21.0);
            b.c(10.3, 21.0, 9.0, 19.7, 9.0, 18.0);
            b.c(9.0, 16.0, 10.5, 15.0, 12.0, 13.0);
            b.c(13.5, 15.0, 15.0, 16.0, 15.0, 18.0);
            b.c(15.0, 19.7, 13.7, 21.0, 12.0, 21.0);
        }),
        Icon::Wifi | Icon::WifiOff => {
            stroke(c, &|b| {
                for r in [14.0, 9.0, 4.0] {
                    b.arc(12.0, 19.0, r, -135.0, -45.0);
                }
            });
            dot(c, 12.0, 19.0, 1.4);
            if icon == Icon::WifiOff {
                c.line(ox + 3.5 * s, oy + 3.5 * s, ox + 20.5 * s, oy + 20.5 * s, sw, grey);
            }
        }
        Icon::Battery(pct) => {
            stroke(c, &|b| {
                b.rrect(2.0, 7.0, 19.0, 10.0, 2.5);
                b.poly(&[(22.5, 10.5), (22.5, 13.5)], false);
            });
            let pct = pct.min(100) as f32;
            if pct > 0.0 {
                let w = 14.0 * pct / 100.0;
                let mut b = new();
                b.rrect(4.5, 9.5, w.max(1.6), 5.0, 0.8_f32.min(w / 2.0));
                if let Some(p) = b.done() {
                    c.fill_path(&p, grey);
                }
            }
        }
        Icon::Charging => stroke(c, &|b| {
            b.poly(&[(13.0, 2.5), (4.5, 13.5), (12.0, 13.5), (11.0, 21.5), (19.5, 10.5), (12.0, 10.5)], true);
        }),
        Icon::Check => stroke(c, &|b| {
            b.poly(&[(4.0, 12.5), (9.5, 18.0), (20.0, 6.5)], false);
        }),
        Icon::Bookmark => stroke(c, &|b| {
            b.poly(&[(6.0, 3.5), (18.0, 3.5), (18.0, 21.0), (12.0, 16.5), (6.0, 21.0)], true);
        }),
        Icon::Book => stroke(c, &|b| {
            b.m(2.5, 4.5).l(8.0, 4.5);
            b.c(10.2, 4.5, 12.0, 6.3, 12.0, 8.5).l(12.0, 20.0);
            b.c(12.0, 18.6, 10.9, 17.5, 9.5, 17.5).l(2.5, 17.5).z();
            b.m(21.5, 4.5).l(16.0, 4.5);
            b.c(13.8, 4.5, 12.0, 6.3, 12.0, 8.5).l(12.0, 20.0);
            b.c(12.0, 18.6, 13.1, 17.5, 14.5, 17.5).l(21.5, 17.5).z();
        }),
        Icon::Plus => {
            c.line(ox + 12.0 * s, oy + 5.0 * s, ox + 12.0 * s, oy + 19.0 * s, sw, grey);
            c.line(ox + 5.0 * s, oy + 12.0 * s, ox + 19.0 * s, oy + 12.0 * s, sw, grey);
        }
        Icon::Backspace => {
            stroke(c, &|b| {
                b.poly(&[(9.0, 5.0), (21.0, 5.0), (21.0, 19.0), (9.0, 19.0), (2.5, 12.0)], true);
            });
            c.line(ox + 12.5 * s, oy + 9.0 * s, ox + 17.5 * s, oy + 15.0 * s, sw, grey);
            c.line(ox + 17.5 * s, oy + 9.0 * s, ox + 12.5 * s, oy + 15.0 * s, sw, grey);
        }
        Icon::Shift => stroke(c, &|b| {
            b.poly(&[(12.0, 3.5), (21.0, 12.5), (15.5, 12.5), (15.5, 20.5), (8.5, 20.5), (8.5, 12.5), (3.0, 12.5)], true);
        }),
        Icon::ShiftLock => {
            stroke(c, &|b| {
                b.poly(&[(12.0, 2.5), (21.0, 11.5), (15.5, 11.5), (15.5, 17.0), (8.5, 17.0), (8.5, 11.5), (3.0, 11.5)], true);
            });
            c.line(ox + 8.5 * s, oy + 21.0 * s, ox + 15.5 * s, oy + 21.0 * s, sw, grey);
        }
        Icon::Enter => stroke(c, &|b| {
            b.poly(&[(20.5, 5.0), (20.5, 14.0), (4.5, 14.0)], false);
            b.poly(&[(10.0, 8.5), (4.5, 14.0), (10.0, 19.5)], false);
        }),
        Icon::Eye | Icon::EyeOff => {
            stroke(c, &|b| {
                b.m(2.0, 12.0);
                b.c(5.0, 6.5, 8.5, 5.0, 12.0, 5.0);
                b.c(15.5, 5.0, 19.0, 6.5, 22.0, 12.0);
                b.c(19.0, 17.5, 15.5, 19.0, 12.0, 19.0);
                b.c(8.5, 19.0, 5.0, 17.5, 2.0, 12.0);
                b.z();
            });
            c.stroke_circle(ox + 12.0 * s, oy + 12.0 * s, 3.2 * s, sw, grey);
            if icon == Icon::EyeOff {
                c.line(ox + 4.0 * s, oy + 3.5 * s, ox + 20.0 * s, oy + 20.5 * s, sw, grey);
            }
        }
        Icon::ChevronDown => stroke(c, &|b| {
            b.poly(&[(5.0, 9.0), (12.0, 16.0), (19.0, 9.0)], false);
        }),
        Icon::Airplane => stroke(c, &|b| {
            b.poly(
                &[(12.0, 2.5), (14.0, 5.0), (14.0, 9.5), (21.5, 14.0), (21.5, 16.5), (14.0, 14.5), (14.0, 19.0), (16.5, 21.0), (16.5, 22.0), (12.0, 21.0), (7.5, 22.0), (7.5, 21.0), (10.0, 19.0), (10.0, 14.5), (2.5, 16.5), (2.5, 14.0), (10.0, 9.5), (10.0, 5.0)],
                true,
            );
        }),
        Icon::Rotate => stroke(c, &|b| {
            b.arc(12.0, 12.0, 8.0, -60.0, 220.0);
            b.poly(&[(3.0, 5.5), (4.0, 12.0), (10.0, 10.5)], false);
        }),
        Icon::Refresh => stroke(c, &|b| {
            b.arc(12.0, 12.0, 8.0, -30.0, 250.0);
            b.poly(&[(20.5, 3.5), (19.5, 9.5), (13.5, 8.5)], false);
        }),
        Icon::Moon => stroke(c, &|b| {
            b.m(19.5, 14.5);
            b.c(12.5, 17.5, 5.5, 12.5, 7.5, 3.5);
            b.c(2.5, 4.5, 2.5, 15.0, 8.5, 19.5);
            b.c(13.0, 22.5, 19.0, 20.5, 19.5, 14.5);
            b.z();
        }),
        Icon::Font => stroke(c, &|b| {
            b.poly(&[(2.5, 19.0), (7.5, 5.0), (12.5, 19.0)], false);
            b.poly(&[(4.3, 14.0), (10.7, 14.0)], false);
            b.arc(17.5, 15.5, 3.3, 0.0, 360.0).z();
            b.poly(&[(20.8, 12.5), (20.8, 19.0)], false);
        }),
        Icon::Apps => stroke(c, &|b| {
            for (x, y) in [(3.5, 3.5), (13.5, 3.5), (3.5, 13.5), (13.5, 13.5)] {
                b.rrect(x, y, 7.0, 7.0, 2.0);
            }
        }),
        Icon::Store => stroke(c, &|b| {
            b.poly(&[(4.5, 8.0), (19.5, 8.0), (20.5, 21.0), (3.5, 21.0)], true);
            b.m(8.5, 11.5);
            b.c(8.5, 4.0, 15.5, 4.0, 15.5, 11.5);
        }),
        Icon::Download => stroke(c, &|b| {
            b.poly(&[(12.0, 3.0), (12.0, 15.0)], false);
            b.poly(&[(6.5, 9.5), (12.0, 15.0), (17.5, 9.5)], false);
            b.poly(&[(3.5, 15.5), (3.5, 21.0), (20.5, 21.0), (20.5, 15.5)], false);
        }),
        Icon::Trash => stroke(c, &|b| {
            b.poly(&[(3.5, 6.0), (20.5, 6.0)], false);
            b.poly(&[(9.0, 6.0), (9.0, 3.5), (15.0, 3.5), (15.0, 6.0)], false);
            b.poly(&[(5.5, 6.0), (6.5, 21.0), (17.5, 21.0), (18.5, 6.0)], false);
            b.poly(&[(10.0, 10.0), (10.0, 17.0)], false);
            b.poly(&[(14.0, 10.0), (14.0, 17.0)], false);
        }),
        Icon::Link => stroke(c, &|b| {
            b.m(10.0, 14.0);
            b.c(7.5, 11.5, 7.5, 9.5, 9.5, 7.5).l(13.0, 4.0);
            b.c(15.0, 2.5, 18.0, 2.8, 19.5, 4.5);
            b.c(21.0, 6.2, 21.0, 9.0, 19.0, 11.0).l(17.0, 13.0);
            b.m(14.0, 10.0);
            b.c(16.5, 12.5, 16.5, 14.5, 14.5, 16.5).l(11.0, 20.0);
            b.c(9.0, 21.5, 6.0, 21.2, 4.5, 19.5);
            b.c(3.0, 17.8, 3.0, 15.0, 5.0, 13.0).l(7.0, 11.0);
        }),
        Icon::Clock => {
            c.stroke_circle(ox + 12.0 * s, oy + 12.0 * s, 9.0 * s, sw, grey);
            stroke(c, &|b| {
                b.poly(&[(12.0, 6.5), (12.0, 12.0), (16.0, 14.5)], false);
            });
        }
        Icon::Globe => {
            c.stroke_circle(ox + 12.0 * s, oy + 12.0 * s, 9.0 * s, sw, grey);
            stroke(c, &|b| {
                b.poly(&[(3.0, 12.0), (21.0, 12.0)], false);
                b.m(12.0, 3.0);
                b.c(7.0, 8.0, 7.0, 16.0, 12.0, 21.0);
                b.m(12.0, 3.0);
                b.c(17.0, 8.0, 17.0, 16.0, 12.0, 21.0);
            });
        }
        Icon::Note => stroke(c, &|b| {
            b.poly(&[(16.5, 3.5), (20.5, 7.5), (8.5, 19.5), (3.5, 20.5), (4.5, 15.5)], true);
            b.poly(&[(13.5, 6.5), (17.5, 10.5)], false);
        }),
        Icon::Highlight => stroke(c, &|b| {
            b.poly(&[(14.5, 3.0), (21.0, 9.5), (12.0, 15.0), (9.0, 12.0)], true);
            b.poly(&[(9.0, 12.0), (5.5, 15.5), (8.5, 18.5), (12.0, 15.0)], false);
            b.poly(&[(3.0, 21.0), (11.0, 21.0)], false);
        }),
        Icon::Dictionary => {
            stroke(c, &|b| {
                b.rrect(4.0, 3.0, 16.0, 18.0, 2.0);
                b.poly(&[(8.5, 3.0), (8.5, 21.0)], false);
                b.arc(14.3, 12.5, 2.3, 0.0, 360.0).z();
                b.poly(&[(16.6, 10.5), (16.6, 14.8)], false);
            });
        }
        Icon::ZoomIn | Icon::ZoomOut => {
            c.stroke_circle(ox + 10.5 * s, oy + 10.5 * s, 7.0 * s, sw, grey);
            c.line(ox + 15.7 * s, oy + 15.7 * s, ox + 21.0 * s, oy + 21.0 * s, sw, grey);
            c.line(ox + 7.0 * s, oy + 10.5 * s, ox + 14.0 * s, oy + 10.5 * s, sw, grey);
            if icon == Icon::ZoomIn {
                c.line(ox + 10.5 * s, oy + 7.0 * s, ox + 10.5 * s, oy + 14.0 * s, sw, grey);
            }
        }
        Icon::Crop => stroke(c, &|b| {
            b.poly(&[(7.0, 2.0), (7.0, 17.0), (22.0, 17.0)], false);
            b.poly(&[(2.0, 7.0), (17.0, 7.0), (17.0, 22.0)], false);
        }),
        Icon::Columns => stroke(c, &|b| {
            b.rrect(3.0, 4.0, 18.0, 16.0, 2.0);
            b.poly(&[(12.0, 4.0), (12.0, 20.0)], false);
        }),
        Icon::Contrast => {
            c.stroke_circle(ox + 12.0 * s, oy + 12.0 * s, 9.0 * s, sw, grey);
            let mut b = new();
            b.arc(12.0, 12.0, 9.0, -90.0, 90.0).z();
            if let Some(p) = b.done() {
                c.fill_path(&p, grey);
            }
        }
        Icon::Export => stroke(c, &|b| {
            b.poly(&[(8.0, 10.0), (4.5, 10.0), (4.5, 21.0), (19.5, 21.0), (19.5, 10.0), (16.0, 10.0)], false);
            b.poly(&[(12.0, 15.0), (12.0, 3.0)], false);
            b.poly(&[(7.5, 7.0), (12.0, 3.0), (16.5, 7.0)], false);
        }),
        Icon::Stats => stroke(c, &|b| {
            b.poly(&[(3.0, 21.0), (21.0, 21.0)], false);
            b.rrect(4.5, 12.0, 4.0, 6.0, 0.8);
            b.rrect(10.0, 6.0, 4.0, 12.0, 0.8);
            b.rrect(15.5, 9.0, 4.0, 9.0, 0.8);
        }),
        Icon::Star => stroke(c, &|b| {
            let mut pts = Vec::new();
            for i in 0..10 {
                let r = if i % 2 == 0 { 9.5 } else { 4.2 };
                let t = (-90.0 + i as f32 * 36.0).to_radians();
                pts.push((12.0 + r * t.cos(), 12.5 + r * t.sin()));
            }
            b.poly(&pts, true);
        }),
        Icon::Power => stroke(c, &|b| {
            b.poly(&[(12.0, 3.0), (12.0, 11.5)], false);
            b.arc(12.0, 13.0, 8.0, -50.0, -130.0 + 360.0);
        }),
        Icon::Lock => stroke(c, &|b| {
            b.rrect(4.5, 10.5, 15.0, 10.5, 2.0);
            b.m(7.5, 10.5);
            b.l(7.5, 7.5);
            b.c(7.5, 1.5, 16.5, 1.5, 16.5, 7.5).l(16.5, 10.5);
        }),
        Icon::Minus => c.line(ox + 5.0 * s, oy + 12.0 * s, ox + 19.0 * s, oy + 12.0 * s, sw, grey),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Vec<Icon> {
        use Icon::*;
        vec![
            Home, Library, Settings, Search, Back, Forward, ChevronRight, Close, More, Sort, Filter,
            Grid, List, Author, Series, Sun, Warmth, Wifi, WifiOff, Battery(0), Battery(35),
            Battery(100), Charging, Check, Bookmark, Book, Plus, Minus, Backspace, Shift, ShiftLock,
            Enter, Eye, EyeOff, ChevronDown, Airplane, Rotate, Refresh, Moon, Font, Apps, Store,
            Download, Trash, Link, Clock, Globe, Note, Highlight, Dictionary, ZoomIn, ZoomOut, Crop,
            Columns, Contrast, Export, Stats, Star, Power, Lock,
        ]
    }

    #[test]
    fn icons_sheet() {
        let icons = all();
        let cols = 7usize;
        let rows = icons.len().div_ceil(cols);
        let (cw, ch) = (70u32, 120u32);
        let mut c = Canvas::new(cols as u32 * cw, rows as u32 * ch);
        for (i, &ic) in icons.iter().enumerate() {
            let (cx, cy) = ((i % cols) as u32 * cw, (i / cols) as u32 * ch);
            let r40 = Rect::new(cx as i32 + 15, cy as i32 + 10, 40, 40);
            let r24 = Rect::new(cx as i32 + 23, cy as i32 + 70, 24, 24);
            draw(&mut c, ic, r40, 0);
            draw(&mut c, ic, r24, 0);
        }
        // Containment: render each alone and check nothing leaks outside its rect.
        for &ic in &icons {
            for (side, rect) in [(40u32, Rect::new(20, 20, 40, 40)), (24, Rect::new(20, 20, 24, 24)), (40, Rect::new(20, 20, 60, 40))] {
                let mut t = Canvas::new(100, 100);
                draw(&mut t, ic, rect, 0);
                let sq = Rect::new(rect.x + (rect.w as i32 - side as i32) / 2, rect.y, side, side);
                let mut dark = 0;
                for y in 0..100i32 {
                    for x in 0..100i32 {
                        if t.pixels[(y * 100 + x) as usize] < 250 {
                            let inside = x >= sq.x && x < sq.x + side as i32 && y >= sq.y && y < sq.y + side as i32;
                            assert!(inside, "{ic:?} paints outside rect at {x},{y}");
                            dark += 1;
                        }
                    }
                }
                assert!(dark > 0, "{ic:?} drew nothing");
            }
        }
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/B");
        std::fs::create_dir_all(&dir).unwrap();
        let f = std::fs::File::create(dir.join("icons.png")).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(f), c.width, c.height);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&c.pixels).unwrap();
    }
}
