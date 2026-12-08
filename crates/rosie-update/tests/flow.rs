use rosie_update::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{atomic::{AtomicU32, Ordering}, Arc};
use std::collections::HashMap;

const TARGET: &str = "armv7-unknown-linux-musleabihf";

fn tmp(name: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let p = std::env::temp_dir().join(format!(
        "rosie-update-test-{}-{}-{name}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn pubkey(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("rosie.pub")).unwrap()
}

/// Build + sign a package for `version`; returns (pkg, sig).
fn make_pkg(work: &Path, secret: &Path, version: &str) -> (PathBuf, PathBuf) {
    let src = work.join(format!("src-{version}"));
    std::fs::create_dir_all(src.join("assets")).unwrap();
    std::fs::write(src.join("rosie"), format!("#!/bin/sh\necho {version}\n")).unwrap();
    std::fs::write(src.join("assets/a.txt"), "asset").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(src.join("rosie"), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let pkg = work.join(format!("rosie-{version}-{TARGET}.tar.gz"));
    pack(&src, version, TARGET, &pkg).unwrap();
    let sig = sign_file(secret, &pkg).unwrap();
    (pkg, sig)
}

/// Tiny HTTP server on 127.0.0.1: `routes(base, path)` gives the body.
fn serve(routes: impl Fn(&str, &str) -> Option<Vec<u8>> + Send + Sync + 'static) -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let routes = Arc::new(routes);
    let b = base.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            let (routes, base) = (routes.clone(), b.clone());
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                assert!(req.to_lowercase().contains("user-agent: rosie-update"));
                let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
                let (code, body) = match routes(&base, &path) {
                    Some(b) => ("200 OK", b),
                    None => ("404 Not Found", b"nope".to_vec()),
                };
                let _ = write!(s, "HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(&body);
            });
        }
    });
    base
}

#[test]
fn full_flow() {
    let work = tmp("flow");
    let keys = work.join("keys");
    let (_, secret) = keygen(&keys).unwrap();
    let pk = pubkey(&keys);
    let root = work.join("root");

    let mut files: HashMap<String, Vec<u8>> = HashMap::new();
    let mut pkgs = Vec::new();
    for v in ["1.0.0", "1.1.0", "1.2.0", "1.3.0"] {
        let (pkg, sig) = make_pkg(&work, &secret, v);
        files.insert(format!("/dl/{v}/pkg"), std::fs::read(&pkg).unwrap());
        files.insert(format!("/dl/{v}/sig"), std::fs::read(&sig).unwrap());
        pkgs.push((v, (pkg, sig)));
    }
    let base = serve(move |b, path| {
        if path == "/repos/tahuffman1s/rosie/releases/latest" {
            let v = "1.0.0";
            let n = format!("rosie-{v}-{TARGET}.tar.gz");
            return Some(format!(
                r#"{{"tag_name":"v{v}","assets":[
 {{"name":"other.zip","browser_download_url":"{b}/dl/x"}},
 {{"name":"{n}","browser_download_url":"{b}/dl/{v}/pkg"}},
 {{"name":"{n}.minisig","browser_download_url":"{b}/dl/{v}/sig"}}]}}"#
            ).into_bytes());
        }
        files.get(path).cloned()
    });

    let up = Updater::new(&root, &pk, TARGET);
    let rel = latest_release(&base, "tahuffman1s/rosie").unwrap();
    assert_eq!(rel.tag_name, "v1.0.0");
    assert!(up.is_offered(&rel, "0.9.0").unwrap());
    assert!(!up.is_offered(&rel, "1.0.0").unwrap());
    let (pkg, sig) = download(&rel, TARGET, &work.join("staging")).unwrap();
    let m = up.install(&pkg, &sig).unwrap();
    assert_eq!(m.version, "1.0.0");
    assert!(root.join("versions/1.0.0/rosie").is_file());
    assert!(root.join("versions/1.0.0/assets/a.txt").is_file());
    assert!(!root.join("versions/1.0.0.tmp").exists());

    // nothing installed as current yet
    assert_eq!(launch_choice(&root), None);
    up.stage("1.0.0").unwrap();
    let bin = root.join("versions/1.0.0/rosie");
    for _ in 0..MAX_TRIES {
        assert_eq!(launch_choice(&root), Some(bin.clone()));
    }
    // never healthy: dropped and marked bad
    assert_eq!(launch_choice(&root), None);
    let st = State::load(&root).unwrap();
    assert_eq!(st.pending, None);
    assert_eq!(st.bad, vec!["1.0.0".to_string()]);
    assert!(!up.is_offered(&rel, "0.9.0").unwrap());

    // pruned with the drop; reinstall, this time it turns healthy
    up.install(&pkg, &sig).unwrap();
    up.stage("1.0.0").unwrap();
    assert_eq!(launch_choice(&root), Some(bin.clone()));
    assert!(!mark_healthy(&root, "9.9.9").unwrap());
    assert!(mark_healthy(&root, "1.0.0").unwrap());
    let st = State::load(&root).unwrap();
    assert_eq!((st.current.as_deref(), st.pending.as_deref()), (Some("1.0.0"), None));

    // upgrade chain, then fall back to current after 3 failed tries
    for (v, (pkg, sig)) in pkgs.iter().skip(1) {
        up.install(pkg, sig).unwrap();
        up.stage(v).unwrap();
        if *v == "1.3.0" {
            let cur = root.join("versions/1.2.0/rosie");
            let new = root.join("versions/1.3.0/rosie");
            for _ in 0..3 {
                assert_eq!(launch_choice(&root), Some(new.clone()));
            }
            assert_eq!(launch_choice(&root), Some(cur));
        } else {
            launch_choice(&root);
            assert!(mark_healthy(&root, v).unwrap());
        }
    }
    // current 1.2.0, previous 1.1.0; 1.0.0 pruned, 1.3.0 (bad, dropped) pruned too
    let mut names: Vec<_> = std::fs::read_dir(root.join("versions"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, vec!["1.1.0", "1.2.0"]);

    assert_eq!(rollback(&root).unwrap(), "1.1.0");
    assert_eq!(launch_choice(&root), Some(root.join("versions/1.1.0/rosie")));
    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn tampered_and_wrong_key_rejected() {
    let work = tmp("tamper");
    let (_, secret) = keygen(&work.join("k1")).unwrap();
    keygen(&work.join("k2")).unwrap();
    let (pkg, sig) = make_pkg(&work, &secret, "2.0.0");
    let root = work.join("root");

    // wrong key
    let up = Updater::new(&root, &pubkey(&work.join("k2")), TARGET);
    assert!(matches!(up.install(&pkg, &sig), Err(Error::Signature(_))));

    // tampered package
    let up = Updater::new(&root, &pubkey(&work.join("k1")), TARGET);
    let mut b = std::fs::read(&pkg).unwrap();
    let n = b.len() / 2;
    b[n] ^= 0xff;
    std::fs::write(&pkg, b).unwrap();
    assert!(matches!(up.install(&pkg, &sig), Err(Error::Signature(_))));
    assert!(!root.join("versions/2.0.0").exists());

    // wrong target
    let (pkg, sig) = make_pkg(&work, &secret, "2.0.1");
    let up = Updater::new(&root, &pubkey(&work.join("k1")), "x86_64-unknown-linux-musl");
    assert!(matches!(up.install(&pkg, &sig), Err(Error::Package(_))));
    let _ = std::fs::remove_dir_all(&work);
}

fn raw_tar(entries: &[(&str, u8, &[u8])], manifest: &str) -> Vec<u8> {
    let mut b = tar::Builder::new(Vec::new());
    let mut all = vec![("manifest.json", b'0', manifest.as_bytes())];
    all.extend_from_slice(entries);
    for (name, ty, data) in all {
        let mut h = tar::Header::new_gnu();
        h.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_entry_type(tar::EntryType::new(ty));
        if ty == b'2' {
            let l = b"/etc/passwd";
            h.as_old_mut().linkname[..l.len()].copy_from_slice(l);
        }
        h.set_cksum();
        b.append(&h, data).unwrap();
    }
    let tar = b.into_inner().unwrap();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(&tar).unwrap();
    gz.finish().unwrap()
}

fn try_bad(name: &str, entries: &[(&str, u8, &[u8])], manifest: &str) -> Error {
    let work = tmp(name);
    let (pk, sk) = keygen(&work.join("k")).unwrap();
    let _ = pk;
    let pkg = work.join("p.tar.gz");
    std::fs::write(&pkg, raw_tar(entries, manifest)).unwrap();
    let sig = sign_file(&sk, &pkg).unwrap();
    let up = Updater::new(work.join("root"), &pubkey(&work.join("k")), TARGET);
    let e = up.install(&pkg, &sig).unwrap_err();
    assert!(!work.join("root/versions/3.0.0").exists());
    let _ = std::fs::remove_dir_all(&work);
    e
}

fn manifest(files: &str) -> String {
    format!(r#"{{"name":"rosie","version":"3.0.0","target":"{TARGET}","files":[{files}]}}"#)
}

#[test]
fn hostile_archives_rejected() {
    // sha256 of "x"
    let h = "2d711642b726b04401627ca9fbac32f5c8530fb1903cc4db02258717921a4881";
    let ok = format!(r#"{{"path":"rosie","sha256":"{h}"}}"#);
    // sanity: well-formed archive works
    let work = tmp("sanity");
    let (_, sk) = keygen(&work.join("k")).unwrap();
    let pkg = work.join("p.tar.gz");
    std::fs::write(&pkg, raw_tar(&[("rosie", b'0', b"x")], &manifest(&ok))).unwrap();
    let sig = sign_file(&sk, &pkg).unwrap();
    Updater::new(work.join("root"), &pubkey(&work.join("k")), TARGET).install(&pkg, &sig).unwrap();

    let e = try_bad("trav", &[("rosie", b'0', b"x"), ("../evil", b'0', b"x")], &manifest(&ok));
    assert!(e.to_string().contains("unsafe path"), "{e}");
    let e = try_bad("abs", &[("rosie", b'0', b"x"), ("/etc/evil", b'0', b"x")], &manifest(&ok));
    assert!(e.to_string().contains("unsafe path"), "{e}");
    let e = try_bad("link", &[("rosie", b'0', b"x"), ("l", b'2', b"")], &manifest(&ok));
    assert!(e.to_string().contains("non-regular"), "{e}");
    let e = try_bad("hash", &[("rosie", b'0', b"y")], &manifest(&ok));
    assert!(e.to_string().contains("sha256 mismatch"), "{e}");
    let e = try_bad("extra", &[("rosie", b'0', b"x"), ("z", b'0', b"x")], &manifest(&ok));
    assert!(e.to_string().contains("not in manifest"), "{e}");
    let e = try_bad("missing", &[], &manifest(&ok));
    assert!(e.to_string().contains("missing"), "{e}");
    let e = try_bad("mtrav", &[("rosie", b'0', b"x")], &manifest(&format!(r#"{{"path":"../rosie","sha256":"{h}"}}"#)));
    assert!(e.to_string().contains("unsafe path"), "{e}");
}
