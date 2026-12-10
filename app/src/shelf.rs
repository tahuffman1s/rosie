//! The Library's sheets and book actions: the options sheet (show, group by, sort,
//! layout, storage), the long-press action sheet of a book, the delete confirmation and
//! the short message after a failure. The lists themselves are in `screens::library`.
use crate::app::{App, Filter, Layout, Msg as AppMsg, Screen, View};
use crate::screens::{gap, E};
use crate::sd::Source;
use crate::widgets::{chip, panel};
use rosie_library::{Book, BookId, Error, Sort, Status};
use rosie_ui::icons::Icon;
use rosie_ui::refresh::Change;
use rosie_ui::theme::*;
use rosie_ui::widget::*;
use std::io::ErrorKind;
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    /// Long press on a book: its action sheet.
    Menu(BookId),
    AskDelete(BookId),
    CancelDelete,
    Delete(BookId),
    Hide(BookId),
    Show(BookId),
    OpenHidden,
    CloseNotice,
}

#[derive(Default)]
pub struct State {
    pub options: bool,
    pub menu: Option<BookId>,
    /// Waiting for the user to confirm deleting this book.
    pub confirm: Option<BookId>,
    /// A message waiting for OK.
    pub notice: Option<String>,
    /// Books hidden (shown in the options sheet), read when it opens.
    pub hidden_count: usize,
}

impl State {
    pub fn any(&self) -> bool {
        self.options || self.menu.is_some() || self.confirm.is_some() || self.notice.is_some()
    }
    pub fn close(&mut self) {
        self.options = false;
        self.menu = None;
        self.confirm = None;
        self.notice = None;
    }
    /// Close the topmost sheet; `false` when none is open.
    pub fn back(&mut self) -> bool {
        if self.notice.take().is_some() || self.confirm.take().is_some() || self.menu.take().is_some() {
            return true;
        }
        std::mem::take(&mut self.options)
    }
}

pub fn open_options(app: &mut App) -> Change {
    app.shelf.hidden_count = app.hidden().items.len();
    app.shelf.options = true;
    Change::Content
}

/// A change to the library from here: lists are rebuilt, the sheets close. The page
/// number stays (the list clamps it), the redraw is a content change.
fn changed(app: &mut App) -> Change {
    app.lib.take_changed();
    app.changed();
    app.shelf.menu = None;
    app.shelf.confirm = None;
    Change::Content
}

pub fn update(app: &mut App, m: Msg) -> Change {
    match m {
        Msg::Menu(id) => {
            app.shelf.options = false;
            app.shelf.menu = Some(id);
            Change::Content
        }
        Msg::AskDelete(id) => {
            app.shelf.menu = None;
            app.shelf.confirm = Some(id);
            Change::Content
        }
        Msg::CancelDelete => {
            app.shelf.confirm = None;
            Change::Content
        }
        Msg::Delete(id) => delete(app, id),
        Msg::Hide(id) | Msg::Show(id) => {
            let hide = matches!(m, Msg::Hide(_));
            match app.lib.set_hidden(id, hide) {
                Ok(()) => {
                    if hide {
                        app.shelf.hidden_count += 1;
                    }
                    changed(app)
                }
                Err(e) => {
                    app.shelf.menu = None;
                    app.shelf.notice = Some(format!("Could not {} the book: {}", if hide { "hide" } else { "show" }, why(&e, false)));
                    Change::Content
                }
            }
        }
        Msg::OpenHidden => {
            app.push(Screen::Hidden);
            Change::Screen
        }
        Msg::CloseNotice => {
            app.shelf.notice = None;
            Change::Content
        }
    }
}

/// The reason for a failure, short, for a message.
fn why(e: &Error, on_sd: bool) -> String {
    match e {
        Error::Io(io) if io.kind() == ErrorKind::PermissionDenied || io.raw_os_error() == Some(30) => {
            format!("the {} is read-only", if on_sd { "card" } else { "storage" })
        }
        Error::Io(io) => io.to_string(),
        Error::NotFound(_) => "the book is gone".to_string(),
        e => e.to_string(),
    }
}

fn delete(app: &mut App, id: BookId) -> Change {
    let Some(b) = app.book(id) else {
        app.shelf.confirm = None;
        app.shelf.notice = Some("Could not delete: the book is gone".into());
        return Change::Content;
    };
    let on_sd = app.sd.on_sd(&b.path);
    match app.lib.delete(id) {
        Ok(()) => {
            forget_in_calibre(&b.path);
            crate::sd::space_changed(app);
            app.covers.borrow_mut().evict(&[id]);
            changed(app)
        }
        Err(e) => {
            app.shelf.confirm = None;
            app.shelf.notice = Some(format!("Could not delete: {}", why(&e, on_sd)));
            Change::Content
        }
    }
}

/// Rosie's wireless-Calibre store keeps its own list of books (`metadata.calibre`): when
/// the file lay under such a folder, take it out there too. Best effort.
fn forget_in_calibre(path: &Path) {
    use rosie_calibre::{DeviceStorage, DirStorage};
    let Some(root) = path.parent().and_then(|p| p.ancestors().find(|d| d.join(".rosie-calibre.json").is_file())) else { return };
    let Ok(rel) = path.strip_prefix(root) else { return };
    let lpath = rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
    match DirStorage::new(root).and_then(|mut s| s.delete_book(&lpath)) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => eprintln!("rosie: calibre store: {e}"),
    }
}

// ------------------------------------------------------------------------- views

fn chips<T: Copy + PartialEq>(opts: &[(&str, T)], now: T, msg: impl Fn(T) -> AppMsg) -> E {
    row(opts.iter().map(|(n, v)| chip(*n, *v == now, msg(*v)).el()).collect()).gap(S).el()
}

/// A labelled row of choices inside the options sheet.
fn choice(name: &str, body: E) -> E {
    column(vec![label(name, TextStyle { weight: 600, ..CAPTION }).el(), body]).gap(XS).padding((XS, MARGIN, XS, MARGIN)).el()
}

pub const FILTERS: [(&str, Filter); 4] = [("All", Filter::All), ("New", Filter::Unread), ("Reading", Filter::Reading), ("Finished", Filter::Finished)];
pub const SORTS: [(&str, Sort); 4] = [("Recent", Sort::Recent), ("Title", Sort::Title), ("Author", Sort::Author), ("Added", Sort::Added)];
pub const VIEWS: [(&str, View); 5] = [("Books", View::Books), ("Authors", View::Authors), ("Series", View::Series), ("Collections", View::Collections), ("Folders", View::Folders)];
const LAYOUTS: [(&str, Layout); 2] = [("Covers", Layout::Covers), ("List", Layout::List)];

fn options_sheet(app: &App) -> E {
    let mut col = column(vec![padding((L, MARGIN, S, MARGIN), label("View", TITLE).el()).el()]);
    col = col.push(choice("GROUP BY", chips(&VIEWS, app.view, AppMsg::SetView)));
    if app.view == View::Books {
        col = col.push(choice("SHOW", chips(&FILTERS, app.filter, AppMsg::SetFilter)));
        col = col.push(choice("SORT", chips(&SORTS, app.sort, AppMsg::SetSort)));
        col = col.push(choice("LAYOUT", chips(&LAYOUTS, app.layout, AppMsg::SetLayout)));
        // Where the books are: only when there is a card to choose.
        if app.sd.mounted() {
            let src = [("All", Source::All), ("Internal", Source::Internal), ("SD card", Source::Sd)];
            col = col.push(choice("STORAGE", chips(&src, app.source, AppMsg::SetSource)));
        }
    }
    let n = app.shelf.hidden_count;
    col = col.push(gap(S as u32));
    col = col.push(
        list_row(if n == 0 { "Hidden books".to_string() } else { format!("Hidden books ({n})") })
            .trailing(Trailing::Chevron)
            .on_tap(AppMsg::Shelf(Msg::OpenHidden))
            .no_divider()
            .el(),
    );
    col = col.push(gap(M as u32));
    panel(col.el(), AppMsg::Swallow).el()
}

fn action(name: &str, icon: Icon, m: Msg, last: bool) -> E {
    let r = list_row(name).trailing(Trailing::El(crate::screens::icon_el(icon))).on_tap(AppMsg::Shelf(m));
    if last { r.no_divider().el() } else { r.el() }
}

fn menu_sheet(app: &App, id: BookId) -> E {
    let Some(b) = app.book(id) else { return gap(0) };
    let mut col = column(vec![
        padding((L, MARGIN, 0, MARGIN), label(&b.title, TITLE).lines(1).el()).el(),
        padding((XS, MARGIN, S, MARGIN), label(crate::screens::author(&b), CAPTION).lines(1).el()).el(),
    ]);
    if app.screen == Screen::Hidden {
        col = col.push(action("Show in library", Icon::Eye, Msg::Show(id), false));
    } else {
        col = col.push(list_row("Open").trailing(Trailing::El(crate::screens::icon_el(Icon::Forward))).on_tap(AppMsg::Open(id)).el());
        let (name, icon) = if b.status == Status::Finished { ("Mark as unread", Icon::Book) } else { ("Mark as finished", Icon::Check) };
        col = col.push(list_row(name).trailing(Trailing::El(crate::screens::icon_el(icon))).on_tap(AppMsg::ToggleFinished(id)).el());
        col = col.push(action("Hide from library", Icon::EyeOff, Msg::Hide(id), false));
    }
    col = col.push(action("Delete\u{2026}", Icon::Trash, Msg::AskDelete(id), true));
    col = col.push(gap(L as u32));
    panel(col.el(), AppMsg::Swallow).el()
}

fn confirm_sheet(app: &App, b: &Book) -> E {
    let place = if app.sd.on_sd(&b.path) { "SD card" } else { "internal storage" };
    let buttons = row(vec![secondary("Cancel", AppMsg::Shelf(Msg::CancelDelete)).el(), primary("Delete", AppMsg::Shelf(Msg::Delete(b.id))).icon(Icon::Trash).el()]).gap(M).justify(Justify::End);
    let col = column(vec![
        padding((L, MARGIN, S, MARGIN), label(format!("Delete \u{201c}{}\u{201d}?", b.title), TITLE).lines(2).el()).el(),
        crate::settings::parts::note(format!("The file will be removed from the {place}. This cannot be undone."), BODY.color(INK_2)),
        padding((L, MARGIN, L, MARGIN), buttons.el()).el(),
    ]);
    panel(col.el(), AppMsg::Swallow).el()
}

fn notice_sheet(text: &str) -> E {
    let col = column(vec![
        padding((L, MARGIN, S, MARGIN), label("Heads up", TITLE).el()).el(),
        crate::settings::parts::note(text, BODY),
        padding((L, MARGIN, L, MARGIN), row(vec![primary("OK", AppMsg::Shelf(Msg::CloseNotice)).el()]).justify(Justify::End).el()).el(),
    ]);
    panel(col.el(), AppMsg::Swallow).el()
}

/// The open sheets over `page`; tapping outside closes them (the notice has its own OK).
pub fn overlays(app: &mut App, page: E) -> E {
    let s = &app.shelf;
    let sheet: Option<E> = if let Some(t) = &s.notice {
        Some(notice_sheet(t))
    } else if let Some(b) = s.confirm.and_then(|id| app.book(id)) {
        Some(confirm_sheet(app, &b))
    } else if let Some(id) = s.menu {
        Some(menu_sheet(app, id))
    } else if s.options {
        Some(options_sheet(app))
    } else {
        None
    };
    let Some(sheet) = sheet else { return page };
    let backdrop = column(vec![]).flex(1, tappable(spacer_el(), AppMsg::Dismiss).el()).push(sheet).el();
    overlay(vec![page, backdrop]).el()
}
