//! One TCP session with Calibre. The device never initiates anything: it reads
//! a request, answers it the way `driver.py` expects, and repeats.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::{self, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine;
use serde_json::{json, Map, Value};

use crate::proto::{self as p, encode_frame, read_frame};
use crate::storage::{is_safe_lpath, CalibreBook, DeviceStorage};
use crate::{Config, Error};

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// First request after the handshake; `library` is Calibre's current library name.
    Connected { library: String },
    /// A book is about to arrive: its title, 1-based position and the number in this batch.
    Receiving { title: String, index: u64, total: u64 },
    BookReceived { lpath: String },
    BookDeleted { lpath: String },
    MetadataUpdated { lpath: String },
    Message(String),
    Disconnected,
}

/// Value of ccVersionNumber. driver.py only compares it when `appName` is
/// "CalibreCompanion" (CURRENT_CC_VERSION = 128), so with our own app name no
/// "update needed" message is ever shown.
const APP_NAME: &str = "Rosie";
const CC_VERSION: u64 = 128;
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// What we tell Calibre as `maxBookContentPacketLen` (it chunks uploads by it).
const PACKET_LEN: u64 = 4096;
/// Poll interval so `stop` is noticed while blocked on the socket.
const POLL: Duration = Duration::from_millis(250);

/// The socket plus its buffered reader. `Read` retries read timeouts until the
/// `stop` flag is raised, so frames and raw book bytes can be read with plain
/// `read_exact` without losing data on a timeout.
struct Conn<'a> {
    r: BufReader<TcpStream>,
    w: TcpStream,
    stop: &'a AtomicBool,
}

impl Read for Conn<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.r.read(buf) {
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => {
                    if self.stop.load(Ordering::Relaxed) {
                        return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
                    }
                }
                other => return other,
            }
        }
    }
}

impl Conn<'_> {
    fn send(&mut self, op: u64, args: &Value) -> Result<(), Error> {
        self.w.write_all(&encode_frame(op, args))?;
        Ok(())
    }
    fn ok(&mut self, args: Value) -> Result<(), Error> {
        self.send(p::OK, &args)
    }
}

enum Flow {
    Continue,
    End,
}

/// Connect over TCP and serve Calibre's requests until it disconnects or `stop` is set.
pub fn run_session(
    addr: SocketAddr,
    cfg: &Config,
    store: &mut dyn DeviceStorage,
    stop: &AtomicBool,
    on_event: &mut dyn FnMut(Event),
) -> Result<(), Error> {
    let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(10))?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(POLL))?;
    stream.set_write_timeout(Some(Duration::from_secs(60)))?;
    let mut conn = Conn { r: BufReader::new(stream.try_clone()?), w: stream, stop };
    let mut s = Session { cfg, store, on_event, library: String::new(), announced: false, snapshot: Vec::new() };
    let res = s.serve(&mut conn);
    (s.on_event)(Event::Disconnected);
    match res {
        // Our own stop request surfaces as an I/O error from `Conn::read`.
        Err(_) if stop.load(Ordering::Relaxed) => Ok(()),
        r => r,
    }
}

struct Session<'a> {
    cfg: &'a Config,
    store: &'a mut dyn DeviceStorage,
    on_event: &'a mut dyn FnMut(Event),
    library: String,
    announced: bool,
    /// The book list as sent for the last GET_BOOK_COUNT; `priKey` indexes it.
    snapshot: Vec<CalibreBook>,
}

fn s<'v>(args: &'v Value, key: &str) -> Option<&'v str> {
    args.get(key)?.as_str()
}

impl Session<'_> {
    fn emit(&mut self, e: Event) {
        (self.on_event)(e);
    }

    fn serve(&mut self, conn: &mut Conn) -> Result<(), Error> {
        loop {
            let Some((op, args)) = read_frame(conn)? else { return Ok(()) };
            if !self.announced && !matches!(op, p::GET_INITIALIZATION_INFO | p::DISPLAY_MESSAGE | p::CALIBRE_BUSY) {
                self.announced = true;
                let library = self.library.clone();
                self.emit(Event::Connected { library });
            }
            match self.handle(conn, op, &args)? {
                Flow::Continue => {}
                Flow::End => return Ok(()),
            }
        }
    }

    fn handle(&mut self, conn: &mut Conn, op: u64, args: &Value) -> Result<Flow, Error> {
        match op {
            p::GET_INITIALIZATION_INFO => self.init_info(conn, args)?,
            p::GET_DEVICE_INFORMATION => {
                let info = match self.store.device_info() {
                    Some(i) if i.get("device_store_uuid").is_some_and(Value::is_string) => i,
                    // driver.py indexes info['device_store_uuid'], so a fresh device must invent one.
                    _ => {
                        let i = json!({"device_store_uuid": uuid4(), "device_name": self.cfg.device_name});
                        let _ = self.store.set_device_info(i.clone());
                        i
                    }
                };
                conn.ok(json!({"device_info": info, "version": VERSION, "device_version": VERSION}))?;
            }
            p::SET_CALIBRE_DEVICE_INFO => {
                if let Err(e) = self.store.set_device_info(args.clone()) {
                    self.emit(Event::Message(format!("could not save device info: {e}")));
                }
                conn.ok(json!({}))?;
            }
            p::SET_CALIBRE_DEVICE_NAME => {
                if let (Some(name), Some(mut info)) = (s(args, "name"), self.store.device_info()) {
                    info["device_name"] = name.into();
                    let _ = self.store.set_device_info(info);
                }
                conn.ok(json!({}))?;
            }
            p::TOTAL_SPACE => conn.ok(json!({"total_space_on_device": self.store.total_space()}))?,
            p::FREE_SPACE => conn.ok(json!({"free_space_on_device": self.store.free_space()}))?,
            p::SET_LIBRARY_INFO => {
                if let Some(n) = s(args, "libraryName").or_else(|| s(args, "currentLibraryName")) {
                    self.library = n.to_owned();
                }
                conn.ok(json!({}))?;
            }
            p::GET_BOOK_COUNT => self.book_count(conn, args)?,
            p::SEND_BOOKLISTS => {} // announces `count` SEND_BOOK_METADATA packets; no reply, collections unused
            p::SEND_BOOK => self.send_book(conn, args)?,
            p::SEND_BOOK_METADATA => self.send_book_metadata(args),
            p::DELETE_BOOK => self.delete_books(conn, args)?,
            p::GET_BOOK_FILE_SEGMENT => self.file_segment(conn, args)?,
            p::NOOP => return self.noop(conn, args),
            p::DISPLAY_MESSAGE => {
                // driver.py's `_call_client('DISPLAY_MESSAGE', ...)` waits for a reply, so always answer.
                conn.ok(json!({}))?;
                match args.get("messageKind").and_then(Value::as_u64) {
                    Some(p::MESSAGE_PASSWORD_ERROR) => return Err(Error::BadPassword),
                    Some(p::MESSAGE_UPDATE_NEEDED) => self.emit(Event::Message("calibre asks for an updated app".into())),
                    _ => {
                        let m = s(args, "message").unwrap_or("message from calibre").to_owned();
                        self.emit(Event::Message(m));
                    }
                }
            }
            p::CALIBRE_BUSY => return Err(Error::Busy(s(args, "otherDevice").unwrap_or("").to_owned())),
            p::ERROR => {
                let m = s(args, "message").unwrap_or("error from calibre").to_owned();
                self.emit(Event::Message(m));
            }
            // Collections are not supported (we never ask for them in SEND_BOOKLISTS' reply).
            p::GET_COLLECTIONS | p::UPDATE_COLLECTIONS => conn.ok(json!({}))?,
            other => self.emit(Event::Message(format!("ignoring unknown opcode {other}"))),
        }
        Ok(Flow::Continue)
    }

    /// `open()` in driver.py: reads our reply for the fields listed there.
    fn init_info(&mut self, conn: &mut Conn, args: &Value) -> Result<(), Error> {
        self.library = s(args, "currentLibraryName").unwrap_or("").to_owned();
        let challenge = s(args, "passwordChallenge").unwrap_or("");
        let lens: Map<String, Value> =
            self.cfg.extensions.iter().map(|e| (e.clone(), json!(e.len() + 1))).collect();
        let mut info = json!({
            "versionOK": true,
            "appName": APP_NAME,
            "ccVersionNumber": CC_VERSION,
            "deviceKind": "Rosie e-reader",
            "deviceName": self.cfg.device_name,
            "acceptedExtensions": self.cfg.extensions,
            "extensionPathLengths": lens,
            "passwordHash": p::password_hash(self.cfg.password.as_deref(), challenge),
            "maxBookContentPacketLen": PACKET_LEN,
            "coverHeight": 240,
            "useUuidFileNames": false,
            "canStreamBooks": true,
            "canStreamMetadata": true,
            "canReceiveBookBinary": true,
            "canDeleteMultipleBooks": true,
            "canUseCachedMetadata": true,
            "cacheUsesLpaths": true,
            "canSendOkToSendbook": true,
            "canAcceptLibraryInfo": true,
            "willAskForUpdateBooks": false,
            "setTempMarkWhenReadInfoSynced": false,
        });
        if let Some(c) = &self.cfg.is_read_sync_col {
            info["isReadSyncCol"] = c.as_str().into();
        }
        if let Some(c) = &self.cfg.is_read_date_sync_col {
            info["isReadDateSyncCol"] = c.as_str().into();
        }
        conn.ok(info)
    }

    // ---- book list -------------------------------------------------------

    /// Fields the device owns on top of Calibre's verbatim metadata (the
    /// `_is_read_` family consumed by `synchronize_with_db`).
    ///
    /// Calibre (standard sync, `_sync_type_` 1) compares `_is_read_` with the
    /// column value it last sent us and writes any difference to its database.
    /// So when we have no opinion we must echo the column value back, never
    /// `null`, or we would erase Calibre's data.
    fn sync_fields(&self, book: &CalibreBook, m: &mut Map<String, Value>) {
        let col = |c: &Option<String>| c.as_ref().and_then(|c| book.metadata.get(c)).cloned();
        let st = self.store.read_state(&book.lpath);
        let calibre_read = col(&self.cfg.is_read_sync_col).filter(Value::is_boolean);
        let is_read = match &st {
            Some(s) if s.is_read => json!(true),
            Some(_) if calibre_read.is_some() => json!(false),
            Some(_) => Value::Null,
            None => calibre_read.unwrap_or(Value::Null),
        };
        let last_read = match st.and_then(|s| s.last_read) {
            Some(d) => json!(d),
            None => col(&self.cfg.is_read_date_sync_col).filter(Value::is_string).unwrap_or(Value::Null),
        };
        m.insert("_is_read_".into(), is_read);
        m.insert("_last_read_date_".into(), last_read);
        // 3 = metadata the device made up itself; calibre then fetches the file
        // (GET_BOOK_FILE_SEGMENT) and reads the real metadata from it.
        let new = book.uuid().is_none();
        m.insert("_sync_type_".into(), json!(if new { 3 } else { 1 }));
        if new {
            m.insert("_new_book_".into(), json!(true));
        }
    }

    fn full_metadata(&self, book: &CalibreBook) -> Value {
        let mut m = book.metadata.clone();
        m.insert("lpath".into(), book.lpath.clone().into());
        if book.title().is_none() {
            let stem = book.lpath.rsplit('/').next().unwrap_or("").rsplit_once('.').map_or("", |x| x.0);
            m.insert("title".into(), stem.into());
        }
        if book.authors().is_empty() {
            m.insert("authors".into(), json!(["Unknown"]));
        }
        self.sync_fields(book, &mut m);
        Value::Object(m)
    }

    /// `books()` in driver.py. With `willUseCachedMetadata` we first list every
    /// book briefly (`priKey`, uuid, lpath, last_modified + sync fields); calibre
    /// then sends `NOOP {count}` and `NOOP {priKey}` for the ones it lacks,
    /// which `noop()` answers with full metadata.
    fn book_count(&mut self, conn: &mut Conn, args: &Value) -> Result<(), Error> {
        self.snapshot = self.store.books()?;
        conn.ok(json!({"willStream": true, "willScan": true, "count": self.snapshot.len()}))?;
        let cached = args.get("willUseCachedMetadata").and_then(Value::as_bool).unwrap_or(false);
        for (i, b) in self.snapshot.iter().enumerate() {
            let rec = if cached {
                let mut m = Map::new();
                m.insert("priKey".into(), json!(i));
                m.insert("uuid".into(), b.uuid().map_or(Value::Null, Value::from));
                m.insert("lpath".into(), b.lpath.clone().into());
                // 'None' makes calibre treat it as a cache miss (see `_metadata_in_cache`).
                m.insert("last_modified".into(), b.last_modified().unwrap_or("None").into());
                m.insert("extension".into(), b.lpath.rsplit_once('.').map_or("", |x| x.1).into());
                self.sync_fields(b, &mut m);
                Value::Object(m)
            } else {
                self.full_metadata(b)
            };
            conn.ok(rec)?;
        }
        Ok(())
    }

    fn noop(&mut self, conn: &mut Conn, args: &Value) -> Result<Flow, Error> {
        if args.get("ejecting").is_some() {
            conn.ok(json!({}))?;
            return Ok(Flow::End);
        }
        if args.get("count").is_some() {
            return Ok(Flow::Continue); // number of priKey requests that follow; no reply
        }
        if let Some(k) = args.get("priKey") {
            let idx = k.as_u64().or_else(|| k.as_str().and_then(|s| s.parse().ok()));
            let rec = idx.and_then(|i| self.snapshot.get(i as usize)).map_or_else(|| json!({}), |b| self.full_metadata(b));
            conn.ok(rec)?;
            return Ok(Flow::Continue);
        }
        conn.ok(json!({}))?; // keep-alive probe
        Ok(Flow::Continue)
    }

    // ---- receiving books -------------------------------------------------

    /// `_put_file` in driver.py: JSON header (we answer OK/ERROR because we
    /// advertised canSendOkToSendbook), then `length` raw bytes.
    fn send_book(&mut self, conn: &mut Conn, args: &Value) -> Result<(), Error> {
        let lpath = s(args, "lpath").unwrap_or("").to_owned();
        let len = args.get("length").and_then(Value::as_u64).unwrap_or(0);
        let wants_ok = args.get("wantsSendOkToSendbook").and_then(Value::as_bool).unwrap_or(false);
        let ext_ok = lpath.rsplit_once('.').is_some_and(|(_, e)| self.cfg.extensions.iter().any(|x| x.eq_ignore_ascii_case(e)));
        let refusal = if !is_safe_lpath(&lpath) || !ext_ok {
            Some("invalid file name")
        } else if !args.get("metadata").is_some_and(Value::is_object) {
            Some("invalid book metadata")
        } else if len > self.store.free_space() {
            Some("no space left on device")
        } else {
            None
        };
        if let Some(why) = refusal {
            self.emit(Event::Message(format!("refused {lpath}: {why}")));
            if wants_ok {
                // calibre >= 4.18 raises a UserFeedback and sends no binary.
                return conn.send(p::ERROR, &json!({"message": format!("Can't receive {lpath}: {why}")}));
            }
            return drain(conn, len); // old calibre sends the bytes regardless
        }
        if wants_ok {
            conn.ok(json!({"lpath": lpath}))?;
        }
        {
            let title = args.get("metadata").and_then(|m| m.get("title")).and_then(Value::as_str).unwrap_or(&lpath).to_owned();
            let n = |k: &str| args.get(k).and_then(Value::as_u64);
            let (index, total) = (n("thisBook").map_or(1, |i| i + 1), n("totalBooks").unwrap_or(1));
            self.emit(Event::Receiving { title, index, total });
        }
        let Some(Value::Object(mut meta)) = args.get("metadata").cloned() else { unreachable!() };
        meta.insert("lpath".into(), lpath.clone().into());
        let thumb = meta.remove("thumbnail");
        let book = CalibreBook { lpath: lpath.clone(), metadata: meta };

        let mut body = conn.by_ref().take(len);
        let res = self.store.store_book(&book, &mut body, len);
        let left = body.limit();
        drain(conn, left)?; // keep the stream in sync whatever the store did
        if let Err(e) = res {
            self.emit(Event::Message(format!("storing {lpath} failed: {e}")));
            return Ok(());
        }
        if let Some(jpeg) = thumbnail_bytes(thumb.as_ref()) {
            if let Err(e) = self.store.store_cover(&lpath, &jpeg) {
                self.emit(Event::Message(format!("storing cover of {lpath} failed: {e}")));
            }
        }
        self.adopt_read_state(&lpath, &book.metadata);
        self.emit(Event::BookReceived { lpath });
        Ok(())
    }

    /// Calibre pushes its current read / last-read column values inside book
    /// metadata; mirror them into the device's own state.
    fn adopt_read_state(&mut self, lpath: &str, meta: &Map<String, Value>) {
        let (rc, dc) = (&self.cfg.is_read_sync_col, &self.cfg.is_read_date_sync_col);
        if rc.is_none() && dc.is_none() {
            return;
        }
        let before = self.store.read_state(lpath).unwrap_or_default();
        let mut st = before.clone();
        if let Some(v) = rc.as_ref().and_then(|c| meta.get(c)) {
            st.is_read = v.as_bool().unwrap_or(false);
        }
        if let Some(v) = dc.as_ref().and_then(|c| meta.get(c)) {
            // 0101-01-01 is calibre's "undefined date"
            st.last_read = v.as_str().filter(|d| !d.is_empty() && !d.starts_with("0101-01-01")).map(str::to_owned);
        }
        if st != before {
            if let Err(e) = self.store.set_read_state(lpath, st) {
                self.emit(Event::Message(format!("saving read state of {lpath} failed: {e}")));
            }
        }
    }

    /// `sync_booklists`: one packet per changed book, no reply.
    fn send_book_metadata(&mut self, args: &Value) {
        let Some(Value::Object(mut meta)) = args.get("data").cloned() else { return };
        let Some(lpath) = meta.get("lpath").and_then(Value::as_str).map(str::to_owned) else { return };
        // `_series_sort_` is a transport helper; the sync fields are ours.
        for k in ["_series_sort_", "_is_read_", "_sync_type_", "_last_read_date_", "_new_book_"] {
            meta.remove(k);
        }
        let thumb = meta.remove("thumbnail");
        let book = CalibreBook { lpath: lpath.clone(), metadata: meta };
        match self.store.update_metadata(&book) {
            Ok(()) => {
                if let Some(jpeg) = thumbnail_bytes(thumb.as_ref()) {
                    let _ = self.store.store_cover(&lpath, &jpeg);
                }
                self.adopt_read_state(&lpath, &book.metadata);
                self.emit(Event::MetadataUpdated { lpath });
            }
            Err(e) => self.emit(Event::Message(format!("metadata for {lpath} not stored: {e}"))),
        }
    }

    /// `delete_books`: OK for the request, then one `OK {uuid}` per lpath.
    fn delete_books(&mut self, conn: &mut Conn, args: &Value) -> Result<(), Error> {
        conn.ok(json!({}))?;
        let lpaths: Vec<String> = args
            .get("lpaths")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        let known = self.store.books().unwrap_or_default();
        for lpath in lpaths {
            let uuid = known.iter().find(|b| b.lpath == lpath).and_then(|b| b.uuid()).map_or(Value::Null, Value::from);
            // Never let a malformed request reach the file system.
            match if is_safe_lpath(&lpath) { self.store.delete_book(&lpath) } else { Err(io::ErrorKind::InvalidInput.into()) } {
                Ok(()) => self.emit(Event::BookDeleted { lpath }),
                Err(e) => self.emit(Event::Message(format!("delete {lpath}: {e}"))),
            }
            conn.ok(json!({"uuid": uuid}))?;
        }
        Ok(())
    }

    /// `get_file`: OK {fileLength} then the raw bytes (calibre always asks for position 0).
    fn file_segment(&mut self, conn: &mut Conn, args: &Value) -> Result<(), Error> {
        let lpath = s(args, "lpath").unwrap_or("");
        let opened = if is_safe_lpath(lpath) { self.store.open_book(lpath) } else { Err(io::ErrorKind::InvalidInput.into()) };
        match opened {
            Ok((mut rd, len)) => {
                conn.ok(json!({"fileLength": len}))?;
                let n = io::copy(&mut rd.by_ref().take(len), &mut conn.w)?;
                if n != len {
                    return Err(Error::Protocol(format!("{lpath} shrank while being sent")));
                }
            }
            Err(e) => conn.send(p::ERROR, &json!({"message": format!("cannot read {lpath}: {e}")}))?,
        }
        Ok(())
    }
}

/// Discard `n` bytes of raw payload.
fn drain(conn: &mut Conn, n: u64) -> Result<(), Error> {
    io::copy(&mut conn.by_ref().take(n), &mut io::sink())?;
    Ok(())
}

/// `thumbnail` is `[width, height, base64 jpeg]` in calibre's JSON metadata.
fn thumbnail_bytes(t: Option<&Value>) -> Option<Vec<u8>> {
    let b64 = t?.as_array()?.get(2)?.as_str()?;
    base64::engine::general_purpose::STANDARD.decode(b64).ok().filter(|b| !b.is_empty())
}

/// Random UUID v4 from std's randomly seeded hasher (no rand dependency needed).
fn uuid4() -> String {
    let rs = RandomState::new();
    let mut b = [0u8; 16];
    for (i, half) in b.chunks_mut(8).enumerate() {
        let mut h = rs.build_hasher();
        h.write_u8(i as u8);
        half.copy_from_slice(&h.finish().to_le_bytes());
    }
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let x: Vec<String> = b.iter().map(|v| format!("{v:02x}")).collect();
    format!("{}-{}-{}-{}-{}", x[0..4].concat(), x[4..6].concat(), x[6..8].concat(), x[8..10].concat(), x[10..].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_shape() {
        let u = uuid4();
        assert_eq!(u.len(), 36);
        assert_eq!(&u[14..15], "4");
        assert_ne!(u, uuid4());
    }
}
