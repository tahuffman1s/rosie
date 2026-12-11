//! Writes the Rosie package for a release (CI runs this; sign.rs signs the manifest after).
//!
//!   rosie-package --bin PATH --version X.Y.Z --rev HEX40 --gz-url URL --notes FILE
//!                 --toolchain STR --out DIR
//!
//!   rosie-package verify PUBKEY-FILE DIR
//!
//! The first form writes DIR/rosie-package.json (the manifest, see rosiepkg.rs) and
//! DIR/rosie-X.Y.Z-armv7.gz (deterministic gzip: no name, mtime 0); `built` comes from
//! SOURCE_DATE_EPOCH when set. The second form checks DIR's manifest against its .minisig and
//! the key (what the device does) and DIR's gz against the manifest. Signing: examples/sign.rs.
use flate2::{Compression, GzBuilder};
use rosie_update::launch::{INTERFACE_MAX, INTERFACE_MIN};
use rosie_update::rosiepkg::{PackageManifest, KIND, MANIFEST_NAME, TARGET};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::PathBuf;

fn hex(b: impl AsRef<[u8]>) -> String {
    b.as_ref().iter().map(|x| format!("{x:02x}")).collect()
}

/// `2026-12-10T12:00:00Z` from unix seconds (proleptic Gregorian, UTC).
fn iso8601(t: u64) -> String {
    let (days, rem) = ((t / 86400) as i64, t % 86400);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

fn verify(pubkey: &str, dir: &str) -> Result<(), String> {
    let dir = PathBuf::from(dir);
    let key = fs::read_to_string(pubkey).map_err(|e| format!("{pubkey}: {e}"))?;
    let rd = |n: &str| fs::read(dir.join(n)).map_err(|e| format!("{n}: {e}"));
    let m = rosie_update::rosiepkg::parse_and_verify(
        &rd(MANIFEST_NAME)?,
        &rd(rosie_update::rosiepkg::SIG_NAME)?,
        &key,
    )
    .map_err(|e| e.to_string())?;
    let gz = rd(&format!("rosie-{}-armv7.gz", m.version))?;
    if gz.len() as u64 != m.gz_size || hex(Sha256::digest(&gz)) != m.gz_sha256 {
        return Err("gz does not match the manifest".into());
    }
    println!("rosie {} verified", m.version);
    Ok(())
}

fn run() -> Result<(), String> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.first().map(String::as_str) == Some("verify") {
        return match a.as_slice() {
            [_, key, dir] => verify(key, dir),
            _ => Err("usage: rosie-package verify PUBKEY-FILE DIR".into()),
        };
    }
    let mut opts: HashMap<String, String> = HashMap::new();
    let mut args = std::env::args().skip(1);
    while let Some(k) = args.next() {
        let k = k
            .strip_prefix("--")
            .ok_or(format!("unexpected argument {k}"))?
            .to_string();
        let v = args.next().ok_or(format!("--{k} needs a value"))?;
        opts.insert(k, v);
    }
    let get = |k: &str| opts.get(k).cloned().ok_or(format!("missing --{k}"));
    let (bin, version, rev) = (get("bin")?, get("version")?, get("rev")?);
    let (gz_url, notes, toolchain, out) = (
        get("gz-url")?,
        get("notes")?,
        get("toolchain")?,
        get("out")?,
    );
    let gz_name = format!("rosie-{version}-armv7.gz");
    if version.split('.').count() != 3
        || !version
            .split('.')
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(format!("version {version:?} is not X.Y.Z"));
    }
    if rev.len() != 40 || !rev.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("rev is not 40 hex digits".into());
    }
    if !gz_url.ends_with(&format!("/{gz_name}")) {
        return Err(format!("gz-url must end in /{gz_name}"));
    }
    let raw = fs::read(&bin).map_err(|e| format!("{bin}: {e}"))?;
    let notes_md = fs::read_to_string(&notes).map_err(|e| format!("{notes}: {e}"))?;
    let out = PathBuf::from(out);
    fs::create_dir_all(&out).map_err(|e| e.to_string())?;

    let mut gz = Vec::new();
    {
        let mut enc = GzBuilder::new()
            .mtime(0)
            .write(&mut gz, Compression::best());
        enc.write_all(&raw).map_err(|e| e.to_string())?;
        enc.finish().map_err(|e| e.to_string())?;
    }
    let built = match std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
    {
        Some(t) => t,
        None => std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_secs(),
    };
    let m = PackageManifest {
        format: 1,
        kind: KIND.into(),
        version,
        rev: rev.to_ascii_lowercase(),
        target: TARGET.into(),
        interface_min: INTERFACE_MIN,
        interface_max: INTERFACE_MAX,
        size: raw.len() as u64,
        sha256: hex(Sha256::digest(&raw)),
        gz_url,
        gz_size: gz.len() as u64,
        gz_sha256: hex(Sha256::digest(&gz)),
        toolchain,
        built: iso8601(built),
        notes_md,
    };
    fs::write(out.join(&gz_name), &gz).map_err(|e| e.to_string())?;
    let mut json = serde_json::to_string_pretty(&m).map_err(|e| e.to_string())?;
    json.push('\n');
    fs::write(out.join(MANIFEST_NAME), json).map_err(|e| e.to_string())?;
    println!(
        "wrote {} and {} ({} -> {} bytes)",
        MANIFEST_NAME, gz_name, m.size, m.gz_size
    );
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}\nusage: rosie-package --bin PATH --version X.Y.Z --rev HEX --gz-url URL --notes FILE --toolchain STR --out DIR");
        std::process::exit(2);
    }
}
