//! `app.toml`: what an app says about itself.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Component, Path, PathBuf};

/// What an app may use. Declared and shown at install; advisory for now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Permission {
    Wifi,
    Light,
    Power,
    BooksRead,
    BooksWrite,
    Network,
    /// Play sound (where the device has it).
    Audio,
    /// A permission this version of Rosie does not know.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ManifestError(pub String);

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "app.toml: {}", self.0)
    }
}
impl std::error::Error for ManifestError {}

fn err<T>(s: impl Into<String>) -> Result<T, ManifestError> {
    Err(ManifestError(s.into()))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub exec: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default = "zero_version")]
    pub min_rosie: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub permissions: Vec<Permission>,
    /// What the app can be the default for (Settings, Default apps): `reader`, `browser`,
    /// `email`, `music`. Names this Rosie does not know are kept and ignored.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<String>,
}

fn zero_version() -> String {
    "0.0.0".into()
}

/// `[a-z0-9._-]`, 3..=64 characters, not starting with a dot.
pub fn valid_id(id: &str) -> bool {
    (3..=64).contains(&id.len())
        && !id.starts_with('.')
        && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-'))
}

/// A relative path that stays inside its folder.
pub fn safe_relative(p: &str) -> bool {
    !p.is_empty()
        && !p.contains('\0')
        && !p.contains('\\')
        && Path::new(p).components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        && Path::new(p).components().any(|c| matches!(c, Component::Normal(_)))
}

impl Manifest {
    /// Parse and validate.
    pub fn parse(s: &str) -> Result<Manifest, ManifestError> {
        let m: Manifest = toml::from_str(s).map_err(|e| ManifestError(e.to_string()))?;
        m.validate()?;
        Ok(m)
    }

    /// Read `<dir>/app.toml`.
    pub fn load(dir: &Path) -> Result<Manifest, ManifestError> {
        let s = std::fs::read_to_string(dir.join("app.toml")).map_err(|e| ManifestError(format!("{}: {e}", dir.join("app.toml").display())))?;
        Manifest::parse(&s)
    }

    pub fn validate(&self) -> Result<(), ManifestError> {
        if !valid_id(&self.id) {
            return err(format!("id {:?} must be 3..64 characters of [a-z0-9._-], not starting with '.'", self.id));
        }
        if self.name.trim().is_empty() {
            return err("name is empty");
        }
        if semver::Version::parse(&self.version).is_err() {
            return err(format!("version {:?} is not semver", self.version));
        }
        if semver::Version::parse(&self.min_rosie).is_err() {
            return err(format!("min_rosie {:?} is not semver", self.min_rosie));
        }
        if !safe_relative(&self.exec) {
            return err(format!("exec {:?} must be a relative path without '..'", self.exec));
        }
        if let Some(i) = &self.icon {
            if !safe_relative(i) {
                return err(format!("icon {:?} must be a relative path without '..'", i));
            }
            let ext = Path::new(i).extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase());
            if !matches!(ext.as_deref(), Some("png" | "svg")) {
                return err(format!("icon {:?} must be a .png or .svg file", i));
            }
        }
        Ok(())
    }

    pub fn exec_path(&self, dir: &Path) -> PathBuf {
        dir.join(&self.exec)
    }

    pub fn icon_path(&self, dir: &Path) -> Option<PathBuf> {
        self.icon.as_ref().map(|i| dir.join(i))
    }

    pub fn version(&self) -> Option<semver::Version> {
        semver::Version::parse(&self.version).ok()
    }

    /// `min_rosie <= rosie_version`, comparing major.minor.patch (a pre-release of
    /// the needed version counts as that version).
    pub fn compatible_with(&self, rosie_version: &str) -> bool {
        min_rosie_ok(&self.min_rosie, rosie_version)
    }
}

pub(crate) fn min_rosie_ok(min: &str, running: &str) -> bool {
    match (semver::Version::parse(min), semver::Version::parse(running)) {
        (Ok(a), Ok(b)) => (a.major, a.minor, a.patch) <= (b.major, b.minor, b.patch),
        _ => false,
    }
}
