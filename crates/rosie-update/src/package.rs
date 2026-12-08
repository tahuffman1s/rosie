use crate::{Error, Result};
use flate2::{write::GzEncoder, Compression};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    /// Relative path with `/` separators.
    pub path: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub target: String,
    pub files: Vec<FileEntry>,
    /// Oldest installed version this package may be applied over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_previous: Option<String>,
}

pub(crate) fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn collect(base: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<std::io::Result<_>>()?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let ft = e.file_type()?;
        if ft.is_dir() {
            collect(base, &e.path(), out)?;
        } else if ft.is_file() {
            out.push(e.path().strip_prefix(base).unwrap().to_path_buf());
        } else {
            return Err(Error::Package(format!("unsupported file {:?}", e.path())));
        }
    }
    Ok(())
}

/// Build the package `out` from the files in `dir` (which must contain
/// `rosie`), writing `manifest.json` first in the archive.
pub fn pack(dir: &Path, version: &str, target: &str, out: &Path) -> Result<Manifest> {
    semver::Version::parse(version).map_err(|e| Error::Package(format!("version: {e}")))?;
    let mut rel = Vec::new();
    collect(dir, dir, &mut rel)?;
    let mut files = Vec::new();
    for r in &rel {
        let path = r
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        if path == "manifest.json" {
            return Err(Error::Package("manifest.json is generated".into()));
        }
        files.push(FileEntry {
            sha256: sha256_hex(&fs::read(dir.join(r))?),
            path,
        });
    }
    if !files.iter().any(|f| f.path == "rosie") {
        return Err(Error::Package("no `rosie` binary in input dir".into()));
    }
    let manifest = Manifest {
        name: "rosie".into(),
        version: version.into(),
        target: target.into(),
        files,
        min_previous: None,
    };
    let mut tar = tar::Builder::new(GzEncoder::new(File::create(out)?, Compression::best()));
    let mjson = serde_json::to_vec_pretty(&manifest)?;
    append(&mut tar, "manifest.json", &mjson, false)?;
    for f in &manifest.files {
        let mut data = Vec::new();
        let p = dir.join(&f.path);
        File::open(&p)?.read_to_end(&mut data)?;
        append(&mut tar, &f.path, &data, is_exec(&p))?;
    }
    let gz = tar.into_inner()?;
    gz.finish()?.sync_all()?;
    Ok(manifest)
}

#[cfg(unix)]
fn is_exec(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(p).map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}
#[cfg(not(unix))]
fn is_exec(_: &Path) -> bool {
    false
}

fn append<W: std::io::Write>(t: &mut tar::Builder<W>, path: &str, data: &[u8], exec: bool) -> Result<()> {
    let mut h = tar::Header::new_gnu();
    h.set_size(data.len() as u64);
    h.set_mode(if exec { 0o755 } else { 0o644 });
    h.set_mtime(0);
    h.set_uid(0);
    h.set_gid(0);
    t.append_data(&mut h, path, data)?;
    Ok(())
}
