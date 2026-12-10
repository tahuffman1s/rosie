//! Bounded cache of cover images: only what the screens showed lately stays in memory
//! (a library of thousands of books must not keep every thumbnail).
use rosie_library::{Book, BookId};
use rosie_ui::canvas::GreyImage;
use rosie_ui::text::Text;
use std::collections::HashMap;
use std::hash::Hash;
use std::rc::Rc;

/// A map that keeps at most `cap` entries; the least recently used ones go first.
pub struct Lru<K, V> {
    map: HashMap<K, (V, u64)>,
    tick: u64,
    cap: usize,
}

impl<K: Hash + Eq + Clone, V: Clone> Lru<K, V> {
    pub fn new(cap: usize) -> Self {
        Lru { map: HashMap::new(), tick: 0, cap: cap.max(4) }
    }
    pub fn get(&mut self, k: &K) -> Option<V> {
        self.tick += 1;
        let t = self.tick;
        self.map.get_mut(k).map(|e| {
            e.1 = t;
            e.0.clone()
        })
    }
    pub fn insert(&mut self, k: K, v: V) {
        self.tick += 1;
        self.map.insert(k, (v, self.tick));
        if self.map.len() > self.cap {
            // Drop the older quarter at once so this scan is rare.
            let mut ticks: Vec<u64> = self.map.values().map(|e| e.1).collect();
            ticks.sort_unstable();
            let cut = ticks[(ticks.len() / 4).max(1) - 1];
            self.map.retain(|_, e| e.1 > cut);
        }
    }
    pub fn retain(&mut self, mut f: impl FnMut(&K) -> bool) {
        self.map.retain(|k, _| f(k));
    }
    pub fn clear(&mut self) {
        self.map.clear();
    }
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.map.len()
    }
}

/// Decoded thumbnails and placeholders, by book and size.
pub struct Covers {
    imgs: Lru<(i64, u32, u32), Rc<GreyImage>>,
    /// Decoded files (`None`: the book has no usable thumbnail), shared by all sizes.
    files: Lru<(i64, bool), Option<Rc<GreyImage>>>,
    /// Books shown with a placeholder because they have no cover yet; the app tells the
    /// library, which makes them next in its queue.
    wanted: Vec<BookId>,
}

impl Default for Covers {
    fn default() -> Self {
        Covers { imgs: Lru::new(150), files: Lru::new(120), wanted: vec![] }
    }
}

impl Covers {
    /// A cover for `w` x `h`: the library's grey thumbnail (the grid one, or the hero one
    /// for big covers), else a placeholder with the title.
    pub fn get(&mut self, text: &mut Text, b: &Book, w: u32, h: u32) -> Rc<GreyImage> {
        let key = (b.id.0, w, h);
        if let Some(c) = self.imgs.get(&key) {
            return c;
        }
        if b.cover_thumb.is_none() {
            self.wanted.push(b.id);
        }
        let img = self.file(b, w > 220).unwrap_or_else(|| Rc::new(crate::widgets::placeholder(text, &b.title, w, h)));
        self.imgs.insert(key, img.clone());
        img
    }

    fn file(&mut self, b: &Book, hero: bool) -> Option<Rc<GreyImage>> {
        let key = (b.id.0, hero);
        if let Some(c) = self.files.get(&key) {
            return c;
        }
        let path = if hero { b.cover_hero.as_ref().or(b.cover_thumb.as_ref()) } else { b.cover_thumb.as_ref() };
        let img = path.and_then(|p| image::open(p).ok()).map(|i| {
            let g = i.to_luma8();
            Rc::new(GreyImage { width: g.width(), height: g.height(), pixels: g.into_raw() })
        });
        self.files.insert(key, img.clone());
        img
    }

    /// Forget the covers of these books (their thumbnail or title changed).
    pub fn evict(&mut self, ids: &[BookId]) {
        self.imgs.retain(|k| !ids.iter().any(|i| i.0 == k.0));
        self.files.retain(|k| !ids.iter().any(|i| i.0 == k.0));
    }

    pub fn clear(&mut self) {
        self.imgs.clear();
        self.files.clear();
    }

    /// Books shown without a cover since the last call.
    pub fn take_wanted(&mut self) -> Vec<BookId> {
        std::mem::take(&mut self.wanted)
    }

    /// Images held (for tests).
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.imgs.len() + self.files.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lru_is_bounded_and_keeps_the_recent() {
        let mut l: Lru<u32, u32> = Lru::new(100);
        l.insert(0, 0);
        for i in 1..1000 {
            l.insert(i, i);
            // Keep touching key 0: it must survive.
            assert_eq!(l.get(&0), Some(0));
            assert!(l.len() <= 100, "{}", l.len());
        }
        assert!(l.get(&999).is_some());
        assert!(l.get(&1).is_none());
    }
}
