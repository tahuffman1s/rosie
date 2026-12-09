use rosie_app::{Manifest, Permission};

const GOOD: &str = r#"
id = "dev.example.hello"
name = "Hello"
version = "1.2.3"
exec = "bin/hello"
icon = "icon.png"
min_rosie = "0.2.0"
description = "Counts."
author = "Someone"
permissions = ["wifi", "books-read"]
future_key = 1
"#;

#[test]
fn parses_a_good_manifest_and_ignores_unknown_keys() {
    let m = Manifest::parse(GOOD).unwrap();
    assert_eq!(m.id, "dev.example.hello");
    assert_eq!(m.permissions, vec![Permission::Wifi, Permission::BooksRead]);
    assert_eq!(m.exec_path(std::path::Path::new("/a")), std::path::Path::new("/a/bin/hello"));
    assert!(m.compatible_with("0.2.0") && m.compatible_with("1.0.0") && m.compatible_with("0.2.0-beta.1"));
    assert!(!m.compatible_with("0.1.9") && !m.compatible_with("junk"));
}

#[test]
fn minimal_manifest_gets_defaults() {
    let m = Manifest::parse("id='abc'\nname='A'\nversion='0.1.0'\nexec='a'").unwrap();
    assert_eq!(m.min_rosie, "0.0.0");
    assert!(m.permissions.is_empty() && m.icon.is_none());
}

#[test]
fn unknown_permission_is_kept_as_unknown() {
    let m = Manifest::parse(&GOOD.replace("\"wifi\"", "\"teleport\"")).unwrap();
    assert_eq!(m.permissions[0], Permission::Unknown);
}

#[test]
fn rejects_bad_manifests() {
    let with = |from: &str, to: &str| Manifest::parse(&GOOD.replace(from, to));
    assert!(with("dev.example.hello", "Dev.Example").is_err(), "uppercase id");
    assert!(with("dev.example.hello", "ab").is_err(), "short id");
    assert!(with("dev.example.hello", ".hidden").is_err(), "dot id");
    assert!(with("dev.example.hello", "a/b/c").is_err(), "slash id");
    assert!(with("dev.example.hello", &"a".repeat(65)).is_err(), "long id");
    assert!(with("1.2.3", "1.2").is_err(), "version");
    assert!(with("0.2.0", "x").is_err(), "min_rosie");
    assert!(with("bin/hello", "../hello").is_err(), "exec ..");
    assert!(with("bin/hello", "/bin/hello").is_err(), "exec absolute");
    assert!(with("bin/hello", "").is_err(), "exec empty");
    assert!(with("icon.png", "a/../../b.png").is_err(), "icon ..");
    assert!(with("name = \"Hello\"", "name = \" \"").is_err(), "name");
    assert!(Manifest::parse("id = 'abc'").is_err(), "missing fields");
}

#[test]
fn load_reads_app_toml() {
    let d = tempfile::tempdir().unwrap();
    assert!(Manifest::load(d.path()).is_err());
    std::fs::write(d.path().join("app.toml"), GOOD).unwrap();
    assert_eq!(Manifest::load(d.path()).unwrap().name, "Hello");
}

#[test]
fn icon_may_be_png_or_svg_only() {
    let with = |to: &str| Manifest::parse(&GOOD.replace("icon.png", to));
    assert!(with("icon.png").is_ok());
    assert!(with("art/Icon.SVG").is_ok());
    assert!(with("icon.svg").is_ok());
    let e = with("icon.gif").unwrap_err().to_string();
    assert!(e.contains(".png or .svg"), "{e}");
    assert!(with("icon").is_err(), "no extension");
}
