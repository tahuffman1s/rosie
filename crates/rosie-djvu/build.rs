//! Builds djvulibre's libdjvu (C++, no JPEG/iconv/TIFF, pthreads) from a pinned source
//! tarball (fetched once into `.cache/`, sha256 checked) with the cc crate, plus a small C++
//! shim over ddjvuapi. On a host build it also builds `cjb2`, `djvused` and `djvm` from the
//! same tarball; the tests use them to generate their fixtures.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const VERSION: &str = "3.5.28";
const SHA256: &str = "fcd009ea7654fde5a83600eb80757bd3a76998e47d13c66b54c8db849f8f2edc";

/// libdjvu sources (djvulibre's libdjvu/Makefile.am, minus the optional ones).
const SOURCES: &[&str] = &[
    "Arrays", "BSByteStream", "BSEncodeByteStream", "ByteStream", "DataPool", "DjVmDir",
    "DjVmDir0", "DjVmDoc", "DjVmNav", "DjVuAnno", "DjVuDocEditor", "DjVuDocument",
    "DjVuDumpHelper", "DjVuErrorList", "DjVuFile", "DjVuFileCache", "DjVuGlobal",
    "DjVuGlobalMemory", "DjVuImage", "DjVuInfo", "DjVuMessage", "DjVuMessageLite",
    "DjVuNavDir", "DjVuPalette", "DjVuPort", "DjVuText", "DjVuToPS", "GBitmap", "GContainer",
    "GException", "GIFFManager", "GMapAreas", "GOS", "GPixmap", "GRect", "GScaler",
    "GSmartPointer", "GString", "GThreads", "GURL", "GUnicode", "IFFByteStream",
    "IW44EncodeCodec", "IW44Image", "JB2EncodeCodec", "JB2Image", "JPEGDecoder", "MMRDecoder",
    "MMX", "UnicodeByteStream", "XMLParser", "XMLTags", "ZPCodec", "atomic", "ddjvuapi",
    "debug", "miniexp",
];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=csrc");
    println!("cargo:rerun-if-env-changed=ROSIE_DJVULIBRE_TARBALL");

    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let tarball = fetch(&manifest.join(".cache"));

    let src = out.join(format!("djvulibre-{VERSION}"));
    let marker = out.join("extracted");
    if !marker.exists() {
        let _ = fs::remove_dir_all(&src);
        run(Command::new("tar").arg("xzf").arg(&tarball).arg("-C").arg(&out));
        fs::write(&marker, VERSION).unwrap();
    }
    let libdjvu = src.join("libdjvu");
    let csrc = manifest.join("csrc");

    let mut lib = cc::Build::new();
    lib.cpp(true)
        .cpp_link_stdlib(None)
        .include(&csrc) // our config.h
        .include(&libdjvu)
        .define("HAVE_CONFIG_H", None)
        .define("NO_DEBUG", None)
        .define("DIR_DATADIR", "\"/usr/share\"")
        .opt_level(2)
        .warnings(false)
        .flag_if_supported("-fno-strict-aliasing")
        .flag_if_supported("-Wno-deprecated");
    // `-D_REENTRANT` as the pthread detection of djvulibre's configure does.
    lib.define("_REENTRANT", None);
    for s in SOURCES {
        lib.file(libdjvu.join(format!("{s}.cpp")));
    }
    lib.file(csrc.join("shim.cpp"));
    lib.compile("djvu");

    let target = env::var("TARGET").unwrap();
    let host = env::var("HOST").unwrap();
    if target == host {
        build_tools(&src, &csrc, &out);
    }

    // C++ runtime, statically, from the toolchain in use.
    let cxx = cc::Build::new().cpp(true).get_compiler();
    if let Ok(o) = Command::new(cxx.path()).args(cxx.args()).arg("-print-file-name=libstdc++.a").output() {
        let p = PathBuf::from(String::from_utf8_lossy(&o.stdout).trim());
        if let Some(dir) = p.parent().filter(|d| d.is_absolute()) {
            println!("cargo:rustc-link-search=native={}", dir.display());
        }
    }
    println!("cargo:rustc-link-lib=static=stdc++");
    println!("cargo:rustc-link-lib=m");
    if !target.contains("musl") {
        println!("cargo:rustc-link-lib=pthread");
    }
}

/// Host-only: cjb2, djvused and djvm, linked against the freshly built libdjvu.a.
fn build_tools(src: &Path, csrc: &Path, out: &Path) {
    let tools = out.join("tools");
    fs::create_dir_all(&tools).unwrap();
    let cxx = cc::Build::new().cpp(true).get_compiler();
    let lib = out.join("libdjvu.a");
    for name in ["cjb2", "djvused", "djvm"] {
        let exe = tools.join(name);
        let mut cmd = cxx.to_command();
        cmd.arg("-O1")
            .arg("-w")
            .arg("-DHAVE_CONFIG_H")
            .arg("-D_REENTRANT")
            .arg(format!("-I{}", csrc.display()))
            .arg(format!("-I{}", src.join("libdjvu").display()))
            .arg(format!("-I{}", src.join("tools").display()))
            .arg(src.join("tools").join(format!("{name}.cpp")))
            .arg(&lib)
            .arg("-o")
            .arg(&exe)
            .arg("-lpthread")
            .arg("-lm");
        if name == "cjb2" {
            cmd.arg(src.join("tools").join("jb2tune.cpp")).arg(csrc.join("mdjvu_stub.cpp"));
        }
        run(&mut cmd);
    }
    println!("cargo:rustc-env=ROSIE_DJVU_TOOLS={}", tools.display());
}

fn run(cmd: &mut Command) {
    let st = cmd.status().unwrap_or_else(|e| panic!("cannot run {:?}: {e}", cmd.get_program()));
    if !st.success() {
        panic!("{:?} failed: {st}", cmd.get_program());
    }
}

/// Returns the path of the verified tarball, downloading it if needed.
fn fetch(cache: &Path) -> PathBuf {
    if let Ok(p) = env::var("ROSIE_DJVULIBRE_TARBALL") {
        let p = PathBuf::from(p);
        verify(&p);
        return p;
    }
    fs::create_dir_all(cache).unwrap();
    let file = cache.join(format!("djvulibre-{VERSION}.tar.gz"));
    if file.exists() && sha256_hex(&fs::read(&file).unwrap()) == SHA256 {
        return file;
    }
    let url = format!(
        "https://downloads.sourceforge.net/project/djvu/DjVuLibre/{VERSION}/djvulibre-{VERSION}.tar.gz"
    );
    let part = cache.join("download.part");
    let ok = Command::new("curl").args(["-fsSL", "-o"]).arg(&part).arg(&url).status().map(|s| s.success()).unwrap_or(false)
        || Command::new("wget").arg("-q").arg("-O").arg(&part).arg(&url).status().map(|s| s.success()).unwrap_or(false);
    if !ok {
        panic!("could not download {url} (needs curl or wget); or set ROSIE_DJVULIBRE_TARBALL to a local copy");
    }
    verify(&part);
    fs::rename(&part, &file).unwrap();
    file
}

fn verify(p: &Path) {
    let got = sha256_hex(&fs::read(p).unwrap());
    if got != SHA256 {
        panic!("{}: sha256 {got}, expected {SHA256}", p.display());
    }
}

fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[4 * i], chunk[4 * i + 1], chunk[4 * i + 2], chunk[4 * i + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..64 {
            let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
            let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
            let t1 = v[7].wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
            let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
            let t2 = s0.wrapping_add(maj);
            v = [t1.wrapping_add(t2), v[0], v[1], v[2], v[3].wrapping_add(t1), v[4], v[5], v[6]];
        }
        for i in 0..8 {
            h[i] = h[i].wrapping_add(v[i]);
        }
    }
    h.iter().map(|x| format!("{x:08x}")).collect()
}
