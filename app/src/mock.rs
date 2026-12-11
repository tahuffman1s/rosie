//! Demo data for the sim and the tests: a library of three dozen small but valid EPUB
//! files (`write_demo_library`), with procedural covers, and the reading state to go with
//! them (`apply_demo_state`). The app never sees this module on the device.

use rosie_library::{BookId, Library, Status as LibStatus};
use rosie_ui::canvas::{Canvas, GreyImage};
use rosie_ui::text::{Align, Text};
use rosie_ui::theme::{Family, TextStyle};
use rosie_ui::Rect;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

/// Demo reading state of a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    New,
    Reading,
    Finished,
}

/// One row of the demo list.
#[derive(Clone, Debug)]
pub struct Book {
    pub id: u32,
    pub title: String,
    pub author: String,
    pub series: Option<(String, f32)>,
    pub pages: u32,
    pub progress: f32,
    pub status: Status,
    pub added_days_ago: u32,
    pub last_read_days_ago: Option<u32>,
    pub description: String,
    pub tags: Vec<String>,
}

type Row = (&'static str, &'static str, Option<(&'static str, f32)>, u32, &'static str, &'static str);

const EARTHSEA: &str = "Earthsea Cycle";
const LOTR: &str = "The Lord of the Rings";
const HOLMES: &str = "Sherlock Holmes";
const DUNE: &str = "Dune Chronicles";
const EXPANSE: &str = "The Expanse";
const DISC: &str = "Discworld";

/// title, author, series, pages, description, tags (comma separated)
#[rustfmt::skip]
const ROWS: [Row; 36] = [
    ("A Wizard of Earthsea", "Ursula K. Le Guin", Some((EARTHSEA, 1.0)), 264, "Young Ged is gifted and proud, and in his haste to prove himself he looses a shadow upon the world. To set it right he must follow it across the archipelago and beyond the edge of the sea.", "Fantasy,Classic"),
    ("The Tombs of Atuan", "Ursula K. Le Guin", Some((EARTHSEA, 2.0)), 208, "Buried alive in the dark labyrinth of an ancient temple, a young priestess guards secrets older than her gods. A wizard arrives to steal the one treasure she serves.", "Fantasy"),
    ("The Farthest Shore", "Ursula K. Le Guin", Some((EARTHSEA, 3.0)), 272, "Magic is draining out of Earthsea, and no one can say why. The Archmage and a young prince sail toward the end of the world to find the wound.", "Fantasy"),
    ("Tehanu", "Ursula K. Le Guin", Some((EARTHSEA, 4.0)), 288, "Years after her escape from the tombs, Tenar lives quietly as a farmer's widow. A burned and broken child brings the old powers back to her door.", "Fantasy"),
    ("The Other Wind", "Ursula K. Le Guin", Some((EARTHSEA, 5.0)), 246, "A sorcerer haunted by dreams of the dead seeks the king's help. Together they must face the oldest division in the world and mend it.", "Fantasy"),
    ("The Fellowship of the Ring", "J. R. R. Tolkien", Some((LOTR, 1.0)), 423, "A modest hobbit inherits a ring that the Dark Lord would give anything to own. Nine companions set out from Rivendell to carry it to the fires where it was made.", "Fantasy,Classic"),
    ("The Two Towers", "J. R. R. Tolkien", Some((LOTR, 2.0)), 352, "The Fellowship is broken, and its members scattered across Middle-earth. War comes to Rohan while two hobbits descend toward Mordor with a treacherous guide.", "Fantasy,Classic"),
    ("The Return of the King", "J. R. R. Tolkien", Some((LOTR, 3.0)), 416, "Gondor stands against the full might of the enemy as Frodo nears Mount Doom. The last battle will decide the fate of every free people.", "Fantasy,Classic"),
    ("The Hobbit", "J. R. R. Tolkien", None, 310, "Bilbo Baggins would much rather stay home with his pipe and his armchair. Instead a wizard and thirteen dwarves sweep him off to steal a dragon's gold.", "Fantasy,Classic"),
    ("A Study in Scarlet", "Arthur Conan Doyle", Some((HOLMES, 1.0)), 176, "Dr Watson, newly home from war, takes rooms with a strange consulting detective. Their first case begins with a body in an empty house and a word written in blood.", "Mystery,Classic"),
    ("The Sign of the Four", "Arthur Conan Doyle", Some((HOLMES, 2.0)), 160, "A mysterious pearl arrives in the post, and a client's father is long missing. The trail leads through a secret treasure to a chase down the Thames.", "Mystery,Classic"),
    ("The Adventures of Sherlock Holmes", "Arthur Conan Doyle", Some((HOLMES, 3.0)), 307, "Twelve stories of Baker Street, from a scandal in Bohemia to a speckled band. Holmes reads a stranger's life from a hat, a boot, or a bent finger.", "Mystery,Short stories"),
    ("The Hound of the Baskervilles", "Arthur Conan Doyle", Some((HOLMES, 4.0)), 256, "A family curse and the howl of a spectral hound hang over the moors of Devon. Holmes sends Watson ahead to watch over the last heir.", "Mystery,Classic"),
    ("Dune", "Frank Herbert", Some((DUNE, 1.0)), 612, "On the desert planet Arrakis, the only source of the spice that makes travel between stars possible, House Atreides is betrayed. The son who survives learns the ways of the desert and the people who live in it.", "Science fiction,Classic"),
    ("Dune Messiah", "Frank Herbert", Some((DUNE, 2.0)), 331, "Paul Atreides rules the known universe, and the holy war carried out in his name has killed billions. His enemies plot to bring him down with his own prophecy.", "Science fiction"),
    ("Children of Dune", "Frank Herbert", Some((DUNE, 3.0)), 444, "Paul's twin children inherit a throne contested by every faction. Both have inherited memories, and both are in danger from within the family.", "Science fiction"),
    ("God Emperor of Dune", "Frank Herbert", Some((DUNE, 4.0)), 423, "Thousands of years on, Leto II rules as a tyrant who is no longer entirely human. His peace is a long and terrible plan for the survival of the species.", "Science fiction"),
    ("Leviathan Wakes", "James S. A. Corey", Some((EXPANSE, 1.0)), 592, "A ship's officer and a hard-bitten detective, each on a different world, are pulled into a missing-person case that threatens to start a war across the solar system.", "Science fiction"),
    ("Caliban's War", "James S. A. Corey", Some((EXPANSE, 2.0)), 595, "A gunfight on Ganymede leaves a child missing and a protomolecule monster loose. The crew of the Rocinante is caught between three superpowers.", "Science fiction"),
    ("Abaddon's Gate", "James S. A. Corey", Some((EXPANSE, 3.0)), 539, "A vast alien structure opens beyond Uranus, and every fleet in the system races to it. Whatever lies inside will not welcome them.", "Science fiction"),
    ("Cibola Burn", "James S. A. Corey", Some((EXPANSE, 4.0)), 583, "Thousands of new worlds are open, and settlers claim one before the corporation that owns it arrives. Holden is sent to keep the peace on a planet that wants everyone dead.", "Science fiction"),
    ("The Colour of Magic", "Terry Pratchett", Some((DISC, 1.0)), 288, "Rincewind, the worst wizard on the Disc, is hired as guide to the world's first tourist. What follows is a tour of disaster on the back of a turtle.", "Fantasy,Humour"),
    ("Mort", "Terry Pratchett", Some((DISC, 4.0)), 272, "Death takes on an apprentice, a gangly boy with no prospects. It goes well until the lad falls into the family business a bit too enthusiastically.", "Fantasy,Humour"),
    ("Guards! Guards!", "Terry Pratchett", Some((DISC, 8.0)), 355, "The Night Watch of Ankh-Morpork is underpaid, outnumbered and has been disbanded twice. When a dragon appears in the city, it is the only force that can stop it.", "Fantasy,Humour"),
    ("Small Gods", "Terry Pratchett", Some((DISC, 13.0)), 384, "Brutha is a novice in the Citadel, and the great god Om has come back to him in the shape of a tortoise. Faith is easy to find, but belief is a harder thing.", "Fantasy,Humour"),
    ("Pride and Prejudice", "Jane Austen", None, 432, "Elizabeth Bennet has no intention of marrying for anything less than love, and certainly not the proud Mr Darcy. Everyone in the county has an opinion on the matter.", "Classic,Romance"),
    ("Sense and Sensibility", "Jane Austen", None, 380, "The Dashwood sisters are left with little money and fewer prospects. Elinor hides her heart, Marianne wears hers on her sleeve, and both are tested.", "Classic,Romance"),
    ("Emma", "Jane Austen", None, 474, "Emma Woodhouse is handsome, clever, rich, and quite sure she knows who should marry whom. Her matchmaking is about to go very wrong.", "Classic,Romance"),
    ("Persuasion", "Jane Austen", None, 249, "Anne Elliot was persuaded to refuse a young naval officer eight years ago. Now he has returned, rich and still unforgiving.", "Classic,Romance"),
    ("Frankenstein", "Mary Shelley", None, 280, "Victor Frankenstein gives life to a creature assembled from the dead and then abandons it in horror. The being he made sets out to find him.", "Classic,Gothic"),
    ("Moby-Dick", "Herman Melville", None, 635, "Ishmael ships aboard the whaler Pequod without knowing its captain's purpose. Ahab means to hunt one white whale across every ocean until one of them is dead.", "Classic,Adventure"),
    ("Dracula", "Bram Stoker", None, 418, "A solicitor travels to a castle in the Carpathians to close a property deal for a count. He does not return the same, and something follows him to England.", "Classic,Gothic"),
    ("The Time Machine", "H. G. Wells", None, 118, "An inventor builds a machine and rides it far into the future. He finds a gentle people in a garden world, and something worse beneath it.", "Science fiction,Classic"),
    ("Treasure Island", "Robert Louis Stevenson", None, 292, "Young Jim Hawkins finds a map in a dead sailor's chest and sails for buried gold. The ship's cook, Long John Silver, has his own plans.", "Adventure,Classic"),
    ("Wuthering Heights", "Emily Brontë", None, 342, "Heathcliff, a foundling raised at Wuthering Heights, loves Catherine Earnshaw and is not allowed her. His revenge reaches across two generations on the Yorkshire moors.", "Classic,Gothic"),
    ("Jane Eyre", "Charlotte Brontë", None, 532, "An orphan with a sharp mind becomes governess at the brooding house of Mr Rochester. Something in the attic does not want her there.", "Classic,Gothic"),
];

/// (status, progress, last read days ago) for a row index.
fn state(i: usize) -> (Status, f32, Option<u32>) {
    match ROWS[i].0 {
        "Dune" => (Status::Reading, 0.37, Some(0)),
        "Emma" => (Status::Reading, 0.82, Some(1)),
        "The Fellowship of the Ring" => (Status::Reading, 0.12, Some(3)),
        "Moby-Dick" => (Status::Reading, 0.55, Some(9)),
        "A Wizard of Earthsea" => (Status::Finished, 1.0, Some(40)),
        "The Tombs of Atuan" => (Status::Finished, 1.0, Some(28)),
        "Pride and Prejudice" => (Status::Finished, 1.0, Some(75)),
        "A Study in Scarlet" => (Status::Finished, 1.0, Some(15)),
        "The Sign of the Four" => (Status::Finished, 1.0, Some(6)),
        "Frankenstein" => (Status::Finished, 1.0, Some(120)),
        "Leviathan Wakes" => (Status::Finished, 1.0, Some(21)),
        "The Hobbit" => (Status::Finished, 1.0, Some(200)),
        _ => (Status::New, 0.0, None),
    }
}

fn mix32(mut x: u32) -> u32 {
    x = x.wrapping_add(0x9E37_79B9);
    x = (x ^ (x >> 16)).wrapping_mul(0x85EB_CA6B);
    x = (x ^ (x >> 13)).wrapping_mul(0xC2B2_AE35);
    x ^ (x >> 16)
}

// ---------------------------------------------------------------------------------------
// Covers

fn style(fam: Family, px: f32, weight: u16, color: u8) -> TextStyle {
    TextStyle::new(fam, px * 72.0 / 150.0, weight, if fam == Family::Serif { 1.12 } else { 1.2 }).color(color)
}

fn rc(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::new(x.round() as i32, y.round() as i32, w.max(0.0).round() as u32, h.max(0.0).round() as u32)
}

/// Draw `s` into the box (x, y, w, h), shrinking from `start` px until it fits `max_lines`
/// without breaking words (not below `min`). `valign` 0 top, 0.5 middle, 1 bottom.
#[allow(clippy::too_many_arguments)]
fn fit(text: &mut Text, c: &mut Canvas, s: &str, fam: Family, weight: u16, italic: bool, color: u8, start: f32, min: f32, bx: Rect, align: Align, max_lines: usize, valign: f32) -> u32 {
    let mut px = start;
    let mut st;
    loop {
        st = style(fam, px, weight, color);
        if italic {
            st = st.italic();
        }
        let (_, h) = text.measure(s, &st, Some(bx.w), None);
        let lines = (h as f32 / (px * st.line_height)).round() as usize;
        let words_fit = s.split_whitespace().all(|w| text.width(w, &st) <= bx.w);
        let tall = h > bx.h;
        if (lines <= max_lines && words_fit && !tall) || px <= min {
            break;
        }
        px = (px * 0.93).max(min);
    }
    let (_, h) = text.measure(s, &st, Some(bx.w), Some(max_lines));
    let y = bx.y + ((bx.h as f32 - h as f32).max(0.0) * valign).round() as i32;
    let draw_box = Rect::new(bx.x, y, bx.w, h + (px * 0.4) as u32);
    text.draw(c, s, &st, draw_box, align, Some(max_lines));
    h
}

fn gradient_rows(c: &mut Canvas, y0: u32, y1: u32, top: f32, bottom: f32, curve: f32) {
    let w = c.width as usize;
    for y in y0..y1.min(c.height) {
        let t = ((y - y0) as f32 / (y1 - y0).max(1) as f32).powf(curve);
        let g = (top + (bottom - top) * t).round().clamp(0.0, 255.0) as u8;
        c.pixels[y as usize * w..(y as usize + 1) * w].fill(g);
    }
}

fn caps(s: &str) -> String {
    s.to_uppercase()
}

fn initial(title: &str) -> String {
    let t = title.trim_start_matches("The ").trim_start_matches("A ");
    t.chars().find(|c| c.is_alphabetic()).map(|c| c.to_uppercase().to_string()).unwrap_or_default()
}

/// A cover for the book: deterministic, varied, in grey.
pub fn cover(book: &Book, text: &mut Text, w: u32, h: u32) -> GreyImage {
    let mut c = Canvas::new(w, h);
    let (wf, hf) = (w as f32, h as f32);
    let s = wf / 220.0;
    let hash = mix32(book.id.wrapping_mul(7919));
    // Consecutive ids (a series on the shelf) get different designs.
    let template = book.id.wrapping_mul(5) % 6;
    match template {
        0 => dark(&mut c, text, book, wf, hf, s, hash),
        1 => paper(&mut c, text, book, wf, hf, s, hash),
        2 => hills(&mut c, text, book, wf, hf, s, hash),
        3 => band(&mut c, text, book, wf, hf, s, hash),
        4 => framed(&mut c, text, book, wf, hf, s, hash),
        _ => letter(&mut c, text, book, wf, hf, s, hash),
    }
    GreyImage { width: w, height: h, pixels: c.pixels }
}

fn author_line(text: &mut Text, c: &mut Canvas, book: &Book, color: u8, size: f32, bx: Rect, align: Align, valign: f32) {
    fit(text, c, &caps(&book.author), Family::Sans, 600, false, color, size, 8.0, bx, align, 2, valign);
}

fn dark(c: &mut Canvas, text: &mut Text, b: &Book, w: f32, h: f32, s: f32, hash: u32) {
    gradient_rows(c, 0, h as u32, 14.0 + (hash % 3) as f32 * 8.0, 44.0, 1.0);
    c.stroke_circle(w * 0.9, h * 0.95, w * 0.75, 1.5 * s, 62);
    c.stroke_circle(w * 0.9, h * 0.95, w * 0.55, 1.5 * s, 62);
    c.stroke_circle(w * 0.9, h * 0.95, w * 0.35, 1.5 * s, 62);
    c.fill_circle(w / 2.0, h * 0.1, 3.5 * s, 200);
    fit(text, c, &b.title, Family::Serif, 700, false, 255, w * 0.15, w * 0.065, rc(w * 0.1, h * 0.17, w * 0.8, h * 0.46), Align::Center, 5, 0.5);
    c.fill_rect(rc(w * 0.3, h * 0.685, w * 0.4, 1.5 * s.max(1.0)), 190);
    author_line(text, c, b, 235, w * 0.06, rc(w * 0.1, h * 0.72, w * 0.8, h * 0.16), Align::Center, 0.0);
}

fn paper(c: &mut Canvas, text: &mut Text, b: &Book, w: f32, h: f32, s: f32, hash: u32) {
    c.fill(240);
    let (cx, cy, r) = (w / 2.0, h * 0.33, w * 0.34);
    let dark = 28 + (hash >> 4) as u8 % 40;
    match (hash >> 8) % 4 {
        0 => {
            let greys = [dark, 150, 80, 205, 40];
            for (i, g) in greys.iter().enumerate() {
                c.fill_circle(cx, cy + i as f32 * r * 0.06, r * (1.0 - i as f32 * 0.19), *g);
            }
        }
        1 => {
            c.fill_circle(cx, cy, r, dark);
            for k in 0..6 {
                let y = cy + r * 0.05 + k as f32 * r * 0.17;
                c.fill_rect(rc(cx - r - 2.0, y, 2.0 * r + 4.0, (k as f32 + 1.0) * r * 0.025 + s), 240);
            }
            c.fill_rect(rc(cx - r * 1.2, cy + r + 1.0, r * 2.4, 2.0 * s), dark);
        }
        2 => {
            let greys = [dark, 140, 70, 200];
            let bottom = cy + r;
            for (i, g) in greys.iter().enumerate() {
                let aw = 2.0 * r * (1.0 - i as f32 * 0.23);
                let top = cy - r + i as f32 * r * 0.13;
                c.fill_rounded(rc(cx - aw / 2.0, top, aw, bottom - top), aw / 2.0, *g);
                c.fill_rect(rc(cx - aw / 2.0, top + aw / 2.0, aw, bottom - top - aw / 2.0), *g);
            }
        }
        _ => {
            let rr = r * 0.62;
            c.fill_circle(cx - rr * 0.55, cy - rr * 0.3, rr, 60);
            c.fill_circle(cx + rr * 0.55, cy - rr * 0.3, rr, 150);
            c.fill_circle(cx, cy + rr * 0.55, rr, 205);
            c.stroke_circle(cx - rr * 0.55, cy - rr * 0.3, rr, 2.0 * s, dark);
            c.stroke_circle(cx + rr * 0.55, cy - rr * 0.3, rr, 2.0 * s, dark);
            c.stroke_circle(cx, cy + rr * 0.55, rr, 2.0 * s, dark);
        }
    }
    fit(text, c, &b.title, Family::Serif, 700, false, 20, w * 0.115, w * 0.06, rc(w * 0.1, h * 0.65, w * 0.8, h * 0.2), Align::Center, 3, 0.0);
    author_line(text, c, b, 68, w * 0.05, rc(w * 0.1, h * 0.88, w * 0.8, h * 0.09), Align::Center, 0.5);
}

fn hills(c: &mut Canvas, text: &mut Text, b: &Book, w: f32, h: f32, s: f32, hash: u32) {
    gradient_rows(c, 0, h as u32, 26.0 + (hash % 30) as f32, 200.0, 1.6);
    let sx = w * (0.3 + (hash >> 5) as f32 % 40.0 / 100.0);
    c.fill_circle(sx, h * 0.55, w * 0.14, 238);
    c.stroke_circle(sx, h * 0.55, w * 0.2, 1.5 * s, 225);
    c.fill_circle(w * 0.15, h * 1.02, h * 0.36, 128);
    c.fill_circle(w * 0.9, h * 0.98, h * 0.33, 96);
    c.fill_circle(w * 0.5, h * 1.12, h * 0.42, 52);
    fit(text, c, &b.title, Family::Serif, 700, false, 255, w * 0.14, w * 0.065, rc(w * 0.09, h * 0.07, w * 0.82, h * 0.36), Align::Left, 4, 0.0);
    author_line(text, c, b, 245, w * 0.055, rc(w * 0.09, h * 0.86, w * 0.82, h * 0.09), Align::Left, 1.0);
}

fn band(c: &mut Canvas, text: &mut Text, b: &Book, w: f32, h: f32, s: f32, hash: u32) {
    c.fill(206 + (hash % 3) as u8 * 8);
    c.fill_circle(w * 0.5, h * 0.38, w * 0.27, 242);
    let (y0, y1) = (h * 0.36, h * 0.67);
    c.fill_rect(rc(0.0, y0, w, y1 - y0), 18);
    c.fill_rect(rc(0.0, y0 - 5.0 * s, w, 2.0 * s), 18);
    c.fill_rect(rc(0.0, y1 + 3.0 * s, w, 2.0 * s), 18);
    author_line(text, c, b, 30, w * 0.055, rc(w * 0.08, h * 0.08, w * 0.84, h * 0.14), Align::Center, 0.5);
    fit(text, c, &b.title, Family::Serif, 700, false, 255, w * 0.14, w * 0.065, rc(w * 0.08, y0 + h * 0.02, w * 0.84, y1 - y0 - h * 0.04), Align::Center, 3, 0.5);
    for k in 0..6 {
        let y = h * 0.74 + (k as f32) * (3.0 + k as f32 * 1.7) * s;
        c.fill_rect(rc(w * 0.18, y, w * 0.64, (1.0 + k as f32 * 0.4) * s), 60 + k as u8 * 10);
    }
}

fn framed(c: &mut Canvas, text: &mut Text, b: &Book, w: f32, h: f32, s: f32, hash: u32) {
    c.fill(232 + (hash % 3) as u8 * 6);
    let i1 = 0.045 * w;
    c.stroke_rounded(rc(i1, i1, w - 2.0 * i1, h - 2.0 * i1), 0.0, 3.5 * s, 40);
    let i2 = 0.085 * w;
    c.stroke_rounded(rc(i2, i2, w - 2.0 * i2, h - 2.0 * i2), 0.0, 1.0_f32.max(s), 60);
    for (x, y) in [(i2, i2), (w - i2, i2), (i2, h - i2), (w - i2, h - i2)] {
        c.fill_circle(x, y, 3.2 * s, 40);
    }
    let cx = w / 2.0;
    c.stroke_circle(cx, h * 0.15, w * 0.045, 1.5 * s, 50);
    c.fill_circle(cx, h * 0.15, w * 0.015, 50);
    fit(text, c, &b.title, Family::Serif, 600, false, 22, w * 0.125, w * 0.06, rc(w * 0.17, h * 0.22, w * 0.66, h * 0.36), Align::Center, 4, 0.5);
    let dy = h * 0.63;
    c.fill_rect(rc(w * 0.24, dy, w * 0.2, 1.2 * s.max(1.0)), 70);
    c.fill_rect(rc(w * 0.56, dy, w * 0.2, 1.2 * s.max(1.0)), 70);
    c.fill_circle(cx, dy, 3.0 * s, 40);
    fit(text, c, &b.author, Family::Serif, 400, true, 40, w * 0.068, w * 0.04, rc(w * 0.17, h * 0.67, w * 0.66, h * 0.12), Align::Center, 2, 0.0);
    c.stroke_circle(cx, h * 0.855, w * 0.04, 1.5 * s, 50);
}

fn letter(c: &mut Canvas, text: &mut Text, b: &Book, w: f32, h: f32, s: f32, hash: u32) {
    c.fill(246);
    let tone = 186 + (hash % 5) as u8 * 6;
    let big = style(Family::Serif, h * 0.78, 700, tone);
    text.draw(c, &initial(&b.title), &big, Rect::new((-0.04 * w) as i32, (-0.1 * h) as i32, (w * 2.0) as u32, (h * 1.2) as u32), Align::Left, Some(1));
    c.fill_rect(rc(0.0, 0.0, 0.065 * w, h), 16);
    fit(text, c, &b.title, Family::Sans, 700, false, 12, w * 0.12, w * 0.058, rc(w * 0.14, h * 0.4, w * 0.78, h * 0.42), Align::Left, 4, 1.0);
    c.fill_rect(rc(w * 0.14, h * 0.845, w * 0.12, 2.5 * s), 16);
    author_line(text, c, b, 55, w * 0.05, rc(w * 0.14, h * 0.87, w * 0.78, h * 0.1), Align::Left, 0.0);
}

// ---------------------------------------------------------------------------------------
// The demo library

/// The demo books, deterministic. Ids are 1-based row numbers (they pick the cover design).
pub fn demo_books() -> Vec<Book> {
    ROWS.iter()
        .enumerate()
        .map(|(i, &(title, author, series, pages, desc, tags))| {
            let id = i as u32 + 1;
            let (status, progress, last_read) = state(i);
            let h = mix32(id);
            Book {
                id,
                title: title.to_string(),
                author: author.to_string(),
                series: series.map(|(n, x)| (n.to_string(), x)),
                pages,
                progress,
                status,
                added_days_ago: 2 + (h >> 8) % 300,
                last_read_days_ago: last_read,
                description: desc.to_string(),
                tags: tags.split(',').map(str::to_string).collect(),
            }
        })
        .collect()
}

const SENTENCES: [&str; 40] = [
    "The morning came in grey over the roofs, and nobody in the house was yet awake to see it.",
    "It was a long road, and the dust of it had settled into every seam of their coats.",
    "She turned the letter over twice before she could bring herself to break the seal.",
    "There is a kind of silence that belongs only to places where something has just ended.",
    "He had never thought of the river as a boundary until the day it became one.",
    "The lamp threw a small, steady circle on the table, and beyond it the room kept its own counsel.",
    "\u{201c}You will not believe me,\u{201d} he said at last, \u{201c}but I would rather you did not try.\u{201d}",
    "Nothing in the town had changed, and that was precisely what made it so strange to come back.",
    "They walked on without speaking, each of them listening to the other's footsteps.",
    "The wind rose toward evening and carried with it the smell of rain and woodsmoke.",
    "On the far side of the valley a single light was burning, small and stubborn against the dark.",
    "It is easy to be brave when there is nobody left to disappoint.",
    "She kept the map folded in her pocket, though she had long since learned every line of it.",
    "A bell rang somewhere below, once, and the sound hung in the cold air for a very long time.",
    "\u{201c}Tell me what you saw,\u{201d} she said, \u{201c}and tell it plainly, as you would to a child.\u{201d}",
    "The old man laughed, not unkindly, and went on with his work as though nothing had been said.",
    "Whatever had happened there, the house had made up its mind not to speak of it.",
    "By noon the heat had driven even the birds into the shade, and the whole land seemed to hold its breath.",
    "He counted the days on the wall, and found that he had lost count somewhere in the second week.",
    "They had come a long way for very little, and yet no one proposed to turn back.",
    "The books on the shelf were arranged by an order that only the dead owner had understood.",
    "A thin rain began to fall, soft enough that it seemed to come from the air itself.",
    "It was the sort of question that has no answer, and for that reason deserves to be asked slowly.",
    "She remembered, with sudden clearness, the smell of the kitchen and the sound of her mother's voice.",
    "The harbour was full of masts, and among them, small and patient, the ship they had been promised.",
    "There were rumours, of course; there are always rumours where people have too little to do.",
    "He read the passage again, slowly, and found that it said something quite different the second time.",
    "At the end of the street the lamplighter had stopped, and was looking up at the sky.",
    "Few of them slept that night, and those who did dreamed of water.",
    "\u{201c}It is not the distance,\u{201d} said the guide, \u{201c}but the weather that you must respect.\u{201d}",
    "The fire burned low, and the shadows came creeping back across the floor to take their places.",
    "No one had told them how quiet it would be, nor how much of that quiet would have to be filled.",
    "He folded the paper into smaller and smaller squares, as if it might thereby be made to disappear.",
    "Somewhere behind the wall a clock struck the hour, and was answered by another, a little late.",
    "The plan, such as it was, rested on a single assumption, and that assumption was about to be tested.",
    "She had always suspected that the truth would turn out to be smaller than the lie.",
    "Snow lay on the hills in long, clean folds, and the sky above them was the colour of pewter.",
    "They shared what bread they had, and for a while the world seemed to arrange itself around the table.",
    "In the end it was a small thing that decided it: a word, a glance, a door left open.",
    "The road bent east, and with the bend came the first sight of the sea.",
];

const CHAPTER_TITLES: [&str; 16] = [
    "The Road Before Us",
    "A Letter Unopened",
    "Grey Morning",
    "What the River Knew",
    "The House on the Hill",
    "Strangers at the Gate",
    "A Question of Weather",
    "The Long Way Round",
    "Lamplight",
    "Rumours",
    "The Map",
    "Low Fire",
    "An Honest Answer",
    "The Turning of the Year",
    "Salt and Rain",
    "What Was Left",
];

fn chapter_count(b: &Book) -> u32 {
    4 + b.id % 3
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn chapter_title(b: &Book, c: u32) -> String {
    CHAPTER_TITLES[(mix32(b.id * 31 + c) % 16) as usize].to_string()
}

fn chapter_xhtml(b: &Book, c: u32) -> String {
    let mut s = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>x</title></head><body>\n",
    );
    s += &format!("<h1>{}. {}</h1>\n", c + 1, esc(&chapter_title(b, c)));
    if c == 0 {
        s += &format!("<p>{}</p>\n", esc(&b.description));
    }
    for p in 0..9 {
        let n = 4 + mix32(b.id * 977 + c * 131 + p) % 3;
        let start = mix32(b.id * 7919 + c * 6007 + p * 101);
        // A stride of 7 is coprime with 40: no sentence twice in a paragraph.
        let sentences: Vec<&str> = (0..n).map(|k| SENTENCES[((start + k * 7) % 40) as usize]).collect();
        s += &format!("<p>{}</p>\n", esc(&sentences.join(" ")));
    }
    s += "</body></html>\n";
    s
}

fn epub_bytes(b: &Book, cover_png: &[u8]) -> io::Result<Vec<u8>> {
    let z = |e: zip::result::ZipError| io::Error::other(e.to_string());
    let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let deflated = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut w = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
    w.start_file("mimetype", stored).map_err(z)?;
    w.write_all(b"application/epub+zip")?;
    w.start_file("META-INF/container.xml", deflated).map_err(z)?;
    w.write_all(
        b"<?xml version=\"1.0\"?>\n<container version=\"1.0\" xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\"><rootfiles><rootfile full-path=\"OEBPS/content.opf\" media-type=\"application/oebps-package+xml\"/></rootfiles></container>\n",
    )?;
    let n = chapter_count(b);
    let mut opf = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"uid\">\n<metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:opf=\"http://www.idpf.org/2007/opf\">\n");
    opf += &format!("<dc:identifier id=\"uid\">urn:rosie-demo:{}</dc:identifier>\n<dc:title>{}</dc:title>\n<dc:creator>{}</dc:creator>\n<dc:language>en</dc:language>\n", b.id, esc(&b.title), esc(&b.author));
    opf += &format!("<dc:description>{}</dc:description>\n", esc(&b.description));
    for t in &b.tags {
        opf += &format!("<dc:subject>{}</dc:subject>\n", esc(t));
    }
    if let Some((name, idx)) = &b.series {
        opf += &format!("<meta name=\"calibre:series\" content=\"{}\"/>\n<meta name=\"calibre:series_index\" content=\"{idx:.1}\"/>\n", esc(name));
    }
    opf += "<meta name=\"cover\" content=\"cover-image\"/>\n<meta property=\"dcterms:modified\">2026-01-01T00:00:00Z</meta>\n</metadata>\n<manifest>\n";
    opf += "<item id=\"cover-image\" href=\"cover.png\" media-type=\"image/png\" properties=\"cover-image\"/>\n";
    opf += "<item id=\"nav\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\"/>\n<item id=\"ncx\" href=\"toc.ncx\" media-type=\"application/x-dtbncx+xml\"/>\n";
    for c in 0..n {
        opf += &format!("<item id=\"c{c}\" href=\"c{c}.xhtml\" media-type=\"application/xhtml+xml\"/>\n");
    }
    opf += "</manifest>\n<spine toc=\"ncx\">\n";
    for c in 0..n {
        opf += &format!("<itemref idref=\"c{c}\"/>\n");
    }
    opf += "</spine>\n</package>\n";
    w.start_file("OEBPS/content.opf", deflated).map_err(z)?;
    w.write_all(opf.as_bytes())?;

    let mut nav = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\"><head><title>Contents</title></head><body>\n<nav epub:type=\"toc\"><h1>Contents</h1><ol>\n");
    let mut ncx = format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<ncx xmlns=\"http://www.daisy.org/z3986/2005/ncx/\" version=\"2005-1\"><head><meta name=\"dtb:uid\" content=\"urn:rosie-demo:{}\"/></head><docTitle><text>{}</text></docTitle><navMap>\n", b.id, esc(&b.title));
    for c in 0..n {
        let t = format!("{}. {}", c + 1, esc(&chapter_title(b, c)));
        nav += &format!("<li><a href=\"c{c}.xhtml\">{t}</a></li>\n");
        ncx += &format!("<navPoint id=\"p{c}\" playOrder=\"{}\"><navLabel><text>{t}</text></navLabel><content src=\"c{c}.xhtml\"/></navPoint>\n", c + 1);
    }
    nav += "</ol></nav></body></html>\n";
    ncx += "</navMap></ncx>\n";
    w.start_file("OEBPS/nav.xhtml", deflated).map_err(z)?;
    w.write_all(nav.as_bytes())?;
    w.start_file("OEBPS/toc.ncx", deflated).map_err(z)?;
    w.write_all(ncx.as_bytes())?;
    for c in 0..n {
        w.start_file(format!("OEBPS/c{c}.xhtml"), deflated).map_err(z)?;
        w.write_all(chapter_xhtml(b, c).as_bytes())?;
    }
    w.start_file("OEBPS/cover.png", stored).map_err(z)?;
    w.write_all(cover_png)?;
    Ok(w.finish().map_err(z)?.into_inner())
}

/// 8-bit grey PNG.
pub fn png_grey(w: u32, h: u32, px: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w, h);
    enc.set_color(png::ColorType::Grayscale);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    if let Ok(mut wr) = enc.write_header() {
        let _ = wr.write_image_data(px);
    }
    out
}

/// Every demo EPUB, built once per process (covers are slow to draw in debug builds).
fn demo_epubs() -> &'static Vec<(Book, Vec<u8>)> {
    static CELL: OnceLock<Vec<(Book, Vec<u8>)>> = OnceLock::new();
    CELL.get_or_init(|| {
        let mut text = Text::new();
        demo_books()
            .into_iter()
            .map(|b| {
                let img = cover(&b, &mut text, 360, 540);
                let png = png_grey(360, 540, &img.pixels);
                let bytes = epub_bytes(&b, &png).expect("demo epub");
                (b, bytes)
            })
            .collect()
    })
}

fn file_safe(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || " .-'".contains(c) { c } else if c == '\u{eb}' { 'e' } else { '_' }).collect()
}

/// Writes the demo books as `Author/Title.epub` below `dir`, with mtimes from the demo's
/// added dates (relative to the sim clock). Returns the files in row order.
pub fn write_demo_library(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for (b, bytes) in demo_epubs() {
        let folder = dir.join(file_safe(&b.author));
        std::fs::create_dir_all(&folder)?;
        let path = folder.join(format!("{}.epub", file_safe(&b.title)));
        std::fs::write(&path, bytes)?;
        let secs = rosie_platform::sim::SIM_UNIX as u64 - b.added_days_ago as u64 * 86_400;
        let f = std::fs::OpenOptions::new().write(true).open(&path)?;
        f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(secs))?;
        files.push(path);
    }
    Ok(files)
}

/// Sets the demo's reading state in the library: some books being read (progress and a
/// reader location), some finished. `spaced` waits a second between two groups of
/// books so that "Dune" is certainly the most recently read.
pub fn apply_demo_state(lib: &mut Library, spaced: bool) -> Result<(), rosie_library::Error> {
    let demo = demo_books();
    let all = lib.all(rosie_library::Sort::Title)?;
    let id_of = |title: &str| all.iter().find(|b| b.title == title).map(|b| b.id);
    let mut reading: Vec<&Book> = demo.iter().filter(|b| b.status == Status::Reading).collect();
    // Least recent first.
    reading.sort_by_key(|b| std::cmp::Reverse(b.last_read_days_ago));
    let mut tie = None;
    for (k, b) in reading.iter().enumerate() {
        let Some(id) = id_of(&b.title) else { continue };
        if spaced && k + 1 == reading.len() {
            std::thread::sleep(Duration::from_millis(1100));
        }
        let n = chapter_count(b) as f32;
        let at = b.progress * n;
        let loc = format!("{}:{}", at.floor() as u32, at.fract());
        lib.set_progress(id, b.progress, &loc)?;
        if tie.as_ref().is_none_or(|t: &(rosie_library::BookId, f32, String)| id.0 > t.0 .0) {
            tie = Some((id, b.progress, loc));
        }
    }
    // Not spaced: the books above were stamped within one second, or the second turned over
    // somewhere among them (a slow machine), and the book that counts as the current one
    // (latest, then highest id) depended on where. Stamp the highest id once more, last: it is
    // the current book either way.
    if let (false, Some((id, progress, loc))) = (spaced, &tie) {
        lib.set_progress(*id, *progress, loc)?;
    }
    for b in demo.iter().filter(|b| b.status == Status::Finished) {
        if let Some(id) = id_of(&b.title) {
            lib.set_status(id, LibStatus::Finished)?;
        }
    }
    Ok(())
}

/// A fresh directory for a sim platform root; removed when dropped.
pub struct TempRoot(PathBuf);

impl TempRoot {
    pub fn new(tag: &str) -> TempRoot {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let p = std::env::temp_dir().join(format!("rosie-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).expect("temp root");
        TempRoot(p)
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The id of a demo book by title, for tests (`BookId` of the library, after a scan).
pub fn id_by_title(lib: &Library, title: &str) -> Option<BookId> {
    lib.all(rosie_library::Sort::Title).ok()?.into_iter().find(|b| b.title == title).map(|b| b.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_sheet() {
        let books = demo_books();
        let mut text = Text::new();
        let (cw, ch, gap) = (220u32, 330u32, 20u32);
        let (sw, sh) = (4 * (cw + gap) + gap, 3 * (ch + gap) + gap);
        let mut sheet = Canvas::new(sw, sh);
        sheet.fill(255);
        for (i, b) in books.iter().take(12).enumerate() {
            let img = cover(b, &mut text, cw, ch);
            assert_eq!(img.pixels.len(), (cw * ch) as usize);
            let (x, y) = ((i as u32 % 4) * (cw + gap) + gap, (i as u32 / 4) * (ch + gap) + gap);
            sheet.draw_image(&img, Rect::new(x as i32, y as i32, cw, ch));
        }
        let dir = format!("{}/../target/B2/a", env!("CARGO_MANIFEST_DIR"));
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(format!("{dir}/covers.png"), png_grey(sw, sh, &sheet.pixels)).unwrap();
        // The extremes render without panicking.
        for (w, h) in [(120, 180), (330, 495)] {
            for b in &books {
                cover(b, &mut text, w, h);
            }
        }
    }

    #[test]
    fn demo_library_scans() {
        let root = TempRoot::new("mock");
        let books = root.path().join("books");
        let files = write_demo_library(&books).unwrap();
        assert_eq!(files.len(), 36);
        let cfg = rosie_library::Config {
            books_dir: books.clone(),
            db_path: root.path().join("data/library.db"),
            thumbs_dir: root.path().join("data/thumbs"),
            thumbs: Default::default(),
            exclude: vec![root.path().join("data")],
        };
        std::fs::create_dir_all(root.path().join("data")).unwrap();
        let mut lib = Library::open(cfg).unwrap();
        let rep = lib.scan().unwrap();
        assert_eq!((rep.added, rep.failed), (36, 0));
        let all = lib.all(rosie_library::Sort::Title).unwrap();
        assert_eq!(all.len(), 36);
        assert!(all.iter().all(|b| b.cover_thumb.is_some()), "every demo book has a cover");
        let earthsea = lib.by_series("Earthsea Cycle").unwrap();
        assert_eq!(earthsea.len(), 5);
        assert_eq!(earthsea[0].title, "A Wizard of Earthsea");
        assert_eq!(lib.series().unwrap().len(), 6);
        apply_demo_state(&mut lib, false).unwrap();
        assert_eq!(lib.continue_reading(9).unwrap().len(), 4);
        assert_eq!(lib.all(rosie_library::Sort::Title).unwrap().iter().filter(|b| b.status == LibStatus::Finished).count(), 8);
        // Every file opens as a book with a table of contents.
        let doc = rosie_reader::Document::open(&files[0], &rosie_reader::Reflow::default()).unwrap();
        assert!(doc.page_count() >= 3);
        assert!(doc.toc().unwrap().len() >= 4);
    }
}
