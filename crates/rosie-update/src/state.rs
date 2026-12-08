use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

/// How many launches a pending version gets to reach `mark_healthy`.
pub const MAX_TRIES: u32 = 3;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub current: Option<String>,
    pub previous: Option<String>,
    pub pending: Option<String>,
    pub pending_tries: u32,
    /// Versions that failed to become healthy; never offered again.
    pub bad: Vec<String>,
}

impl State {
    pub fn path(root: &Path) -> PathBuf {
        root.join("state.json")
    }

    /// Load the state; a missing file is the empty state.
    pub fn load(root: &Path) -> Result<State> {
        match fs::read(Self::path(root)) {
            Ok(b) => Ok(serde_json::from_slice(&b)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
            Err(e) => Err(e.into()),
        }
    }

    /// Atomic write: temp file, fsync, rename, fsync of the directory.
    pub fn save(&self, root: &Path) -> Result<()> {
        fs::create_dir_all(root)?;
        let tmp = root.join("state.json.tmp");
        let mut f = File::create(&tmp)?;
        f.write_all(&serde_json::to_vec_pretty(self)?)?;
        f.sync_all()?;
        fs::rename(&tmp, Self::path(root))?;
        sync_dir(root);
        Ok(())
    }
}

pub(crate) fn sync_dir(dir: &Path) {
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
}

pub(crate) fn binary(root: &Path, version: &str) -> PathBuf {
    root.join("versions").join(version).join("rosie")
}

/// Which binary the launcher should start now. `None`: nothing installed, run
/// the factory binary. See the crate docs for the transitions.
pub fn launch_choice(root: &Path) -> Option<PathBuf> {
    let mut st = State::load(root).unwrap_or_default();
    if let Some(p) = st.pending.clone() {
        if st.pending_tries < MAX_TRIES {
            st.pending_tries += 1;
            if st.save(root).is_ok() {
                return Some(binary(root, &p));
            }
        } else {
            st.pending = None;
            st.pending_tries = 0;
            if !st.bad.contains(&p) {
                st.bad.push(p);
            }
            let _ = st.save(root);
            let _ = crate::install::prune(root);
        }
    }
    st.current.map(|c| binary(root, &c))
}

/// Called by the app after its first drawn screen. Returns true if it promoted.
pub fn mark_healthy(root: &Path, running_version: &str) -> Result<bool> {
    let mut st = State::load(root)?;
    if st.pending.as_deref() != Some(running_version) {
        return Ok(false);
    }
    st.previous = st.current.take();
    st.current = st.pending.take();
    st.pending_tries = 0;
    st.save(root)?;
    crate::install::prune(root)?;
    Ok(true)
}

/// Manual switch to the previous version (current and previous swap).
/// Returns the version now current.
pub fn rollback(root: &Path) -> Result<String> {
    let mut st = State::load(root)?;
    let prev = st
        .previous
        .take()
        .ok_or_else(|| Error::State("no previous version".into()))?;
    st.previous = st.current.replace(prev.clone());
    st.pending = None;
    st.pending_tries = 0;
    st.save(root)?;
    Ok(prev)
}
