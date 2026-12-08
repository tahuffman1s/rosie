# Rosie design language

For an 825 × 1200 portrait e-ink panel at 150 dpi with 16 greys. Quiet chrome, big
covers, good type, black for what matters. Constants live in `rosie_ui::theme`; screens
use those names, never raw numbers.

## Units

- 1 pt = 150/72 px ≈ 2.08 px. 1 mm ≈ 5.9 px.
- Spacing scale (px): `XS 4 · S 8 · M 16 · L 24 · XL 32 · XXL 48`. Screen margin: 40 px
  (≈ 6.8 mm) left and right; content width 745 px.
- Corner radius: 12 px for buttons, cards and fields; 4 px for covers; full (pill) for
  toggles, chips and progress tracks.

## Type

Two families, both OFL and bundled: **Inter** for interface text, **Literata** for book
titles, descriptions and reading. Book titles always in Literata: it marks “this is a
book” without any ornament.

| Role | Family, weight | pt | px |
|---|---|---|---|
| Display (screen titles: “Library”) | Literata SemiBold | 24 | 50 |
| Headline (hero book title) | Literata SemiBold | 20 | 42 |
| Title (section headings, dialog titles) | Inter SemiBold | 14 | 29 |
| Book title in grids and lists | Literata SemiBold | 11.5 | 24 |
| Body (labels, settings rows, descriptions) | Inter Regular (Literata for descriptions) | 12 | 25 |
| Label (buttons, tabs) | Inter Medium | 11 | 23 |
| Caption (author, metadata, status bar) | Inter Regular | 9.5 | 20 |

Line height 1.3 × size for body, 1.15 × for titles. Titles wrap to at most two lines and
end with an ellipsis. Never below 9 pt.

## Grey

Only the panel's own levels (multiples of 17), so flat UI never dithers:

| Name | Value | Use |
|---|---|---|
| `INK` | 0 | text, icons, selected fills, primary buttons |
| `INK_2` | 68 | secondary text (author, captions) |
| `INK_3` | 119 | disabled text, inactive tab icons |
| `LINE` | 170 | dividers, outlines of secondary controls |
| `FILL` | 221 | tracks, chips, pressed-state on white, placeholder covers |
| `PAPER` | 255 | background |

Secondary text never lighter than `INK_2`: e-ink contrast is low already. Photos and
covers are reduced to grey and ordered-dithered (Bayer 8 × 8) to the 16 levels.

## Touch

- Every target at least 9 mm: **56 px** minimum in both directions; primary buttons
  64 px tall. Neighbouring targets at least 8 px apart.
- A tap inverts the touched control at once (A2), then the result is drawn.
- Long press (500 ms): context actions (a book's menu). Swipe left/right (≥ 80 px,
  mostly horizontal): next/previous page of any paged view. Page keys do the same.

## Components

- **Status bar** (40 px): time centred; Wi-Fi and battery right; caption type. A
  2 px `LINE` rule under it only on screens without a header.
- **Tab bar** (bottom, 96 px): Home, Library, Settings; icon over label. Active: `INK`
  icon and label with a 4 px black bar on top; inactive `INK_2` (not lighter: contrast).
- **Header**: Display title left, up to two icon buttons right (search, more). Back
  screens: chevron + title in Title type.
- **Buttons**: primary = black fill, white Label text; secondary = 2 px `INK` outline;
  quiet = text only, underlined on press.
- **Segmented control / tabs** (view switcher: Grid · List · Authors · Series): pill
  group, selected segment black with white text, others text on `FILL`.
- **Toggle**: 64 × 36 pill; on = black with white knob, off = `FILL` track with 2 px
  `INK` outline knob.
- **Slider**: 8 px `FILL` track, black filled part, 32 px black knob; − and + icon
  buttons at the ends step by 5; tapping the track jumps there.
- **Progress**: 6 px pill, black on `FILL`, with “42 %” in caption type.
- **Lists**: rows ≥ 72 px, 1 px `LINE` dividers inset by the margin, chevron for
  drill-down. **No scrolling anywhere**: lists and grids are paged, with a pager row
  (‹ Page 2 of 7 ›) at the bottom.
- **Covers**: aspect 2:3, 4 px radius, 1 px `INK_2` outline (white covers need an
  edge). Missing cover: `FILL` with the title in Literata, centred.

## Icons

Vector line icons on a 24-unit grid, 2 units stroke (≈ 3.3 px at 40 px), round caps and
joins, drawn by tiny-skia at any size (default 40 px, inside a 56 px target). Set:
home, library, settings, search, back, forward, chevron-right, close, more, sort,
filter, grid, list, author, series, sun, warmth, wifi, wifi-off, battery (with level),
charging, check, bookmark, book, plus, minus.

## Refresh

New screen: GL16 of the whole screen; every 10th screen change or on leaving a book:
GC16 full. Pressed feedback: A2 of the control. Changes that are black and white only:
DU; anything with greys: GL16. The planner merges overlapping or near (≤ 16 px) dirty
rects and goes full-screen when they cover more than 60 % of it.
