//! Rosie. `rosie` on the device; `rosie --sim OUTDIR` draws every screen to PNG files.
mod app;
#[allow(dead_code)]
mod mock;
mod screens;
#[cfg(test)]
mod tests;
mod widgets;

use app::{App, Screen, Tab, View};
use rosie_ui::refresh::Change;
use std::path::Path;

fn sim(out: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(out)?;
    let (mut p, state) = rosie_platform::sim::headless();
    let mut app = App::new(&p, true);
    let first_new = app.lib.books.iter().find(|b| b.status == mock::Status::New).map(|b| b.id).unwrap_or(1);
    let reading = app.lib.current().map(|b| b.id).unwrap_or(1);
    let shots: Vec<(&str, Screen, View, usize, bool)> = vec![
        ("home", Screen::Root(Tab::Home), View::Grid, 0, false),
        ("library-grid", Screen::Root(Tab::Library), View::Grid, 0, false),
        ("library-grid-p2", Screen::Root(Tab::Library), View::Grid, 1, false),
        ("library-list", Screen::Root(Tab::Library), View::List, 0, false),
        ("library-authors", Screen::Root(Tab::Library), View::Authors, 0, false),
        ("library-author", Screen::Author("Ursula K. Le Guin".into()), View::Grid, 0, false),
        ("library-series", Screen::Root(Tab::Library), View::Series, 0, false),
        ("library-series-books", Screen::SeriesBooks("Earthsea Cycle".into()), View::Grid, 0, false),
        ("library-sort", Screen::Root(Tab::Library), View::Grid, 0, true),
        ("details", Screen::Details(first_new), View::Grid, 0, false),
        ("details-reading", Screen::Details(reading), View::Grid, 0, false),
        ("settings", Screen::Root(Tab::Settings), View::Grid, 0, false),
        ("wifi", Screen::Wifi, View::Grid, 0, false),
        ("about", Screen::About, View::Grid, 0, false),
        ("reader", Screen::Reader(reading), View::Grid, 0, false),
    ];
    for (name, screen, view, page, sheet) in shots {
        app.screen = screen;
        app.view = view;
        app.page = page;
        app.sort_open = sheet;
        app.redraw(&mut p, Change::Screen)?;
        let path = out.join(format!("{name}.png"));
        state.borrow().save_png(&path)?;
        println!("{}", path.display());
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
