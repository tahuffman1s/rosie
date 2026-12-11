//! Independent Rosie updates: the signed Rosie package published on Rosie's GitHub releases.
//!
//! Assets of release `vX.Y.Z`: `rosie-package.json` (the signed manifest), its detached
//! minisign signature `rosie-package.json.minisig` (trusted comment `file:rosie-package.json`)
//! and `rosie-X.Y.Z-armv7.gz` (the gzipped static binary). Flow: [`check`] fetches the
//! manifest from `releases/latest/download/` and verifies it; [`download`] fetches the gz
//! (resumable), verifies it, unpacks and verifies the binary and leaves
//! `rosie`, `rosie-package.json` and `rosie-package.json.minisig` in the staging directory;
//! `launch::install` hands those three files to `rosie-launch install`.
//!
//! The signature is checked over the exact bytes that are then parsed. The key is the same
//! release key as everything else; the mandatory `"kind":"rosie-package"` field keeps other
//! signed manifests from being accepted here. Nothing identifying is sent (user agent `rosie`).
//! Everything blocks: run it on a worker thread.

use crate::system::{free_space, SystemError, SPACE_MARGIN};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

type Result<T> = std::result::Result<T, SystemError>;

pub const DEFAULT_BASE: &str = "https://github.com/tahuffman1s/rosie/releases/latest/download";
pub const MANIFEST_NAME: &str = "rosie-package.json";
pub const SIG_NAME: &str = "rosie-package.json.minisig";
pub const TARGET: &str = "armv7-unknown-linux-musleabihf";
pub const KIND: &str = "rosie-package";
/// Largest raw binary (and gz) accepted.
pub const MAX_SIZE: u64 = 64 * 1024 * 1024;
const MAX_MANIFEST: u64 = 1024 * 1024;

/// The signed manifest. Flat: strings and non-negative integers only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageManifest {
    pub format: u32,
    pub kind: String,
    pub version: String,
    pub rev: String,
    pub target: String,
    pub interface_min: u32,
    pub interface_max: u32,
    pub size: u64,
    pub sha256: String,
    pub gz_url: String,
    pub gz_size: u64,
    pub gz_sha256: String,
    #[serde(default)]
    pub toolchain: String,
    #[serde(default)]
    pub built: String,
    #[serde(default)]
    pub notes_md: String,
}

impl PackageManifest {
    /// The parsed `version` (valid after [`parse_and_verify`]).
    pub fn semver(&self) -> semver::Version {
        semver::Version::parse(&self.version).expect("version checked by parse_and_verify")
    }
    /// Does the system's interface level lie in this package's range?
    pub fn supports(&self, interface: u32) -> bool {
        self.interface_min <= interface && interface <= self.interface_max
    }
}

/// A verified manifest with the exact signed bytes (kept for the launcher install).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signed {
    pub manifest: PackageManifest,
    pub manifest_bytes: Vec<u8>,
    pub sig_bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckOutcome {
    /// A newer, compatible Rosie.
    Available(Signed),
    /// The published Rosie is not newer than the running one.
    UpToDate,
    /// A newer Rosie exists but does not work with this system's interface level
    /// (the system itself needs an update first, or this Rosie is newer than the system).
    Incompatible(PackageManifest),
}

fn bad(m: impl Into<String>) -> SystemError {
    SystemError::Manifest(m.into())
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `X.Y.Z`: three parts of digits, nothing else.
fn is_plain_version(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 9 && p.bytes().all(|b| b.is_ascii_digit()))
}

fn verify_signature(bytes: &[u8], sig: &[u8], pubkey: &str) -> Result<()> {
    let e = |e: minisign::PError| SystemError::Signature(e.to_string());
    let key = pubkey.trim();
    let pk = if key.contains('\n') {
        minisign::PublicKeyBox::from_string(key)
            .and_then(|b| b.into_public_key())
            .map_err(e)?
    } else {
        minisign::PublicKey::from_base64(key).map_err(e)?
    };
    let text = std::str::from_utf8(sig)
        .map_err(|_| SystemError::Signature("signature is not text".into()))?;
    let sb = minisign::SignatureBox::from_string(text).map_err(e)?;
    minisign::verify(&pk, &sb, std::io::Cursor::new(bytes), true, false, false).map_err(e)?;
    match sb.trusted_comment() {
        Ok(c) if c == format!("file:{MANIFEST_NAME}") => Ok(()),
        _ => Err(SystemError::Signature(format!(
            "not a signature of {MANIFEST_NAME}"
        ))),
    }
}

/// Verify the signature over `bytes` first, then parse and apply the manifest rules (format 1,
/// kind, target, plain `X.Y.Z`, lowercase sha256, size 1..=64 MiB, sane interface range).
/// Whether the system's interface level is supported is up to the caller ([`check`]).
pub fn parse_and_verify(bytes: &[u8], sig: &[u8], pubkey: &str) -> Result<PackageManifest> {
    verify_signature(bytes, sig, pubkey)?;
    let m: PackageManifest =
        serde_json::from_slice(bytes).map_err(|e| SystemError::Json(e.to_string()))?;
    if m.format != 1 {
        return Err(bad(format!("unsupported format {}", m.format)));
    }
    if m.kind != KIND {
        return Err(bad(format!("kind {:?} is not {KIND}", m.kind)));
    }
    if m.target != TARGET {
        return Err(bad(format!("target {} is not {TARGET}", m.target)));
    }
    if !is_plain_version(&m.version) {
        return Err(bad(format!("bad version {:?}", m.version)));
    }
    if !is_hex64(&m.sha256) || !is_hex64(&m.gz_sha256) {
        return Err(bad("sha256 is not 64 lowercase hex"));
    }
    if m.size == 0 || m.size > MAX_SIZE || m.gz_size == 0 || m.gz_size > MAX_SIZE {
        return Err(bad("size out of range"));
    }
    if m.interface_min > m.interface_max {
        return Err(bad("interface_min > interface_max"));
    }
    if !(m.gz_url.starts_with("https://") || m.gz_url.starts_with("http://")) {
        return Err(bad("gz_url is not an http(s) url"));
    }
    Ok(m)
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .user_agent("rosie")
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .build()
}

fn map_http(e: ureq::Error) -> SystemError {
    match e {
        ureq::Error::Status(code, resp) => {
            let retry_after_secs = resp
                .header("Retry-After")
                .and_then(|v| v.trim().parse().ok());
            let reset_unix = resp
                .header("X-RateLimit-Reset")
                .and_then(|v| v.trim().parse().ok());
            match code {
                429 => SystemError::RateLimited {
                    reset_unix,
                    retry_after_secs,
                },
                404 => SystemError::NoReleases,
                c => SystemError::Http(format!("HTTP {c}")),
            }
        }
        ureq::Error::Transport(t) => match t.kind() {
            ureq::ErrorKind::Dns | ureq::ErrorKind::ConnectionFailed | ureq::ErrorKind::Io => {
                SystemError::Offline
            }
            _ => SystemError::Http(t.to_string()),
        },
    }
}

/// The base URL: `ROSIE_PKG_BASE` if set and non-empty, else [`DEFAULT_BASE`].
pub fn default_base() -> String {
    std::env::var("ROSIE_PKG_BASE")
        .ok()
        .filter(|b| !b.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_BASE.to_string())
}

fn get_small(url: &str) -> Result<Vec<u8>> {
    let resp = agent().get(url).call().map_err(map_http)?;
    let mut body = Vec::new();
    resp.into_reader()
        .take(MAX_MANIFEST + 1)
        .read_to_end(&mut body)
        .map_err(|_| SystemError::Offline)?;
    if body.len() as u64 > MAX_MANIFEST {
        return Err(SystemError::Http("manifest too large".into()));
    }
    Ok(body)
}

/// Fetch and verify the latest Rosie package manifest from `base_url`
/// (see [`default_base`]), with [`crate::RELEASE_PUBLIC_KEY`] unless `check_with_key` is used.
/// `running` is the running Rosie's version; `interface` is the system's level
/// (`LaunchStatus::interface`).
pub fn check(base_url: &str, running: &semver::Version, interface: u32) -> Result<CheckOutcome> {
    check_with_key(base_url, running, interface, crate::RELEASE_PUBLIC_KEY)
}

/// As [`check`] with an explicit public key (tests).
pub fn check_with_key(
    base_url: &str,
    running: &semver::Version,
    interface: u32,
    pubkey: &str,
) -> Result<CheckOutcome> {
    let base = base_url.trim_end_matches('/');
    let manifest_bytes = get_small(&format!("{base}/{MANIFEST_NAME}"))?;
    let sig_bytes = get_small(&format!("{base}/{SIG_NAME}"))?;
    let manifest = parse_and_verify(&manifest_bytes, &sig_bytes, pubkey)?;
    if manifest.semver() <= *running {
        return Ok(CheckOutcome::UpToDate);
    }
    if !manifest.supports(interface) {
        return Ok(CheckOutcome::Incompatible(manifest));
    }
    Ok(CheckOutcome::Available(Signed {
        manifest,
        manifest_bytes,
        sig_bytes,
    }))
}

/// What [`download`] left in the staging directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Downloaded {
    pub binary: PathBuf,
    pub manifest: PathBuf,
    pub sig: PathBuf,
}

fn hex(h: impl AsRef<[u8]>) -> String {
    h.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_file(p: &Path) -> std::io::Result<String> {
    let mut f = File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            return Ok(hex(h.finalize()));
        }
        h.update(&buf[..n]);
    }
}

fn write_synced(p: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut f = File::create(p)?;
    f.write_all(bytes)?;
    f.sync_all()
}

/// Download (resuming `<name>.gz.part`), verify (gz size + sha256), gunzip to `rosie`, verify
/// (size + sha256) and write the manifest and signature next to it. `manifest` must come
/// from [`check`] / [`parse_and_verify`]. `progress(done, total)` counts gz bytes.
pub fn download(
    manifest: &PackageManifest,
    manifest_bytes: &[u8],
    sig_bytes: &[u8],
    staging_dir: &Path,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<Downloaded> {
    fs::create_dir_all(staging_dir)?;
    let gz_name = format!("rosie-{}-armv7.gz", manifest.version);
    let gz = staging_dir.join(&gz_name);
    let size = manifest.gz_size;
    let want = manifest.gz_sha256.as_str();
    if !(gz.exists() && sha256_file(&gz)? == want) {
        let part = staging_dir.join(format!("{gz_name}.part"));
        let mut have_part = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        if have_part > size {
            fs::remove_file(&part)?;
            have_part = 0;
        }
        let need = (size - have_part).saturating_add(SPACE_MARGIN + manifest.size);
        let have = free_space(staging_dir)?;
        if have < need {
            return Err(SystemError::NoSpace { need, have });
        }
        if have_part < size {
            let mut attempt = 0;
            loop {
                attempt += 1;
                let mut req = agent().get(&manifest.gz_url);
                if have_part > 0 {
                    req = req.set("Range", &format!("bytes={have_part}-"));
                }
                let resp = match req.call() {
                    Ok(r) => r,
                    Err(ureq::Error::Status(416, _)) if have_part > 0 && attempt == 1 => {
                        fs::remove_file(&part)?;
                        have_part = 0;
                        continue;
                    }
                    Err(e) => return Err(map_http(e)),
                };
                let mut f = if resp.status() == 206 && have_part > 0 {
                    OpenOptions::new().append(true).open(&part)?
                } else {
                    have_part = 0;
                    File::create(&part)?
                };
                let mut r = resp.into_reader();
                let (mut done, mut buf) = (have_part, vec![0u8; 64 * 1024]);
                progress(done, size);
                while done < size {
                    let n = match r.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => n.min((size - done) as usize),
                        Err(e) => {
                            f.flush()?;
                            return Err(if e.kind() == std::io::ErrorKind::Other {
                                SystemError::Http(e.to_string())
                            } else {
                                SystemError::Io(e)
                            });
                        }
                    };
                    f.write_all(&buf[..n])?;
                    done += n as u64;
                    progress(done, size);
                }
                f.flush()?;
                f.sync_all()?;
                break;
            }
        }
        if fs::metadata(&part)?.len() != size {
            return Err(SystemError::Http("download ended early".into())); // keep .part to resume
        }
        if sha256_file(&part)? != want {
            let _ = fs::remove_file(&part);
            return Err(SystemError::HashMismatch(gz_name));
        }
        fs::rename(&part, &gz)?;
    }
    progress(size, size);

    // Unpack, bounded by the manifest's size, hashing on the way.
    let raw_part = staging_dir.join("rosie.part");
    let mut dec = flate2::read::GzDecoder::new(File::open(&gz)?).take(manifest.size + 1);
    let (mut out, mut h, mut total, mut buf) = (
        File::create(&raw_part)?,
        Sha256::new(),
        0u64,
        vec![0u8; 64 * 1024],
    );
    loop {
        let n = dec
            .read(&mut buf)
            .map_err(|e| SystemError::HashMismatch(format!("gunzip: {e}")))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        h.update(&buf[..n]);
        total += n as u64;
    }
    out.sync_all()?;
    drop(out);
    if total != manifest.size || hex(h.finalize()) != manifest.sha256 {
        let _ = fs::remove_file(&raw_part);
        return Err(SystemError::HashMismatch("rosie".into()));
    }
    let binary = staging_dir.join("rosie");
    fs::rename(&raw_part, &binary)?;
    let (mp, sp) = (staging_dir.join(MANIFEST_NAME), staging_dir.join(SIG_NAME));
    write_synced(&mp, manifest_bytes)?;
    write_synced(&sp, sig_bytes)?;
    Ok(Downloaded {
        binary,
        manifest: mp,
        sig: sp,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest_json(over: &[(&str, &str)]) -> String {
        let mut kv: Vec<(String, String)> = vec![
            ("format".into(), "1".into()),
            ("kind".into(), "\"rosie-package\"".into()),
            ("version".into(), "\"0.3.0\"".into()),
            ("rev".into(), format!("\"{}\"", "a".repeat(40))),
            ("target".into(), format!("\"{TARGET}\"")),
            ("interface_min".into(), "1".into()),
            ("interface_max".into(), "1".into()),
            ("size".into(), "100".into()),
            ("sha256".into(), format!("\"{}\"", "b".repeat(64))),
            ("gz_url".into(), "\"https://example.org/x.gz\"".into()),
            ("gz_size".into(), "50".into()),
            ("gz_sha256".into(), format!("\"{}\"", "c".repeat(64))),
            ("future".into(), "\"ignored\"".into()),
        ];
        for (k, v) in over {
            kv.retain(|(a, _)| a != k);
            kv.push((k.to_string(), v.to_string()));
        }
        format!(
            "{{{}}}",
            kv.iter()
                .map(|(k, v)| format!("\"{k}\":{v}"))
                .collect::<Vec<_>>()
                .join(",")
        )
    }

    fn keys(name: &str) -> (String, PathBuf) {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let d =
            std::env::temp_dir().join(format!("rosie-pkg-unit-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let (p, s) = crate::keygen(&d).unwrap();
        (fs::read_to_string(p).unwrap(), s)
    }

    /// Sign `text` as the file `name`.
    fn sign(secret: &Path, text: &str, name: &str) -> Vec<u8> {
        let d = secret.parent().unwrap().join(format!("sign-{name}"));
        fs::create_dir_all(&d).unwrap();
        let f = d.join(name);
        fs::write(&f, text).unwrap();
        fs::read(crate::sign_file(secret, &f).unwrap()).unwrap()
    }

    fn verify(over: &[(&str, &str)]) -> Result<PackageManifest> {
        let (pk, sk) = keys("rules");
        let t = manifest_json(over);
        let sig = sign(&sk, &t, MANIFEST_NAME);
        parse_and_verify(t.as_bytes(), &sig, &pk)
    }

    #[test]
    fn accepts_a_good_manifest_and_ignores_unknown_keys() {
        let m = verify(&[]).unwrap();
        assert_eq!(m.version, "0.3.0");
        assert!(m.supports(1) && !m.supports(0) && !m.supports(2));
        assert_eq!(m.notes_md, "");
    }

    #[test]
    fn manifest_rules() {
        let bad = |o: &[(&str, &str)]| {
            let r = verify(o);
            assert!(matches!(r, Err(SystemError::Manifest(_))), "{o:?} {r:?}")
        };
        bad(&[("format", "2")]);
        bad(&[("kind", "\"eros-update\"")]);
        bad(&[("target", "\"x86_64\"")]);
        bad(&[("version", "\"0.3\"")]);
        bad(&[("version", "\"0.3.0-rc1\"")]);
        bad(&[("version", "\"v0.3.0\"")]);
        bad(&[("sha256", "\"ABCDEF\"")]);
        bad(&[("sha256", &format!("\"{}\"", "B".repeat(64)))]);
        bad(&[("gz_sha256", "\"zz\"")]);
        bad(&[("size", "0")]);
        bad(&[("size", &(MAX_SIZE + 1).to_string())]);
        bad(&[("interface_min", "2"), ("interface_max", "1")]);
        bad(&[("gz_url", "\"ftp://x/y\"")]);
        assert!(matches!(
            verify(&[("size", "-1")]),
            Err(SystemError::Json(_))
        ));
        assert!(matches!(
            verify(&[("interface_min", "\"1\"")]),
            Err(SystemError::Json(_))
        ));
    }

    #[test]
    fn signature_comes_first() {
        let (pk, sk) = keys("sig");
        let (other_pk, _) = keys("sig-other");
        let t = manifest_json(&[]);
        let sig = sign(&sk, &t, MANIFEST_NAME);
        assert!(parse_and_verify(t.as_bytes(), &sig, &pk).is_ok());
        assert!(matches!(
            parse_and_verify(t.replace("0.3.0", "0.3.1").as_bytes(), &sig, &pk),
            Err(SystemError::Signature(_))
        ));
        assert!(matches!(
            parse_and_verify(t.as_bytes(), &sig, &other_pk),
            Err(SystemError::Signature(_))
        ));
        // garbage that is not even JSON: still a signature error, never a parse error
        assert!(matches!(
            parse_and_verify(b"{", &sig, &pk),
            Err(SystemError::Signature(_))
        ));
        // a signature of another file (eros-update.json) is refused
        let other = sign(&sk, &t, "eros-update.json");
        assert!(matches!(
            parse_and_verify(t.as_bytes(), &other, &pk),
            Err(SystemError::Signature(_))
        ));
        assert!(matches!(
            parse_and_verify(t.as_bytes(), b"nope", &pk),
            Err(SystemError::Signature(_))
        ));
    }

    #[test]
    fn base_override() {
        std::env::remove_var("ROSIE_PKG_BASE");
        assert_eq!(default_base(), DEFAULT_BASE);
        std::env::set_var("ROSIE_PKG_BASE", "http://127.0.0.1:1/x");
        assert_eq!(default_base(), "http://127.0.0.1:1/x");
        std::env::remove_var("ROSIE_PKG_BASE");
    }

    #[test]
    fn plain_versions() {
        assert!(is_plain_version("0.3.10") && is_plain_version("10.0.0"));
        assert!(
            !is_plain_version("1.2")
                && !is_plain_version("1.2.3.4")
                && !is_plain_version("1..3")
                && !is_plain_version("1.2.x")
        );
    }
}
