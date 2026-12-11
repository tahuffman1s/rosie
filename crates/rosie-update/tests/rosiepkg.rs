//! Rosie package flow against a local fake HTTP server, plus the `rosie-launch` runners against
//! fake shell scripts.
use flate2::{Compression, GzBuilder};
use rosie_update::launch::{self, PackageState};
use rosie_update::rosiepkg::{self, CheckOutcome, PackageManifest};
use rosie_update::system::{InstallEvent, SystemError};
use rosie_update::{keygen, sign_file};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

fn tmp(name: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let p = std::env::temp_dir().join(format!(
        "rosiepkg-it-{}-{}-{name}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

fn hex(b: impl AsRef<[u8]>) -> String {
    b.as_ref().iter().map(|x| format!("{x:02x}")).collect()
}

fn v(s: &str) -> semver::Version {
    semver::Version::parse(s).unwrap()
}

// ------------------------------------------------------------ fake server

type Routes = Arc<Mutex<HashMap<String, Vec<u8>>>>;

struct Server {
    base: String,
    routes: Routes,
    log: Arc<Mutex<Vec<String>>>, // "path|range|user-agent"
}

impl Server {
    fn new() -> Server {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let routes: Routes = Default::default();
        let log: Arc<Mutex<Vec<String>>> = Default::default();
        let (r2, l2) = (routes.clone(), log.clone());
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { continue };
                let (r3, l3) = (r2.clone(), l2.clone());
                std::thread::spawn(move || {
                    let mut rd = BufReader::new(s.try_clone().unwrap());
                    let mut first = String::new();
                    rd.read_line(&mut first).unwrap();
                    let path = first.split_whitespace().nth(1).unwrap_or("/").to_string();
                    let (mut range, mut ua, mut all) =
                        (String::new(), String::new(), String::new());
                    loop {
                        let mut h = String::new();
                        rd.read_line(&mut h).unwrap();
                        if h.trim().is_empty() {
                            break;
                        }
                        all += &h.to_ascii_lowercase();
                        if let Some(x) = h.to_ascii_lowercase().strip_prefix("range:") {
                            range = x.trim().to_string();
                        }
                        if let Some(x) = h
                            .strip_prefix("User-Agent:")
                            .or(h.strip_prefix("user-agent:"))
                        {
                            ua = x.trim().to_string();
                        }
                    }
                    // nothing identifying beyond the user agent
                    assert!(
                        !all.contains("cookie") && !all.contains("authorization"),
                        "{all}"
                    );
                    l3.lock().unwrap().push(format!("{path}|{range}|{ua}"));
                    let body = r3.lock().unwrap().get(&path).cloned();
                    let Some(mut body) = body else {
                        let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                        return;
                    };
                    let (mut code, mut extra) = (200, String::new());
                    if let Some(start) = range.strip_prefix("bytes=") {
                        let start: usize = start.trim_end_matches('-').parse().unwrap_or(0);
                        extra = format!(
                            "Content-Range: bytes {start}-{}/{}\r\n",
                            body.len() - 1,
                            body.len()
                        );
                        body = body[start..].to_vec();
                        code = 206;
                    }
                    let head = format!("HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n", body.len());
                    let _ = s.write_all(head.as_bytes());
                    let _ = s.write_all(&body);
                });
            }
        });
        Server { base, routes, log }
    }
    fn put(&self, path: &str, body: &[u8]) {
        self.routes
            .lock()
            .unwrap()
            .insert(path.into(), body.to_vec());
    }
}

// ------------------------------------------------------------ release builder

struct Rel {
    json: String,
    sig: Vec<u8>,
    raw: Vec<u8>,
    gz: Vec<u8>,
}

struct Keys {
    pk: String,
    sk: PathBuf,
}

fn keys() -> Keys {
    let d = tmp("keys");
    let (p, s) = keygen(&d).unwrap();
    Keys {
        pk: fs::read_to_string(p).unwrap(),
        sk: s,
    }
}

fn sign_as(k: &Keys, text: &str, name: &str) -> Vec<u8> {
    let d = tmp("sign");
    let f = d.join(name);
    fs::write(&f, text).unwrap();
    fs::read(sign_file(&k.sk, &f).unwrap()).unwrap()
}

/// A release of `version` served at `{base}/dl/...`; `edit` changes the manifest before signing.
fn release(k: &Keys, base: &str, version: &str, edit: impl FnOnce(&mut PackageManifest)) -> Rel {
    let raw: Vec<u8> = (0..200_000u32)
        .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
        .collect();
    let mut gz = Vec::new();
    let mut enc = GzBuilder::new()
        .mtime(0)
        .write(&mut gz, Compression::best());
    enc.write_all(&raw).unwrap();
    enc.finish().unwrap();
    let mut m = PackageManifest {
        format: 1,
        kind: "rosie-package".into(),
        version: version.into(),
        rev: "a".repeat(40),
        target: rosiepkg::TARGET.into(),
        interface_min: 1,
        interface_max: 1,
        size: raw.len() as u64,
        sha256: hex(Sha256::digest(&raw)),
        gz_url: format!("{base}/dl/rosie-{version}-armv7.gz"),
        gz_size: gz.len() as u64,
        gz_sha256: hex(Sha256::digest(&gz)),
        toolchain: "rustc test".into(),
        built: "2026-12-10T12:00:00Z".into(),
        notes_md: "notes".into(),
    };
    edit(&mut m);
    let json = serde_json::to_string(&m).unwrap();
    let sig = sign_as(k, &json, "rosie-package.json");
    Rel { json, sig, raw, gz }
}

fn publish(s: &Server, r: &Rel, version: &str) {
    s.put("/rosie-package.json", r.json.as_bytes());
    s.put("/rosie-package.json.minisig", &r.sig);
    s.put(&format!("/dl/rosie-{version}-armv7.gz"), &r.gz);
}

fn available(o: CheckOutcome) -> rosie_update::rosiepkg::Signed {
    match o {
        CheckOutcome::Available(s) => s,
        o => panic!("{o:?}"),
    }
}

// ------------------------------------------------------------ rosiepkg

#[test]
fn happy_path() {
    let (s, k) = (Server::new(), keys());
    let r = release(&k, &s.base, "0.3.0", |_| {});
    publish(&s, &r, "0.3.0");
    let sg = available(rosiepkg::check_with_key(&s.base, &v("0.2.0"), 1, &k.pk).unwrap());
    assert_eq!(sg.manifest.version, "0.3.0");
    assert_eq!(sg.manifest_bytes, r.json.as_bytes());
    let st = tmp("stage");
    let mut last = (0, 0);
    let d = rosiepkg::download(
        &sg.manifest,
        &sg.manifest_bytes,
        &sg.sig_bytes,
        &st,
        &mut |a, b| last = (a, b),
    )
    .unwrap();
    assert_eq!(last, (r.gz.len() as u64, r.gz.len() as u64));
    assert_eq!(fs::read(&d.binary).unwrap(), r.raw);
    assert_eq!(d.binary, st.join("rosie"));
    assert_eq!(fs::read(&d.manifest).unwrap(), r.json.as_bytes());
    assert_eq!(
        fs::read(st.join("rosie-package.json.minisig")).unwrap(),
        r.sig
    );
    assert!(!st.join("rosie.part").exists());
    // the same signed manifest is accepted by the standalone verifier
    rosiepkg::parse_and_verify(
        &fs::read(&d.manifest).unwrap(),
        &fs::read(&d.sig).unwrap(),
        &k.pk,
    )
    .unwrap();
    assert!(
        s.log.lock().unwrap().iter().all(|l| l.ends_with("|rosie")),
        "{:?}",
        s.log.lock().unwrap()
    );
    // a second download finds the verified gz and fetches nothing
    let n = s.log.lock().unwrap().len();
    rosiepkg::download(
        &sg.manifest,
        &sg.manifest_bytes,
        &sg.sig_bytes,
        &st,
        &mut |_, _| {},
    )
    .unwrap();
    assert_eq!(s.log.lock().unwrap().len(), n);
}

#[test]
fn up_to_date_and_older() {
    let (s, k) = (Server::new(), keys());
    publish(&s, &release(&k, &s.base, "0.3.0", |_| {}), "0.3.0");
    assert_eq!(
        rosiepkg::check_with_key(&s.base, &v("0.3.0"), 1, &k.pk).unwrap(),
        CheckOutcome::UpToDate
    );
    assert_eq!(
        rosiepkg::check_with_key(&s.base, &v("0.4.0"), 1, &k.pk).unwrap(),
        CheckOutcome::UpToDate
    );
    // a pre-release of the published version is older than it
    assert!(matches!(
        rosiepkg::check_with_key(&s.base, &v("0.3.0-dev"), 1, &k.pk).unwrap(),
        CheckOutcome::Available(_)
    ));
}

#[test]
fn incompatible_interface() {
    let (s, k) = (Server::new(), keys());
    publish(
        &s,
        &release(&k, &s.base, "0.3.0", |m| {
            (m.interface_min, m.interface_max) = (2, 3)
        }),
        "0.3.0",
    );
    for iface in [1, 4] {
        match rosiepkg::check_with_key(&s.base, &v("0.2.0"), iface, &k.pk).unwrap() {
            CheckOutcome::Incompatible(m) => assert_eq!(m.version, "0.3.0"),
            o => panic!("{o:?}"),
        }
    }
    assert!(matches!(
        rosiepkg::check_with_key(&s.base, &v("0.2.0"), 2, &k.pk).unwrap(),
        CheckOutcome::Available(_)
    ));
    assert!(matches!(
        rosiepkg::check_with_key(&s.base, &v("0.2.0"), 3, &k.pk).unwrap(),
        CheckOutcome::Available(_)
    ));
}

#[test]
fn tampered_wrong_key_and_wrong_kind() {
    let (s, k) = (Server::new(), keys());
    let r = release(&k, &s.base, "0.3.0", |_| {});
    // tampered after signing
    s.put(
        "/rosie-package.json",
        r.json.replace("0.3.0", "9.9.9").as_bytes(),
    );
    s.put("/rosie-package.json.minisig", &r.sig);
    assert!(matches!(
        rosiepkg::check_with_key(&s.base, &v("0.2.0"), 1, &k.pk),
        Err(SystemError::Signature(_))
    ));
    // right content, other key
    publish(&s, &r, "0.3.0");
    let other = keys();
    assert!(matches!(
        rosiepkg::check_with_key(&s.base, &v("0.2.0"), 1, &other.pk),
        Err(SystemError::Signature(_))
    ));
    // the compiled-in release key does not accept a throw-away key's package
    assert!(matches!(
        rosiepkg::check(&s.base, &v("0.2.0"), 1),
        Err(SystemError::Signature(_))
    ));
    // properly signed, but another kind of manifest
    let wrong = release(&k, &s.base, "0.3.0", |m| m.kind = "eros-update".into());
    publish(&s, &wrong, "0.3.0");
    assert!(matches!(
        rosiepkg::check_with_key(&s.base, &v("0.2.0"), 1, &k.pk),
        Err(SystemError::Manifest(_))
    ));
    // missing signature file
    s.routes
        .lock()
        .unwrap()
        .remove("/rosie-package.json.minisig");
    assert!(matches!(
        rosiepkg::check_with_key(&s.base, &v("0.2.0"), 1, &k.pk),
        Err(SystemError::NoReleases)
    ));
}

#[test]
fn hash_mismatches() {
    let (s, k) = (Server::new(), keys());
    // gz sha mismatch: the manifest (signed) claims another digest than the file served
    let r = release(&k, &s.base, "0.3.0", |m| m.gz_sha256 = "0".repeat(64));
    publish(&s, &r, "0.3.0");
    let sg = available(rosiepkg::check_with_key(&s.base, &v("0.2.0"), 1, &k.pk).unwrap());
    let st = tmp("gzbad");
    assert!(matches!(
        rosiepkg::download(
            &sg.manifest,
            &sg.manifest_bytes,
            &sg.sig_bytes,
            &st,
            &mut |_, _| {}
        ),
        Err(SystemError::HashMismatch(_))
    ));
    assert!(!st.join("rosie").exists() && !st.join("rosie-0.3.0-armv7.gz").exists());
    assert!(
        !st.join("rosie-0.3.0-armv7.gz.part").exists(),
        "a bad file is not kept for resume"
    );
    // raw sha mismatch (gz fine)
    let r = release(&k, &s.base, "0.3.1", |m| m.sha256 = "1".repeat(64));
    publish(&s, &r, "0.3.1");
    let sg = available(rosiepkg::check_with_key(&s.base, &v("0.2.0"), 1, &k.pk).unwrap());
    let st = tmp("rawbad");
    assert!(matches!(
        rosiepkg::download(
            &sg.manifest,
            &sg.manifest_bytes,
            &sg.sig_bytes,
            &st,
            &mut |_, _| {}
        ),
        Err(SystemError::HashMismatch(_))
    ));
    assert!(!st.join("rosie").exists() && !st.join("rosie.part").exists());
    assert!(
        !st.join("rosie-package.json").exists(),
        "manifest only written for a verified binary"
    );
    // raw size that lies (smaller than the real one)
    let r = release(&k, &s.base, "0.3.2", |m| m.size -= 1);
    publish(&s, &r, "0.3.2");
    let sg = available(rosiepkg::check_with_key(&s.base, &v("0.2.0"), 1, &k.pk).unwrap());
    assert!(matches!(
        rosiepkg::download(
            &sg.manifest,
            &sg.manifest_bytes,
            &sg.sig_bytes,
            &tmp("size"),
            &mut |_, _| {}
        ),
        Err(SystemError::HashMismatch(_))
    ));
}

#[test]
fn resume_from_part() {
    let (s, k) = (Server::new(), keys());
    let r = release(&k, &s.base, "0.3.0", |_| {});
    publish(&s, &r, "0.3.0");
    let sg = available(rosiepkg::check_with_key(&s.base, &v("0.2.0"), 1, &k.pk).unwrap());
    let st = tmp("resume");
    let half = r.gz.len() / 2;
    fs::write(st.join("rosie-0.3.0-armv7.gz.part"), &r.gz[..half]).unwrap();
    let mut first = None;
    let d = rosiepkg::download(
        &sg.manifest,
        &sg.manifest_bytes,
        &sg.sig_bytes,
        &st,
        &mut |a, _| {
            first.get_or_insert(a);
        },
    )
    .unwrap();
    assert_eq!(
        first,
        Some(half as u64),
        "progress starts at the resume point"
    );
    assert_eq!(fs::read(&d.binary).unwrap(), r.raw);
    let log = s.log.lock().unwrap().clone();
    assert!(
        log.iter().any(|l| l.contains(&format!("|bytes={half}-|"))),
        "{log:?}"
    );
    // a corrupt .part (right length, wrong bytes) ends as a mismatch and is dropped
    let st2 = tmp("resume-bad");
    let mut bad = r.gz[..half].to_vec();
    bad[0] ^= 0xff;
    fs::write(st2.join("rosie-0.3.0-armv7.gz.part"), &bad).unwrap();
    assert!(matches!(
        rosiepkg::download(
            &sg.manifest,
            &sg.manifest_bytes,
            &sg.sig_bytes,
            &st2,
            &mut |_, _| {}
        ),
        Err(SystemError::HashMismatch(_))
    ));
    assert!(!st2.join("rosie-0.3.0-armv7.gz.part").exists());
}

// ------------------------------------------------------------ rosie-launch runners

static FORK_LOCK: Mutex<()> = Mutex::new(());

/// Write an executable script and run `f` on it; serialised, because a fork while the script's
/// write fd is open in another thread fails the exec with ETXTBSY.
fn with_script<T>(body: &str, f: impl FnOnce(&Path) -> T) -> T {
    use std::os::unix::fs::PermissionsExt;
    let _g = FORK_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let p = tmp("launch").join("rosie-launch");
    fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    f(&p)
}

#[test]
fn launcher_status() {
    let body = "test \"$1\" = status || exit 2\nprintf 'interface 1\\nbuiltin_version 0.1.0\\nbuiltin_rev unknown\\nselected 0.3.0\\npackage 0.3.0 trial\\npackage 0.2.0 good\\nnotice 0.3.0 abandoned: hung; running 0.2.0\\n'";
    let st = with_script(body, |b| launch::status(b)).unwrap();
    assert_eq!((st.interface, st.selected.as_str()), (1, "0.3.0"));
    assert_eq!(st.packages[0].state, PackageState::Trial);
    assert_eq!(st.packages[1].state, PackageState::Good);
    assert_eq!(
        st.notice.as_deref(),
        Some("0.3.0 abandoned: hung; running 0.2.0")
    );
    // a system without the launcher
    assert!(matches!(
        launch::status(Path::new("/nonexistent/rosie-launch")),
        Err(SystemError::Unsupported(_))
    ));
    assert!(matches!(
        launch::install(
            Path::new("/nonexistent/rosie-launch"),
            Path::new("m"),
            Path::new("s"),
            Path::new("b"),
            &mut |_| {}
        ),
        Err(SystemError::Unsupported(_))
    ));
    // a launcher that fails, or says something else
    assert!(
        matches!(with_script("echo 'error no state'; exit 1", |b| launch::status(b)), Err(SystemError::Install(m)) if m == "no state")
    );
    assert!(matches!(
        with_script("echo hello", |b| launch::status(b)),
        Err(SystemError::Unsupported(_))
    ));
}

#[test]
fn launcher_install() {
    let ok = "echo stage verify-signature; echo progress 0; echo 'info checking'; echo stage copy; echo progress 40; echo progress 30; echo progress 100; echo stage commit; echo done restart-required; test \"$1 $2 $3 $4 $5\" = \"install m s b \" ";
    let mut ev = vec![];
    with_script(ok, |b| {
        launch::install(
            b,
            Path::new("m"),
            Path::new("s"),
            Path::new("b"),
            &mut |e| ev.push(e),
        )
    })
    .unwrap();
    assert_eq!(
        ev,
        vec![
            InstallEvent::Stage("verify-signature".into()),
            InstallEvent::Progress(0),
            InstallEvent::Stage("copy".into()),
            InstallEvent::Progress(40),
            InstallEvent::Progress(40),
            InstallEvent::Progress(100),
            InstallEvent::Stage("commit".into()),
        ]
    );
    // --retry is passed on request only
    with_script("test \"$5\" = --retry", |b| {
        launch::install_with(
            b,
            Path::new("m"),
            Path::new("s"),
            Path::new("b"),
            true,
            &mut |_| {},
        )
    })
    .unwrap();
    with_script("test $# -eq 4", |b| {
        launch::install(
            b,
            Path::new("m"),
            Path::new("s"),
            Path::new("b"),
            &mut |_| {},
        )
    })
    .unwrap();
    // failure: the launcher's error text
    let mut ev = vec![];
    let e = with_script(
        "echo stage check; echo 'error 0.3.0 is not newer than the built-in'; exit 1",
        |b| {
            launch::install(
                b,
                Path::new("m"),
                Path::new("s"),
                Path::new("b"),
                &mut |e| ev.push(e),
            )
        },
    );
    assert!(
        matches!(e, Err(SystemError::Install(m)) if m == "0.3.0 is not newer than the built-in")
    );
    assert_eq!(ev, vec![InstallEvent::Stage("check".into())]);
    // failure without an error line: exit code and stderr
    let e = with_script("echo oops >&2; exit 3", |b| {
        launch::install(
            b,
            Path::new("m"),
            Path::new("s"),
            Path::new("b"),
            &mut |_| {},
        )
    });
    assert!(
        matches!(e, Err(SystemError::Install(m)) if m.contains("exit 3") && m.contains("oops"))
    );
    // usage error
    assert!(
        with_script("echo 'error usage'; exit 2", |b| launch::install(
            b,
            Path::new("m"),
            Path::new("s"),
            Path::new("b"),
            &mut |_| {}
        ))
        .is_err()
    );
}

#[test]
fn launcher_clear_notice() {
    with_script("test \"$1\" = clear-notice && echo done", |b| {
        launch::clear_notice(b)
    })
    .unwrap();
    assert!(
        matches!(with_script("echo 'error state not writable'; exit 1", |b| launch::clear_notice(b)), Err(SystemError::Install(m)) if m == "state not writable")
    );
    assert!(matches!(
        launch::clear_notice(Path::new("/nonexistent/x")),
        Err(SystemError::Unsupported(_))
    ));
}
