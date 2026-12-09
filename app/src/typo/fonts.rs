//! Reader font families: the bundled ones and those found in the books folder's `fonts/`.
use std::path::{Path, PathBuf};

/// Where a font file comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum Src {
    /// A file name known to `rosie_ui::text::bundled_font` (written to the data folder on use).
    Bundled(&'static str),
    File(PathBuf),
}

/// A family with the faces it has.
#[derive(Clone, Debug, PartialEq)]
pub struct Family {
    /// Saved in the settings: the name for bundled families, `user:<name>` for the others.
    pub id: String,
    pub name: String,
    pub regular: Src,
    /// A heavier-than-regular but lighter-than-bold face (SemiBold), for the Medium weight.
    pub medium: Option<Src>,
    pub bold: Option<Src>,
    pub italic: Option<Src>,
    pub bold_italic: Option<Src>,
    pub user: bool,
}

pub const DEFAULT: &str = "Literata";

/// The bundled families, in list order.
pub fn bundled() -> Vec<Family> {
    let b = |id: &str, name: &str, reg, med, bold, it, bi| Family {
        id: id.into(),
        name: name.into(),
        regular: Src::Bundled(reg),
        medium: med,
        bold,
        italic: it,
        bold_italic: bi,
        user: false,
    };
    let s = |f: &'static str| Some(Src::Bundled(f));
    vec![
        b("Literata", "Literata", "Literata-Regular.ttf", s("Literata-SemiBold.ttf"), s("Literata-Bold.ttf"), s("Literata-Italic.ttf"), None),
        b("Bitter", "Bitter", "Bitter-Regular.ttf", None, s("Bitter-Bold.ttf"), s("Bitter-Italic.ttf"), None),
        b("Noto Serif", "Noto Serif", "NotoSerif-Regular.ttf", None, s("NotoSerif-Bold.ttf"), s("NotoSerif-Italic.ttf"), s("NotoSerif-BoldItalic.ttf")),
        b(
            "Atkinson Hyperlegible",
            "Atkinson Hyperlegible",
            "AtkinsonHyperlegible-Regular.ttf",
            None,
            s("AtkinsonHyperlegible-Bold.ttf"),
            s("AtkinsonHyperlegible-Italic.ttf"),
            s("AtkinsonHyperlegible-BoldItalic.ttf"),
        ),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Regular,
    Medium,
    Bold,
    Italic,
    BoldItalic,
}

/// Splits a font file name (no extension) into a family name and the face it holds:
/// "Crimson-BoldItalic", "Crimson Bold Italic", "Crimson_Bold" and plain "Crimson".
pub fn parse_name(stem: &str) -> (String, Slot) {
    let norm = stem.replace('_', "-");
    let mut toks: Vec<&str> = norm.split(['-', ' ']).filter(|t| !t.is_empty()).collect();
    let (mut bold, mut italic, mut medium) = (false, false, false);
    while toks.len() > 1 {
        let t = toks[toks.len() - 1].to_ascii_lowercase();
        match t.as_str() {
            "regular" | "normal" | "roman" | "book" => {}
            "bold" | "bd" => bold = true,
            "italic" | "it" | "ital" | "oblique" | "obl" => italic = true,
            "bolditalic" | "boldoblique" | "bi" | "bdit" => {
                bold = true;
                italic = true
            }
            "medium" | "semibold" | "demibold" | "demi" => medium = true,
            _ => break,
        }
        toks.pop();
    }
    let name = if toks.is_empty() { stem.replace('_', " ") } else { toks.join(" ") };
    let slot = match (bold, italic, medium) {
        (true, true, _) => Slot::BoldItalic,
        (true, false, _) => Slot::Bold,
        (false, true, _) => Slot::Italic,
        (false, false, true) => Slot::Medium,
        _ => Slot::Regular,
    };
    (name, slot)
}

/// Every `.ttf` and `.otf` in `dir`, grouped into families by file name.
pub fn scan_user(dir: &Path) -> Vec<Family> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("ttf") || e.eq_ignore_ascii_case("otf"))
                && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'))
        })
        .collect();
    files.sort();
    let mut fams: Vec<(String, [Option<PathBuf>; 5])> = Vec::new();
    for f in files {
        let stem = f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let (name, slot) = parse_name(&stem);
        let i = match fams.iter().position(|(n, _)| n.eq_ignore_ascii_case(&name)) {
            Some(i) => i,
            None => {
                fams.push((name, Default::default()));
                fams.len() - 1
            }
        };
        let cell = &mut fams[i].1[slot as usize];
        if cell.is_none() {
            *cell = Some(f);
        }
    }
    let mut out: Vec<Family> = fams
        .into_iter()
        .filter_map(|(name, [r, m, b, i, bi])| {
            let regular = r.clone().or_else(|| i.clone()).or_else(|| m.clone()).or_else(|| b.clone()).or_else(|| bi.clone())?;
            let f = |p: Option<PathBuf>| p.map(Src::File);
            Some(Family {
                id: format!("user:{name}"),
                name,
                regular: Src::File(regular),
                medium: f(m),
                bold: f(b),
                italic: f(i),
                bold_italic: f(bi),
                user: true,
            })
        })
        .collect();
    out.sort_by_key(|f| f.name.to_lowercase());
    out
}

/// Writes a bundled font to `dir` (once) and gives its path; user files are used in place.
pub fn path_of(src: &Src, dir: &Path) -> Option<PathBuf> {
    match src {
        Src::File(p) => Some(p.clone()),
        Src::Bundled(name) => {
            let data = rosie_ui::text::bundled_font(name)?;
            let path = dir.join(name);
            if std::fs::metadata(&path).map(|m| m.len() as usize).ok() != Some(data.len()) {
                std::fs::create_dir_all(dir).ok()?;
                std::fs::write(&path, data).ok()?;
            }
            Some(path)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_split_into_family_and_face() {
        assert_eq!(parse_name("Crimson-BoldItalic"), ("Crimson".into(), Slot::BoldItalic));
        assert_eq!(parse_name("Crimson Text Bold Italic"), ("Crimson Text".into(), Slot::BoldItalic));
        assert_eq!(parse_name("Lora_Bold"), ("Lora".into(), Slot::Bold));
        assert_eq!(parse_name("Lora-Italic"), ("Lora".into(), Slot::Italic));
        assert_eq!(parse_name("Lora-SemiBold"), ("Lora".into(), Slot::Medium));
        assert_eq!(parse_name("Lora-Regular"), ("Lora".into(), Slot::Regular));
        assert_eq!(parse_name("Merriweather"), ("Merriweather".into(), Slot::Regular));
        assert_eq!(parse_name("Bold"), ("Bold".into(), Slot::Regular));
    }

    #[test]
    fn user_files_group_into_families() {
        let d = tempfile::tempdir().unwrap();
        for n in ["Lora-Regular.ttf", "Lora-Bold.ttf", "Lora-Italic.ttf", "Lora-BoldItalic.ttf", "Zilla.otf", "readme.txt", "alpha-Bold.ttf"] {
            std::fs::write(d.path().join(n), b"x").unwrap();
        }
        let f = scan_user(d.path());
        let names: Vec<_> = f.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["alpha", "Lora", "Zilla"]);
        let lora = &f[1];
        assert!(lora.bold.is_some() && lora.italic.is_some() && lora.bold_italic.is_some());
        assert_eq!(lora.id, "user:Lora");
        // A family with only a bold file still opens (it uses it as its regular face).
        assert!(matches!(&f[0].regular, Src::File(p) if p.ends_with("alpha-Bold.ttf")));
    }
}
