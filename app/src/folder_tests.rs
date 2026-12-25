//! The books folder on the simulated device: the demo library is one folder per author.
use super::*;
use crate::app::{Screen, Tab};
use crate::mock;
use crate::settings::Page;
use rosie_library::{Sort, Status};
use rosie_platform::sim::{self};

struct Rig {
    _root: mock::TempRoot,
    p: Platform,
    app: App,
    books: Vec<PathBuf>,
}

impl Rig {
    fn new() -> Rig {
        let root = mock::TempRoot::new("folder");
        let (mut p, _st) = sim::headless_in(root.path());
        let books = mock::write_demo_library(&p.system.paths().books).unwrap();
        let mut app = App::new(&p, true);
        app.show(Screen::Root(Tab::Settings));
        app.redraw(&mut p, Change::Screen).unwrap();
        Rig { _root: root, p, app, books }
    }
    fn send(&mut self, msg: Msg) {
        self.app.dispatch(&mut self.p, m(msg)).unwrap();
    }
    fn open(&mut self) {
        self.app.dispatch(&mut self.p, set(SMsg::Open(Page::BooksFolder))).unwrap();
        assert_eq!(self.app.screen, Screen::Setting(Page::BooksFolder));
    }
    fn paths(&self) -> Vec<PathBuf> {
        self.app.all(Sort::Title).iter().map(|b| b.path.clone()).collect()
    }
    fn storage(&self) -> PathBuf {
        self.p.system.paths().books
    }
    /// The folder of the first demo book (its author's) and its name.
    fn author_dir(&self) -> (PathBuf, String) {
        let d = self.books[0].parent().unwrap().to_path_buf();
        let n = d.file_name().unwrap().to_string_lossy().into_owned();
        (d, n)
    }
}

#[test]
fn unless_chosen_the_books_folder_is_the_whole_storage() {
    let r = Rig::new();
    assert_eq!(books_dir(&r.app.prefs, &r.p.system.paths()), r.storage());
    assert_eq!(row_value(&r.app), "All of the storage");
    assert_eq!(r.paths().len(), r.books.len());
}

#[test]
fn the_chooser_walks_the_folders_and_takes_the_one_shown() {
    let mut r = Rig::new();
    let (dir, name) = r.author_dir();
    let all = r.books.len();
    r.open();
    assert_eq!(r.app.folder.at, r.storage());
    assert!(r.app.folder.dirs.contains(&name), "{:?}", r.app.folder.dirs);
    // Rosie's own folders and hidden ones are not offered.
    let data = r.p.system.paths().data;
    for d in &r.app.folder.dirs {
        assert!(!d.starts_with('.') && !data.starts_with(r.storage().join(d)), "{d}");
    }
    // A name that is not in the list goes nowhere; Up at the top stays.
    r.send(Msg::Enter("../..".into()));
    r.send(Msg::Up);
    assert_eq!(r.app.folder.at, r.storage());
    r.send(Msg::Enter(name.clone()));
    assert_eq!(r.app.folder.at, dir);
    r.send(Msg::Up);
    assert_eq!(r.app.folder.at, r.storage());
    r.send(Msg::Enter(name.clone()));
    r.send(Msg::Use);
    // Back on the Storage page, which names the folder.
    assert_ne!(r.app.screen, Screen::Setting(Page::BooksFolder));
    assert_eq!(row_value(&r.app), name);
    assert_eq!(r.app.prefs.str(PREF), Some(&*dir.to_string_lossy()));
    // The library is that folder's books and no others.
    let now = r.paths();
    assert!(!now.is_empty() && now.len() < all, "{} of {all}", now.len());
    assert!(now.iter().all(|p| p.starts_with(&dir)), "{now:?}");
    // New books from Calibre go below it.
    assert_eq!(r.app.cal.books_dir, dir);

    // The next start uses it too.
    let app2 = App::new(&r.p, true);
    assert_eq!(app2.all(Sort::Title).len(), now.len());
    assert_eq!(app2.cal.books_dir, dir);
}

#[test]
fn books_outside_the_folder_keep_their_reading_state() {
    let mut r = Rig::new();
    let (dir, _) = r.author_dir();
    let outside = r.paths().into_iter().find(|p| !p.starts_with(&dir)).expect("a book of another author");
    let id = r.app.all(Sort::Title).iter().find(|b| b.path == outside).unwrap().id;
    r.app.lib.set_progress(id, 0.5, "half").unwrap();
    r.app.lib.set_status(id, Status::Finished).unwrap();
    set_books_dir(&mut r.app, &mut r.p, &dir).unwrap();
    assert!(!r.paths().contains(&outside));
    assert!(r.app.book(id).is_none(), "set aside: not opened");
    // Scans do not forget it.
    crate::index::scan(&mut r.app.lib).unwrap();
    // All of the storage again: the book is back as it was left.
    let storage = r.storage();
    set_books_dir(&mut r.app, &mut r.p, &storage).unwrap();
    assert_eq!(r.app.prefs.str(PREF), None);
    assert_eq!(r.paths().len(), r.books.len());
    let b = r.app.all(Sort::Title).iter().find(|b| b.path == outside).cloned().expect("back");
    assert_eq!((b.id, b.status), (id, Status::Finished));
    assert_eq!(r.app.lib.location(id).unwrap().as_deref(), Some("half"));
}

#[test]
fn a_folder_that_is_gone_or_outside_the_storage_is_not_used() {
    let mut r = Rig::new();
    let paths = r.p.system.paths();
    r.app.prefs.set(PREF, paths.books.join("No such folder").display());
    assert_eq!(books_dir(&r.app.prefs, &paths), paths.books);
    r.app.prefs.set(PREF, "/");
    assert_eq!(books_dir(&r.app.prefs, &paths), paths.books);
    r.app.prefs.remove(PREF);
    assert!(set_books_dir(&mut r.app, &mut r.p, Path::new("/")).is_err());
    assert_eq!(r.paths().len(), r.books.len());
    // A folder deleted while the chooser shows it: said, nothing changes.
    let gone = paths.books.join("Soon gone");
    std::fs::create_dir_all(&gone).unwrap();
    r.open();
    r.send(Msg::Enter("Soon gone".into()));
    std::fs::remove_dir(&gone).unwrap();
    r.send(Msg::Use);
    assert_eq!(r.app.screen, Screen::Setting(Page::BooksFolder));
    assert!(r.app.folder.note.is_some());
    assert_eq!(r.app.prefs.str(PREF), None);
}
