//! Rosie's keyboard over an app: what the two sides say to each other.
//!
//! Rosie owns the on-screen keyboard. An app does not draw one: it leaves a band of the
//! screen free and tells Rosie through the file named by `ROSIE_KEYBOARD` (a FIFO Rosie
//! reads), one line per change:
//!
//! - `show <top> <cursor keys: 0|1> <text of the enter key, may be empty>`: the keyboard goes
//!   in the rows from `top` down ([`KEYBOARD_H`] of them, the whole width). Sent after the
//!   app has drawn; from then on the app draws nothing in those rows.
//! - `hide`: the app takes the rows back (and draws them itself next).
//!
//! Rosie draws the keyboard, shows which key is pressed, keeps Shift and the symbol pages,
//! and sends each key to the app through its input bridge
//! ([`rosie_platform::SoftKey`]). Apps written with this SDK need to do nothing: the
//! `keyboard` widget becomes the free band and its `on_key` gets Rosie's keys. Without
//! `ROSIE_KEYBOARD` (an older Rosie, the simulator) the widget draws itself as before.

use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

pub use rosie_ui::widget::KEYBOARD_H;

/// What an app asks of Rosie's keyboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Show { top: i32, cursor_keys: bool, enter_label: Option<String> },
    Hide,
}

impl Request {
    /// The line that says it (with its newline).
    pub fn line(&self) -> String {
        match self {
            Request::Hide => "hide\n".into(),
            Request::Show { top, cursor_keys, enter_label } => {
                let label: String = enter_label.as_deref().unwrap_or("").chars().filter(|c| !c.is_control()).collect();
                format!("show {top} {} {}\n", u8::from(*cursor_keys), label.trim())
            }
        }
    }

    /// One line (without its newline). `None` for anything else.
    pub fn parse(line: &str) -> Option<Request> {
        let line = line.trim_end_matches(['\r', '\n']);
        if line == "hide" {
            return Some(Request::Hide);
        }
        let mut parts = line.strip_prefix("show ")?.splitn(3, ' ');
        let top = parts.next()?.parse().ok()?;
        let cursor_keys = match parts.next()? {
            "0" => false,
            "1" => true,
            _ => return None,
        };
        let label = parts.next().unwrap_or("").trim();
        Some(Request::Show { top, cursor_keys, enter_label: (!label.is_empty()).then(|| label.to_string()) })
    }
}

/// The app's end: writes requests to Rosie.
pub struct Link(File);

impl Link {
    /// Open the file Rosie named. Fails when nobody reads it.
    pub fn open(path: &Path) -> io::Result<Link> {
        let mut o = std::fs::OpenOptions::new();
        o.append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // O_NONBLOCK (Linux): a Rosie that stopped reading must not hang the app.
            o.custom_flags(0o4000);
        }
        o.open(path).map(Link)
    }

    /// A lost line only costs the keyboard, so errors are reported and not fatal.
    pub fn send(&mut self, r: &Request) {
        if let Err(e) = self.0.write_all(r.line().as_bytes()) {
            eprintln!("rosie-app: keyboard request: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_round_trip() {
        for r in [
            Request::Hide,
            Request::Show { top: 800, cursor_keys: true, enter_label: Some("Look up".into()) },
            Request::Show { top: 0, cursor_keys: false, enter_label: None },
        ] {
            let line = r.line();
            assert!(line.ends_with('\n'));
            assert_eq!(Request::parse(&line), Some(r));
        }
        assert_eq!(Request::Show { top: 5, cursor_keys: false, enter_label: Some("a\nb".into()) }.line(), "show 5 0 ab\n");
        for bad in ["", "show", "show x 1", "show 10 2", "shown 1 1", "hide now"] {
            assert_eq!(Request::parse(bad), None, "{bad:?}");
        }
    }
}
