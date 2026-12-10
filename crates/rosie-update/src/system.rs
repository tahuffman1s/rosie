//! Updates of the eros operating system (kernel, boot package and root image), as
//! opposed to Rosie itself. Everything here blocks: run it on a worker thread.
//!
//! Flow: [`check`] -> [`fetch_manifest`] (signed with the Rosie release key) ->
//! [`download_image`] (resumable, sha256 verified) -> [`install`] (`eros-update install`
//! writes the inactive slot and arms a trial boot) -> [`reboot`]. After the new system
//! starts healthy, [`confirm_boot_good`] marks it good; otherwise the boot code falls
//! back to the previous slot on its own.

use crate::fetch::fetch_to;
use serde::Deserialize;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub const EROS_RELEASES_REPO: &str = "tahuffman1s/eros-releases";
pub const DEFAULT_API_BASE: &str = "https://api.github.com";
pub const MANIFEST_ASSET: &str = "eros-update.json";
pub const EROS_UPDATE_BIN: &str = "/usr/sbin/eros-update";
pub const BOOTCTL_BIN: &str = "/sbin/eros-bootctl";
/// Free space required beyond the download itself.
pub const SPACE_MARGIN: u64 = 16 * 1024 * 1024;
const DAY: u64 = 24 * 60 * 60;

#[derive(Debug)]
pub enum SystemError {
    /// No network, DNS or connect failure.
    Offline,
    /// GitHub rate limit; `reset_unix` from `X-RateLimit-Reset`, `retry_after_secs` from `Retry-After`.
    RateLimited { reset_unix: Option<u64>, retry_after_secs: Option<u64> },
    /// 404: no releases published.
    NoReleases,
    Http(String),
    Json(String),
    Signature(String),
    /// Manifest content is invalid (format, missing fields, version vs tag).
    Manifest(String),
    /// This Rosie is older than the release requires.
    MinRosie { need: String, have: String },
    NoSpace { need: u64, have: u64 },
    HashMismatch(String),
    Cancelled,
    Install(String),
    /// `eros-update boot-status` says this release cannot be installed on this device.
    Unsupported(String),
    Boot(String),
    Io(std::io::Error),
}

pub type Result<T> = std::result::Result<T, SystemError>;

impl fmt::Display for SystemError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SystemError::Offline => write!(f, "no network connection"),
            SystemError::RateLimited { .. } => write!(f, "GitHub rate limit reached, try later"),
            SystemError::NoReleases => write!(f, "no releases published"),
            SystemError::Http(e) => write!(f, "http: {e}"),
            SystemError::Json(e) => write!(f, "json: {e}"),
            SystemError::Signature(e) => write!(f, "signature: {e}"),
            SystemError::Manifest(e) => write!(f, "manifest: {e}"),
            SystemError::MinRosie { need, have } => write!(f, "needs Rosie {need} (have {have})"),
            SystemError::NoSpace { need, have } => write!(f, "not enough space: need {need} bytes, have {have}"),
            SystemError::HashMismatch(w) => write!(f, "checksum mismatch: {w}"),
            SystemError::Cancelled => write!(f, "cancelled"),
            SystemError::Install(e) => write!(f, "install: {e}"),
            SystemError::Unsupported(e) => write!(f, "unsupported: {e}"),
            SystemError::Boot(e) => write!(f, "bootctl: {e}"),
            SystemError::Io(e) => write!(f, "io: {e}"),
        }
    }
}
impl std::error::Error for SystemError {}
impl From<std::io::Error> for SystemError {
    fn from(e: std::io::Error) -> Self {
        SystemError::Io(e)
    }
}

// ---------------------------------------------------------------- release check

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SystemAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemRelease {
    pub version: semver::Version,
    pub tag: String,
    /// `published_at` as given by GitHub (ISO 8601).
    pub date: String,
    pub notes_md: String,
    pub assets: Vec<SystemAsset>,
}

impl SystemRelease {
    pub fn asset(&self, name: &str) -> Option<&SystemAsset> {
        self.assets.iter().find(|a| a.name == name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckOutcome {
    UpToDate,
    Available(SystemRelease),
}

#[derive(Deserialize)]
struct RawRelease {
    tag_name: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<SystemAsset>,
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
            let reset_unix = resp.header("X-RateLimit-Reset").and_then(|v| v.trim().parse().ok());
            let retry_after_secs = resp.header("Retry-After").and_then(|v| v.trim().parse().ok());
            let remaining0 = resp.header("X-RateLimit-Remaining").map(|v| v.trim() == "0").unwrap_or(false);
            match code {
                429 => SystemError::RateLimited { reset_unix, retry_after_secs },
                403 if remaining0 || retry_after_secs.is_some() => {
                    SystemError::RateLimited { reset_unix, retry_after_secs }
                }
                404 => SystemError::NoReleases,
                c => SystemError::Http(format!("HTTP {c}")),
            }
        }
        ureq::Error::Transport(t) => match t.kind() {
            ureq::ErrorKind::Dns | ureq::ErrorKind::ConnectionFailed | ureq::ErrorKind::Io => SystemError::Offline,
            _ => SystemError::Http(t.to_string()),
        },
    }
}

/// Lenient semver: strips a leading `v`, pads `1.2` to `1.2.0`.
pub fn parse_version(s: &str) -> Option<semver::Version> {
    let s = s.trim().trim_start_matches('v');
    if let Ok(v) = semver::Version::parse(s) {
        return Some(v);
    }
    let dots = s.split('-').next()?.matches('.').count();
    (dots < 2 && !s.contains('-')).then(|| semver::Version::parse(&format!("{s}{}", ".0".repeat(2 - dots)))).and_then(|r| r.ok())
}

/// Look for a newer eros release. `current` is the running version (`None` = unknown, older than any).
pub fn check(api_base: &str, current: Option<&semver::Version>) -> Result<CheckOutcome> {
    let url = format!("{}/repos/{EROS_RELEASES_REPO}/releases/latest", api_base.trim_end_matches('/'));
    let resp = agent().get(&url).set("Accept", "application/vnd.github+json").call().map_err(map_http)?;
    let mut body = Vec::new();
    resp.into_reader().take(8 * 1024 * 1024).read_to_end(&mut body).map_err(|_| SystemError::Offline)?;
    let raw: RawRelease = serde_json::from_slice(&body).map_err(|e| SystemError::Json(e.to_string()))?;
    let version = parse_version(&raw.tag_name)
        .ok_or_else(|| SystemError::Manifest(format!("bad release tag {}", raw.tag_name)))?;
    if current.map(|c| &version <= c).unwrap_or(false) {
        return Ok(CheckOutcome::UpToDate);
    }
    Ok(CheckOutcome::Available(SystemRelease {
        version,
        tag: raw.tag_name,
        date: raw.published_at.unwrap_or_default(),
        notes_md: raw.body.unwrap_or_default(),
        assets: raw.assets,
    }))
}

/// Version of the running eros: `{root}/etc/eros-release`, else `{root}/etc/os-release` `VERSION_ID`.
pub fn running_version(root: &Path) -> Option<semver::Version> {
    fn scan(text: &str, keys: &[&str], bare: bool) -> Option<semver::Version> {
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                if keys.contains(&k.trim()) {
                    if let Some(v) = parse_version(v.trim().trim_matches(|c| c == '"' || c == '\'')) {
                        return Some(v);
                    }
                }
            } else if bare {
                if let Some(v) = parse_version(line) {
                    return Some(v);
                }
            }
        }
        None
    }
    if let Ok(t) = fs::read_to_string(root.join("etc/eros-release")) {
        if let Some(v) = scan(&t, &["VERSION", "VERSION_ID"], true) {
            return Some(v);
        }
    }
    scan(&fs::read_to_string(root.join("etc/os-release")).ok()?, &["VERSION_ID"], false)
}

/// Daily automatic check: only when enabled and on wifi.
pub fn should_auto_check(last_check_unix: u64, now_unix: u64, enabled: bool, on_wifi: bool) -> bool {
    enabled && on_wifi && (last_check_unix == 0 || now_unix >= last_check_unix.saturating_add(DAY))
}

// ---------------------------------------------------------------- manifest

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SystemImage {
    pub url: String,
    pub size: u64,
    pub sha256: String,
    #[serde(default)]
    pub sha256_uncompressed: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct BootPackage {
    pub url: String,
    pub size: u64,
    pub sha256: String,
    #[serde(default)]
    pub changed: bool,
    /// Hash of what is written to a boot slot (new manifests; Rosie does not use it).
    #[serde(default)]
    pub sha256_slot: String,
    /// Boot layout the package needs (new manifests; Rosie does not use it).
    #[serde(default)]
    pub layout: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct UpdateManifest {
    pub format: u32,
    pub version: String,
    #[serde(default)]
    pub notes_md: String,
    pub system: SystemImage,
    #[serde(default)]
    pub boot: Option<BootPackage>,
    #[serde(default)]
    pub min_rosie: Option<String>,
}

/// A manifest verified on disk (paths are what `eros-update install` is given).
#[derive(Debug, Clone)]
pub struct FetchedManifest {
    pub manifest: UpdateManifest,
    pub manifest_path: PathBuf,
    pub sig_path: PathBuf,
}

/// Parse and sanity-check manifest JSON (no signature check).
pub fn parse_manifest(bytes: &[u8]) -> Result<UpdateManifest> {
    let m: UpdateManifest = serde_json::from_slice(bytes).map_err(|e| SystemError::Manifest(e.to_string()))?;
    if m.format != 1 {
        return Err(SystemError::Manifest(format!("unsupported format {}", m.format)));
    }
    Ok(m)
}

/// Download `eros-update.json` and its `.minisig` for `release` into `staging`, verify the
/// signature with `public_key` (normally `crate::RELEASE_PUBLIC_KEY`), then parse and check
/// version == tag and `min_rosie <= rosie_version` (normally `env!("CARGO_PKG_VERSION")`).
pub fn fetch_manifest(
    release: &SystemRelease,
    staging: &Path,
    rosie_version: &str,
    public_key: &str,
) -> Result<FetchedManifest> {
    let need = |n: &str| {
        release.asset(n).ok_or_else(|| SystemError::Manifest(format!("release {} has no {n}", release.tag)))
    };
    let (m, s) = (need(MANIFEST_ASSET)?, need(&format!("{MANIFEST_ASSET}.minisig"))?);
    fs::create_dir_all(staging)?;
    let (mp, sp) = (staging.join(MANIFEST_ASSET), staging.join(format!("{MANIFEST_ASSET}.minisig")));
    fetch_to(&m.browser_download_url, &mp).map_err(map_crate)?;
    fetch_to(&s.browser_download_url, &sp).map_err(map_crate)?;
    crate::keys::verify_file(&mp, &sp, public_key).map_err(map_crate)?;
    let manifest = parse_manifest(&fs::read(&mp)?)?;
    if parse_version(&manifest.version) != Some(release.version.clone()) {
        return Err(SystemError::Manifest(format!(
            "manifest version {} does not match release {}",
            manifest.version, release.tag
        )));
    }
    if let Some(min) = &manifest.min_rosie {
        let (minv, have) = (parse_version(min), parse_version(rosie_version));
        match (minv, have) {
            (Some(a), Some(b)) if a <= b => {}
            (Some(_), _) => return Err(SystemError::MinRosie { need: min.clone(), have: rosie_version.into() }),
            _ => return Err(SystemError::Manifest(format!("bad min_rosie {min}"))),
        }
    }
    Ok(FetchedManifest { manifest, manifest_path: mp, sig_path: sp })
}

fn map_crate(e: crate::Error) -> SystemError {
    match e {
        crate::Error::Signature(s) => SystemError::Signature(s),
        crate::Error::Io(e) => SystemError::Io(e),
        e => SystemError::Http(e.to_string()),
    }
}

// ---------------------------------------------------------------- download

/// Free bytes on the filesystem holding `path` (statvfs).
pub fn free_space(path: &Path) -> std::io::Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "nul in path"))?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok((st.f_bavail as u64).saturating_mul(st.f_frsize as u64))
}

fn leaf(url: &str) -> String {
    url.split(['?', '#']).next().unwrap_or("").rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or("download").to_string()
}

fn sha256_file(p: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    let mut f = File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Resumable download of `url` to `<staging>/<final_name>` via `<final_name>.part`.
fn download_verified(
    url: &str,
    final_name: &str,
    size: u64,
    sha256: &str,
    staging: &Path,
    progress: &mut dyn FnMut(u64, u64),
    cancel: &AtomicBool,
    free: &dyn Fn(&Path) -> std::io::Result<u64>,
) -> Result<PathBuf> {
    fs::create_dir_all(staging)?;
    let final_path = staging.join(final_name);
    if final_path.exists() && sha256_file(&final_path)? == sha256.to_ascii_lowercase() {
        progress(size, size);
        return Ok(final_path);
    }
    let part = staging.join(format!("{final_name}.part"));
    let mut have_part = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if have_part > size {
        fs::remove_file(&part)?;
        have_part = 0;
    }
    let need = (size - have_part).saturating_add(SPACE_MARGIN);
    let have = free(staging)?;
    if have < need {
        return Err(SystemError::NoSpace { need, have });
    }
    if have_part < size {
        let mut attempt = 0;
        loop {
            attempt += 1;
            let mut req = agent().get(url);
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
            let mut done = have_part;
            let mut buf = vec![0u8; 64 * 1024];
            progress(done, size);
            while done < size {
                if cancel.load(Ordering::Relaxed) {
                    f.flush()?;
                    return Err(SystemError::Cancelled);
                }
                let n = match r.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) => {
                        f.flush()?;
                        return Err(if e.kind() == std::io::ErrorKind::Other { SystemError::Http(e.to_string()) } else { SystemError::Io(e) });
                    }
                };
                let n = n.min((size - done) as usize);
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
        // Truncated by the server; keep the .part for another resume.
        return Err(SystemError::Http("download ended early".into()));
    }
    if sha256_file(&part)? != sha256.to_ascii_lowercase() {
        let _ = fs::remove_file(&part);
        return Err(SystemError::HashMismatch(final_name.into()));
    }
    fs::rename(&part, &final_path)?;
    Ok(final_path)
}

/// Paths of what was downloaded.
#[derive(Debug, Clone)]
pub struct Downloaded {
    pub image: PathBuf,
    pub boot: Option<PathBuf>,
}

/// Download the system image (and the boot package if `want_boot`, which the device
/// decides: see [`boot_status`]), resuming `.part` files. Progress is `(done, total)`
/// bytes over the image, then the boot package. `want_boot` with a manifest that has no
/// boot package is an error.
pub fn download_image(
    manifest: &UpdateManifest,
    want_boot: bool,
    staging: &Path,
    progress: &mut dyn FnMut(u64, u64),
    cancel: &AtomicBool,
) -> Result<Downloaded> {
    download_image_with(manifest, want_boot, staging, progress, cancel, &free_space)
}

/// As [`download_image`] with an injectable free-space function.
pub fn download_image_with(
    manifest: &UpdateManifest,
    want_boot: bool,
    staging: &Path,
    progress: &mut dyn FnMut(u64, u64),
    cancel: &AtomicBool,
    free: &dyn Fn(&Path) -> std::io::Result<u64>,
) -> Result<Downloaded> {
    let v = manifest.version.trim_start_matches('v');
    let boot = if want_boot {
        Some(manifest.boot.as_ref().ok_or_else(|| SystemError::Manifest("the device needs the boot package but the release has none".into()))?)
    } else {
        None
    };
    let total = manifest.system.size + boot.map(|b| b.size).unwrap_or(0);
    let s = &manifest.system;
    let image = download_verified(
        &s.url,
        &format!("eros-system-v{v}.img.gz"),
        s.size,
        &s.sha256,
        staging,
        &mut |d, _| progress(d, total),
        cancel,
        free,
    )?;
    let boot = match boot {
        Some(b) => {
            let base = s.size;
            Some(download_verified(
                &b.url,
                &format!("eros-boot-v{v}-{}", leaf(&b.url)),
                b.size,
                &b.sha256,
                staging,
                &mut |d, _| progress(base + d, total),
                cancel,
                free,
            )?)
        }
        None => None,
    };
    Ok(Downloaded { image, boot })
}

// ---------------------------------------------------------------- install / boot

fn tail(lines: &[String]) -> String {
    let start = lines.len().saturating_sub(8);
    lines[start..].join("; ")
}

/// What `eros-update install` reports while it works.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallEvent {
    /// Overall progress, 0-100; never goes down.
    Progress(u8),
    /// A step began (`stage <name>`, e.g. `write`, `boot-write`).
    Stage(String),
}

/// Run `eros_update_bin install <manifest> <sig> <img.gz>`. Stdout lines `progress N`
/// (0-100, kept monotonic) and `stage NAME` go to `events`. With `boot` (the downloaded boot
/// package, exactly when [`boot_status`] said it is needed) it adds `--boot <pkg>`: system and
/// boot package install together. On success the inactive slot is in trial; offer a restart.
pub fn install(
    eros_update_bin: &Path,
    manifest_path: &Path,
    sig_path: &Path,
    img_path: &Path,
    boot: Option<&Path>,
    events: &mut dyn FnMut(InstallEvent),
) -> Result<()> {
    let mut cmd = Command::new(eros_update_bin);
    cmd.arg("install").arg(manifest_path).arg(sig_path).arg(img_path);
    if let Some(b) = boot {
        cmd.arg("--boot").arg(b);
    }
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut err = child.stderr.take().unwrap();
    let errt = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    let mut other = Vec::new();
    let mut top = 0u8;
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        if let Some(n) = line.strip_prefix("progress ").and_then(|n| n.trim().parse::<u32>().ok()) {
            top = top.max(n.min(100) as u8);
            events(InstallEvent::Progress(top));
        } else if let Some(name) = line.strip_prefix("stage ").map(str::trim).filter(|n| !n.is_empty()) {
            events(InstallEvent::Stage(name.to_string()));
        } else if !line.is_empty() {
            other.push(line.to_string());
        }
    }
    let status = child.wait()?;
    let stderr = errt.join().unwrap_or_default();
    other.extend(stderr.lines().filter(|l| !l.trim().is_empty()).map(|l| l.trim().to_string()));
    if status.success() {
        Ok(())
    } else {
        Err(SystemError::Install(format!("exit {}: {}", status.code().unwrap_or(-1), tail(&other))))
    }
}

/// What the device says about the boot package of a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootPlan {
    /// Install the boot package with the system image (pass `--boot`).
    pub needed: bool,
    /// This install is the one-time switch to the A/B boot layout.
    pub migration: bool,
    pub reason: String,
}

fn yes(v: &str) -> bool {
    v.trim() == "yes"
}

/// Ask the device (`eros-update boot-status <manifest> <sig>`, which verifies the signature
/// first) whether this release needs its boot package. `Ok(None)`: an older `eros-update`
/// without the command (exit 2); the caller falls back to the manifest's `boot.changed`.
/// Exit 1 with an `error` line (the release cannot be installed on this device) is
/// [`SystemError::Unsupported`] carrying that message.
pub fn boot_status(eros_update_bin: &Path, manifest_path: &Path, sig_path: &Path) -> Result<Option<BootPlan>> {
    let out = Command::new(eros_update_bin)
        .arg("boot-status")
        .arg(manifest_path)
        .arg(sig_path)
        .stdin(Stdio::null())
        .output()?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let code = out.status.code().unwrap_or(-1);
    let lines: Vec<String> = stdout.lines().chain(stderr.lines()).map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
    match code {
        0 => {
            let (mut needed, mut migration, mut reason) = (None, false, String::new());
            for l in &lines {
                if let Some(v) = l.strip_prefix("boot_needed ") {
                    needed = Some(yes(v));
                } else if let Some(v) = l.strip_prefix("boot_migration ") {
                    migration = yes(v);
                } else if let Some(v) = l.strip_prefix("boot_reason ") {
                    reason = v.trim().to_string();
                }
            }
            match needed {
                Some(needed) => Ok(Some(BootPlan { needed, migration: migration && needed, reason })),
                None => Err(SystemError::Install(format!("boot-status gave no answer: {}", tail(&lines)))),
            }
        }
        2 => Ok(None),
        1 => match lines.iter().find_map(|l| l.strip_prefix("error ")) {
            Some(msg) => Err(SystemError::Unsupported(msg.trim().to_string())),
            None => Err(SystemError::Install(format!("exit 1: {}", tail(&lines)))),
        },
        c => Err(SystemError::Install(format!("exit {c}: {}", tail(&lines)))),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotState {
    Good,
    Trial,
}

/// Parsed `eros-bootctl show`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootState {
    pub valid: bool,
    pub active: Option<char>,
    pub state: Option<SlotState>,
    pub tries: u32,
    pub max_tries: u32,
    pub rollback: bool,
    pub recovery_pending: bool,
}

impl BootState {
    pub fn in_trial(&self) -> bool {
        self.valid && self.state == Some(SlotState::Trial)
    }
}

pub fn parse_boot_state(text: &str) -> BootState {
    let mut b = BootState { valid: false, active: None, state: None, tries: 0, max_tries: 0, rollback: false, recovery_pending: false };
    for line in text.lines() {
        let Some((k, v)) = line.trim().split_once('=') else { continue };
        match k {
            "valid" => b.valid = v == "1",
            "active" => b.active = v.chars().next(),
            "state" => b.state = match v { "good" => Some(SlotState::Good), "trial" => Some(SlotState::Trial), _ => None },
            "tries" => b.tries = v.parse().unwrap_or(0),
            "max_tries" => b.max_tries = v.parse().unwrap_or(0),
            "rollback" => b.rollback = v == "1",
            "recovery_pending" => b.recovery_pending = v == "1",
            _ => {}
        }
    }
    b
}

fn run_bootctl(bin: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new(bin).args(args).output()?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(SystemError::Boot(format!(
            "{} {}: {}",
            bin.display(),
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}

/// `eros-bootctl show`, parsed.
pub fn boot_state(bootctl_bin: &Path) -> Result<BootState> {
    Ok(parse_boot_state(&run_bootctl(bootctl_bin, &["show"])?))
}

/// Mark the running system good, but only when it is a trial boot: the system slot
/// (`show`) or the boot package (`boot-show` `boot_state=trial`; an eros-bootctl without
/// `boot-show` counts as no boot trial). `good` marks both. Returns whether `good` was
/// called. Call after Rosie's first healthy start.
pub fn confirm_boot_good(bootctl_bin: &Path) -> Result<bool> {
    let boot_trial = run_bootctl(bootctl_bin, &["boot-show"])
        .map(|o| o.lines().any(|l| l.trim() == "boot_state=trial"))
        .unwrap_or(false);
    if !boot_state(bootctl_bin)?.in_trial() && !boot_trial {
        return Ok(false);
    }
    run_bootctl(bootctl_bin, &["good"])?;
    Ok(true)
}

/// `eros-bootctl reboot normal` (unmounts FAT volumes first; does not return on success).
pub fn reboot(bootctl_bin: &Path) -> Result<()> {
    run_bootctl(bootctl_bin, &["reboot", "normal"]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    type Routes = Arc<Mutex<HashMap<String, (u16, Vec<(String, String)>, Vec<u8>)>>>;

    struct Server {
        base: String,
        routes: Routes,
        log: Arc<Mutex<Vec<String>>>, // "path|range"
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
                        let mut range = String::new();
                        loop {
                            let mut h = String::new();
                            rd.read_line(&mut h).unwrap();
                            if h.trim().is_empty() {
                                break;
                            }
                            if let Some(v) = h.to_ascii_lowercase().strip_prefix("range:") {
                                range = v.trim().to_string();
                            }
                        }
                        l3.lock().unwrap().push(format!("{path}|{range}"));
                        let r = r3.lock().unwrap().get(&path).cloned();
                        let Some((code, hdrs, body)) = r else {
                            let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                            return;
                        };
                        let (mut code, mut body) = (code, body);
                        let mut extra = String::new();
                        let norange = hdrs.iter().any(|(k, _)| k == "X-NoRange");
                        if code == 200 && range.starts_with("bytes=") && !norange {
                            let start: usize = range[6..].trim_end_matches('-').parse().unwrap_or(0);
                            extra = format!("Content-Range: bytes {start}-{}/{}\r\n", body.len() - 1, body.len());
                            body = body[start..].to_vec();
                            code = 206;
                        }
                        let mut head = format!("HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n{extra}", body.len());
                        for (k, v) in hdrs.into_iter().filter(|(k, _)| k != "X-NoRange") {
                            head += &format!("{k}: {v}\r\n");
                        }
                        head += "\r\n";
                        let _ = s.write_all(head.as_bytes());
                        let _ = s.write_all(&body);
                    });
                }
            });
            Server { base, routes, log }
        }
        fn put(&self, path: &str, body: &[u8]) {
            self.routes.lock().unwrap().insert(path.into(), (200, vec![], body.to_vec()));
        }
        fn put_status(&self, path: &str, code: u16, hdrs: &[(&str, &str)]) {
            let h = hdrs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
            self.routes.lock().unwrap().insert(path.into(), (code, h, vec![]));
        }
    }

    const LATEST: &str = "/repos/tahuffman1s/eros-releases/releases/latest";

    fn release_json(base: &str, tag: &str) -> String {
        format!(
            r##"{{"tag_name":"{tag}","published_at":"2026-12-01T10:00:00Z","body":"# Notes","assets":[
            {{"name":"eros-update.json","browser_download_url":"{base}/a/eros-update.json","size":10}},
            {{"name":"eros-update.json.minisig","browser_download_url":"{base}/a/eros-update.json.minisig","size":10}}]}}"##
        )
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rosie-sys-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn v(s: &str) -> semver::Version {
        semver::Version::parse(s).unwrap()
    }

    fn sha(b: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn check_available_and_up_to_date() {
        let s = Server::new();
        s.put(LATEST, release_json(&s.base, "v1.2.0").as_bytes());
        match check(&s.base, Some(&v("1.1.0"))).unwrap() {
            CheckOutcome::Available(r) => {
                assert_eq!(r.version, v("1.2.0"));
                assert_eq!(r.tag, "v1.2.0");
                assert_eq!(r.date, "2026-12-01T10:00:00Z");
                assert_eq!(r.notes_md, "# Notes");
                assert_eq!(r.assets.len(), 2);
                assert_eq!(r.assets[0].size, 10);
            }
            o => panic!("{o:?}"),
        }
        assert_eq!(check(&s.base, Some(&v("1.2.0"))).unwrap(), CheckOutcome::UpToDate);
        assert!(matches!(check(&s.base, None).unwrap(), CheckOutcome::Available(_)));
    }

    #[test]
    fn check_errors() {
        // Offline: nothing listens on the port.
        let port = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        assert!(matches!(check(&format!("http://127.0.0.1:{port}"), None), Err(SystemError::Offline)));
        let s = Server::new();
        s.put_status(LATEST, 403, &[("X-RateLimit-Remaining", "0"), ("X-RateLimit-Reset", "1800000000")]);
        match check(&s.base, None) {
            Err(SystemError::RateLimited { reset_unix, .. }) => assert_eq!(reset_unix, Some(1800000000)),
            o => panic!("{o:?}"),
        }
        s.put_status(LATEST, 403, &[]);
        assert!(matches!(check(&s.base, None), Err(SystemError::Http(_))));
        s.put_status(LATEST, 429, &[("Retry-After", "60")]);
        assert!(matches!(check(&s.base, None), Err(SystemError::RateLimited { retry_after_secs: Some(60), .. })));
        s.put_status(LATEST, 404, &[]);
        assert!(matches!(check(&s.base, None), Err(SystemError::NoReleases)));
        s.put_status(LATEST, 500, &[]);
        assert!(matches!(check(&s.base, None), Err(SystemError::Http(_))));
    }

    #[test]
    fn version_files() {
        let d = tmp("ver");
        fs::create_dir_all(d.join("etc")).unwrap();
        assert_eq!(running_version(&d), None);
        fs::write(d.join("etc/os-release"), "NAME=eros\nVERSION_ID=\"0.3.1\"\n").unwrap();
        assert_eq!(running_version(&d), Some(v("0.3.1")));
        fs::write(d.join("etc/eros-release"), "v1.4.2\n").unwrap();
        assert_eq!(running_version(&d), Some(v("1.4.2")));
        fs::write(d.join("etc/eros-release"), "NAME=eros\nVERSION=2.0.0\n").unwrap();
        assert_eq!(running_version(&d), Some(v("2.0.0")));
        fs::write(d.join("etc/eros-release"), "garbage\n").unwrap();
        assert_eq!(running_version(&d), Some(v("0.3.1")));
    }

    #[test]
    fn auto_check() {
        assert!(should_auto_check(0, 100, true, true));
        assert!(!should_auto_check(0, 100, false, true));
        assert!(!should_auto_check(0, 100, true, false));
        assert!(!should_auto_check(1000, 1000 + DAY - 1, true, true));
        assert!(should_auto_check(1000, 1000 + DAY, true, true));
    }

    fn manifest_json(base: &str, version: &str, img: &[u8], min: &str) -> String {
        format!(
            r#"{{"format":1,"version":"{version}","notes_md":"n","future":1,"min_rosie":"{min}",
            "system":{{"url":"{base}/a/img.gz","size":{},"sha256":"{}","sha256_uncompressed":"00"}},
            "boot":{{"url":"{base}/a/boot.pkg","size":4,"sha256":"{}","changed":true}}}}"#,
            img.len(),
            sha(img),
            sha(b"boot")
        )
    }

    fn rel(s: &Server) -> SystemRelease {
        match { s.put(LATEST, release_json(&s.base, "v1.2.0").as_bytes()); check(&s.base, None).unwrap() } {
            CheckOutcome::Available(r) => r,
            _ => unreachable!(),
        }
    }

    fn publish(s: &Server, dir: &Path, text: &str, sign_with: &Path) {
        let mp = dir.join("m.json");
        fs::write(&mp, text).unwrap();
        let sp = crate::keys::sign_file(sign_with, &mp).unwrap();
        s.put("/a/eros-update.json", text.as_bytes());
        s.put("/a/eros-update.json.minisig", &fs::read(sp).unwrap());
    }

    #[test]
    fn manifest_verification() {
        let s = Server::new();
        let d = tmp("man");
        let (pk, sk) = crate::keys::keygen(&d.join("k")).unwrap();
        let (_, sk2) = crate::keys::keygen(&d.join("k2")).unwrap();
        let pkt = fs::read_to_string(pk).unwrap();
        let r = rel(&s);
        let img = vec![7u8; 100];
        publish(&s, &d, &manifest_json(&s.base, "1.2.0", &img, "0.1.0"), &sk);
        let f = fetch_manifest(&r, &d.join("st"), "0.2.0", &pkt).unwrap();
        assert_eq!(f.manifest.system.size, 100);
        assert!(f.manifest.boot.unwrap().changed);
        // Bad signature (signed by another key).
        publish(&s, &d, &manifest_json(&s.base, "1.2.0", &img, "0.1.0"), &sk2);
        assert!(matches!(fetch_manifest(&r, &d.join("st"), "0.2.0", &pkt), Err(SystemError::Signature(_))));
        // Version vs tag.
        publish(&s, &d, &manifest_json(&s.base, "1.3.0", &img, "0.1.0"), &sk);
        assert!(matches!(fetch_manifest(&r, &d.join("st"), "0.2.0", &pkt), Err(SystemError::Manifest(_))));
        // min_rosie.
        publish(&s, &d, &manifest_json(&s.base, "1.2.0", &img, "9.0.0"), &sk);
        assert!(matches!(fetch_manifest(&r, &d.join("st"), "0.2.0", &pkt), Err(SystemError::MinRosie { .. })));
        // Format.
        assert!(parse_manifest(br#"{"format":2,"version":"1.0.0","system":{"url":"u","size":1,"sha256":"x"}}"#).is_err());
    }

    fn manifest_for(base: &str, img: &[u8]) -> UpdateManifest {
        parse_manifest(manifest_json(base, "1.2.0", img, "0.1.0").as_bytes()).unwrap()
    }

    #[test]
    fn download_resume_and_hash() {
        let s = Server::new();
        let d = tmp("dl");
        let img: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        s.put("/a/img.gz", &img);
        s.put("/a/boot.pkg", b"boot");
        let m = manifest_for(&s.base, &img);
        let cancel = AtomicBool::new(false);
        let plenty = |_: &Path| Ok(u64::MAX / 2);
        // Cancel after the first chunk.
        let r = download_image_with(&m, true, &d, &mut |done, _| { if done > 0 { cancel.store(true, Ordering::Relaxed) } }, &cancel, &plenty);
        assert!(matches!(r, Err(SystemError::Cancelled)));
        let part = d.join("eros-system-v1.2.0.img.gz.part");
        let n = fs::metadata(&part).unwrap().len();
        assert!(n > 0 && n < img.len() as u64);
        cancel.store(false, Ordering::Relaxed);
        let mut last = (0, 0);
        let out = download_image_with(&m, true, &d, &mut |a, b| last = (a, b), &cancel, &plenty).unwrap();
        assert_eq!(fs::read(&out.image).unwrap(), img);
        assert_eq!(fs::read(out.boot.unwrap()).unwrap(), b"boot");
        assert_eq!(last, (img.len() as u64 + 4, img.len() as u64 + 4));
        assert!(!part.exists());
        assert!(s.log.lock().unwrap().iter().any(|l| l == &format!("/a/img.gz|bytes={n}-")));
    }

    #[test]
    fn download_follows_want_boot_not_changed() {
        let s = Server::new();
        let img = vec![5u8; 3000];
        s.put("/a/img.gz", &img);
        s.put("/a/boot.pkg", b"boot");
        let c = AtomicBool::new(false);
        let plenty = |_: &Path| Ok(u64::MAX / 2);
        // changed=true but the device does not want it: not even requested.
        let m = manifest_for(&s.base, &img);
        assert!(m.boot.as_ref().unwrap().changed);
        let d = tmp("wb0");
        let out = download_image_with(&m, false, &d, &mut |_, _| {}, &c, &plenty).unwrap();
        assert!(out.boot.is_none());
        assert!(!s.log.lock().unwrap().iter().any(|l| l.starts_with("/a/boot.pkg")));
        // changed=false but the device wants it: downloaded, total includes it.
        let mut m = manifest_for(&s.base, &img);
        m.boot.as_mut().unwrap().changed = false;
        let d = tmp("wb1");
        let mut last = (0, 0);
        let out = download_image_with(&m, true, &d, &mut |a, b| last = (a, b), &c, &plenty).unwrap();
        assert_eq!(fs::read(out.boot.unwrap()).unwrap(), b"boot");
        assert_eq!(last, (3004, 3004));
        // wanted but absent from the manifest
        m.boot = None;
        assert!(matches!(download_image_with(&m, true, &tmp("wb2"), &mut |_, _| {}, &c, &plenty), Err(SystemError::Manifest(_))));
    }

    #[test]
    fn manifest_boot_new_fields_are_optional() {
        let m = parse_manifest(br#"{"format":1,"version":"1.0.0","system":{"url":"u","size":1,"sha256":"x"},"boot":{"url":"b","size":1,"sha256":"y","sha256_slot":"ab","layout":1}}"#).unwrap();
        let b = m.boot.unwrap();
        assert_eq!((b.sha256_slot.as_str(), b.layout, b.changed), ("ab", Some(1), false));
        let m = parse_manifest(br#"{"format":1,"version":"1.0.0","system":{"url":"u","size":1,"sha256":"x"},"boot":{"url":"b","size":1,"sha256":"y"}}"#).unwrap();
        assert_eq!(m.boot.unwrap().layout, None);
    }

    #[test]
    fn download_server_ignores_range() {
        let s = Server::new();
        let d = tmp("dl200");
        let img = vec![9u8; 5000];
        s.routes.lock().unwrap().insert("/a/img.gz".into(), (200, vec![("X-NoRange".into(), "1".into())], img.clone()));
        fs::write(d.join("eros-system-v1.2.0.img.gz.part"), &img[..100]).unwrap();
        let mut m = manifest_for(&s.base, &img);
        m.boot = None;
        let c = AtomicBool::new(false);
        // Server replies 200 (full body) to the Range request: restart from zero.
        let out = download_image_with(&m, false, &d, &mut |_, _| {}, &c, &|_| Ok(u64::MAX / 2)).unwrap();
        assert_eq!(fs::read(out.image).unwrap(), img);
        assert!(s.log.lock().unwrap().iter().any(|l| l == "/a/img.gz|bytes=100-"));
    }
    #[test]
    fn download_hash_mismatch_and_no_space() {
        let s = Server::new();
        let d = tmp("dlbad");
        let img = vec![1u8; 2000];
        s.put("/a/img.gz", &vec![2u8; 2000]);
        let mut m = manifest_for(&s.base, &img);
        m.boot = None;
        let c = AtomicBool::new(false);
        assert!(matches!(
            download_image_with(&m, false, &d, &mut |_, _| {}, &c, &|_| Ok(u64::MAX / 2)),
            Err(SystemError::HashMismatch(_))
        ));
        assert!(!d.join("eros-system-v1.2.0.img.gz").exists());
        match download_image_with(&m, false, &d, &mut |_, _| {}, &c, &|_| Ok(1000)) {
            Err(SystemError::NoSpace { need, have }) => assert_eq!((need, have), (2000 + SPACE_MARGIN, 1000)),
            o => panic!("{o:?}"),
        }
        assert!(free_space(&d).unwrap() > 0);
    }

    /// Tests that write a fake binary and then run one hold this: a fork in another test thread while
    /// a script's write fd is open makes its exec fail with ETXTBSY ("Text file busy").
    static FORK_LOCK: Mutex<()> = Mutex::new(());
    fn fork_lock() -> std::sync::MutexGuard<'static, ()> {
        FORK_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    fn ev_install(bin: &Path, boot: Option<&Path>) -> (Result<()>, Vec<InstallEvent>) {
        let mut ev = vec![];
        let r = install(bin, Path::new("m"), Path::new("s"), Path::new("i"), boot, &mut |e| ev.push(e));
        (r, ev)
    }

    fn progress_of(ev: &[InstallEvent]) -> Vec<u8> {
        ev.iter().filter_map(|e| if let InstallEvent::Progress(n) = e { Some(*n) } else { None }).collect()
    }

    #[test]
    fn install_progress_and_failure() {
        let _serial = fork_lock();
        let d = tmp("inst");
        let ok = script(&d, "ok", "echo progress 0; echo hello; echo progress 50; echo progress 100; test \"$1\" = install");
        let (r, ev) = ev_install(&ok, None);
        r.unwrap();
        assert_eq!(progress_of(&ev), vec![0, 50, 100]);
        // with a boot package the arguments end in `--boot PKG`; without, there is no --boot
        let argv = script(&d, "argv", "echo progress 1; test \"$5 $6\" = \"--boot b.pkg\"");
        ev_install(&argv, Some(Path::new("b.pkg"))).0.unwrap();
        assert!(ev_install(&argv, None).0.is_err());
        let noboot = script(&d, "noboot", "test $# -eq 4");
        ev_install(&noboot, None).0.unwrap();
        assert!(ev_install(&noboot, Some(Path::new("b.pkg"))).0.is_err());
        let bad = script(&d, "bad", "echo progress 10; echo 'slot busy' >&2; exit 3");
        match ev_install(&bad, None).0 {
            Err(SystemError::Install(m)) => assert!(m.contains("exit 3") && m.contains("slot busy"), "{m}"),
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn install_reports_stages_and_keeps_progress_monotonic() {
        let _serial = fork_lock();
        let d = tmp("stg");
        let s = script(
            &d,
            "stg",
            "echo stage start; echo 'info slot B'; echo stage write; echo progress 30; echo progress 20; echo stage boot-write; echo progress 90; echo stage; echo done reboot-required",
        );
        let (r, ev) = ev_install(&s, None);
        r.unwrap();
        assert_eq!(
            ev,
            vec![
                InstallEvent::Stage("start".into()),
                InstallEvent::Stage("write".into()),
                InstallEvent::Progress(30),
                InstallEvent::Progress(30),
                InstallEvent::Stage("boot-write".into()),
                InstallEvent::Progress(90),
            ]
        );
        // other lines are kept for the error text
        let bad = script(&d, "bad2", "echo stage write; echo 'error no room'; exit 1");
        match ev_install(&bad, None).0 {
            Err(SystemError::Install(m)) => assert!(m.contains("error no room"), "{m}"),
            o => panic!("{o:?}"),
        }
    }

    fn status(d: &Path, name: &str, body: &str) -> Result<Option<BootPlan>> {
        let bin = script(d, name, body);
        boot_status(&bin, Path::new("m"), Path::new("s"))
    }

    #[test]
    fn boot_status_parsing() {
        let _serial = fork_lock();
        let d = tmp("bs");
        // arguments are `boot-status MANIFEST SIG`
        let p = status(&d, "a", "test \"$1 $2 $3\" = \"boot-status m s\" || exit 9; echo stage verify-signature; echo boot_needed yes; echo info x; echo boot_migration no; echo boot_reason kernel 6.1 to 6.2").unwrap();
        assert_eq!(p, Some(BootPlan { needed: true, migration: false, reason: "kernel 6.1 to 6.2".into() }));
        let p = status(&d, "b", "echo boot_reason first A/B; echo boot_migration yes; echo boot_needed yes").unwrap().unwrap();
        assert!(p.needed && p.migration && p.reason == "first A/B");
        let p = status(&d, "c", "echo boot_needed no; echo boot_migration no; echo boot_reason up to date").unwrap().unwrap();
        assert!(!p.needed && !p.migration);
        // a migration that is not needed is not a migration
        assert!(!status(&d, "c2", "echo boot_needed no; echo boot_migration yes").unwrap().unwrap().migration);
        // older eros-update: usage error
        assert_eq!(status(&d, "old", "echo 'usage: eros-update ...' >&2; exit 2").unwrap(), None);
        // cannot be installed here
        match status(&d, "err", "echo stage verify-signature; echo 'error needs boot layout 2'; exit 1") {
            Err(SystemError::Unsupported(m)) => assert_eq!(m, "needs boot layout 2"),
            o => panic!("{o:?}"),
        }
        // exit 1 without an error line, other failures, success without an answer
        assert!(matches!(status(&d, "e1", "echo oops >&2; exit 1"), Err(SystemError::Install(m)) if m.contains("oops")));
        assert!(matches!(status(&d, "e3", "exit 3"), Err(SystemError::Install(m)) if m.contains("exit 3")));
        assert!(matches!(status(&d, "e0", "echo info hi"), Err(SystemError::Install(_))));
        // missing binary
        assert!(matches!(boot_status(&d.join("nope"), Path::new("m"), Path::new("s")), Err(SystemError::Io(_))));
    }

    #[test]
    fn bootctl() {
        let _serial = fork_lock();
        let show = "valid=1\ncopy=0\nseq=4\nactive=B\nstate=trial\ntries=1\nmax_tries=3\nflags=0\nrecovery_pending=0\nrollback=0\n";
        let b = parse_boot_state(show);
        assert!(b.in_trial());
        assert_eq!((b.active, b.tries, b.max_tries), (Some('B'), 1, 3));
        assert!(!parse_boot_state("valid=0\n").in_trial());
        let d = tmp("bc");
        let trial = script(&d, "trial", &format!("if [ \"$1\" = show ]; then printf '{}'; else echo \"$@\" > {}/called; fi", show.replace('\n', "\\n"), d.display()));
        assert!(confirm_boot_good(&trial).unwrap());
        assert_eq!(fs::read_to_string(d.join("called")).unwrap().trim(), "good");
        let good = script(&d, "good", "if [ \"$1\" = show ]; then printf 'valid=1\\nstate=good\\n'; else exit 9; fi");
        assert!(!confirm_boot_good(&good).unwrap());
        // system good, boot package on trial (boot-only update): good is called too
        let bt = script(&d, "bt", &format!("case \"$1\" in show) printf 'valid=1\\nstate=good\\n';; boot-show) printf 'boot_valid=1\\nboot_state=trial\\n';; *) echo \"$@\" > {}/called2;; esac", d.display()));
        assert!(confirm_boot_good(&bt).unwrap());
        assert_eq!(fs::read_to_string(d.join("called2")).unwrap().trim(), "good");
        reboot(&trial).unwrap();
        assert_eq!(fs::read_to_string(d.join("called")).unwrap().trim(), "reboot normal");
    }
}
