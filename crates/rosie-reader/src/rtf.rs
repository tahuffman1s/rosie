//! A small RTF to HTML converter (MuPDF has no RTF reader). Handles paragraphs, bold,
//! italic, `\uN`, `\'hh` (cp1252), `\par \line \tab`, common punctuation words, and the
//! `\info` title and author. Groups for fonts, colours, styles, pictures, headers and
//! `\*` destinations are skipped.

pub struct Rtf {
    pub html: String,
    pub title: Option<String>,
    pub author: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Dest {
    Body,
    Title,
    Author,
    Skip,
}

#[derive(Clone, Copy)]
struct State {
    dest: Dest,
    bold: bool,
    italic: bool,
    uc: usize,
}

const CP1252_HIGH: [u16; 32] = [
    0x20AC, 0x81, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0x8D, 0x017D, 0x8F,
    0x90, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x9D, 0x017E, 0x0178,
];

pub(crate) fn cp1252(b: u8) -> char {
    let c = if (0x80..0xA0).contains(&b) { CP1252_HIGH[(b - 0x80) as usize] as u32 } else { b as u32 };
    char::from_u32(c).unwrap_or('\u{FFFD}')
}

fn skipped_destination(word: &str) -> bool {
    matches!(
        word,
        "fonttbl" | "colortbl" | "stylesheet" | "pict" | "header" | "footer" | "headerl" | "headerr" | "headerf"
            | "footerl" | "footerr" | "footerf" | "footnote" | "themedata" | "colorschememapping" | "latentstyles"
            | "datastore" | "listtable" | "listoverridetable" | "rsidtbl" | "generator" | "fldinst" | "object"
            | "bkmkstart" | "bkmkend" | "xmlnstbl" | "revtbl" | "private" | "pgptbl" | "mmathPr"
    )
}

struct Out {
    html: String,
    title: String,
    author: String,
    open_b: bool,
    open_i: bool,
    in_para: bool,
    para_has_text: bool,
    high: Option<u16>,
}

impl Out {
    fn sync(&mut self, st: &State) {
        if self.open_b == st.bold && self.open_i == st.italic {
            return;
        }
        if self.open_i {
            self.html.push_str("</i>");
        }
        if self.open_b {
            self.html.push_str("</b>");
        }
        self.open_b = false;
        self.open_i = false;
        if st.bold {
            self.html.push_str("<b>");
            self.open_b = true;
        }
        if st.italic {
            self.html.push_str("<i>");
            self.open_i = true;
        }
    }

    fn close_inline(&mut self) {
        if self.open_i {
            self.html.push_str("</i>");
        }
        if self.open_b {
            self.html.push_str("</b>");
        }
        self.open_b = false;
        self.open_i = false;
    }

    fn end_para(&mut self) {
        self.close_inline();
        if self.in_para {
            self.html.push_str("</p>\n");
        }
        self.in_para = false;
        self.para_has_text = false;
    }

    fn push_char(&mut self, st: &State, c: char) {
        match st.dest {
            Dest::Skip => {}
            Dest::Title => self.title.push(c),
            Dest::Author => self.author.push(c),
            Dest::Body => {
                if !self.in_para {
                    self.html.push_str("<p>");
                    self.in_para = true;
                }
                self.sync(st);
                self.para_has_text = true;
                match c {
                    '&' => self.html.push_str("&amp;"),
                    '<' => self.html.push_str("&lt;"),
                    '>' => self.html.push_str("&gt;"),
                    c => self.html.push(c),
                }
            }
        }
    }

    fn push_unit(&mut self, st: &State, u: u16) {
        if let Some(h) = self.high.take() {
            if (0xDC00..0xE000).contains(&u) {
                let c = 0x10000 + (((h as u32) - 0xD800) << 10) + (u as u32 - 0xDC00);
                if let Some(c) = char::from_u32(c) {
                    self.push_char(st, c);
                }
                return;
            }
        }
        if (0xD800..0xDC00).contains(&u) {
            self.high = Some(u);
            return;
        }
        self.push_char(st, char::from_u32(u as u32).unwrap_or('\u{FFFD}'));
    }
}

pub fn to_html(data: &[u8]) -> Rtf {
    let mut o = Out {
        html: String::new(),
        title: String::new(),
        author: String::new(),
        open_b: false,
        open_i: false,
        in_para: false,
        para_has_text: false,
        high: None,
    };
    let mut stack: Vec<State> = Vec::new();
    let mut st = State { dest: Dest::Body, bold: false, italic: false, uc: 1 };
    let mut skip_chars = 0usize;
    let mut group_start = false;
    let mut star = false;
    let mut i = 0;
    while i < data.len() {
        let b = data[i];
        match b {
            b'{' => {
                stack.push(st);
                group_start = true;
                star = false;
                i += 1;
            }
            b'}' => {
                if let Some(prev) = stack.pop() {
                    st = prev;
                }
                group_start = false;
                i += 1;
            }
            b'\r' | b'\n' => i += 1,
            b'\\' => {
                i += 1;
                let Some(&c) = data.get(i) else { break };
                if c.is_ascii_alphabetic() {
                    let s = i;
                    while i < data.len() && data[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    let word = std::str::from_utf8(&data[s..i]).unwrap_or("");
                    let ps = i;
                    if i < data.len() && data[i] == b'-' {
                        i += 1;
                    }
                    while i < data.len() && data[i].is_ascii_digit() {
                        i += 1;
                    }
                    let param: Option<i32> = std::str::from_utf8(&data[ps..i]).ok().and_then(|p| p.parse().ok());
                    if i < data.len() && data[i] == b' ' {
                        i += 1;
                    }
                    if group_start && (star || skipped_destination(word)) {
                        st.dest = Dest::Skip;
                    } else if group_start && word == "title" {
                        st.dest = Dest::Title;
                    } else if group_start && word == "author" {
                        st.dest = Dest::Author;
                    } else {
                        control(&mut o, &mut st, &mut skip_chars, word, param);
                    }
                    group_start = false;
                    star = false;
                } else {
                    i += 1;
                    match c {
                        b'*' => {
                            star = true;
                            continue;
                        }
                        b'\'' => {
                            let hex = data.get(i..i + 2).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
                            i = (i + 2).min(data.len());
                            if skip_chars > 0 {
                                skip_chars -= 1;
                            } else if let Some(v) = hex {
                                o.push_char(&st, cp1252(v));
                            }
                        }
                        b'~' => o.push_char(&st, '\u{A0}'),
                        b'_' => o.push_char(&st, '\u{2011}'),
                        b'-' | b'|' | b':' => {}
                        b'\\' | b'{' | b'}' => o.push_char(&st, c as char),
                        b'\r' | b'\n' => {
                            if st.dest == Dest::Body {
                                o.end_para();
                            }
                        }
                        _ => {}
                    }
                    group_start = false;
                    star = false;
                }
            }
            _ => {
                group_start = false;
                if skip_chars > 0 {
                    skip_chars -= 1;
                } else if b < 0x80 {
                    o.push_char(&st, b as char);
                } else {
                    o.push_char(&st, cp1252(b));
                }
                i += 1;
            }
        }
    }
    o.end_para();
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let title = o.title.trim().to_string();
    let author = o.author.trim().to_string();
    let html = format!(
        "<html><head><meta charset=\"utf-8\"/><title>{}</title></head><body>\n{}</body></html>",
        esc(&title),
        o.html
    );
    Rtf {
        html,
        title: if title.is_empty() { None } else { Some(title) },
        author: if author.is_empty() { None } else { Some(author) },
    }
}

fn control(o: &mut Out, st: &mut State, skip_chars: &mut usize, word: &str, param: Option<i32>) {
    let on = param != Some(0);
    match word {
        "b" => st.bold = on,
        "i" => st.italic = on,
        "plain" => {
            st.bold = false;
            st.italic = false;
        }
        "uc" => st.uc = param.unwrap_or(1).max(0) as usize,
        "u" => {
            if let Some(n) = param {
                let u = if n < 0 { (n + 65536) as u16 } else { n as u16 };
                o.push_unit(st, u);
                *skip_chars = st.uc;
            }
        }
        "par" | "sect" | "page" => {
            if st.dest == Dest::Body {
                if o.para_has_text {
                    o.end_para();
                } else if o.in_para {
                    o.close_inline();
                }
            }
        }
        "line" => {
            if st.dest == Dest::Body && o.in_para {
                o.sync(st);
                o.html.push_str("<br/>");
            }
        }
        "tab" => {
            for _ in 0..4 {
                o.push_char(st, '\u{A0}');
            }
        }
        "emdash" => o.push_char(st, '\u{2014}'),
        "endash" => o.push_char(st, '\u{2013}'),
        "lquote" => o.push_char(st, '\u{2018}'),
        "rquote" => o.push_char(st, '\u{2019}'),
        "ldblquote" => o.push_char(st, '\u{201C}'),
        "rdblquote" => o.push_char(st, '\u{201D}'),
        "bullet" => o.push_char(st, '\u{2022}'),
        "emspace" | "enspace" => o.push_char(st, '\u{A0}'),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts() {
        let r = to_html(
            br"{\rtf1\ansi{\fonttbl{\f0 Arial;}}{\info{\title My Book}{\author A. Writer}}\pard Hello \b bold\b0  caf\'e9 \u8364?\line next\par {\*\junk skip}Second \i it\i0 .\par}",
        );
        assert_eq!(r.title.as_deref(), Some("My Book"));
        assert_eq!(r.author.as_deref(), Some("A. Writer"));
        assert!(r.html.contains("<p>Hello <b>bold</b> caf\u{e9} \u{20ac}<br/>next</p>"), "{}", r.html);
        assert!(r.html.contains("<p>Second <i>it</i>.</p>"), "{}", r.html);
        assert!(!r.html.contains("Arial") && !r.html.contains("skip"));
    }
}
