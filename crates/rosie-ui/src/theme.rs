//! The design language in constants (docs/streams/B-design.md). Screens use these names.

/// Device pixels per inch the constants are designed for.
pub const DPI: f32 = 150.0;

/// Points to pixels at 150 dpi.
pub const fn pt(p: f32) -> f32 {
    p * DPI / 72.0
}

// Greys: the panel's own levels (multiples of 17).
pub const INK: u8 = 0;
pub const INK_2: u8 = 68;
pub const INK_3: u8 = 119;
pub const LINE: u8 = 170;
pub const FILL: u8 = 221;
pub const PAPER: u8 = 255;

// Spacing (px).
pub const XS: i32 = 4;
pub const S: i32 = 8;
pub const M: i32 = 16;
pub const L: i32 = 24;
pub const XL: i32 = 32;
pub const XXL: i32 = 48;
/// Left and right screen margin.
pub const MARGIN: i32 = 40;

// Sizes (px).
pub const TARGET: u32 = 56;
pub const BUTTON_H: u32 = 64;
pub const STATUS_H: u32 = 40;
pub const TABBAR_H: u32 = 96;
pub const ROW_H: u32 = 72;
pub const ICON: u32 = 40;
pub const RADIUS: f32 = 12.0;
pub const COVER_RADIUS: f32 = 4.0;

/// Type roles (docs/streams/B-design.md, "Type").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    /// Inter: interface text.
    Sans,
    /// Literata: book titles, descriptions, reading.
    Serif,
    /// JetBrains Mono NL (no ligatures): code, terminals, columns of digits. Regular and
    /// Bold only; every glyph has the same advance.
    Mono,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub family: Family,
    /// Size in points (converted with `pt`).
    pub size_pt: f32,
    /// CSS weight: 400 regular, 500 medium, 600 semibold, 700 bold.
    pub weight: u16,
    pub italic: bool,
    /// Line height as a multiple of the size.
    pub line_height: f32,
    pub color: u8,
}

impl TextStyle {
    pub const fn new(family: Family, size_pt: f32, weight: u16, line_height: f32) -> Self {
        TextStyle { family, size_pt, weight, italic: false, line_height, color: INK }
    }
    pub const fn color(mut self, c: u8) -> Self {
        self.color = c;
        self
    }
    /// The same style in another family (`BODY.family(Family::Mono)`).
    pub const fn family(mut self, f: Family) -> Self {
        self.family = f;
        self
    }
    pub const fn weight(mut self, w: u16) -> Self {
        self.weight = w;
        self
    }
    pub const fn italic(mut self) -> Self {
        self.italic = true;
        self
    }
    pub fn px(&self) -> f32 {
        pt(self.size_pt)
    }
}

pub const DISPLAY: TextStyle = TextStyle::new(Family::Serif, 24.0, 600, 1.15);
pub const HEADLINE: TextStyle = TextStyle::new(Family::Serif, 20.0, 600, 1.15);
pub const TITLE: TextStyle = TextStyle::new(Family::Sans, 14.0, 600, 1.2);
pub const BOOK_TITLE: TextStyle = TextStyle::new(Family::Serif, 11.5, 600, 1.15);
pub const BODY: TextStyle = TextStyle::new(Family::Sans, 12.0, 400, 1.3);
pub const BODY_SERIF: TextStyle = TextStyle::new(Family::Serif, 12.0, 400, 1.4);
pub const LABEL: TextStyle = TextStyle::new(Family::Sans, 11.0, 500, 1.2);
pub const CAPTION: TextStyle = TextStyle::new(Family::Sans, 9.5, 400, 1.3).color(INK_2);
/// Monospace text at body size (JetBrains Mono NL).
pub const MONO: TextStyle = TextStyle::new(Family::Mono, 11.0, 400, 1.25);
