use crate::{Error, Result};
use serde::Deserialize;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

const MAX_DOWNLOAD: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub assets: Vec<Asset>,
}

impl Release {
    /// Version from the tag (`v1.2.3` or `1.2.3`).
    pub fn version(&self) -> Result<semver::Version> {
        semver::Version::parse(self.tag_name.trim_start_matches('v'))
            .map_err(|e| Error::Package(format!("tag {}: {e}", self.tag_name)))
    }

    /// The package for `target` (`*<target>.tar.gz`) and its `.minisig`.
    pub fn assets_for(&self, target: &str) -> Option<(&Asset, &Asset)> {
        let suffix = format!("{target}.tar.gz");
        let pkg = self.assets.iter().find(|a| a.name.ends_with(&suffix))?;
        let sig = self.assets.iter().find(|a| a.name == format!("{}.minisig", pkg.name))?;
        Some((pkg, sig))
    }
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .user_agent("rosie-update")
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .build()
}

fn http_err(e: ureq::Error) -> Error {
    Error::Http(e.to_string())
}

/// `GET {api_base}/repos/{repo}/releases/latest`.
pub fn latest_release(api_base: &str, repo: &str) -> Result<Release> {
    let url = format!("{}/repos/{repo}/releases/latest", api_base.trim_end_matches('/'));
    let resp = agent()
        .get(&url)
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(http_err)?;
    Ok(serde_json::from_reader(resp.into_reader().take(8 * 1024 * 1024))?)
}

pub(crate) fn fetch_to(url: &str, dest: &Path) -> Result<()> {
    let resp = agent().get(url).call().map_err(http_err)?;
    let mut r = resp.into_reader().take(MAX_DOWNLOAD + 1);
    let mut f = File::create(dest)?;
    let n = std::io::copy(&mut r, &mut f)?;
    if n > MAX_DOWNLOAD {
        return Err(Error::Http("download too large".into()));
    }
    f.flush()?;
    f.sync_all()?;
    Ok(())
}

/// Download the package and signature for `target` into `staging`.
/// Returns (package path, signature path).
pub fn download(release: &Release, target: &str, staging: &Path) -> Result<(PathBuf, PathBuf)> {
    let (pkg, sig) = release
        .assets_for(target)
        .ok_or_else(|| Error::Package(format!("release {} has no asset for {target}", release.tag_name)))?;
    std::fs::create_dir_all(staging)?;
    // Asset names come from the network: keep only the last component.
    let leaf = |n: &str| Path::new(n).file_name().map(PathBuf::from).unwrap_or_else(|| "asset".into());
    let (pp, sp) = (staging.join(leaf(&pkg.name)), staging.join(leaf(&sig.name)));
    fetch_to(&pkg.browser_download_url, &pp)?;
    fetch_to(&sig.browser_download_url, &sp)?;
    Ok((pp, sp))
}
