//! All mock data for the UI (books, library queries, generated covers). Replace the types
//! here with the real library crate's when it exists.

use rosie_ui::canvas::{Canvas, GreyImage};
use rosie_ui::text::{Align, Text};
use rosie_ui::theme::{Family, TextStyle};
use rosie_ui::Rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    New,
    Reading,
    Finished,
}

#[derive(Clone, Debug)]
pub struct Book {
    pub id: u32,
    pub title: String,
    pub author: String,
    pub series: Option<(String, f32)>,
    pub format: &'static str,
    pub size_kb: u32,
    pub pages: u32,
    pub progress: f32,
    pub status: Status,
    pub added_days_ago: u32,
    pub last_read_days_ago: Option<u32>,
    pub description: String,
    pub tags: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    /// Last read, then added.
    Recent,
    Title,
    Author,
    Added,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    All,
    /// Status New.
    Unread,
    Reading,
    Finished,
}

pub struct Library {
    pub books: Vec<Book>,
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

fn surname(author: &str) -> &str {
    author.rsplit(' ').next().unwrap_or(author)
}

fn title_key(t: &str) -> String {
    let l = t.to_lowercase();
    for a in ["the ", "a ", "an "] {
        if let Some(r) = l.strip_prefix(a) {
            return r.to_string();
        }
    }
    l
}

impl Library {
    /// About three dozen public-domain classics and well-known series; deterministic.
    pub fn mock() -> Self {
        let books = ROWS
            .iter()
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
                    format: "EPUB",
                    size_kb: 180 + pages * 2 + h % 300,
                    pages,
                    progress,
                    status,
                    added_days_ago: 2 + (h >> 8) % 300,
                    last_read_days_ago: last_read,
                    description: desc.to_string(),
                    tags: tags.split(',').map(str::to_string).collect(),
                }
            })
            .collect();
        Library { books }
    }

    /// The most recently read book that is still being read.
    pub fn current(&self) -> Option<&Book> {
        self.books
            .iter()
            .filter(|b| b.status == Status::Reading)
            .min_by_key(|b| b.last_read_days_ago.unwrap_or(u32::MAX))
    }

    pub fn recently_added(&self, n: usize) -> Vec<&Book> {
        let mut v: Vec<&Book> = self.books.iter().collect();
        v.sort_by_key(|b| (b.added_days_ago, b.id));
        v.truncate(n);
        v
    }

    pub fn sorted(&self, sort: Sort, filter: Filter) -> Vec<&Book> {
        let mut v: Vec<&Book> = self
            .books
            .iter()
            .filter(|b| match filter {
                Filter::All => true,
                Filter::Unread => b.status == Status::New,
                Filter::Reading => b.status == Status::Reading,
                Filter::Finished => b.status == Status::Finished,
            })
            .collect();
        match sort {
            Sort::Recent => v.sort_by_key(|b| (b.last_read_days_ago.is_none(), b.last_read_days_ago, b.added_days_ago, b.id)),
            Sort::Title => v.sort_by_key(|b| title_key(&b.title)),
            Sort::Author => v.sort_by(|a, b| {
                (surname(&a.author), &a.author, series_pos(a), title_key(&a.title)).cmp(&(surname(&b.author), &b.author, series_pos(b), title_key(&b.title)))
            }),
            Sort::Added => v.sort_by_key(|b| (b.added_days_ago, b.id)),
        }
        v
    }

    /// Authors with their book counts, by surname.
    pub fn authors(&self) -> Vec<(String, usize)> {
        let mut v: Vec<(String, usize)> = Vec::new();
        for b in &self.books {
            match v.iter_mut().find(|(a, _)| *a == b.author) {
                Some(e) => e.1 += 1,
                None => v.push((b.author.clone(), 1)),
            }
        }
        v.sort_by(|a, b| (surname(&a.0), &a.0).cmp(&(surname(&b.0), &b.0)));
        v
    }

    /// Series order first, then title.
    pub fn by_author(&self, author: &str) -> Vec<&Book> {
        let mut v: Vec<&Book> = self.books.iter().filter(|b| b.author == author).collect();
        v.sort_by(|a, b| (series_pos(a), title_key(&a.title)).cmp(&(series_pos(b), title_key(&b.title))));
        v
    }

    /// (name, author of the first book, book count), by name.
    pub fn series(&self) -> Vec<(String, String, usize)> {
        let mut v: Vec<(String, String, usize)> = Vec::new();
        for b in &self.books {
            if let Some((n, _)) = &b.series {
                match v.iter_mut().find(|(s, _, _)| s == n) {
                    Some(e) => e.2 += 1,
                    None => v.push((n.clone(), b.author.clone(), 1)),
                }
            }
        }
        v.sort_by_key(|(n, _, _)| title_key(n));
        v
    }

    pub fn in_series(&self, name: &str) -> Vec<&Book> {
        let mut v: Vec<&Book> = self.books.iter().filter(|b| b.series.as_ref().is_some_and(|(n, _)| n == name)).collect();
        v.sort_by(|a, b| series_idx(a).total_cmp(&series_idx(b)));
        v
    }

    pub fn get(&self, id: u32) -> Option<&Book> {
        self.books.iter().find(|b| b.id == id)
    }
}

fn series_idx(b: &Book) -> f32 {
    b.series.as_ref().map_or(f32::MAX, |s| s.1)
}

/// Sort key: series name and index (milli) for series books, before the lone books.
fn series_pos(b: &Book) -> (bool, String, u32) {
    match &b.series {
        Some((n, x)) => (false, n.clone(), (x * 1000.0) as u32),
        None => (true, String::new(), 0),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn write_png(path: &str, w: u32, h: u32, px: &[u8]) {
        fn crc(data: &[u8]) -> u32 {
            let mut c = !0u32;
            for &b in data {
                c ^= b as u32;
                for _ in 0..8 {
                    c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
                }
            }
            !c
        }
        fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
            out.extend((data.len() as u32).to_be_bytes());
            let mut body = kind.to_vec();
            body.extend(data);
            out.extend(&body);
            out.extend(crc(&body).to_be_bytes());
        }
        let mut raw = Vec::new();
        for row in px.chunks(w as usize) {
            raw.push(0);
            raw.extend(row);
        }
        let mut z = vec![0x78, 0x01];
        let blocks: Vec<&[u8]> = raw.chunks(65535).collect();
        for (i, b) in blocks.iter().enumerate() {
            z.push((i + 1 == blocks.len()) as u8);
            z.extend((b.len() as u16).to_le_bytes());
            z.extend((!(b.len() as u16)).to_le_bytes());
            z.extend(*b);
        }
        let (mut a, mut s) = (1u32, 0u32);
        for &b in &raw {
            a = (a + b as u32) % 65521;
            s = (s + a) % 65521;
        }
        z.extend(((s << 16) | a).to_be_bytes());
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = Vec::new();
        ihdr.extend(w.to_be_bytes());
        ihdr.extend(h.to_be_bytes());
        ihdr.extend([8, 0, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &ihdr);
        chunk(&mut out, b"IDAT", &z);
        chunk(&mut out, b"IEND", &[]);
        std::fs::create_dir_all(std::path::Path::new(path).parent().unwrap()).unwrap();
        std::fs::write(path, out).unwrap();
    }

    #[test]
    fn cover_sheet() {
        let lib = Library::mock();
        let mut text = Text::new();
        let (cw, ch, gap) = (220u32, 330u32, 20u32);
        let (sw, sh) = (4 * (cw + gap) + gap, 3 * (ch + gap) + gap);
        let mut sheet = Canvas::new(sw, sh);
        sheet.fill(255);
        for (i, b) in lib.books.iter().take(12).enumerate() {
            let img = cover(b, &mut text, cw, ch);
            assert_eq!(img.pixels.len(), (cw * ch) as usize);
            let (x, y) = ((i as u32 % 4) * (cw + gap) + gap, (i as u32 / 4) * (ch + gap) + gap);
            sheet.draw_image(&img, Rect::new(x as i32, y as i32, cw, ch));
        }
        let dir = format!("{}/../target/B", env!("CARGO_MANIFEST_DIR"));
        write_png(&format!("{dir}/covers.png"), sw, sh, &sheet.pixels);
        // The extremes render without panicking.
        for (w, h) in [(120, 180), (330, 495)] {
            for b in &lib.books {
                cover(b, &mut text, w, h);
            }
        }
    }

    #[test]
    fn queries() {
        let lib = Library::mock();
        assert_eq!(lib.books.len(), 36);
        assert_eq!(lib.books.iter().filter(|b| b.status == Status::Reading).count(), 4);
        assert_eq!(lib.books.iter().filter(|b| b.status == Status::Finished).count(), 8);
        assert_eq!(lib.current().unwrap().title, "Dune");
        let titles: Vec<_> = lib.in_series("Earthsea Cycle").iter().map(|b| b.title.clone()).collect();
        assert_eq!(titles[0], "A Wizard of Earthsea");
        assert_eq!(titles[4], "The Other Wind");
        let authors = lib.authors();
        assert_eq!(authors[0].0, "Jane Austen");
        let surnames: Vec<_> = authors.iter().map(|a| surname(&a.0).to_string()).collect();
        let mut sorted = surnames.clone();
        sorted.sort();
        assert_eq!(surnames, sorted);
        assert_eq!(lib.series().len(), 6);
        assert_eq!(lib.by_author("J. R. R. Tolkien").last().unwrap().title, "The Hobbit");
        assert_eq!(lib.sorted(Sort::Recent, Filter::Reading).len(), 4);
        assert_eq!(lib.sorted(Sort::Recent, Filter::All)[0].title, "Dune");
        assert_eq!(lib.sorted(Sort::Title, Filter::All)[0].title, "Abaddon's Gate");
        assert_eq!(lib.sorted(Sort::Author, Filter::Unread).iter().all(|b| b.status == Status::New), true);
        assert_eq!(lib.sorted(Sort::Added, Filter::Finished).len(), 8);
        assert!(lib.recently_added(5).len() == 5 && lib.get(1).is_some());
    }
}
