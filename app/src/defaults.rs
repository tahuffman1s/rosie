//! Default apps (Settings, Default apps): which program opens books, links, mail and music.
//!
//! Each [`Role`] has one saved choice, `default.<role>` in the prefs: the id of an
//! installed app, or nothing. Nothing means Rosie's own reader for books and "no app" for
//! the rest (Rosie has no browser, mail or music program of its own). A choice whose app
//! was removed counts as nothing until the app is installed again.
//!
//! Where a choice is used:
//! - a book opened in Rosie (`Msg::Read`: Home, the Library, a book's page) goes to the
//!   reader app when one is chosen ([`read`]);
//! - what an app asks Rosie to open (`request.toml`, `crate::apps`) goes to the app chosen
//!   for its kind ([`role_of`]): a link to the web browser, `mailto:` to email, a sound
//!   file to music, any other file to the reader.
//!
//! The chosen app is started with `ROSIE_OPEN` set to the file's path or the link
//! (`docs/apps.md`). Any installed app can be chosen; those whose `app.toml` lists the role
//! in `roles` come first.
use crate::app::{App, Msg as AppMsg};
use crate::settings::parts::{nav_row, set};
use crate::settings::{Msg as SMsg, Page};
use rosie_library::{BookId, Status};
use rosie_platform::Platform;
use rosie_ui::icons::Icon;
use rosie_ui::refresh::Change;
use rosie_ui::theme::*;
use rosie_ui::widget::*;

type E = El<AppMsg>;

/// Something an app can be the default for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Reader,
    Browser,
    Email,
    Music,
}

/// File name endings that are sound, not books.
const AUDIO: [&str; 9] = [".mp3", ".flac", ".ogg", ".oga", ".opus", ".m4a", ".m4b", ".aac", ".wav"];

impl Role {
    pub const ALL: [Role; 4] = [Role::Reader, Role::Browser, Role::Email, Role::Music];

    /// The row's name in Settings.
    pub fn title(self) -> &'static str {
        match self {
            Role::Reader => "Reader",
            Role::Browser => "Web browser",
            Role::Email => "Email",
            Role::Music => "Music",
        }
    }

    /// The name in `app.toml` (`roles`) and in the prefs key.
    pub fn word(self) -> &'static str {
        match self {
            Role::Reader => "reader",
            Role::Browser => "browser",
            Role::Email => "email",
            Role::Music => "music",
        }
    }

    pub fn pref(self) -> String {
        format!("default.{}", self.word())
    }

    /// What it opens, for the chooser.
    fn opens(self) -> &'static str {
        match self {
            Role::Reader => "Opens your books.",
            Role::Browser => "Opens links to web pages.",
            Role::Email => "Opens email addresses and writes mail.",
            Role::Music => "Opens music and other sound files.",
        }
    }

    /// The choice that is no app: Rosie itself where it can do the job.
    fn none_name(self) -> &'static str {
        match self {
            Role::Reader => "Rosie",
            _ => "None",
        }
    }

    fn none_what(self) -> &'static str {
        match self {
            Role::Reader => "The built-in reader",
            Role::Browser => "Links are not opened",
            Role::Email => "Email addresses are not opened",
            Role::Music => "Sound files are not opened",
        }
    }
}

/// What kind of thing `target` is: a link, a mail address, a sound file, else a book.
pub fn role_of(target: &str) -> Role {
    let t = target.trim().to_ascii_lowercase();
    if t.starts_with("mailto:") {
        Role::Email
    } else if t.starts_with("http://") || t.starts_with("https://") {
        Role::Browser
    } else if AUDIO.iter().any(|e| t.ends_with(e)) {
        Role::Music
    } else {
        Role::Reader
    }
}

/// The id of the app chosen for `role`, if it is (still) installed.
pub fn chosen(app: &App, role: Role) -> Option<String> {
    let id = app.prefs.str(&role.pref()).filter(|v| !v.is_empty())?;
    app.apps.find(id).map(|a| a.manifest.id.clone())
}

/// The name of what is chosen: the app's, else "Rosie" or "None".
pub fn label(app: &App, role: Role) -> String {
    chosen(app, role).and_then(|id| app.apps.find(&id).map(|a| a.manifest.name.clone())).unwrap_or_else(|| role.none_name().to_string())
}

/// Shown when something should be opened and no app is chosen for it.
pub fn none_chosen(role: Role, target: &str) -> String {
    let kind = match role {
        Role::Reader => "reader",
        Role::Browser => "web browser",
        Role::Email => "email app",
        Role::Music => "music app",
    };
    format!("No {kind} is chosen to open {target}. Pick one in Settings, Default apps.")
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    /// Make this app (id) the default for the role; `None`: no app.
    Pick(Role, Option<String>),
}

pub fn update(app: &mut App, msg: Msg) -> Change {
    match msg {
        Msg::Pick(role, Some(id)) => app.prefs.set(&role.pref(), id),
        Msg::Pick(role, None) => app.prefs.remove(&role.pref()),
    }
    Change::Content
}

/// A book is to be read (`Msg::Read`). `Some`: it went to the chosen reader app, which has
/// run and ended; the caller redraws. `None`: Rosie's own reader opens it.
pub fn read(app: &mut App, p: &mut Platform, id: BookId) -> Option<Change> {
    let reader = chosen(app, Role::Reader)?;
    let book = app.book(id)?;
    opened_elsewhere(app, id, p.clock.unix());
    crate::apps::launch_with(app, p, &reader, Some(book.path.to_string_lossy().into_owned()));
    // The app drew on the panel: show Rosie again in full.
    app.force_full();
    Some(Change::Screen)
}

/// A book was handed to a reader app: Rosie cannot see the place in it, but Home and the
/// Library still show it as the book being read.
pub(crate) fn opened_elsewhere(app: &mut App, id: BookId, now: i64) {
    let _ = app.lib.set_last_read(id, now);
    if app.book(id).is_some_and(|b| b.status == Status::New) {
        let _ = app.lib.set_status(id, Status::Reading);
    }
    app.changed();
}

// ---------------------------------------------------------------- settings

/// The rows of Settings, Default apps: one per role, with what is chosen.
pub fn settings_rows(app: &App) -> Vec<E> {
    let n = Role::ALL.len();
    Role::ALL.iter().enumerate().map(|(i, &r)| nav_row(r.title(), Some(label(app, r)), set(SMsg::Open(Page::DefaultApp(r))), i + 1 == n)).collect()
}

/// The row of the Reading page.
pub fn reader_row(app: &App) -> E {
    nav_row("Default reader", Some(label(app, Role::Reader)), set(SMsg::Open(Page::DefaultApp(Role::Reader))), false)
}

/// The Default apps page was opened: the installed apps may have changed.
pub fn on_open(app: &mut App) {
    app.apps.reload();
}

/// The chooser of one role: no app (Rosie itself for books), then every installed app,
/// those made for the role first.
pub fn view(app: &mut App, role: Role) -> E {
    let now = chosen(app, role);
    let check = |on: bool| -> Trailing<AppMsg> {
        if on {
            Trailing::El(icon(Icon::Check).size(36).el())
        } else {
            Trailing::None
        }
    };
    let pick = |id: Option<String>| set(SMsg::Default(Msg::Pick(role, id)));
    let mut order: Vec<usize> = (0..app.apps.list.len()).collect();
    let made_for = |app: &App, i: usize| app.apps.list[i].manifest.roles.iter().any(|w| w == role.word());
    order.sort_by_key(|&i| (!made_for(app, i), app.apps.list[i].manifest.name.to_lowercase()));
    let mut rows: Vec<E> = vec![list_row(role.none_name())
        .title_style(BOOK_TITLE)
        .subtitle(role.none_what())
        .leading(sized(Some(72), Some(72), center(icon(if role == Role::Reader { Icon::Book } else { Icon::Close }).size(44).el()).el()).el())
        .trailing(check(now.is_none()))
        .on_tap(pick(None))
        .el()];
    for i in order {
        let pic = app.apps.app_icon(i, 72);
        let m = &app.apps.list[i].manifest;
        let what = if made_for(app, i) {
            format!("Made for this \u{b7} {}", m.description)
        } else {
            m.description.clone()
        };
        let mut r = list_row(&m.name)
            .title_style(BOOK_TITLE)
            .leading(sized(Some(72), Some(72), image(pic).radius(RADIUS).outline(false).el()).el())
            .trailing(check(now.as_deref() == Some(m.id.as_str())))
            .on_tap(pick(Some(m.id.clone())));
        if !what.trim().is_empty() {
            r = r.subtitle(what.trim_end_matches(" \u{b7} ").to_string());
        }
        rows.push(r.el());
    }
    let only_none = rows.len() == 1;
    let mut top = column(vec![header(role.title()).back(AppMsg::Back).el(), crate::settings::parts::note(role.opens(), BODY.color(INK_2))]);
    if only_none {
        top = top.push(crate::settings::parts::note("No apps are installed. Apps from the store (the Apps tab) can be chosen here.", BODY.color(INK_2)));
    }
    let list = crate::screens::paged_list(app).items(rows);
    let body = top.flex(1, list.el());
    crate::screens::frame(app, body.el(), None, false)
}

#[cfg(test)]
#[path = "defaults_tests.rs"]
mod tests;
