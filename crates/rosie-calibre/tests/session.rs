//! End-to-end tests against `tests/fake_calibre.py`, a stdlib-only Python
//! re-implementation of calibre's server side of the protocol.

use std::io::{BufRead, BufReader, Read};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rosie_calibre::{discover, run_session, CalibreBook, Config, DeviceStorage, DirStorage, Error, Event, ReadState};
use serde_json::{json, Map, Value};

fn python_available() -> bool {
    Command::new("python3").arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

fn unique_dir(tag: &str) -> PathBuf {
    let n = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("rosie-calibre-{tag}-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

struct Fake {
    child: Child,
    out: BufReader<std::process::ChildStdout>,
    udp_port: u16,
}

impl Fake {
    fn spawn(args: &[&str]) -> Fake {
        // A UDP port that is free right now (the fake binds it itself).
        let udp_port = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake_calibre.py");
        let mut child = Command::new("python3")
            .arg("-I")
            .arg(script)
            .args(args)
            .arg(udp_port.to_string())
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn python3");
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        assert!(line.starts_with("READY"), "fake calibre did not start: {line:?}");
        Fake { child, out, udp_port }
    }

    fn cfg(&self) -> Config {
        Config {
            broadcast_addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
            broadcast_ports: vec![self.udp_port],
            is_read_sync_col: Some("#read".into()),
            is_read_date_sync_col: Some("#read_date".into()),
            ..Config::default()
        }
    }

    /// Wait for the fake to finish; returns (success, its output).
    fn finish(mut self) -> (bool, String) {
        let mut rest = String::new();
        self.out.read_to_string(&mut rest).unwrap();
        let status = self.child.wait().unwrap();
        (status.success(), rest)
    }
}

fn md(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

fn seed(store: &mut DirStorage, lpath: &str, metadata: Map<String, Value>) {
    let content = format!("content of {lpath}");
    let book = CalibreBook { lpath: lpath.into(), metadata };
    store.store_book(&book, &mut content.as_bytes(), content.len() as u64).unwrap();
}

#[test]
fn full_session_with_password_sync_and_books() {
    if !python_available() {
        eprintln!("NOTE: python3 not found, skipping the fake calibre session test");
        return;
    }
    let dir = unique_dir("full");
    let mut store = DirStorage::new(&dir).unwrap();
    seed(
        &mut store,
        "seed.epub",
        md(json!({"uuid": "uuid-seed", "title": "Seeded Book", "authors": ["Seed Author"],
                  "last_modified": "2026-11-30T12:00:00+00:00", "#read": false, "#read_date": null})),
    );
    seed(&mut store, "raw.txt", Map::new()); // on the device, calibre knows nothing about it
    store
        .put_read_state("seed.epub", ReadState { is_read: true, last_read: Some("2026-12-01T10:00:00+00:00".into()), progress: Some(0.5) })
        .unwrap();

    let fake = Fake::spawn(&["--password", "secret", "--seeded", "seed.epub", "--raw", "raw.txt"]);
    let mut cfg = fake.cfg();
    cfg.password = Some("secret".into());

    let found = discover(&cfg, Duration::from_secs(2)).unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].host, IpAddr::V4(Ipv4Addr::LOCALHOST));

    let mut events = Vec::new();
    let stop = AtomicBool::new(false);
    let addr = SocketAddr::new(found[0].host, found[0].port);
    let res = run_session(addr, &cfg, &mut store, &stop, &mut |e| events.push(e));
    let (ok, output) = fake.finish();
    res.unwrap();
    assert!(ok, "fake calibre reported failures:\n{output}");

    assert!(events.contains(&Event::Connected { library: "Fake Library".into() }), "{events:?}");
    for lpath in ["Author One/Alpha - Author One.epub", "beta.pdf"] {
        assert!(events.contains(&Event::BookReceived { lpath: lpath.into() }), "{events:?}");
    }
    assert!(events.iter().any(|e| matches!(e, Event::Receiving { title, index: 1, total } if title == "Alpha" && *total >= 1)), "{events:?}");
    assert!(events.contains(&Event::MetadataUpdated { lpath: "beta.pdf".into() }));
    assert!(events.contains(&Event::BookDeleted { lpath: "beta.pdf".into() }));
    assert_eq!(events.last(), Some(&Event::Disconnected));

    // Reopen from disk: what a later run would see.
    let store = DirStorage::new(&dir).unwrap();
    let books = store.books().unwrap();
    let mut lpaths: Vec<_> = books.iter().map(|b| b.lpath.as_str()).collect();
    lpaths.sort();
    assert_eq!(lpaths, ["Author One/Alpha - Author One.epub", "raw.txt", "seed.epub"]);

    let alpha = books.iter().find(|b| b.lpath.starts_with("Author One")).unwrap();
    assert_eq!(alpha.title(), Some("Alpha"));
    assert_eq!(alpha.uuid(), Some("uuid-alpha"));
    assert_eq!(alpha.authors(), ["Author One"]);
    assert_eq!(alpha.series(), Some(("Saga".to_string(), 2.5)));
    assert_eq!(alpha.tags(), ["fantasy", "epic"]);
    assert!(!alpha.metadata.contains_key("thumbnail"));
    let data = std::fs::read(dir.join(&alpha.lpath)).unwrap();
    assert_eq!(data.len(), 5 * 3000 + 3);
    assert!(data.starts_with(b"ALPHAALPHA") && data.ends_with(b"end"));
    let cover = std::fs::read(store.cover_path(&alpha.lpath)).unwrap();
    assert!(cover.starts_with(b"\xff\xd8\xff\xe0FAKEJPEG") && cover.ends_with(b"\xff\xd9"));

    // Calibre pushed "read" for Alpha; the device adopted it.
    let st = store.read_state(&alpha.lpath).unwrap();
    assert!(st.is_read);
    assert_eq!(st.last_read.as_deref(), Some("2026-12-05T08:00:00+00:00"));
    // The seeded read state survived and kept its progress.
    assert_eq!(store.read_state("seed.epub").unwrap().progress, Some(0.5));

    assert!(!dir.join("beta.pdf").exists());
    // The files other Calibre-aware readers expect in the books root.
    let mc: Value = serde_json::from_slice(&std::fs::read(dir.join("metadata.calibre")).unwrap()).unwrap();
    let mc = mc.as_array().unwrap();
    assert!(mc.iter().any(|b| b["lpath"] == "Author One/Alpha - Author One.epub" && b["series"] == "Saga"), "{mc:?}");
    assert!(!mc.iter().any(|b| b["lpath"] == "beta.pdf"));
    assert!(dir.join(".driveinfo.calibre").is_file());
    let info = store.device_info().unwrap();
    assert_eq!(info["device_name"], "My Rosie");
    assert!(info["device_store_uuid"].as_str().unwrap().len() >= 32);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wrong_password_is_reported() {
    if !python_available() {
        eprintln!("NOTE: python3 not found, skipping the wrong password test");
        return;
    }
    let dir = unique_dir("pw");
    let mut store = DirStorage::new(&dir).unwrap();
    let fake = Fake::spawn(&["--password", "right", "--expect-bad-password"]);
    let mut cfg = fake.cfg();
    cfg.password = Some("wrong".into());

    let found = discover(&cfg, Duration::from_secs(2)).unwrap();
    assert_eq!(found.len(), 1);
    let stop = AtomicBool::new(false);
    let mut events = Vec::new();
    let res = run_session(SocketAddr::new(found[0].host, found[0].port), &cfg, &mut store, &stop, &mut |e| events.push(e));
    assert!(matches!(res, Err(Error::BadPassword)), "{res:?}");
    assert_eq!(events.last(), Some(&Event::Disconnected));
    let (ok, output) = fake.finish();
    assert!(ok, "fake calibre:\n{output}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn discovery_finds_nothing_when_nobody_answers() {
    let port = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let cfg = Config { broadcast_addr: IpAddr::V4(Ipv4Addr::LOCALHOST), broadcast_ports: vec![port], ..Config::default() };
    assert!(discover(&cfg, Duration::from_millis(300)).unwrap().is_empty());
}
