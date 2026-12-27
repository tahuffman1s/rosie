//! The button map (`rosie_app::keymap`: the file, its parsing and the press resolver) as
//! Rosie uses it: `app.rs` feeds raw key events in and the actions that come out are run
//! here.

use crate::app::{App, Msg, Screen, Tab};
use crate::screens::reader;
use rosie_platform::Platform;
use std::io;
use std::path::PathBuf;

pub use rosie_app::keymap::{file_in, load_map, Action, Context, Keymap, Keys, Logical, Press};

pub fn file(p: &Platform) -> PathBuf {
    file_in(&p.system.paths())
}

/// Load at start (`App::new`) and again when an app exits.
pub fn reload(app: &mut App, p: &Platform) {
    app.keys.set_map(load_map(&file(p)));
}

pub fn context(screen: &Screen) -> Context {
    if matches!(screen, Screen::Reader(_)) {
        Context::Reader
    } else {
        Context::Ui
    }
}

/// Run one action (the one place that maps actions to Rosie's messages).
pub fn run(app: &mut App, p: &mut Platform, action: Action) -> io::Result<()> {
    let reading = context(&app.screen) == Context::Reader;
    // Over the power menu the keys only work the menu: power again or anything else puts
    // it away.
    if app.power.open {
        return match action {
            Action::None | Action::Select => Ok(()),
            _ => app.dispatch(p, Msg::Power(crate::power::Msg::Close)),
        };
    }
    let msg = match action {
        Action::None | Action::Select => return Ok(()),
        Action::NextPage | Action::PrevPage if reading && app.readx.zones.swap_keys => {
            if action == Action::NextPage { Msg::PagePrev } else { Msg::PageNext }
        }
        Action::NextPage => Msg::PageNext,
        Action::PrevPage => Msg::PagePrev,
        Action::NextChapter | Action::PrevChapter if reading => {
            let d = if action == Action::NextChapter { 1 } else { -1 };
            let c = reader::chapter(app, d);
            return app.redraw(p, c).map(|_| ());
        }
        Action::NextChapter => Msg::PageNext,
        Action::PrevChapter => Msg::PagePrev,
        Action::Home => Msg::Tab(Tab::Home),
        Action::Menu if reading => Msg::ReaderMenu,
        Action::Menu => Msg::Quick(crate::quick::Msg::Toggle),
        Action::Back => Msg::Back,
        Action::ToggleFrontlight => Msg::ToggleLight,
        Action::RefreshScreen => {
            app.force_full();
            return app.redraw(p, rosie_ui::refresh::Change::Content).map(|_| ());
        }
        Action::Sleep => return crate::settings::power_key(app, p),
        Action::OpenLibrary => Msg::Tab(Tab::Library),
        Action::PowerMenu => Msg::Power(crate::power::Msg::Open),
        Action::VolumeUp | Action::VolumeDown | Action::ToggleMute if !app.audio.ready() => return Ok(()),
        Action::VolumeUp => crate::audio::step_msg(crate::audio::KEY_STEP),
        Action::VolumeDown => crate::audio::step_msg(-crate::audio::KEY_STEP),
        Action::ToggleMute => crate::audio::mute_msg(),
    };
    app.dispatch(p, msg)
}

#[cfg(test)]
mod tests;
