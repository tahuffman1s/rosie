//! Rosie. `rosie` on the device; `rosie --sim OUTDIR` draws every screen to PNG files.
mod app;
mod apps;
mod cal;
mod idle;
mod index;
mod keymap;
mod prefs;
mod quick;
mod rotate;
mod readx;
mod sd;
mod timeset;
mod typo;
mod usb;
#[allow(dead_code)]
mod mock;
mod screens;
mod settings;
#[cfg(test)]
mod sd_tests;
#[cfg(test)]
mod tests;
mod widgets;

use app::{App, Msg, Screen, Tab, View};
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
    let shots: Vec<(&str, Screen, View, usize, bool)> = vec![
        ("home", Screen::Root(Tab::Home), View::Grid, 0, false),
        ("library-grid", Screen::Root(Tab::Library), View::Grid, 0, false),
        ("library-grid-p2", Screen::Root(Tab::Library), View::Grid, 1, false),
        ("library-list", Screen::Root(Tab::Library), View::List, 0, false),
        ("library-authors", Screen::Root(Tab::Library), View::Authors, 0, false),
        ("library-author", Screen::Author("Ursula K. Le Guin".into()), View::Grid, 0, false),
        ("library-series", Screen::Root(Tab::Library), View::Series, 0, false),
        ("library-series-books", Screen::SeriesBooks("Earthsea Cycle".into()), View::Grid, 0, false),
        ("library-collections", Screen::Root(Tab::Library), View::Collections, 0, false),
        ("library-collection-books", Screen::CollectionBooks("Science fiction".into()), View::Grid, 0, false),
        ("library-sort", Screen::Root(Tab::Library), View::Grid, 0, true),
        ("details", Screen::Details(first_new), View::Grid, 0, false),
        ("details-reading", Screen::Details(reading), View::Grid, 0, false),
        ("settings", Screen::Root(Tab::Settings), View::Grid, 0, false),
    ];
    for (name, screen, view, page, sheet) in shots {
        app.show(screen);
        app.view = view;
        app.page = page;
        app.sort_open = sheet;
        shot(&mut app, &mut p, name, Change::Screen)?;
    }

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
    for shots in [typo::sim_shots, quick::sim_shots, timeset::sim_shots, cal::sim_shots, apps::sim_shots, readx::sim_shots] {
        app.show(Screen::Root(Tab::Home));
        shots(&mut app, &mut p, &state, out)?;
    }
    Ok(())
}

fn main() {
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
    let mut app = App::new(&platform, false);
    if let Err(e) = app.run(&mut platform) {
        eprintln!("rosie: {e}");
        std::process::exit(1);
    }
}
