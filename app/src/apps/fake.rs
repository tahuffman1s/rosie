//! Fake apps and a fake signed store for the tests and for `rosie --sim` pictures: nothing
//! here runs on the device.
use rosie_app::store;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};

/// A 128 x 128 grey icon; `seed` changes the picture.
pub fn icon_png(seed: u8) -> Vec<u8> {
    let n = 128usize;
    let mut px = vec![255u8; n * n];
    for y in 0..n {
        for x in 0..n {
            let (dx, dy) = (x as i32 - 64, y as i32 - 64);
            let r2 = dx * dx + dy * dy;
            px[y * n + x] = if dx.abs() > 58 || dy.abs() > 58 {
                255
            } else if r2 < 30 * 30 {
                0
            } else if r2 < 40 * 40 {
                255
            } else {
                let band = ((x + y) / (8 + seed as usize % 4 * 3) + seed as usize) % 4;
                [68u8, 119, 170, 221][band]
            };
        }
    }
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, n as u32, n as u32);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().expect("png header");
        w.write_image_data(&px).expect("png data");
    }
    out
}

/// An app folder `apps_root/<id>` whose exec is the shell script `script`.
pub fn write_app(apps_root: &Path, id: &str, name: &str, version: &str, description: &str, script: &str, seed: u8) -> PathBuf {
    let dir = apps_root.join(id);
    std::fs::create_dir_all(dir.join("bin")).expect("app dir");
    let toml = format!(
        "id = \"{id}\"\nname = \"{name}\"\nversion = \"{version}\"\nexec = \"bin/run\"\nicon = \"icon.png\"\ndescription = \"{description}\"\nauthor = \"Test Author\"\npermissions = [\"wifi\", \"books-read\"]\n"
    );
    std::fs::write(dir.join("app.toml"), toml).expect("app.toml");
    std::fs::write(dir.join("icon.png"), icon_png(seed)).expect("icon");
    let exec = dir.join("bin/run");
    std::fs::write(&exec, format!("#!/bin/sh\n{script}\n")).expect("exec");
    set_exec(&exec);
    dir
}

#[cfg(unix)]
fn set_exec(p: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
}
#[cfg(not(unix))]
fn set_exec(_: &Path) {}

/// Serve `files` (path to bytes) on `l` for the life of the process; anything else is a 404.
fn serve_listener(l: TcpListener, files: HashMap<String, Vec<u8>>) {
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            respond(s, &files);
        }
    });
}

fn respond(mut s: std::net::TcpStream, files: &HashMap<String, Vec<u8>>) {
    let mut req = Vec::new();
    let mut b = [0u8; 512];
    while !req.windows(4).any(|w| w == b"\r\n\r\n") {
        match s.read(&mut b) {
            Ok(0) | Err(_) => break,
            Ok(n) => req.extend_from_slice(&b[..n]),
        }
    }
    let text = String::from_utf8_lossy(&req).into_owned();
    let path = text.split_whitespace().nth(1).unwrap_or("/").to_string();
    let _ = match files.get(&path) {
        Some(body) => s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes()).and_then(|_| s.write_all(body)),
        None => s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
    };
}

/// A server that has nothing (every path is a 404, like a repository without a release).
pub fn empty_server() -> String {
    let l = TcpListener::bind("127.0.0.1:0").expect("bind");
    let base = format!("http://127.0.0.1:{}", l.local_addr().expect("addr").port());
    serve_listener(l, HashMap::new());
    base
}

fn b64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                s.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

pub struct Spec {
    pub id: &'static str,
    pub name: &'static str,
    pub version: &'static str,
    pub description: &'static str,
    pub script: &'static str,
    pub seed: u8,
}

pub struct FakeStore {
    pub base: String,
    pub pubkey: String,
}

/// Build packages and a signed index for `apps` under `work`, and serve them. `tamper`:
/// change the index after signing it.
pub fn store(work: &Path, apps: &[Spec], tamper: bool) -> FakeStore {
    let l = TcpListener::bind("127.0.0.1:0").expect("bind");
    let base = format!("http://127.0.0.1:{}", l.local_addr().expect("addr").port());
    let mut files: HashMap<String, Vec<u8>> = HashMap::new();
    let mut entries = Vec::new();
    for a in apps {
        let src = work.join("src");
        let dir = write_app(&src, a.id, a.name, a.version, a.description, a.script, a.seed);
        let pkg = work.join(format!("{}-{}.tar.gz", a.id, a.version));
        let (sha, size) = store::pack(&dir, &pkg).expect("pack");
        files.insert(format!("/pkg/{}-{}.tar.gz", a.id, a.version), std::fs::read(&pkg).expect("pkg"));
        entries.push(format!(
            "{{\"id\":\"{}\",\"name\":\"{}\",\"version\":\"{}\",\"description\":\"{}\",\"author\":\"Test Author\",\"min_rosie\":\"0.1.0\",\"permissions\":[\"wifi\",\"books-read\"],\"url\":\"{base}/pkg/{}-{}.tar.gz\",\"sha256\":\"{sha}\",\"size\":{size},\"icon_png\":\"{}\"}}",
            a.id, a.name, a.version, a.description, a.id, a.version, b64(&icon_png(a.seed))
        ));
    }
    let keys = work.join("keys");
    std::fs::create_dir_all(&keys).expect("keys");
    let (pubf, secf) = rosie_update::keygen(&keys).expect("keygen");
    let json = format!("{{\"format\":1,\"generated\":\"2026-12-09T10:00:00Z\",\"apps\":[{}]}}", entries.join(","));
    let ip = work.join("index.json");
    std::fs::write(&ip, &json).expect("index");
    let sig = rosie_update::sign_file(&secf, &ip).expect("sign");
    let body = if tamper { json.replace("Test Author", "Evil Author") } else { json };
    files.insert("/index.json".into(), body.into_bytes());
    files.insert("/index.json.minisig".into(), std::fs::read(sig).expect("sig"));
    serve_listener(l, files);
    FakeStore { base, pubkey: std::fs::read_to_string(pubf).expect("pub") }
}
