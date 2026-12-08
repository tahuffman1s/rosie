//! Release tooling.
//!
//!   sign keygen <dir>                          writes rosie.pub and rosie.key
//!                                              (the secret key is UNENCRYPTED)
//!   sign sign <secret-key> <package>           writes <package>.minisig
//!   sign pack <dir> <version> <target> <out>   writes manifest + .tar.gz
use std::path::Path;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let r = match a.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["keygen", dir] => rosie_update::keygen(Path::new(dir)).map(|(p, s)| {
            println!("public key: {}\nsecret key: {} (unencrypted)", p.display(), s.display());
        }),
        ["sign", key, pkg] => rosie_update::sign_file(Path::new(key), Path::new(pkg))
            .map(|p| println!("wrote {}", p.display())),
        ["pack", dir, ver, target, out] => {
            rosie_update::pack(Path::new(dir), ver, target, Path::new(out))
                .map(|m| println!("packed {} {} ({} files)", m.name, m.version, m.files.len()))
        }
        _ => {
            eprintln!("usage: sign keygen <dir> | sign <secret-key> <package> | pack <dir> <version> <target> <out.tar.gz>");
            std::process::exit(2);
        }
    };
    if let Err(e) = r {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
