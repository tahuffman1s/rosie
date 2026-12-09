//! The store side: the signed index, installing, removing and updating apps, and
//! packing. Used by Rosie and by the rosie-apps repository. Format: `docs/apps.md`.

use crate::manifest::{min_rosie_ok, safe_relative, valid_id, Manifest};
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

#[derive(Debug)]
pub struct Error(pub String);
pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error(format!("io: {e}"))
    }
}
impl From<crate::manifest::ManifestError> for Error {
    fn from(e: crate::manifest::ManifestError) -> Self {
        Error(e.to_string())
    }
}

fn bad<T>(s: impl Into<String>) -> Result<T> {
    Err(Error(s.into()))
}

/// Largest package or unpacked app Rosie accepts.
pub const MAX_PACKAGE: u64 = 64 << 20;
pub const INDEX_FORMAT: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Index {
    pub format: u32,
    /// RFC 3339.
    pub generated: String,
    pub apps: Vec<IndexEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    #[serde(default = "zero")]
    pub min_rosie: String,
    #[serde(default)]
    pub permissions: Vec<String>,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    /// Base64 PNG, optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_png: Option<String>,
    /// Base64 of the SVG bytes, optional (contract with the rosie-apps xtask).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_svg: Option<String>,
}

fn zero() -> String {
    "0.0.0".into()
}

impl IndexEntry {
    /// `min_rosie` <= the running Rosie.
    pub fn compatible_with(&self, rosie_version: &str) -> bool {
        min_rosie_ok(&self.min_rosie, rosie_version)
    }

    pub fn icon_bytes(&self) -> Option<Vec<u8>> {
        base64::engine::general_purpose::STANDARD.decode(self.icon_png.as_ref()?).ok()
    }

    pub fn icon_svg_bytes(&self) -> Option<Vec<u8>> {
        base64::engine::general_purpose::STANDARD.decode(self.icon_svg.as_ref()?).ok()
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

/// Check `sig` (the `.minisig` text) over `json` against `pubkey` (the bare base64 key
/// or a `.pub` file's contents), then parse.
pub fn verify_index(json: &[u8], sig: &str, pubkey: &str) -> Result<Index> {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "rosie-index-{}-{}",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir)?;
    let (jp, sp) = (dir.join("index.json"), dir.join("index.json.minisig"));
    let r = fs::write(&jp, json)
        .and_then(|_| fs::write(&sp, sig))
        .map_err(Error::from)
        .and_then(|_| rosie_update::verify_file(&jp, &sp, pubkey).map_err(|e| Error(e.to_string())));
    let _ = fs::remove_dir_all(&dir);
    r?;
    let idx: Index = serde_json::from_slice(json).map_err(|e| Error(format!("index.json: {e}")))?;
    if idx.format != INDEX_FORMAT {
        return bad(format!("index format {} not supported", idx.format));
    }
    Ok(idx)
}

/// Install `package` (a `.tar.gz`) for `entry` under `apps_root/<id>`. Checks size and
/// sha256 against the (signed) entry, extracts to `apps_root/.<id>.tmp`, validates the
/// manifest, then renames over the old version.
pub fn install(entry: &IndexEntry, package: &[u8], apps_root: &Path, data_root: &Path, rosie_version: &str) -> Result<Manifest> {
    if !valid_id(&entry.id) {
        return bad(format!("invalid id {:?}", entry.id));
    }
    if !min_rosie_ok(&entry.min_rosie, rosie_version) {
        return bad(format!("{} needs Rosie {}", entry.id, entry.min_rosie));
    }
    if package.len() as u64 != entry.size || package.len() as u64 > MAX_PACKAGE {
        return bad("package size does not match the index");
    }
    if !sha256_hex(package).eq_ignore_ascii_case(&entry.sha256) {
        return bad("package sha256 does not match the index");
    }
    fs::create_dir_all(apps_root)?;
    let tmp = apps_root.join(format!(".{}.tmp", entry.id));
    let old = apps_root.join(format!(".{}.old", entry.id));
    let dest = apps_root.join(&entry.id);
    let _ = fs::remove_dir_all(&tmp);
    let staged = extract(package, &tmp).and_then(|_| check_staged(&tmp, entry));
    let m = match staged {
        Ok(m) => m,
        Err(e) => {
            let _ = fs::remove_dir_all(&tmp);
            return Err(e);
        }
    };
    let _ = fs::remove_dir_all(&old);
    let had_old = dest.exists();
    if had_old {
        fs::rename(&dest, &old).inspect_err(|_| {
            let _ = fs::remove_dir_all(&tmp);
        })?;
    }
    if let Err(e) = fs::rename(&tmp, &dest) {
        if had_old {
            let _ = fs::rename(&old, &dest);
        }
        let _ = fs::remove_dir_all(&tmp);
        return Err(e.into());
    }
    let _ = fs::remove_dir_all(&old);
    let _ = fs::create_dir_all(data_root.join(&entry.id));
    Ok(m)
}

fn check_staged(dir: &Path, entry: &IndexEntry) -> Result<Manifest> {
    let m = Manifest::load(dir)?;
    if m.id != entry.id {
        return bad(format!("package id {:?} is not the index id {:?}", m.id, entry.id));
    }
    if m.version != entry.version {
        return bad(format!("package version {} is not the index version {}", m.version, entry.version));
    }
    let exec = m.exec_path(dir);
    if !exec.is_file() {
        return bad(format!("exec {:?} is missing", m.exec));
    }
    set_mode(&exec, 0o755)?;
    Ok(m)
}

#[cfg(unix)]
fn set_mode(p: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(p, fs::Permissions::from_mode(mode))
}
#[cfg(not(unix))]
fn set_mode(_: &Path, _: u32) -> io::Result<()> {
    Ok(())
}

/// Unpack a `.tar.gz` into `dest`: regular files and folders only, every path inside.
fn extract(package: &[u8], dest: &Path) -> Result<()> {
    fs::create_dir_all(dest)?;
    let gz = flate2::read::GzDecoder::new(package);
    let mut ar = tar::Archive::new(gz);
    let mut total: u64 = 0;
    for e in ar.entries().map_err(|e| Error(format!("package: {e}")))? {
        let mut e = e.map_err(|e| Error(format!("package: {e}")))?;
        let kind = e.header().entry_type();
        let raw = e.path_bytes().into_owned();
        let name = String::from_utf8(raw).map_err(|_| Error("package: non-UTF-8 path".into()))?;
        if !(kind.is_file() || kind.is_dir()) {
            return bad(format!("package: {name:?} is not a regular file"));
        }
        let rel: PathBuf = {
            let p = Path::new(&name);
            if p.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir)) {
                return bad(format!("package: path {name:?} escapes the app folder"));
            }
            p.components().filter(|c| matches!(c, Component::Normal(_))).collect()
        };
        if rel.as_os_str().is_empty() {
            continue;
        }
        let target = dest.join(&rel);
        if kind.is_dir() {
            fs::create_dir_all(&target)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = fs::File::create(&target)?;
        let mut limited = (&mut e).take(MAX_PACKAGE.saturating_sub(total) + 1);
        let n = io::copy(&mut limited, &mut out)?;
        total += n;
        if total > MAX_PACKAGE {
            return bad("package: unpacked size too large");
        }
    }
    Ok(())
}

/// Delete the app and its data.
pub fn remove(id: &str, apps_root: &Path, data_root: &Path) -> Result<()> {
    if !valid_id(id) {
        return bad(format!("invalid id {id:?}"));
    }
    for p in [apps_root.join(id), data_root.join(id)] {
        match fs::remove_dir_all(&p) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// Installed apps, by name, skipping dot-folders and folders without a valid manifest.
pub fn installed(apps_root: &Path) -> Vec<(Manifest, PathBuf)> {
    let Ok(rd) = fs::read_dir(apps_root) else {
        return Vec::new();
    };
    let mut v: Vec<(Manifest, PathBuf)> = rd
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let m = Manifest::load(&e.path()).ok()?;
            (e.file_name().to_string_lossy() == m.id).then_some((m, e.path()))
        })
        .collect();
    v.sort_by(|a, b| a.0.name.to_lowercase().cmp(&b.0.name.to_lowercase()).then(a.0.id.cmp(&b.0.id)));
    v
}

/// Index entries newer than the installed version and usable with this Rosie.
pub fn updates<'a>(index: &'a Index, installed: &[(Manifest, PathBuf)], rosie_version: &str) -> Vec<&'a IndexEntry> {
    index
        .apps
        .iter()
        .filter(|e| {
            let Some(have) = installed.iter().find(|(m, _)| m.id == e.id).and_then(|(m, _)| m.version()) else {
                return false;
            };
            semver::Version::parse(&e.version).is_ok_and(|v| v > have) && min_rosie_ok(&e.min_rosie, rosie_version)
        })
        .collect()
}

/// Build the package `out` (`.tar.gz`, files at the top level) from the app folder
/// `dir`; returns its sha256 (hex) and size.
pub fn pack(dir: &Path, out: &Path) -> Result<(String, u64)> {
    let m = Manifest::load(dir)?;
    if !m.exec_path(dir).is_file() {
        return bad(format!("exec {:?} is missing", m.exec));
    }
    if let Some(i) = &m.icon {
        if !safe_relative(i) || !dir.join(i).is_file() {
            return bad(format!("icon {i:?} is missing"));
        }
        let ext = Path::new(i).extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase());
        if !matches!(ext.as_deref(), Some("png" | "svg")) {
            return bad(format!("icon {i:?} must be a .png or .svg file"));
        }
    }
    let mut files = Vec::new();
    collect(dir, dir, &mut files)?;
    files.sort();
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut b = tar::Builder::new(gz);
    for rel in files {
        let data = fs::read(dir.join(&rel))?;
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(if rel == Path::new(&m.exec) || rel == Path::new(m.exec.trim_start_matches("./")) { 0o755 } else { 0o644 });
        h.set_mtime(0);
        h.set_cksum();
        b.append_data(&mut h, &rel, &data[..])?;
    }
    let bytes = b.into_inner()?.finish()?;
    fs::write(out, &bytes)?;
    Ok((sha256_hex(&bytes), bytes.len() as u64))
}

fn collect(base: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for e in fs::read_dir(dir)? {
        let e = e?;
        let t = e.file_type()?;
        if t.is_dir() {
            collect(base, &e.path(), out)?;
        } else if t.is_file() {
            out.push(e.path().strip_prefix(base).unwrap().to_path_buf());
        } else {
            return bad(format!("{:?} is not a regular file", e.path()));
        }
    }
    Ok(())
}
