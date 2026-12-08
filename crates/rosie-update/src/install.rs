use crate::package::{hex, Manifest};
use crate::state::{sync_dir, State};
use crate::{verify_file, Error, Result};
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

const MAX_TOTAL: u64 = 1024 * 1024 * 1024;

fn bad(msg: impl Into<String>) -> Error {
    Error::Package(msg.into())
}

fn safe_rel(p: &Path) -> Result<PathBuf> {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(s) => out.push(s),
            Component::CurDir => {}
            _ => return Err(bad(format!("unsafe path in archive: {}", p.display()))),
        }
    }
    if out.as_os_str().is_empty() {
        return Err(bad("empty path in archive"));
    }
    Ok(out)
}

fn fsync_tree(dir: &Path) -> Result<()> {
    for e in fs::read_dir(dir)? {
        let e = e?;
        if e.file_type()?.is_dir() {
            fsync_tree(&e.path())?;
        } else {
            File::open(e.path())?.sync_all()?;
        }
    }
    sync_dir(dir);
    Ok(())
}

/// Verify `package` against `sig` and `public_key`, then extract it into
/// `<root>/versions/<version>` (via `<version>.tmp`), and prune old versions.
/// Does not change `state.json`; call `Updater::stage` afterwards.
pub fn install(root: &Path, package: &Path, sig: &Path, public_key: &str, target: &str) -> Result<Manifest> {
    verify_file(package, sig, public_key)?;
    let versions = root.join("versions");
    fs::create_dir_all(&versions)?;

    // Read the manifest (the first archive entry) to learn the version.
    let mut ar = tar::Archive::new(GzDecoder::new(File::open(package)?));
    let mut manifest: Option<Manifest> = None;
    if let Some(entry) = ar.entries()?.next() {
        let mut entry = entry?;
        if safe_rel(&entry.path()?)? == Path::new("manifest.json") {
            let mut b = Vec::new();
            (&mut entry).take(1 << 20).read_to_end(&mut b)?;
            manifest = Some(serde_json::from_slice(&b)?);
        }
    }
    let m = manifest.ok_or_else(|| bad("manifest.json must be the first entry"))?;
    if m.name != "rosie" {
        return Err(bad(format!("unexpected package name {}", m.name)));
    }
    if m.target != target {
        return Err(bad(format!("package target {} != {target}", m.target)));
    }
    let ver = semver::Version::parse(&m.version).map_err(|e| bad(format!("version: {e}")))?;
    let version = ver.to_string();
    let st = State::load(root)?;
    // Never overwrite the directory of a version the launcher may be running.
    if st.current.as_deref() == Some(version.as_str()) || st.previous.as_deref() == Some(version.as_str()) {
        return Err(bad(format!("version {version} is already installed")));
    }
    if let (Some(min), Some(cur)) = (&m.min_previous, &st.current) {
        let (min, cur) = (semver::Version::parse(min), semver::Version::parse(cur));
        if let (Ok(min), Ok(cur)) = (min, cur) {
            if cur < min {
                return Err(bad(format!("requires at least {min} installed, have {cur}")));
            }
        }
    }
    let mut expect: HashMap<String, &str> = HashMap::new();
    for f in &m.files {
        let p = safe_rel(Path::new(&f.path))?;
        expect.insert(p.to_string_lossy().into_owned(), &f.sha256);
    }
    if !expect.contains_key("rosie") {
        return Err(bad("manifest lists no `rosie` binary"));
    }

    let tmp = versions.join(format!("{version}.tmp"));
    let fin = versions.join(&version);
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp)?;
    let res = extract(package, &tmp, &mut expect);
    if let Err(e) = res {
        let _ = fs::remove_dir_all(&tmp);
        return Err(e);
    }
    fsync_tree(&tmp)?;
    if fin.exists() {
        fs::remove_dir_all(&fin)?;
    }
    fs::rename(&tmp, &fin)?;
    sync_dir(&versions);
    prune_keeping(root, &[&version])?;
    Ok(m)
}

fn extract(package: &Path, dest: &Path, expect: &mut HashMap<String, &str>) -> Result<()> {
    let mut ar = tar::Archive::new(GzDecoder::new(File::open(package)?));
    let mut total = 0u64;
    for entry in ar.entries()? {
        let mut entry = entry?;
        let ty = entry.header().entry_type();
        if ty.is_pax_global_extensions() {
            continue;
        }
        let rel = safe_rel(&entry.path()?)?;
        if ty.is_dir() {
            fs::create_dir_all(dest.join(&rel))?;
            continue;
        }
        if !ty.is_file() {
            return Err(bad(format!("non-regular entry (symlink/device/...): {}", rel.display())));
        }
        let key = rel.to_string_lossy().into_owned();
        let is_manifest = key == "manifest.json";
        let want = if is_manifest {
            None
        } else {
            Some(expect.remove(&key).ok_or_else(|| bad(format!("{key} not in manifest (or duplicated)")))?)
        };
        let exec = entry.header().mode()? & 0o111 != 0;
        let out = dest.join(&rel);
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut f = File::create(&out)?;
        let mut h = Sha256::new();
        let mut buf = [0u8; 16384];
        loop {
            let n = entry.read(&mut buf)?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > MAX_TOTAL {
                return Err(bad("archive too large"));
            }
            h.update(&buf[..n]);
            f.write_all(&buf[..n])?;
        }
        f.flush()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(fs::Permissions::from_mode(if exec { 0o755 } else { 0o644 }))?;
        }
        #[cfg(not(unix))]
        let _ = exec;
        if let Some(want) = want {
            if !hex(&h.finalize()).eq_ignore_ascii_case(want) {
                return Err(bad(format!("sha256 mismatch for {key}")));
            }
        }
    }
    if let Some(missing) = expect.keys().next() {
        return Err(bad(format!("{missing} listed in manifest but missing from archive")));
    }
    Ok(())
}

/// Delete every version directory (and stale `.tmp`) except current, previous
/// and pending.
pub fn prune(root: &Path) -> Result<()> {
    prune_keeping(root, &[])
}

fn prune_keeping(root: &Path, extra: &[&str]) -> Result<()> {
    let st = State::load(root)?;
    let mut keep: Vec<&str> = extra.to_vec();
    for v in [&st.current, &st.previous, &st.pending].into_iter().flatten() {
        keep.push(v);
    }
    let dir = root.join("versions");
    let rd = match fs::read_dir(&dir) {
        Ok(r) => r,
        Err(_) => return Ok(()),
    };
    for e in rd {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        if !keep.contains(&name.as_str()) {
            let _ = fs::remove_dir_all(e.path());
        }
    }
    Ok(())
}

/// Convenience bundle of the install root, public key and target triple.
pub struct Updater {
    pub root: PathBuf,
    pub public_key: String,
    pub target: String,
}

impl Updater {
    pub fn new(root: impl Into<PathBuf>, public_key: &str, target: &str) -> Updater {
        Updater { root: root.into(), public_key: public_key.into(), target: target.into() }
    }

    /// Is the release newer than the current version and not known bad?
    /// `running` is the version of the running binary (used when nothing is
    /// installed yet).
    pub fn is_offered(&self, release: &crate::Release, running: &str) -> Result<bool> {
        let v = release.version()?;
        let st = State::load(&self.root)?;
        let base = st.current.as_deref().unwrap_or(running);
        let base = semver::Version::parse(base).map_err(|e| bad(format!("version: {e}")))?;
        let v_s = v.to_string();
        Ok(v > base && !st.bad.contains(&v_s) && st.pending.as_deref() != Some(&v_s))
    }

    /// Verify, extract and prune. Returns the installed manifest.
    pub fn install(&self, package: &Path, sig: &Path) -> Result<Manifest> {
        install(&self.root, package, sig, &self.public_key, &self.target)
    }

    /// After `install`: make `version` the pending version with zero tries.
    pub fn stage(&self, version: &str) -> Result<()> {
        if !self.root.join("versions").join(version).join("rosie").is_file() {
            return Err(Error::State(format!("version {version} is not installed")));
        }
        let mut st = State::load(&self.root)?;
        st.pending = Some(version.into());
        st.pending_tries = 0;
        st.save(&self.root)
    }
}
