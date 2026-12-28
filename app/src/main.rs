//! Rosie. `rosie` on the device; `rosie --sim OUTDIR` draws every screen to PNG files.
mod app;
mod apps;
mod audio;
mod bluetooth;
mod cal;
mod covers;
mod defaults;
mod eink;
mod idle;
mod overnight;
mod index;
mod keymap;
mod orient;
mod prefs;
mod quick;
mod rotate;
mod readx;
mod sd;
mod shelf;
mod timeset;
mod typo;
mod usb;
mod usbhost;
mod vpn;
mod firewall;
mod folder;
mod hwkeys;
mod player;
mod pointer;
mod power;
mod mdns;
mod printers;
#[allow(dead_code)]
mod mock;
mod screens;
mod session;
#[cfg(test)]
mod session_tests;
mod settings;
#[cfg(test)]
mod sd_tests;
#[cfg(test)]
mod perf;
#[cfg(test)]
mod tests;
mod widgets;

use app::{App, Layout, Msg, Screen, Tab, View};
use rosie_ui::refresh::Change;
use std::path::Path;

/// One PNG per screen, from a demo library in a fresh temporary root (see `mock`).
fn sim(out: &Path) -> std::io::Result<()> {
    use rosie_ui::widget::KeyPress;
    std::fs::create_dir_all(out)?;
    let root = mock::TempRoot::new("sim");
    let (mut p, state) = rosie_platform::sim::headless_in(root.path());
    mock::write_demo_library(&p.system.paths().books)?;
    let mut app = App::new(&p, true);
    wait_indexed(&mut app);
    settings::refresh(&mut app, &mut p);
    mock::apply_demo_state(&mut app.lib, true).map_err(std::io::Error::other)?;
    app.changed();
    let new_id = app.all(rosie_library::Sort::Added).iter().find(|b| b.status == rosie_library::Status::New).map(|b| b.id);
    let reading = app.current().map(|b| b.id);
    let (Some(first_new), Some(reading)) = (new_id, reading) else {
        return Err(std::io::Error::other("the demo library did not load"));
    };
    let shot = |app: &mut App, p: &mut rosie_platform::Platform, name: &str, change: Change| -> std::io::Result<()> {
        app.redraw(p, change)?;
        let path = out.join(format!("{name}.png"));
        state.borrow().save_png(&path)?;
        println!("{}", path.display());
        Ok(())
    };
    let shots: Vec<(&str, Screen, View, Layout, usize)> = vec![
        ("home", Screen::Root(Tab::Home), View::Books, Layout::Covers, 0),
        ("library-grid", Screen::Root(Tab::Library), View::Books, Layout::Covers, 0),
        ("library-grid-p2", Screen::Root(Tab::Library), View::Books, Layout::Covers, 1),
        ("library-list", Screen::Root(Tab::Library), View::Books, Layout::List, 0),
        ("library-authors", Screen::Root(Tab::Library), View::Authors, Layout::Covers, 0),
        ("library-author", Screen::Author("Ursula K. Le Guin".into()), View::Books, Layout::Covers, 0),
        ("library-series", Screen::Root(Tab::Library), View::Series, Layout::Covers, 0),
        ("library-series-books", Screen::SeriesBooks("Earthsea Cycle".into()), View::Books, Layout::Covers, 0),
        ("library-collections", Screen::Root(Tab::Library), View::Collections, Layout::Covers, 0),
        ("library-collection-books", Screen::CollectionBooks("Science fiction".into()), View::Books, Layout::Covers, 0),
        ("library-folders", Screen::Root(Tab::Library), View::Folders, Layout::Covers, 0),
        ("details", Screen::Details(first_new), View::Books, Layout::Covers, 0),
        ("details-reading", Screen::Details(reading), View::Books, Layout::Covers, 0),
        ("settings", Screen::Root(Tab::Settings), View::Books, Layout::Covers, 0),
    ];
    for (name, screen, view, layout, page) in shots {
        app.show(screen);
        app.view = view;
        app.layout = layout;
        app.page = page;
        shot(&mut app, &mut p, name, Change::Screen)?;
    }
    let books = p.system.paths().books;
    library_shots(&mut app, &mut p, &state, out, &books)?;

    // The reader: the page, its menu, the contents, bigger text.
    app.show(Screen::Reader(reading));
    shot(&mut app, &mut p, "reader", Change::Screen)?;
    app.update(Msg::ReaderMenu);
    shot(&mut app, &mut p, "reader-menu", Change::Content)?;
    app.update(Msg::OpenToc);
    shot(&mut app, &mut p, "reader-contents", Change::Screen)?;
    app.update(Msg::Back);
    app.update(Msg::TextSize(3));
    shot(&mut app, &mut p, "reader-large", Change::Book)?;
    app.update(Msg::ReaderMenu);
    app.update(Msg::TextSize(-3));
    shot(&mut app, &mut p, "reader-turned", Change::Book)?;
    app.show(Screen::Reader(first_new));
    shot(&mut app, &mut p, "reader-first-page", Change::Screen)?;
    app.show(Screen::Root(Tab::Home));

    // Search: empty with the keyboard, typing, results over the whole screen.
    app.show(Screen::Search);
    shot(&mut app, &mut p, "search", Change::Screen)?;
    for c in "ear".chars() {
        app.update(Msg::Key(KeyPress::Char(c)));
    }
    shot(&mut app, &mut p, "search-results", Change::Content)?;
    app.update(Msg::Key(KeyPress::Enter));
    shot(&mut app, &mut p, "search-results-full", Change::Content)?;
    app.show(Screen::Search);
    for c in "zzq".chars() {
        app.update(Msg::Key(KeyPress::Char(c)));
    }
    shot(&mut app, &mut p, "search-none", Change::Screen)?;

    app.show(Screen::Root(Tab::Home));
    settings::sim_shots(&mut app, &mut p, &state, out)?;
    for shots in [power::sim_shots, typo::sim_shots, quick::sim_shots, timeset::sim_shots, cal::sim_shots, apps::sim_shots, readx::sim_shots] {
        app.show(Screen::Root(Tab::Home));
        shots(&mut app, &mut p, &state, out)?;
    }
    Ok(())
}

/// The sim has no input to wait with: let the background listing and indexing finish
/// (the first screens would show a half-filled library) and pick up what it found.
fn wait_indexed(app: &mut App) {
    let start = std::time::Instant::now();
    let mut listed = false;
    while start.elapsed() < std::time::Duration::from_secs(60) {
        listed |= app.lib.take_report().is_some();
        if listed && app.lib.indexing().is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    app.lib.take_changed();
    app.lib.take_updated();
    app.changed();
}

/// The Library's other states: options, book actions, delete, hidden books, an empty
/// library and indexing in progress.
fn library_shots(app: &mut App, p: &mut rosie_platform::Platform, state: &rosie_platform::sim::SimHandle, out: &Path, root: &Path) -> std::io::Result<()> {
    use shelf::Msg as S;
    let shot = |app: &mut App, p: &mut rosie_platform::Platform, name: &str, change: Change| -> std::io::Result<()> {
        app.redraw(p, change)?;
        let path = out.join(format!("{name}.png"));
        state.borrow().save_png(&path)?;
        println!("{}", path.display());
        Ok(())
    };
    let book = mock::id_by_title(&app.lib, "The Fellowship of the Ring").ok_or_else(|| std::io::Error::other("demo book missing"))?;
    app.show(Screen::Root(Tab::Library));
    shot(app, p, "library-grid", Change::Screen)?;
    app.update(Msg::OpenOptions);
    shot(app, p, "library-options", Change::Content)?;
    app.update(Msg::Dismiss);
    app.update(Msg::SetView(View::Authors));
    app.update(Msg::OpenOptions);
    shot(app, p, "library-options-authors", Change::Content)?;
    app.update(Msg::Dismiss);
    app.update(Msg::SetView(View::Books));
    app.update(Msg::SetLayout(Layout::List));
    app.update(Msg::Shelf(S::Menu(book)));
    shot(app, p, "library-menu", Change::Content)?;
    app.update(Msg::Shelf(S::AskDelete(book)));
    shot(app, p, "library-delete", Change::Content)?;
    app.shelf.notice = Some("Could not delete: the card is read-only".into());
    shot(app, p, "library-delete-failed", Change::Content)?;
    app.update(Msg::Dismiss);
    app.update(Msg::SetLayout(Layout::Covers));

    // Indexing in progress, with books on screen.
    app.idx.fake = Some(rosie_library::Indexing { done: 0, total: 0, listing: Some(1204) });
    shot(app, p, "library-finding", Change::Content)?;
    app.idx.fake = Some(rosie_library::Indexing { done: 120, total: 900, listing: None });
    shot(app, p, "library-indexing", Change::Content)?;
    app.idx.fake = None;

    // Hidden books: two the user hid, a file the filter drops.
    let junk = root.join("Software/Tool");
    std::fs::create_dir_all(&junk)?;
    std::fs::write(junk.join("README.txt"), vec![b'x'; 4096])?;
    let hide: Vec<_> = ["Emma", "Moby-Dick"].iter().filter_map(|t| mock::id_by_title(&app.lib, t)).collect();
    app.show(Screen::Root(Tab::Library));
    for id in &hide {
        if let Err(e) = app.lib.set_hidden(*id, true) {
            eprintln!("rosie: sim: hide: {e}");
        }
    }
    let _ = crate::index::scan(&mut app.lib);
    wait_indexed(app);
    app.update(Msg::Shelf(S::OpenHidden));
    shot(app, p, "library-hidden", Change::Screen)?;
    if let Some(id) = app.hidden().items.first().map(|h| h.0.id) {
        app.update(Msg::Shelf(S::Menu(id)));
        shot(app, p, "library-hidden-menu", Change::Content)?;
        app.update(Msg::Dismiss);
    }
    for id in &hide {
        let _ = app.lib.set_hidden(*id, false);
    }
    let _ = std::fs::remove_dir_all(root.join("Software"));
    let _ = crate::index::scan(&mut app.lib);
    wait_indexed(app);
    app.show(Screen::Root(Tab::Library));

    // A library without books, in a root of its own.
    let empty = mock::TempRoot::new("sim-empty");
    let (mut p2, state2) = rosie_platform::sim::headless_in(empty.path());
    std::fs::create_dir_all(p2.system.paths().books)?;
    let mut app2 = App::new(&p2, true);
    wait_indexed(&mut app2);
    for (name, screen) in [("library-empty", Screen::Root(Tab::Library)), ("library-hidden-empty", Screen::Hidden)] {
        app2.show(screen);
        app2.redraw(&mut p2, Change::Screen)?;
        let path = out.join(format!("{name}.png"));
        state2.borrow().save_png(&path)?;
        println!("{}", path.display());
    }
    Ok(())
}

fn main() {
    app::mark_started();
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--sim") {
        let out = args.get(2).map(String::as_str).unwrap_or("rosie-screens");
        if let Err(e) = sim(Path::new(out)) {
            eprintln!("rosie: {e}");
            std::process::exit(1);
        }
        return;
    }
    let mut platform = match rosie_platform::eros::open() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("rosie: {e}");
            std::process::exit(1);
        }
    };
    app::start_mark("platform open");
    let mut app = App::new(&platform, false);
    app::start_mark("app ready");
    if let Err(e) = app.run(&mut platform) {
        eprintln!("rosie: {e}");
        std::process::exit(1);
    }
}
