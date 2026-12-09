//! Device side of Calibre's wireless "smart device" protocol.
//!
//! Calibre (desktop) is the server and answers a UDP probe with the TCP port
//! it listens on; the device connects and then only *answers* requests.
//! See `driver.py` (calibre `devices/smart_device_app`) for the server side.
//!
//! * [`discover`] finds Calibre instances by UDP probe.
//! * [`run_session`] serves one TCP session against a [`DeviceStorage`].
//!
//! Blocking std sockets only; run `run_session` on its own thread and set the
//! `stop` flag to leave it (it notices within ~250 ms).

mod discover;
mod proto;
mod session;
mod server;
mod storage;

use std::net::{IpAddr, Ipv4Addr};
use std::{fmt, io};

pub use discover::{discover, Found};
pub use session::{run_session, Event};
pub use server::{best_format, device_metadata, exact_query, lpath_for, normalize_url, Category, Group, LibraryInfo, Libraries, Order, Paged, RemoteBook, Server, ServerError};
pub use storage::{is_safe_lpath, CalibreBook, DeviceStorage, DirStorage, ReadState, DRIVEINFO_FILE, METADATA_FILE};

/// Calibre's `BROADCAST_PORTS`; clients must probe all of them.
pub const BROADCAST_PORTS: [u16; 5] = [54982, 48123, 39001, 44044, 59678];

#[derive(Debug, Clone)]
pub struct Config {
    pub device_name: String,
    /// Shared secret configured in Calibre's "Security password" option.
    pub password: Option<String>,
    /// Lower-case extensions we accept, e.g. epub, pdf, fb2, txt.
    pub extensions: Vec<String>,
    pub broadcast_ports: Vec<u16>,
    /// 255.255.255.255 by default; tests use 127.0.0.1.
    pub broadcast_addr: IpAddr,
    /// Name of Calibre's Yes/No custom column to sync "read" with (e.g. `#read`); None = off.
    pub is_read_sync_col: Option<String>,
    /// Name of Calibre's date custom column to sync the last-read date with (e.g. `#read_date`); None = off.
    pub is_read_date_sync_col: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            device_name: "Rosie".into(),
            password: None,
            extensions: ["epub", "pdf", "fb2", "txt"].map(String::from).to_vec(),
            broadcast_ports: BROADCAST_PORTS.to_vec(),
            broadcast_addr: IpAddr::V4(Ipv4Addr::BROADCAST),
            is_read_sync_col: None,
            is_read_date_sync_col: None,
        }
    }
}

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    /// Calibre rejected our password (`DISPLAY_MESSAGE` / MESSAGE_PASSWORD_ERROR).
    BadPassword,
    /// Calibre is already talking to another device (`CALIBRE_BUSY`).
    Busy(String),
    Protocol(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "i/o error: {e}"),
            Error::BadPassword => f.write_str("calibre rejected the password"),
            Error::Busy(d) => write!(f, "calibre is busy with another device ({d})"),
            Error::Protocol(m) => write!(f, "protocol error: {m}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}
