//! Background work of the Calibre feature: the wireless session thread and the content
//! server worker. Both talk to the UI through channels polled by `cal::tick`.
use rosie_calibre::{
    discover, run_session, Category, Config, DeviceStorage, DirStorage, Event, LibraryInfo, Order, Paged, ReadState, RemoteBook, Server,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

/// Formats we ask Calibre to send: what the reader opens well.
pub const EXTENSIONS: [&str; 8] = ["epub", "pdf", "fb2", "txt", "cbz", "azw3", "mobi", "djvu"];

// ------------------------------------------------------------------ wireless

pub enum WMsg {
    /// Calibre answered; the TCP session starts.
    Found(String),
    Event(Event),
    /// Something went wrong that does not end the wait (e.g. the broadcast failed).
    Note(String),
    /// The thread is done: how it ended, and the books whose read flag Calibre changed.
    Done(Result<(), String>, Vec<(String, ReadState)>),
}

pub struct WirelessJob {
    pub cfg: Config,
    pub root: PathBuf,
    /// The app's reading state per lpath, handed over before Calibre asks for the book list.
    pub states: Vec<(String, ReadState)>,
    pub stop: Arc<AtomicBool>,
}

/// Looks for Calibre until it answers (or `stop`), then serves the session.
pub fn wireless(job: WirelessJob, tx: Sender<WMsg>) {
    let WirelessJob { cfg, root, states, stop } = job;
    let mut last_note = String::new();
    let found = loop {
        if stop.load(Ordering::Relaxed) {
            let _ = tx.send(WMsg::Done(Ok(()), vec![]));
            return;
        }
        match discover(&cfg, Duration::from_secs(2)) {
            Ok(v) if !v.is_empty() => break v[0].clone(),
            Ok(_) => {}
            Err(e) => {
                let n = e.to_string();
                if n != last_note {
                    let _ = tx.send(WMsg::Note(n.clone()));
                    last_note = n;
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        }
    };
    let _ = tx.send(WMsg::Found(found.host.to_string()));
    let mut store = match DirStorage::new(&root) {
        Ok(s) => s,
        Err(e) => {
            let _ = tx.send(WMsg::Done(Err(format!("cannot use the books folder: {e}")), vec![]));
            return;
        }
    };
    let before: HashMap<String, ReadState> = states.iter().cloned().collect();
    let _ = store.set_read_states(states);
    let addr = std::net::SocketAddr::new(found.host, found.port);
    let tx2 = tx.clone();
    let res = run_session(addr, &cfg, &mut store, &stop, &mut |e| {
        let _ = tx2.send(WMsg::Event(e));
    });
    let changes = read_changes(&store, &before);
    let _ = tx.send(WMsg::Done(res.map_err(|e| e.to_string()), changes));
}

/// Books whose "read" flag differs from what the device handed over.
pub fn read_changes(store: &DirStorage, before: &HashMap<String, ReadState>) -> Vec<(String, ReadState)> {
    let mut out = Vec::new();
    for (lpath, old) in before {
        if let Some(now) = store.read_state(lpath) {
            if now.is_read != old.is_read {
                out.push((lpath.clone(), now));
            }
        }
    }
    out
}

// ------------------------------------------------------------- content server

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Conn {
    pub url: String,
    pub user: String,
    pub password: String,
}

pub enum Job {
    Books { token: u64, conn: Conn, lib: Option<String>, query: String, order: Order, num: usize },
    Groups { token: u64, conn: Conn, lib: Option<String>, cat: Category },
    Cover { conn: Conn, lib: String, id: u64 },
    Download { conn: Conn, lib: String, book: Box<RemoteBook>, root: PathBuf, stop: Arc<AtomicBool> },
}

pub enum SMsg {
    Books { token: u64, lib: String, libs: Vec<LibraryInfo>, res: Result<Paged<RemoteBook>, String> },
    Groups { token: u64, lib: String, libs: Vec<LibraryInfo>, res: Result<Vec<rosie_calibre::Group>, String> },
    /// 8-bit grey pixels of a cover thumbnail (`None`: the server has none).
    Cover { id: u64, img: Option<(u32, u32, Vec<u8>)> },
    Progress { id: u64, done: u64, total: u64 },
    Downloaded { id: u64, res: Result<String, String> },
}

pub const COVER_W: u32 = 240;
pub const COVER_H: u32 = 360;

/// The worker loop: runs jobs one after another until the sender is dropped.
pub fn server_worker(rx: Receiver<Job>, tx: Sender<SMsg>) {
    let mut cached: Option<(Conn, Server, Option<(Vec<LibraryInfo>, String)>)> = None;
    while let Ok(job) = rx.recv() {
        let conn = match &job {
            Job::Books { conn, .. } | Job::Groups { conn, .. } | Job::Cover { conn, .. } | Job::Download { conn, .. } => conn.clone(),
        };
        if cached.as_ref().map(|c| &c.0) != Some(&conn) {
            cached = match Server::new(&conn.url, Some(&conn.user), Some(&conn.password)) {
                Ok(s) => Some((conn.clone(), s, None)),
                Err(e) => {
                    fail(&job, &tx, e.to_string());
                    None
                }
            };
        }
        let Some((_, srv, libs)) = cached.as_mut() else { continue };
        let mut resolve = |want: &Option<String>| -> Result<(String, Vec<LibraryInfo>), String> {
            if libs.is_none() {
                let l = srv.libraries().map_err(|e| e.to_string())?;
                *libs = Some((l.list, l.default));
            }
            let (list, def) = libs.clone().unwrap();
            let id = want.clone().filter(|w| list.iter().any(|l| &l.id == w)).unwrap_or(def);
            Ok((id, list))
        };
        match job {
            Job::Books { token, lib, query, order, num, .. } => {
                let res = resolve(&lib).and_then(|(id, list)| {
                    srv.search(&id, &query, order, 0, num).map(|p| (id, list, p)).map_err(|e| e.to_string())
                });
                let _ = tx.send(match res {
                    Ok((lib, libs, p)) => SMsg::Books { token, lib, libs, res: Ok(p) },
                    Err(e) => SMsg::Books { token, lib: String::new(), libs: vec![], res: Err(e) },
                });
            }
            Job::Groups { token, lib, cat, .. } => {
                let res = resolve(&lib).and_then(|(id, list)| {
                    let cats = srv.categories(&id).map_err(|e| e.to_string())?;
                    let url = cats.iter().find(|c| c.0 == cat).map(|c| c.1.clone()).ok_or_else(|| format!("the server has no {}", cat.title().to_lowercase()))?;
                    let p = srv.category_items(&url, 0, 500).map_err(|e| e.to_string())?;
                    Ok((id, list, p.items))
                });
                let _ = tx.send(match res {
                    Ok((lib, libs, items)) => SMsg::Groups { token, lib, libs, res: Ok(items) },
                    Err(e) => SMsg::Groups { token, lib: String::new(), libs: vec![], res: Err(e) },
                });
            }
            Job::Cover { lib, id, .. } => {
                let img = srv.thumb(&lib, id, COVER_W, COVER_H).ok().and_then(|b| decode(&b));
                let _ = tx.send(SMsg::Cover { id, img });
            }
            Job::Download { lib, book, root, stop, .. } => {
                let id = book.id;
                let res = (|| {
                    let mut store = DirStorage::new(&root).map_err(|e| e.to_string())?;
                    let tx2 = tx.clone();
                    srv.download(&lib, &book, &mut store, &stop, &mut |done, total| {
                        let _ = tx2.send(SMsg::Progress { id, done, total });
                    })
                    .map_err(|e| e.to_string())
                })();
                let _ = tx.send(SMsg::Downloaded { id, res });
            }
        }
    }
}

fn fail(job: &Job, tx: &Sender<SMsg>, e: String) {
    let _ = tx.send(match job {
        Job::Books { token, .. } => SMsg::Books { token: *token, lib: String::new(), libs: vec![], res: Err(e) },
        Job::Groups { token, .. } => SMsg::Groups { token: *token, lib: String::new(), libs: vec![], res: Err(e) },
        Job::Cover { id, .. } => SMsg::Cover { id: *id, img: None },
        Job::Download { book, .. } => SMsg::Downloaded { id: book.id, res: Err(e) },
    });
}

fn decode(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let g = image::load_from_memory(bytes).ok()?.to_luma8();
    Some((g.width(), g.height(), g.into_raw()))
}
