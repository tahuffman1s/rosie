//! The SD card as a library source: what the system says about it, which folders the
//! library scans, and the eject action. Rosie only reads books from the card; its
//! database, thumbnails, annotations and settings stay in the internal data folder.
//! Everything goes through `rosie_platform::System` (`sd_state`, `sd_eject`, ...), so the
//! sim can fake a card (`SimState::sd_insert`).
use crate::app::{App, Screen, Tab};
use rosie_platform::storage::{SdState, StatusLight};
use rosie_platform::{Paths, Platform};
use rosie_ui::refresh::Change;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How often the idle app looks at the state file (a small read).
pub const POLL: Duration = Duration::from_secs(3);
/// Looks closer together than this are skipped (the busy tick is 1 s).
const MIN_GAP: Duration = Duration::from_secs(2);

/// Which volume the Library lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    All,
    Internal,
    Sd,
}

impl Source {
    pub const ALL: [Source; 3] = [Source::All, Source::Internal, Source::Sd];

    pub fn name(self) -> &'static str {
        match self {
            Source::All => "All",
            Source::Internal => "Internal",
            Source::Sd => "SD card",
        }
    }

    /// Whether a book that is (`on_sd`) or is not on the card belongs to this source.
    pub fn keeps(self, on_sd: bool) -> bool {
        match self {
            Source::All => true,
            Source::Internal => !on_sd,
            Source::Sd => on_sd,
        }
    }
}

pub struct State {
    /// Where the card is mounted on this platform; `None` when there is no SD slot.
    pub root: Option<PathBuf>,
    /// The last state seen (`None`: no SD slot).
    pub state: Option<SdState>,
    /// Result of the last eject / mount, for the Storage page.
    pub note: Option<String>,
    pub light: StatusLight,
    /// (total, free) of the internal volume and of the card, loaded by `load_space`.
    pub internal_space: Option<(u64, u64)>,
    pub sd_space: Option<(u64, u64)>,
    pub(crate) last: Option<Instant>,
}

impl State {
    pub fn new(p: &Platform) -> State {
        State {
            root: p.system.sd_mount_point(),
            state: p.system.sd_state(),
            note: None,
            light: p.system.status_light(),
            internal_space: None,
            sd_space: None,
            last: None,
        }
    }

    /// The device has an SD slot Rosie knows about.
    pub fn supported(&self) -> bool {
        self.root.is_some()
    }

    pub fn mounted(&self) -> bool {
        self.state.as_ref().is_some_and(|s| s.is_mounted())
    }

    /// `path` is a file on the card's mount point (whether or not it is mounted now).
    pub fn on_sd(&self, path: &Path) -> bool {
        self.root.as_ref().is_some_and(|r| path.starts_with(r))
    }

    /// A line for the Settings root: "Ready", "No card", ...
    pub fn summary(&self) -> String {
        match &self.state {
            Some(s) => format!("SD card: {}", s.label().to_lowercase()),
            None => "Internal only".to_string(),
        }
    }
}

/// The folders the library scans besides the books folder, and those whose books are
/// unavailable now: `(extra, hidden)` for `Library::set_sources`.
pub fn sources(root: Option<&Path>, mounted: bool) -> (Vec<PathBuf>, Vec<PathBuf>) {
    match root {
        Some(r) if mounted => (vec![r.to_path_buf()], vec![]),
        Some(r) => (vec![], vec![r.to_path_buf()]),
        None => (vec![], vec![]),
    }
}

/// The folders the library scan skips: Rosie's data, the logo and boot-asset folders,
/// installed apps and their data (all under the internal volume, as is the thumbnails
/// folder the library adds itself). Not the SD card: nothing here is inside its mount.
pub fn exclude_list(paths: &Paths) -> Vec<PathBuf> {
    let base = paths.data.parent().map(Path::to_path_buf).unwrap_or_else(|| paths.data.clone());
    let mut v = vec![paths.data.clone(), paths.logos.clone(), paths.boot_assets.clone(), base.join("apps"), base.join("app-data")];
    // The whole system folder (eros: `/mnt/ext1/eros`) unless the books folder is inside it.
    if !paths.books.starts_with(&base) {
        v.push(base);
    }
    v
}

/// The card's folders for the first scan, from the platform.
pub fn initial_sources(p: &Platform) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let st = p.system.sd_state();
    sources(p.system.sd_mount_point().as_deref(), st.is_some_and(|s| s.is_mounted()))
}

/// The idle timeout for `App::run` so a card put in or taken out is noticed.
pub fn poll_timeout(app: &App) -> Option<Duration> {
    app.sd.supported().then_some(POLL)
}

fn apply_sources(app: &mut App) {
    let (extra, hidden) = sources(app.sd.root.as_deref(), app.sd.mounted());
    app.lib.set_sources(extra, hidden);
}

/// Close the open book if it is on the card (the place is saved), and leave the reader.
/// `true` when the screen changed.
pub fn leave_card_book(app: &mut App) -> bool {
    if !app.reader.as_ref().is_some_and(|r| app.sd.on_sd(&r.path)) {
        return false;
    }
    app.close_book();
    if matches!(app.screen, Screen::Reader(_) | Screen::Contents(_)) || app.on_stack_reader() {
        app.root(Tab::Library);
    }
    true
}

/// Look at the card's state; on a change, update the library (scan on insert, hide on
/// eject or removal). `force` skips the rate limit. `true` when something changed.
pub fn poll(app: &mut App, p: &mut Platform, force: bool) -> bool {
    if !app.sd.supported() || (!force && app.sd.last.is_some_and(|t| t.elapsed() < MIN_GAP)) {
        return false;
    }
    app.sd.last = Some(Instant::now());
    let Some(new) = p.system.sd_state() else { return false };
    if app.sd.state.as_ref() == Some(&new) {
        return false;
    }
    let was = app.sd.mounted();
    app.sd.state = Some(new);
    let is = app.sd.mounted();
    if was && !is {
        // The files are gone from under an open book: leave it before anything reads it.
        leave_card_book(app);
        if app.source == Source::Sd {
            app.source = Source::All;
        }
    }
    apply_sources(app);
    if is && !was {
        match crate::index::scan(&mut app.lib) {
            Ok(r) => eprintln!("rosie: sd: {} new, {} changed, {} gone", r.added, r.updated, r.removed),
            Err(e) => eprintln!("rosie: sd scan: {e}"),
        }
    }
    app.changed();
    load_space(app, p);
    true
}

/// Free space of both volumes, for the Storage page.
pub fn load_space(app: &mut App, p: &Platform) {
    let books = p.system.paths().books;
    app.sd.internal_space = p.system.space(&books);
    app.sd.sd_space = match (&app.sd.root, app.sd.mounted()) {
        (Some(r), true) => p.system.space(r),
        _ => None,
    };
}

/// For `App::tick`: notice a card coming or going. Redraws unless a book is open.
pub fn tick(app: &mut App, p: &mut Platform) -> io::Result<Option<Change>> {
    let was_reading = matches!(app.screen, Screen::Reader(_) | Screen::Contents(_));
    if !poll(app, p, false) {
        return Ok(None);
    }
    let reading = matches!(app.screen, Screen::Reader(_) | Screen::Contents(_));
    Ok(match (was_reading, reading) {
        (true, true) => None,
        (true, false) => Some(Change::LeaveBook),
        _ => Some(Change::Content),
    })
}

/// Eject the card: close its open book, sync and unmount through the system. Sets
/// `app.sd.note` to "Safe to remove the SD card" or the reason it failed.
pub fn eject(app: &mut App, p: &mut Platform) {
    if !app.sd.mounted() {
        app.sd.note = Some("There is no SD card to eject.".into());
        return;
    }
    leave_card_book(app);
    app.sd.note = Some(match p.system.sd_eject() {
        Ok(()) => {
            // The state file says "ejected" by now (eros-sdmount writes it before it exits).
            poll(app, p, true);
            "Safe to remove the SD card".to_string()
        }
        Err(e) => {
            poll(app, p, true);
            e.to_string()
        }
    });
}

/// Mount the card again after an eject (no need to reinsert it).
pub fn mount(app: &mut App, p: &mut Platform) {
    app.sd.note = match p.system.sd_mount() {
        Ok(()) => {
            poll(app, p, true);
            None
        }
        Err(e) => {
            poll(app, p, true);
            Some(format!("Could not mount the SD card: {e}"))
        }
    };
}

/// Save the status light choice and apply it.
pub fn set_light(app: &mut App, p: &mut Platform, l: StatusLight) {
    app.sd.light = l;
    if let Err(e) = p.system.set_status_light(l) {
        eprintln!("rosie: status light: {e}");
        app.sd.note = Some(format!("Saved, but the light was not changed: {e}"));
    } else {
        app.sd.note = None;
    }
}
