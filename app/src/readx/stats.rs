//! Reading statistics: time read and pages turned, per day and per book, kept in
//! `<data>/stats.txt` (tab separated: `day<TAB>n<TAB>secs<TAB>pages`,
//! `book<TAB>id<TAB>secs<TAB>pages<TAB>last_day<TAB>title`).
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

/// The longest gap between two page turns that still counts as reading.
pub const IDLE_CAP: i64 = 180;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tally {
    pub secs: u64,
    pub pages: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BookTally {
    pub tally: Tally,
    pub last_day: i64,
    pub title: String,
}

#[derive(Debug, Default)]
pub struct Stats {
    /// By day number (days since 1970-01-01, local).
    pub days: BTreeMap<i64, Tally>,
    pub books: BTreeMap<String, BookTally>,
    path: Option<PathBuf>,
    dirty: bool,
}

/// Day number of a unix time at a UTC offset.
pub fn day_of(unix: i64, utc_offset: i32) -> i64 {
    (unix + utc_offset as i64).div_euclid(86_400)
}

/// "h:mm" style text: "42 min", "3 h 05 min".
pub fn duration(secs: u64) -> String {
    let m = (secs + 30) / 60;
    if m < 1 {
        "under a minute".to_string()
    } else if m < 60 {
        format!("{m} min")
    } else {
        format!("{} h {:02} min", m / 60, m % 60)
    }
}

impl Stats {
    pub fn load(dir: &Path) -> Stats {
        let path = dir.join("stats.txt");
        let mut s = Stats { path: Some(path.clone()), ..Stats::default() };
        let Ok(text) = std::fs::read_to_string(path) else { return s };
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            let n = |i: usize| f.get(i).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
            match f.first().copied() {
                Some("day") if f.len() >= 4 => {
                    s.days.insert(n(1), Tally { secs: n(2) as u64, pages: n(3) as u64 });
                }
                Some("book") if f.len() >= 5 => {
                    s.books.insert(f[1].to_string(), BookTally { tally: Tally { secs: n(2) as u64, pages: n(3) as u64 }, last_day: n(4), title: f.get(5).unwrap_or(&"").to_string() });
                }
                _ => {}
            }
        }
        s
    }

    pub fn memory() -> Stats {
        Stats::default()
    }

    /// Adds reading time and turned pages for a book on `day`.
    pub fn add(&mut self, day: i64, book: &str, title: &str, secs: u64, pages: u64) {
        if secs == 0 && pages == 0 {
            return;
        }
        let d = self.days.entry(day).or_default();
        d.secs += secs;
        d.pages += pages;
        let b = self.books.entry(book.to_string()).or_default();
        b.tally.secs += secs;
        b.tally.pages += pages;
        b.last_day = day;
        if !title.is_empty() {
            b.title = title.to_string();
        }
        self.dirty = true;
    }

    pub fn day(&self, day: i64) -> Tally {
        self.days.get(&day).cloned().unwrap_or_default()
    }

    /// Seconds per page: this book's average once it has a few pages, else everything
    /// read, else `None`.
    pub fn secs_per_page(&self, book: &str) -> Option<f32> {
        let avg = |t: &Tally| (t.pages >= 5 && t.secs > 0).then(|| t.secs as f32 / t.pages as f32);
        self.books.get(book).and_then(|b| avg(&b.tally)).or_else(|| {
            let all = self.books.values().fold(Tally::default(), |a, b| Tally { secs: a.secs + b.tally.secs, pages: a.pages + b.tally.pages });
            avg(&all)
        })
    }

    /// The last `n` days up to and including `today`, oldest first.
    pub fn last_days(&self, today: i64, n: i64) -> Vec<(i64, Tally)> {
        (today - n + 1..=today).map(|d| (d, self.day(d))).collect()
    }

    /// Books by time read, most first.
    pub fn top_books(&self, n: usize) -> Vec<(&str, &BookTally)> {
        let mut v: Vec<(&str, &BookTally)> = self.books.iter().map(|(k, b)| (k.as_str(), b)).collect();
        v.sort_by(|a, b| b.1.tally.secs.cmp(&a.1.tally.secs));
        v.truncate(n);
        v
    }

    pub fn dirty(&self) -> bool {
        self.dirty
    }

    pub fn save(&mut self) -> io::Result<()> {
        let Some(path) = &self.path else { return Ok(()) };
        if !self.dirty {
            return Ok(());
        }
        let mut s = String::new();
        for (d, t) in &self.days {
            s += &format!("day\t{d}\t{}\t{}\n", t.secs, t.pages);
        }
        for (k, b) in &self.books {
            s += &format!("book\t{k}\t{}\t{}\t{}\t{}\n", b.tally.secs, b.tally.pages, b.last_day, b.title.replace(['\t', '\n'], " "));
        }
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, s)?;
        std::fs::rename(&tmp, path)?;
        self.dirty = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totals_days_and_speed() {
        let mut s = Stats::memory();
        s.add(100, "a", "Alpha", 600, 10);
        s.add(100, "b", "Beta", 60, 1);
        s.add(101, "a", "", 300, 5);
        assert_eq!(s.day(100), Tally { secs: 660, pages: 11 });
        assert_eq!(s.books["a"].tally, Tally { secs: 900, pages: 15 });
        assert_eq!(s.books["a"].title, "Alpha");
        assert_eq!(s.secs_per_page("a"), Some(60.0));
        // A book with few pages falls back on the overall speed.
        assert!((s.secs_per_page("b").unwrap() - 960.0 / 16.0).abs() < 0.01);
        assert_eq!(s.secs_per_page("zzz"), s.secs_per_page("b"));
        let l = s.last_days(101, 3);
        assert_eq!(l.iter().map(|(d, t)| (*d, t.secs)).collect::<Vec<_>>(), vec![(99, 0), (100, 660), (101, 300)]);
        assert_eq!(s.top_books(1)[0].0, "a");
    }

    #[test]
    fn saved_and_loaded_and_day_numbers() {
        let d = tempfile::tempdir().unwrap();
        let mut s = Stats::load(d.path());
        s.add(5, "k", "T\tx", 90, 3);
        assert!(s.dirty());
        s.save().unwrap();
        let t = Stats::load(d.path());
        assert_eq!(t.day(5), Tally { secs: 90, pages: 3 });
        assert_eq!(t.books["k"].title, "T x");
        assert_eq!(day_of(86_399, 0), 0);
        assert_eq!(day_of(86_399, 3600), 1);
        assert_eq!(day_of(0, -3600), -1);
        assert_eq!(duration(20), "under a minute");
        assert_eq!(duration(125 * 60), "2 h 05 min");
    }
}
