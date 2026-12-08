use crate::{Error, Result};
use minisign::{KeyPair, PublicKey, PublicKeyBox, SecretKey, SecretKeyBox, SignatureBox};
use std::fs::{self, File};
use std::path::{Path, PathBuf};

fn sig_err<E: std::fmt::Display>(e: E) -> Error {
    Error::Signature(e.to_string())
}

/// Parse a public key given either as the bare base64 line (`RWQ...`) or as
/// the full contents of a minisign `.pub` file.
fn parse_public_key(key: &str) -> Result<PublicKey> {
    let key = key.trim();
    if key.contains('\n') {
        PublicKeyBox::from_string(key)
            .and_then(|b| b.into_public_key())
            .map_err(sig_err)
    } else {
        PublicKey::from_base64(key).map_err(sig_err)
    }
}

/// Verify `package` against the detached minisign signature `sig`.
pub fn verify_file(package: &Path, sig: &Path, public_key: &str) -> Result<()> {
    let pk = parse_public_key(public_key)?;
    let sig_text = fs::read_to_string(sig)?;
    let sig_box = SignatureBox::from_string(&sig_text).map_err(sig_err)?;
    let f = File::open(package)?;
    minisign::verify(&pk, &sig_box, f, true, false, false).map_err(sig_err)
}

/// Write `<dir>/rosie.pub` and `<dir>/rosie.key` in minisign format. The secret
/// key is NOT encrypted (use `minisign -W`-style keys); guard it accordingly.
/// Returns (public key path, secret key path).
pub fn keygen(dir: &Path) -> Result<(PathBuf, PathBuf)> {
    fs::create_dir_all(dir)?;
    let kp = KeyPair::generate_encrypted_keypair(Some(String::new())).map_err(sig_err)?;
    let pk_text = kp.pk.to_box().map_err(sig_err)?.to_string();
    let sk_text = kp.sk.to_box(None).map_err(sig_err)?.to_string();
    let (pk_path, sk_path) = (dir.join("rosie.pub"), dir.join("rosie.key"));
    fs::write(&pk_path, pk_text)?;
    fs::write(&sk_path, sk_text)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&sk_path, fs::Permissions::from_mode(0o600))?;
    }
    Ok((pk_path, sk_path))
}

/// Sign `package`, writing `<package>.minisig`; returns that path. The secret
/// key file must be unencrypted.
pub fn sign_file(secret_key: &Path, package: &Path) -> Result<PathBuf> {
    let text = fs::read_to_string(secret_key)?;
    let sk: SecretKey = SecretKeyBox::from_string(&text)
        .and_then(|b| b.into_secret_key(Some(String::new())))
        .map_err(sig_err)?;
    let name = package
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let sig = minisign::sign(
        None,
        &sk,
        File::open(package)?,
        Some(&format!("file:{name}")),
        Some("signature from rosie-update"),
    )
    .map_err(sig_err)?;
    let mut out = package.as_os_str().to_owned();
    out.push(".minisig");
    let out = PathBuf::from(out);
    fs::write(&out, sig.to_string())?;
    Ok(out)
}
