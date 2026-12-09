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
        c.push_str(&format!("@font-face {{ font-family: RosieFont; src: url(\"{}\"); }}\n", url(regular)));
        // A style without its own file uses MuPDF's own synthesis from the regular one.
        let styled = [
            (&r.font_bold, "font-weight: bold; "),
            (&r.font_italic, "font-style: italic; "),
            (&r.font_bold_italic, "font-weight: bold; font-style: italic; "),
        ];
        for (file, style) in styled {
            if let Some(f) = file {
                c.push_str(&format!("@font-face {{ font-family: RosieFont; {style}src: url(\"{}\"); }}\n", url(f)));
            }
        }
        c.push_str("body, p, div, span, li, td, blockquote, dd, dt, h1, h2, h3, h4, h5, h6 { font-family: RosieFont !important; }\n");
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
