//! Builds MuPDF from a pinned source tarball (fetched once into `.cache/`, sha256
//! checked) with MuPDF's own Makefile, then compiles the C shim and links everything
//! statically. Needs: make, tar, bash, and curl or wget the first time.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const VERSION: &str = "1.26.7";
const SHA256: &str = "52014fcecac48ae3ead947eb90572ff7da9acf9550711675872944e8ef8c4966";
// libarchive (BSD-2-Clause) gives MuPDF its RAR reader (CBR). Read side only, RAR4 and
// RAR5 only, no zlib/bz2/lzma/crypto/iconv/xml.
const LA_VERSION: &str = "3.8.1";
const LA_SHA256: &str = "bde832a5e3344dc723cfe9cc37f8e54bde04565bfe6f136bc1bd31ab352e9fab";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=csrc");
    println!("cargo:rerun-if-env-changed=ROSIE_MUPDF_TARBALL");
    println!("cargo:rerun-if-env-changed=ROSIE_LIBARCHIVE_TARBALL");

    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let tarball = fetch(
        &manifest.join(".cache"),
        "ROSIE_MUPDF_TARBALL",
        &format!("mupdf-{VERSION}-source.tar.gz"),
        &format!("https://mupdf.com/downloads/archive/mupdf-{VERSION}-source.tar.gz"),
        SHA256,
    );
    let la_tarball = fetch(
        &manifest.join(".cache"),
        "ROSIE_LIBARCHIVE_TARBALL",
        &format!("libarchive-{LA_VERSION}.tar.gz"),
        &format!("https://github.com/libarchive/libarchive/releases/download/v{LA_VERSION}/libarchive-{LA_VERSION}.tar.gz"),
        LA_SHA256,
    );

    let src = out.join(format!("mupdf-{VERSION}-source"));
    let marker = out.join("extracted");
    if !marker.exists() {
        let _ = fs::remove_dir_all(&src);
        run(Command::new("tar").arg("xzf").arg(&tarball).arg("-C").arg(&out));
        fs::write(&marker, VERSION).unwrap();
    }

    patch_hyphenation(&src);
    patch_epub(&src);

    let cc = cc::Build::new().get_compiler();
    let cxx = cc::Build::new().cpp(true).get_compiler();
    let ar = cc::Build::new().get_archiver();
    let join = |c: &cc::Tool| {
        let mut s = c.path().to_string_lossy().into_owned();
        for a in c.args() {
            s.push(' ');
            s.push_str(&a.to_string_lossy());
        }
        s
    };
    let ar_cmd = ar.get_program().to_string_lossy().into_owned();

    let la_src = out.join(format!("libarchive-{LA_VERSION}"));
    let la_build = out.join("libarchive-build");
    if !la_build.join(".libs/libarchive.a").exists() {
        let _ = fs::remove_dir_all(&la_src);
        let _ = fs::remove_dir_all(&la_build);
        run(Command::new("tar").arg("xzf").arg(&la_tarball).arg("-C").arg(&out));
        fs::create_dir_all(&la_build).unwrap();
        let mut cfg = Command::new(la_src.join("configure"));
        cfg.current_dir(&la_build)
            .env("CC", join(&cc))
            .env("AR", &ar_cmd)
            .env("RANLIB", ranlib_cmd(&ar_cmd))
            .env("CFLAGS", "-O2 -ffunction-sections -fdata-sections")
            .args(["--disable-shared", "--enable-static", "--disable-bsdtar", "--disable-bsdcat"])
            .args(["--disable-bsdcpio", "--disable-bsdunzip", "--disable-xattr", "--disable-acl"])
            .args(["--disable-largefile", "--without-zlib", "--without-bz2lib", "--without-libb2"])
            .args(["--without-iconv", "--without-lz4", "--without-zstd", "--without-lzma"])
            .args(["--without-openssl", "--without-xml2", "--without-expat", "--without-nettle"])
            .arg("--without-mbedtls");
        if env::var("TARGET").unwrap() != env::var("HOST").unwrap() {
            cfg.arg("--host=arm-linux");
        }
        run(&mut cfg);
        run(Command::new("make").current_dir(&la_build).arg(format!("-j{}", env::var("NUM_JOBS").unwrap_or_else(|_| "4".into()))).arg("libarchive.la"));
    }
    let la_inc = la_src.join("libarchive");

    let build_dir = out.join("mupdf-build");
    let jobs = env::var("NUM_JOBS").unwrap_or_else(|_| "4".into());
    let mut make = Command::new("make");
    make.current_dir(&src)
        .arg(format!("-j{jobs}"))
        .arg("libs")
        .arg(format!("CC={}", join(&cc)))
        .arg(format!("CXX={}", join(&cxx)))
        .arg(format!("AR={ar_cmd}"))
        .arg(format!("OUT={}", build_dir.display()))
        .args(["OS=Linux", "build=release", "shared=no", "verbose=no"])
        .args(["HAVE_X11=no", "HAVE_GLUT=no", "HAVE_CURL=no", "HAVE_LIBCRYPTO=no"])
        .args(["HAVE_TESSERACT=no", "HAVE_LEPTONICA=no", "HAVE_OBJCOPY=no", "USE_SYSTEM_LIBS=no"])
        // No JavaScript, XPS, SVG, brotli (WOFF2), docx output; no CJK/Noto/symbol/emoji
        // fonts. The Latin base fonts stay.
        .args(["mujs=no", "xps=no", "svg=no", "brotli=no", "extract=no", "tofu_cjk=yes"])
        // MuPDF's libarchive glue, with the "all formats" call narrowed to RAR (shim.c).
        .arg(format!(
            "XCFLAGS=-DHAVE_LIBARCHIVE -I{} -Darchive_read_support_format_all=rosie_la_formats \
             -Darchive_read_support_filter_all=archive_read_support_filter_none \
             -DTOFU_NOTO -DTOFU_SYMBOL -DTOFU_EMOJI -DTOFU_HISTORIC -DTOFU_SIL -DTOFU_CJK \
             -DFZ_ENABLE_JS=0 -DFZ_ENABLE_XPS=0 -DFZ_ENABLE_SVG=0 -DFZ_ENABLE_BROTLI=0",
            la_inc.display()
        ))
        .env("PKG_CONFIG", "false");
    run(&mut make);

    cc::Build::new()
        .file("csrc/shim.c")
        .include(src.join("include"))
        .include(&la_inc)
        .define("ROSIE_LIBARCHIVE", None)
        .warnings(true)
        .compile("rosie_shim");

    println!("cargo:rustc-link-search=native={}", build_dir.display());
    println!("cargo:rustc-link-lib=static=mupdf");
    println!("cargo:rustc-link-lib=static=mupdf-third");
    println!("cargo:rustc-link-search=native={}", la_build.join(".libs").display());
    println!("cargo:rustc-link-lib=static=archive");
    // MuPDF's harfbuzz is C++.
    let cxx_path = cxx.path().to_path_buf();
    if let Ok(o) = Command::new(&cxx_path).args(cxx.args()).arg("-print-file-name=libstdc++.a").output() {
        let p = PathBuf::from(String::from_utf8_lossy(&o.stdout).trim());
        if let Some(dir) = p.parent().filter(|d| d.is_absolute()) {
            println!("cargo:rustc-link-search=native={}", dir.display());
        }
    }
    println!("cargo:rustc-link-lib=stdc++");
    println!("cargo:rustc-link-lib=m");
}

/// MuPDF has no `hyphens: auto`; it only honours soft hyphens in the text. This patch makes
/// html-parse.c ask the shim (rr_hyphenate_word, csrc/shim.c) for soft hyphens in each long
/// word while `rr_hyph_on` is set. Idempotent; fails the build if MuPDF's code changed.
fn patch_hyphenation(src: &Path) {
    let file = src.join("source/html/html-parse.c");
    let text = fs::read_to_string(&file).unwrap();
    if text.contains("rr_hyph_on") {
        // An earlier version of this patch declared a plain int.
        if text.contains("extern int rr_hyph_on;") {
            fs::write(&file, text.replace("extern int rr_hyph_on;", "extern __thread int rr_hyph_on;")).unwrap();
        }
        return;
    }
    let a = "\t\t\tconst char *prev, *mark = text;\n";
    let b = "\t\t\tif (mark != text)\n\t\t\t\tadd_flow_word(ctx, pool, flow, box, mark, text, lang);\n";
    assert!(text.matches(a).count() == 1 && text.matches(b).count() == 1, "MuPDF html-parse.c changed: update patch_hyphenation");
    let a2 = format!(
        "{a}\t\t\tconst char *rr_end = NULL;\n\t\t\tchar rr_buf[1024];\n\
         \t\t\tif (rr_hyph_on && (lang == 0 || lang == fz_text_language_from_string(\"en\")))\n\
         \t\t\t{{\n\t\t\t\tconst char *e = text;\n\t\t\t\twhile (*e && !iswhite(*e)) e++;\n\
         \t\t\t\tif (e - text < 250 && rr_hyphenate_word(text, (size_t)(e - text), rr_buf, sizeof rr_buf))\n\
         \t\t\t\t{{\n\t\t\t\t\trr_end = e;\n\t\t\t\t\ttext = mark = rr_buf;\n\t\t\t\t}}\n\t\t\t}}\n"
    );
    let b2 = format!("{b}\t\t\tif (rr_end)\n\t\t\t\ttext = rr_end;\n");
    let mut t = text.replacen(a, &a2, 1).replacen(b, &b2, 1);
    let marker = "static void generate_text(";
    t = t.replacen(marker, &format!("extern __thread int rr_hyph_on;\nextern int rr_hyphenate_word(const char *, size_t, char *, size_t);\n\n{marker}"), 1);
    fs::write(&file, t).unwrap();
}

/// MuPDF's EPUB handler: `epub_layout` compared the user style sheet's checksum with the one
/// from when the book was opened and never stored the new one, so a style change and its undo
/// (bold on, bold off) left page counts from the other style in use. Also adds
/// `rr_epub_chapter_sizes` (the shim's page estimates on a first layout).
fn patch_epub(src: &Path) {
    let file = src.join("source/html/epub-doc.c");
    let text = fs::read_to_string(&file).unwrap();
    if text.contains("rr_epub_chapter_sizes") {
        return;
    }
    let a = "\tdoc->layout_w = w;\n\tdoc->layout_h = h;\n\tdoc->layout_em = em;\n\n\tif (doc->accel == NULL)\n";
    assert!(text.matches(a).count() == 1, "MuPDF epub-doc.c changed: update patch_epub");
    let b = "\tdoc->layout_w = w;\n\tdoc->layout_h = h;\n\tdoc->layout_em = em;\n\tdoc->css_sum = css_sum;\n\n\tif (doc->accel == NULL)\n";
    let mut t = text.replacen(a, b, 1);
    t.push_str(
        "\n/* rosie: uncompressed size of each spine item (0 if unreadable), for page estimates. */\n\
         void rr_epub_chapter_sizes(fz_context *ctx, fz_document *doc_, int *out, int n);\n\
         void rr_epub_chapter_sizes(fz_context *ctx, fz_document *doc_, int *out, int n)\n\
         {\n\
         \tepub_document *doc = (epub_document *)doc_;\n\
         \tepub_chapter *ch;\n\
         \tint i;\n\
         \tfor (i = 0, ch = doc->spine; ch && i < n; ch = ch->next, i++)\n\
         \t{\n\
         \t\tfz_buffer *buf = NULL;\n\
         \t\tfz_var(buf);\n\
         \t\tout[i] = 0;\n\
         \t\tfz_try(ctx)\n\
         \t\t{\n\
         \t\t\tbuf = fz_read_archive_entry(ctx, doc->zip, ch->path);\n\
         \t\t\tout[i] = (int)fz_buffer_storage(ctx, buf, NULL);\n\
         \t\t}\n\
         \t\tfz_always(ctx)\n\
         \t\t\tfz_drop_buffer(ctx, buf);\n\
         \t\tfz_catch(ctx)\n\
         \t\t\tout[i] = 0;\n\
         \t}\n\
         }\n",
    );
    fs::write(&file, t).unwrap();
}

fn ranlib_cmd(ar: &str) -> String {
    match ar.strip_suffix("-ar") {
        Some(prefix) => format!("{prefix}-ranlib"),
        None => "ranlib".into(),
    }
}

fn run(cmd: &mut Command) {
    let st = cmd.status().unwrap_or_else(|e| panic!("cannot run {:?}: {e}", cmd.get_program()));
    if !st.success() {
        panic!("{:?} failed: {st}", cmd.get_program());
    }
}

/// Returns the path of the verified tarball, downloading it if needed.
fn fetch(cache: &Path, env_name: &str, name: &str, url: &str, sha: &str) -> PathBuf {
    if let Ok(p) = env::var(env_name) {
        let p = PathBuf::from(p);
        verify(&p, sha);
        return p;
    }
    fs::create_dir_all(cache).unwrap();
    let file = cache.join(name);
    if file.exists() && sha256_hex(&fs::read(&file).unwrap()) == sha {
        return file;
    }
    let part = cache.join(format!("{name}.part"));
    let ok = Command::new("curl").args(["-fsSL", "-o"]).arg(&part).arg(url).status().map(|s| s.success()).unwrap_or(false)
        || Command::new("wget").arg("-q").arg("-O").arg(&part).arg(url).status().map(|s| s.success()).unwrap_or(false);
    if !ok {
        panic!("could not download {url} (needs curl or wget); or set {env_name} to a local copy");
    }
    verify(&part, sha);
    fs::rename(&part, &file).unwrap();
    file
}

fn verify(p: &Path, sha: &str) {
    let got = sha256_hex(&fs::read(p).unwrap());
    if got != sha {
        panic!("{}: sha256 {got}, expected {sha}", p.display());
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
