#![cfg(feature = "store")]
use rosie_app::store::*;
use rosie_app::Manifest;
use std::fs;
use std::path::{Path, PathBuf};

const ROSIE: &str = "0.1.0";

fn app_dir(root: &Path, version: &str) -> PathBuf {
    let d = root.join(format!("src-{version}"));
    fs::create_dir_all(d.join("assets")).unwrap();
    fs::write(
        d.join("app.toml"),
        format!("id = \"dev.test.hello\"\nname = \"Hello\"\nversion = \"{version}\"\nexec = \"hello\"\nicon = \"icon.png\"\nmin_rosie = \"0.1.0\"\n"),
    )
    .unwrap();
    fs::write(d.join("hello"), b"#!fake").unwrap();
    fs::write(d.join("icon.png"), b"png").unwrap();
    fs::write(d.join("assets/a.txt"), b"asset").unwrap();
    d
}

struct World {
    tmp: tempfile::TempDir,
    apps: PathBuf,
    data: PathBuf,
    sk: PathBuf,
    pk: String,
}

fn world() -> World {
    let tmp = tempfile::tempdir().unwrap();
    let (pk, sk) = rosie_update::keygen(&tmp.path().join("keys")).unwrap();
    let pk = fs::read_to_string(pk).unwrap();
    World { apps: tmp.path().join("apps"), data: tmp.path().join("app-data"), sk, pk, tmp }
}

fn entry(w: &World, version: &str) -> (IndexEntry, Vec<u8>) {
    let src = app_dir(w.tmp.path(), version);
    let out = w.tmp.path().join(format!("pkg-{version}.tar.gz"));
    let (sha, size) = pack(&src, &out).unwrap();
    let bytes = fs::read(&out).unwrap();
    assert_eq!(size, bytes.len() as u64);
    let e = IndexEntry {
        id: "dev.test.hello".into(),
        name: "Hello".into(),
        version: version.into(),
        description: String::new(),
        author: String::new(),
        min_rosie: "0.1.0".into(),
        permissions: vec![],
        url: "https://example.invalid/x.tar.gz".into(),
        sha256: sha,
        size,
        icon_png: None,
        icon_svg: None,
    };
    (e, bytes)
}

fn signed(w: &World, entries: Vec<IndexEntry>) -> (Vec<u8>, String) {
    let json = serde_json::to_vec(&Index { format: 1, generated: "2026-12-09T00:00:00Z".into(), apps: entries }).unwrap();
    let p = w.tmp.path().join("index.json");
    fs::write(&p, &json).unwrap();
    let sig = rosie_update::sign_file(&w.sk, &p).unwrap();
    (json, fs::read_to_string(sig).unwrap())
}

#[test]
fn sign_verify_install_update_remove() {
    let w = world();
    let (e1, p1) = entry(&w, "1.0.0");
    let (json, sig) = signed(&w, vec![e1.clone()]);
    let idx = verify_index(&json, &sig, &w.pk).unwrap();
    assert_eq!(idx.apps[0], e1);

    let m = install(&idx.apps[0], &p1, &w.apps, &w.data, ROSIE).unwrap();
    assert_eq!(m.version, "1.0.0");
    let dir = w.apps.join("dev.test.hello");
    assert_eq!(fs::read(dir.join("assets/a.txt")).unwrap(), b"asset");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(dir.join("hello")).unwrap().permissions().mode() & 0o777, 0o755);
    }
    assert!(w.data.join("dev.test.hello").is_dir());
    fs::create_dir_all(w.apps.join(".junk")).unwrap();
    fs::create_dir_all(w.apps.join("broken")).unwrap();
    let inst = installed(&w.apps);
    assert_eq!(inst.len(), 1);
    assert!(updates(&idx, &inst, ROSIE).is_empty());

    // A newer version: offered, installs over the old one, data kept.
    fs::write(w.data.join("dev.test.hello/save.dat"), b"keep").unwrap();
    let (e2, p2) = entry(&w, "1.1.0");
    let (json, sig) = signed(&w, vec![e2.clone()]);
    let idx2 = verify_index(&json, &sig, &w.pk).unwrap();
    assert_eq!(updates(&idx2, &inst, ROSIE).len(), 1);
    // ...unless it needs a newer Rosie.
    let mut needs = idx2.clone();
    needs.apps[0].min_rosie = "9.0.0".into();
    assert!(updates(&needs, &inst, ROSIE).is_empty());
    install(&idx2.apps[0], &p2, &w.apps, &w.data, ROSIE).unwrap();
    assert_eq!(installed(&w.apps)[0].0.version, "1.1.0");
    assert!(!w.apps.join(".dev.test.hello.old").exists() && !w.apps.join(".dev.test.hello.tmp").exists());
    assert_eq!(fs::read(w.data.join("dev.test.hello/save.dat")).unwrap(), b"keep");

    remove("dev.test.hello", &w.apps, &w.data).unwrap();
    assert!(!dir.exists() && !w.data.join("dev.test.hello").exists());
    assert!(installed(&w.apps).is_empty());
}

#[test]
fn refuses_bad_signature_and_tampered_index() {
    let w = world();
    let (e, _) = entry(&w, "1.0.0");
    let (json, sig) = signed(&w, vec![e]);
    let other = world();
    assert!(verify_index(&json, &sig, &other.pk).is_err(), "wrong key");
    let mut tampered = json.clone();
    tampered.extend_from_slice(b" ");
    assert!(verify_index(&tampered, &sig, &w.pk).is_err(), "tampered");
    assert!(verify_index(&json, "garbage", &w.pk).is_err(), "garbage signature");
}

#[test]
fn refuses_bad_sha_size_and_id_mismatch() {
    let w = world();
    let (e, bytes) = entry(&w, "1.0.0");
    let mut bad = e.clone();
    bad.sha256 = "0".repeat(64);
    assert!(install(&bad, &bytes, &w.apps, &w.data, ROSIE).is_err());
    let mut bad = e.clone();
    bad.size += 1;
    assert!(install(&bad, &bytes, &w.apps, &w.data, ROSIE).is_err());
    let mut bad = e.clone();
    bad.min_rosie = "5.0.0".into();
    assert!(install(&bad, &bytes, &w.apps, &w.data, ROSIE).is_err());
    // The package says dev.test.hello; the signed entry says otherwise.
    let mut bad = e.clone();
    bad.id = "dev.test.other".into();
    assert!(install(&bad, &bytes, &w.apps, &w.data, ROSIE).is_err());
    let mut bad = e.clone();
    bad.version = "2.0.0".into();
    assert!(install(&bad, &bytes, &w.apps, &w.data, ROSIE).is_err());
    let mut bad = e.clone();
    bad.id = "../evil".into();
    assert!(install(&bad, &bytes, &w.apps, &w.data, ROSIE).is_err());
    assert!(installed(&w.apps).is_empty());
    assert!(fs::read_dir(&w.apps).map(|d| d.count() == 0).unwrap_or(true), "no leftovers");
    assert!(remove("../x", &w.apps, &w.data).is_err());
}

fn gz_tar(files: &[(&str, &[u8], u8)]) -> Vec<u8> {
    let mut b = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    for (name, data, kind) in files {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_entry_type(tar::EntryType::new(*kind));
        let raw = h.as_old_mut();
        raw.name[..name.len()].copy_from_slice(name.as_bytes());
        h.set_cksum();
        b.append(&h, &data[..]).unwrap();
    }
    b.into_inner().unwrap().finish().unwrap()
}

fn entry_for(bytes: &[u8]) -> IndexEntry {
    IndexEntry {
        id: "dev.test.hello".into(),
        name: "Hello".into(),
        version: "1.0.0".into(),
        description: String::new(),
        author: String::new(),
        min_rosie: "0.1.0".into(),
        permissions: vec![],
        url: String::new(),
        sha256: sha256_hex(bytes),
        size: bytes.len() as u64,
        icon_png: None,
        icon_svg: None,
    }
}

#[test]
fn refuses_path_escaping_and_special_entries() {
    let w = world();
    let toml = b"id = \"dev.test.hello\"\nname = \"H\"\nversion = \"1.0.0\"\nexec = \"hello\"\n";
    // Sanity: a hand-made good package installs.
    let good = gz_tar(&[("app.toml", toml, b'0'), ("hello", b"x", b'0')]);
    install(&entry_for(&good), &good, &w.apps, &w.data, ROSIE).unwrap();
    remove("dev.test.hello", &w.apps, &w.data).unwrap();

    for evil in ["../escape", "/abs/escape", "a/../../escape"] {
        let pkg = gz_tar(&[("app.toml", toml, b'0'), ("hello", b"x", b'0'), (evil, b"boom", b'0')]);
        assert!(install(&entry_for(&pkg), &pkg, &w.apps, &w.data, ROSIE).is_err(), "{evil}");
    }
    assert!(!w.tmp.path().join("escape").exists() && !w.apps.join("escape").exists());
    // A symlink entry.
    let pkg = gz_tar(&[("app.toml", toml, b'0'), ("hello", b"x", b'0'), ("link", b"", b'2')]);
    assert!(install(&entry_for(&pkg), &pkg, &w.apps, &w.data, ROSIE).is_err());
    // exec missing.
    let pkg = gz_tar(&[("app.toml", toml, b'0')]);
    assert!(install(&entry_for(&pkg), &pkg, &w.apps, &w.data, ROSIE).is_err());
    assert!(installed(&w.apps).is_empty());
}

#[test]
fn a_failed_update_keeps_the_old_version() {
    let w = world();
    let (e1, p1) = entry(&w, "1.0.0");
    install(&e1, &p1, &w.apps, &w.data, ROSIE).unwrap();
    let (mut e2, p2) = entry(&w, "1.1.0");
    e2.sha256 = "f".repeat(64);
    assert!(install(&e2, &p2, &w.apps, &w.data, ROSIE).is_err());
    assert_eq!(Manifest::load(&w.apps.join("dev.test.hello")).unwrap().version, "1.0.0");
}

#[test]
fn index_entry_icon_svg_round_trips_and_stays_compatible() {
    let mut e = entry_for(b"x");
    let plain = serde_json::to_string(&e).unwrap();
    assert!(!plain.contains("icon_svg") && !plain.contains("icon_png"));
    let back: IndexEntry = serde_json::from_str(&plain).unwrap();
    assert!(back.icon_svg.is_none() && back.icon_svg_bytes().is_none());

    let svg = b"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 1 1'/>";
    use base64::Engine;
    e.icon_svg = Some(base64::engine::general_purpose::STANDARD.encode(svg));
    let j = serde_json::to_string(&e).unwrap();
    assert!(j.contains("\"icon_svg\""));
    let back: IndexEntry = serde_json::from_str(&j).unwrap();
    assert_eq!(back.icon_svg_bytes().as_deref(), Some(&svg[..]));
    // An old index (no icon_svg key) still parses.
    let old = j.replace(&format!(",\"icon_svg\":\"{}\"", e.icon_svg.as_ref().unwrap()), "");
    assert!(!old.contains("icon_svg"));
    assert!(serde_json::from_str::<IndexEntry>(&old).is_ok());
}
