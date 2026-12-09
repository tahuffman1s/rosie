//! Converts the vendored Heroicons (assets/icons/heroicons) and Rosie's own icons in the
//! same style (assets/icons/eros) from SVG into Rust constants: path segments (move, line,
//! cubic, close; quads are raised to cubics) with their paint (stroke width, caps, joins, or
//! fill rule). `usvg` is a build-dependency only; nothing parses SVG at run time.
//! Output: $OUT_DIR/icons_gen.rs, included by src/icons.rs. See docs/icons.md.
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use usvg::tiny_skia_path::PathSegment;

/// Coordinates are stored as i16 in 1/SCALE units of the 24-unit viewBox.
const SCALE: f32 = 256.0;

fn q(v: f32) -> i16 {
    let r = (v * SCALE).round();
    assert!(r.abs() < 32000.0, "coordinate {v} out of range");
    r as i16
}

fn shapes(file: &Path) -> String {
    let svg = std::fs::read_to_string(file).unwrap();
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
    let vb = tree.size();
    assert!(vb.width() == 24.0 && vb.height() == 24.0, "{}: viewBox must be 24x24", file.display());
    let mut out = String::new();
    walk(tree.root(), &mut out, file);
    out
}

fn walk(g: &usvg::Group, out: &mut String, file: &Path) {
    for node in g.children() {
        match node {
            usvg::Node::Group(g) => walk(g, out, file),
            usvg::Node::Path(p) => {
                let ts = p.abs_transform();
                let m = |pt: usvg::tiny_skia_path::Point| (ts.sx * pt.x + ts.kx * pt.y + ts.tx, ts.ky * pt.x + ts.sy * pt.y + ts.ty);
                let (mut ops, mut pts) = (Vec::new(), Vec::new());
                let mut cur = usvg::tiny_skia_path::Point::zero();
                let push = |pts: &mut Vec<i16>, pt| {
                    let (x, y) = m(pt);
                    pts.push(q(x));
                    pts.push(q(y));
                };
                for seg in p.data().segments() {
                    match seg {
                        PathSegment::MoveTo(a) => {
                            ops.push(0u8);
                            push(&mut pts, a);
                            cur = a;
                        }
                        PathSegment::LineTo(a) => {
                            ops.push(1);
                            push(&mut pts, a);
                            cur = a;
                        }
                        PathSegment::QuadTo(c, a) => {
                            let t = 2.0 / 3.0;
                            let c1 = usvg::tiny_skia_path::Point::from_xy(cur.x + t * (c.x - cur.x), cur.y + t * (c.y - cur.y));
                            let c2 = usvg::tiny_skia_path::Point::from_xy(a.x + t * (c.x - a.x), a.y + t * (c.y - a.y));
                            ops.push(2);
                            push(&mut pts, c1);
                            push(&mut pts, c2);
                            push(&mut pts, a);
                            cur = a;
                        }
                        PathSegment::CubicTo(c1, c2, a) => {
                            ops.push(2);
                            push(&mut pts, c1);
                            push(&mut pts, c2);
                            push(&mut pts, a);
                            cur = a;
                        }
                        PathSegment::Close => ops.push(3),
                    }
                }
                let mut emit = |paint: u8, width: f32, cap: u8, join: u8| {
                    write!(out, "Shape{{ops:&{ops:?},pts:&{pts:?},paint:{paint},width:{width:?},cap:{cap},join:{join}}},").unwrap();
                };
                if let Some(f) = p.fill() {
                    emit(if f.rule() == usvg::FillRule::EvenOdd { 2 } else { 1 }, 0.0, 0, 0);
                }
                if let Some(s) = p.stroke() {
                    let cap = match s.linecap() {
                        usvg::LineCap::Butt => 0,
                        usvg::LineCap::Round => 1,
                        usvg::LineCap::Square => 2,
                    };
                    let join = match s.linejoin() {
                        usvg::LineJoin::Miter | usvg::LineJoin::MiterClip => 0,
                        usvg::LineJoin::Round => 1,
                        usvg::LineJoin::Bevel => 2,
                    };
                    emit(0, s.width().get(), cap, join);
                }
            }
            _ => {}
        }
    }
}

fn collect(dir: &Path, into: &mut BTreeMap<String, String>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd {
        let f: PathBuf = e.unwrap().path();
        if f.extension().is_some_and(|x| x == "svg") {
            let name = f.file_stem().unwrap().to_str().unwrap().to_string();
            into.insert(name, shapes(&f));
        }
    }
}

fn main() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../assets/icons");
    println!("cargo:rerun-if-changed={}", root.display());
    println!("cargo:rerun-if-changed=build.rs");
    let (mut outline, mut solid) = (BTreeMap::new(), BTreeMap::new());
    for set in ["heroicons", "eros"] {
        collect(&root.join(set).join("outline"), &mut outline);
        collect(&root.join(set).join("solid"), &mut solid);
    }
    let mut names: Vec<&String> = outline.keys().chain(solid.keys()).collect();
    names.sort();
    names.dedup();
    let mut s = String::new();
    s.push_str("pub static ICONS: &[(&str, &[Shape], &[Shape])] = &[\n");
    for n in names {
        let o = outline.get(n).map_or("", |v| v.as_str());
        let so = solid.get(n).map_or("", |v| v.as_str());
        writeln!(s, "({n:?}, &[{o}], &[{so}]),").unwrap();
    }
    s.push_str("];\n");
    writeln!(s, "pub const SCALE: f32 = {SCALE:?};").unwrap();
    std::fs::write(PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("icons_gen.rs"), s).unwrap();
}
