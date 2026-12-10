//! Background indexing of the library: phase 1 of a scan is quick, the library then reads
//! metadata and makes covers on a low-priority thread. This module carries those results
//! to the screen without hammering the e-ink panel: caches of changed books are dropped
//! at once, the redraw is limited to one per few seconds, only on library-like screens
//! (never while reading), and never a full refresh.
use crate::app::{App, Screen};
use crate::screens::thousands;
use rosie_library::{BookId, Indexing, Library, ScanReport};
use rosie_platform::Platform;
use rosie_ui::refresh::Change;
use std::io;
use std::time::{Duration, Instant};

/// Least time between two redraws caused by background indexing.
pub const MIN_REDRAW: Duration = Duration::from_secs(5);
/// How long the background thread stays quiet after input or a page turn.
pub const HOLD: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub struct State {
    last_draw: Option<Instant>,
    /// What the screen showed last (progress numbers; `None` = no progress line).
    shown: Option<Indexing>,
    /// Updated books whose covers still need a redraw.
    pending: bool,
    /// Progress to show instead of the library's (the sim's pictures).
    pub fake: Option<Indexing>,
}

/// Scan for the live paths: fast phase 1 with the rest in the background. Tests (and so
/// everything driven by `cfg(test)`) scan synchronously, so covers and metadata are there
/// at once.
pub fn scan(lib: &mut Library) -> rosie_library::Result<ScanReport> {
    if cfg!(test) {
        lib.scan()
    } else {
        lib.scan_background()
    }
}

/// The status text of the Library while indexing: "Finding books... 1,204 found" while
/// the storage is still being walked, then "Reading covers 120 of 900".
pub fn status_text(app: &App) -> Option<String> {
    let i = app.idx.fake.or_else(|| app.lib.indexing())?;
    if let Some(n) = i.listing {
        return Some(format!("Finding books\u{2026} {} found", thousands(n)));
    }
    if i.total == 0 {
        return None;
    }
    Some(format!("Reading covers {} of {}", thousands(i.done.min(i.total)), thousands(i.total)))
}

pub fn wants_tick(app: &App) -> bool {
    app.lib.indexing().is_some() || app.idx.pending || app.idx.shown.is_some()
}

fn visible_screen(app: &App) -> bool {
    !matches!(app.screen, Screen::Reader(_) | Screen::Contents(_))
}

/// For `App::tick`.
pub fn tick(app: &mut App, _p: &mut Platform) -> io::Result<Option<Change>> {
    // Books found, hidden or removed: the lists are stale. Cheap to drop; they are built
    // again by the next redraw, which is limited below.
    if app.lib.take_changed() {
        app.changed();
        app.idx.pending = true;
    }
    if let Some(r) = app.lib.take_report() {
        eprintln!("rosie: library: {} new, {} changed, {} gone, {} unchanged", r.added, r.updated, r.removed, r.unchanged);
    }
    let updated: Vec<BookId> = app.lib.take_updated();
    if !updated.is_empty() {
        app.evict_covers(&updated);
        app.changed();
        app.idx.pending = true;
    }
    let now = app.lib.indexing();
    if now != app.idx.shown {
        app.idx.pending = true;
    }
    if !app.idx.pending || !visible_screen(app) {
        return Ok(None);
    }
    if app.idx.last_draw.is_some_and(|t| t.elapsed() < MIN_REDRAW) {
        return Ok(None);
    }
    app.idx.pending = false;
    app.idx.shown = now;
    app.idx.last_draw = Some(Instant::now());
    Ok(Some(Change::Content))
}
