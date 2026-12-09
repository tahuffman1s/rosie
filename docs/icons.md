# Icons

Rosie's icons are Heroicons v2.2.0 (MIT, Tailwind Labs), vendored unmodified in
`assets/icons/heroicons/{outline,solid}` (24 px set, all 324 icons each), plus ten of our own
in the same style in `assets/icons/eros/` (AGPL-3.0-or-later). Notices: `THIRD_PARTY_NOTICES.md`.

## Brand icons

`assets/icons/brand/` holds our own work (AGPL-3.0-or-later): `rosie.svg` is Rosie's brand icon
(it has no natural place in the UI yet, as Rosie is not an entry in its own Apps grid) and
`app-placeholder.svg` (a Heroicons squares glyph, MIT, in a rounded tile) is shown for apps
without an icon. Both are rasterised at run time by `rosie_ui::svg::render_grey`.

## App icons (run-time SVG)

App icons (`app.toml` `icon`, store `icon_svg`) may be SVG. These cannot be converted at build
time, so `rosie_ui::svg::render_grey(svg, px)` uses resvg 0.47 (default features off: no text,
no fonts, no raster images; same tiny-skia 0.12 as the canvas) and renders an integer `px`
square over white to 8-bit grey; the canvas dithers it to 16 levels. Rosie renders at the size
used (144 px grid, 72 px store list), cached per size.

## Rendering

`crates/rosie-ui/build.rs` parses every SVG at **build time** with `usvg` (a build-dependency,
default features off: no text, no fonts) and writes `$OUT_DIR/icons_gen.rs`: per icon and style
a list of `Shape`s (path segments move/line/cubic/close, quads raised to cubics, coordinates
as i16 in 1/256 units of the 24-unit viewBox) with paint (stroke width, cap, join, or fill
rule). At run time `icons::draw` builds tiny-skia paths from those constants, scaled from the
24-unit viewBox into an integer-sized square whose origin is a whole pixel, and strokes or
fills them through `Canvas` (the same anti-aliasing and 16-level pipeline as everything else).

Why: no SVG parser or rasteriser cache in the binary, vector so sharp at every size, no
start-up cost. Size: all 648 vendored icons (outline + solid) add about 176 KiB to the
stripped ARM binary (19,404,932 -> 19,585,156 bytes; it embeds MuPDF).

Strokes are 1.5 units (Heroicons outline) scaled by size, but never below 1.5 device pixels
(`MIN_STROKE_PX`), so icons under 24 px (status bar) keep a readable line.

## API (`rosie_ui::icons`)

- `draw(c, Icon, rect, grey)`: outline. `draw_solid(...)`, `draw_style(c, icon, Style, rect, grey)`.
- `Icon::Hero(&'static str)`: any vendored icon by name through the same calls.
- `by_name(&str) -> Option<IconData>`, `names()`, `draw_named(c, name, Style, rect, grey) -> bool`.
- `Icon::name()` gives the name a variant draws. A missing solid variant falls back to outline.

## Outline and solid

Outline everywhere; solid for selected or active state: the current tab of the tab bar
(`TabBar`), quick-settings tiles that are on (`app/src/quick.rs`), and the reader's tool tiles
that are on (`app/src/readx/ui.rs`).

## Variant -> icon

| Icon | name | | Icon | name |
|---|---|---|---|---|
| Home | home | | Eye | eye |
| Library | building-library | | EyeOff | eye-slash |
| Settings | cog-6-tooth | | ChevronDown | chevron-down |
| Search | magnifying-glass | | Airplane | eros: airplane-mode |
| Back | chevron-left | | Rotate | arrow-path-rounded-square |
| Forward, ChevronRight | chevron-right | | Refresh | arrow-path |
| Close | x-mark | | Moon | moon |
| More | ellipsis-horizontal | | Font | eros: font |
| Sort | bars-arrow-down | | Apps | squares-plus |
| Filter | funnel | | Store | building-storefront |
| Grid | squares-2x2 | | Download | arrow-down-tray |
| List | list-bullet | | Trash | trash |
| Author | user | | Link | link |
| Series | rectangle-stack | | Clock | clock |
| Sun | sun | | Globe | globe-alt |
| Warmth | fire | | Note | pencil-square |
| Wifi | wifi | | Highlight | eros: highlight |
| WifiOff | eros: wifi-off | | Dictionary | language |
| Battery(pct) | battery-0 + runtime level bar | | ZoomIn / ZoomOut | magnifying-glass-plus / -minus |
| Charging | bolt | | Crop | eros: crop |
| Check | check | | Columns | view-columns |
| Bookmark | bookmark | | Contrast | eros: contrast |
| Book | book-open | | Export | arrow-up-on-square |
| Plus / Minus | plus / minus | | Stats | chart-bar |
| Backspace | backspace | | Star | star |
| Shift | eros: shift | | Power | power |
| ShiftLock | eros: shift-lock | | Lock | lock-closed |
| Enter | arrow-turn-down-left | | TextSmaller / TextLarger | eros: text-smaller / text-larger |
| Reader "Go to" tile | Hero("hashtag") (no variant) | | | |

## Adding an icon

- A Heroicon: it is already vendored; use `Icon::Hero("name")` or add a variant and its line in
  `Icon::name` (`icons.rs`) and in the table above, and add it to the test list in `icons.rs`.
- Your own: put a 24x24 SVG in `assets/icons/eros/outline/<name>.svg` (optionally
  `solid/<name>.svg`) with `fill="none" stroke="currentColor" stroke-width="1.5"` and round
  caps and joins, using paths, rects or circles only. The name must not repeat a Heroicons
  name. build.rs picks it up on the next build (the lookup test covers every file).
- Upgrading Heroicons: replace the two folders from the new tarball, update
  `assets/icons/heroicons/README.md` (tag, sha256) and `THIRD_PARTY_NOTICES.md`.
- Contact sheet: `ICONS_SHEET=/path/sheet.png cargo test -p rosie-ui icons_sheet`.
