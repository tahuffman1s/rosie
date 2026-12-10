//! The user style sheet handed to MuPDF for a `Reflow` (fonts, margins, spacing,
//! alignment). `!important` makes it win over a book's own style sheet.

use crate::Reflow;
use std::path::Path;

fn url(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"")
}

pub(crate) fn user_css(r: &Reflow) -> String {
    let mv = r.margin_v.unwrap_or(r.margin);
    let mut c = format!(
        "@page {{ margin: {:.2}pt {:.2}pt {:.2}pt {:.2}pt }}\n\
         body, p, div, li, td, blockquote, dd, dt {{ line-height: {:.3} !important; }}\n",
        mv, r.margin, mv, r.margin, r.line_spacing
    );
    if let Some(regular) = &r.font {
        // MuPDF keeps every @font-face a document has seen and, among equal matches, uses the
        // newest; a face it has loaded before (same file and family) is not added again. With one
        // family name, going back to an earlier set of files (bold off: the regular file again)
        // left the later set's face in use. So each set of files gets its own family name.
        let fam = family(r);
        c.push_str(&format!("@font-face {{ font-family: {fam}; src: url(\"{}\"); }}\n", url(regular)));
        // A style without its own file uses MuPDF's own synthesis from the regular one.
        let styled = [
            (&r.font_bold, "font-weight: bold; "),
            (&r.font_italic, "font-style: italic; "),
            (&r.font_bold_italic, "font-weight: bold; font-style: italic; "),
        ];
        for (file, style) in styled {
            if let Some(f) = file {
                c.push_str(&format!("@font-face {{ font-family: {fam}; {style}src: url(\"{}\"); }}\n", url(f)));
            }
        }
        c.push_str(&format!("body, p, div, span, li, td, blockquote, dd, dt, h1, h2, h3, h4, h5, h6 {{ font-family: {fam} !important; }}\n"));
    }
    if r.bold {
        c.push_str("body, p, div, span, li, td, blockquote, dd, dt { font-weight: bold !important; }\n");
    }
    // Not !important: a book's class-level alignment (centred titles) keeps winning, but its
    // plain `p { text-align: ... }` does not.
    let align = if r.justify { "justify" } else { "left" };
    c.push_str(&format!("body p, body li, body blockquote, body dd {{ text-align: {align}; }}\n"));
    c
}

/// "Rosie" and a hash of the font files: one family name per set of files (see `user_css`).
fn family(r: &Reflow) -> String {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for f in [&r.font, &r.font_bold, &r.font_italic, &r.font_bold_italic] {
        let s = f.as_deref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        for b in s.bytes().chain(std::iter::once(0)) {
            h = (h ^ b as u64).wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("Rosie{h:016x}")
}
