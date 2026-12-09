//! Store network work, run on background threads (the UI polls the channels in `tick`).
use rosie_app::manifest::Manifest;
use rosie_app::store::{self, Index, IndexEntry};
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::Duration;

/// Why the index could not be had.
#[derive(Debug, PartialEq)]
pub enum FetchError {
    /// No release in the apps repository yet (HTTP 404).
    Empty,
    Failed(String),
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .user_agent("rosie-store")
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .build()
}

fn get(url: &str, max: u64) -> Result<Vec<u8>, FetchError> {
    match agent().get(url).call() {
        Ok(r) => {
            let mut v = Vec::new();
            r.into_reader().take(max + 1).read_to_end(&mut v).map_err(|e| FetchError::Failed(format!("Download failed: {e}")))?;
            if v.len() as u64 > max {
                return Err(FetchError::Failed("The store sent too much data".into()));
            }
            Ok(v)
        }
        Err(ureq::Error::Status(404, _)) => Err(FetchError::Empty),
        Err(ureq::Error::Status(c, _)) => Err(FetchError::Failed(format!("The store answered with error {c}"))),
        Err(_) => Err(FetchError::Failed("Could not reach the store".into())),
    }
}

/// Fetch and verify `<base>/index.json` with its `.minisig`.
pub fn fetch_index(base: &str, pubkey: &str) -> Result<Index, FetchError> {
    let base = base.trim_end_matches('/');
    let json = get(&format!("{base}/index.json"), 8 << 20)?;
    let sig = get(&format!("{base}/index.json.minisig"), 64 << 10)?;
    let sig = String::from_utf8(sig).map_err(|_| FetchError::Failed("The store's signature is unreadable".into()))?;
    store::verify_index(&json, &sig, pubkey).map_err(|e| FetchError::Failed(format!("The store's list could not be trusted: {e}")))
}

pub fn spawn_fetch(base: String, pubkey: String) -> Receiver<Result<Index, FetchError>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(fetch_index(&base, &pubkey));
    });
    rx
}

/// Download and install `entry`; `done` counts the bytes received.
pub fn spawn_install(entry: IndexEntry, apps_root: PathBuf, data_root: PathBuf, rosie_version: String, done: Arc<AtomicU64>) -> Receiver<Result<Manifest, String>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let r = download(&entry, &done).and_then(|pkg| store::install(&entry, &pkg, &apps_root, &data_root, &rosie_version).map_err(|e| e.to_string()));
        let _ = tx.send(r);
    });
    rx
}

fn download(entry: &IndexEntry, done: &AtomicU64) -> Result<Vec<u8>, String> {
    if entry.size > store::MAX_PACKAGE {
        return Err("The package is too large".into());
    }
    let resp = agent().get(&entry.url).call().map_err(|e| match e {
        ureq::Error::Status(c, _) => format!("The download failed (error {c})"),
        _ => "Could not reach the download".to_string(),
    })?;
    let mut r = resp.into_reader().take(entry.size + 1);
    let mut v = Vec::with_capacity(entry.size as usize);
    let mut buf = [0u8; 16 << 10];
    loop {
        let n = r.read(&mut buf).map_err(|e| format!("Download failed: {e}"))?;
        if n == 0 {
            break;
        }
        v.extend_from_slice(&buf[..n]);
        done.store(v.len() as u64, Ordering::Relaxed);
    }
    Ok(v)
}
