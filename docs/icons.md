# Icons

Rosie's icons are Heroicons v2.2.0 (MIT, Tailwind Labs), vendored unmodified in
`assets/icons/heroicons/{outline,solid}` (24 px set, all 324 icons each). Every icon in the
interface is a Heroicon; Rosie draws none of its own. Notices: `THIRD_PARTY_NOTICES.md`.

## Brand icons

`assets/icons/brand/` holds our own work (AGPL-3.0-or-later): `rosie.svg` is Rosie's brand icon
(it has no natural place in the UI yet, as Rosie is not an entry in its own Apps grid) and
`app-placeholder.svg` (a Heroicons squares-2x2 glyph, MIT, in the app tile below) is shown for apps
without an icon. Both are rasterised at run time by `rosie_ui::svg::render_grey`.

## App icons (run-time SVG)

App icons (`app.toml` `icon`, store `icon_svg`) may be SVG. These cannot be converted at build
time, so `rosie_ui::svg::render_grey(svg, px)` uses resvg 0.47 (default features off: no text,
no fonts, no raster images; same tiny-skia 0.12 as the canvas) and renders an integer `px`
square over white to 8-bit grey; the canvas dithers it to 16 levels. Rosie renders at the size
used (144 px grid, 72 px store list), cached per size.

### Tile template (every app icon follows it exactly)

Outlined style like khome: a white rounded tile with a dark border and a dark Heroicons
outline glyph. Never a filled dark tile. Tile 96x96 viewBox, border 3 units (about 3 % of the
size), corner radius 18, glyph box 60x60 at (18,18) (the 24-unit Heroicon scaled by 2.5, stroke
1.5 so 3.75 units), ink `#111111`, paper `#ffffff`. Only the `<path>` data changes, copied from
`assets/icons/heroicons/outline/<name>.svg` (keep the credit comment):

```svg
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 96 96" width="96" height="96">
<!-- glyph from Heroicons v2.2.0 (MIT, Tailwind Labs) -->
<rect x="1.5" y="1.5" width="93" height="93" rx="18" fill="#ffffff" stroke="#111111" stroke-width="3"/>
<g transform="translate(18 18) scale(2.5)" fill="none" stroke="#111111" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M2.25 12.75V12A2.25 2.25 0 0 1 4.5 9.75h15A2.25 2.25 0 0 1 21.75 12v.75m-8.69-6.44-2.12-2.12a1.5 1.5 0 0 0-1.061-.44H4.5A2.25 2.25 0 0 0 2.25 6v12a2.25 2.25 0 0 0 2.25 2.25h15A2.25 2.25 0 0 0 21.75 18V9a2.25 2.25 0 0 0-2.25-2.25h-5.379a1.5 1.5 0 0 1-1.06-.44Z"/></g>
</svg>
```

Glyphs in use: terminal command-line, calendar calendar-days, notes pencil-square, files
folder, localsend paper-airplane, buttons adjustments-horizontal, a reader book-open, no icon
squares-2x2. The simulator's fake apps use the same files (`app/src/apps/fixtures`).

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
| Search | magnifying-glass | | Airplane | paper-airplane |
| Back | chevron-left | | Rotate | arrow-path-rounded-square |
| Forward, ChevronRight | chevron-right | | Refresh | arrow-path |
| Close | x-mark | | Moon | moon |
| More | ellipsis-horizontal | | Font | h1 |
| Sort | bars-arrow-down | | Apps | squares-plus |
| Filter | funnel | | Store | building-storefront |
| Grid | squares-2x2 | | Download | arrow-down-tray |
| List | list-bullet | | Trash | trash |
| Author | user | | Link | link |
| Series | rectangle-stack | | Clock | clock |
| Sun | sun | | Globe | globe-alt |
| Warmth | fire | | Note | pencil-square |
| Wifi | wifi | | Highlight | paint-brush |
| WifiOff | signal-slash | | Dictionary | language |
| Battery(pct) | battery-0 + runtime level bar | | ZoomIn / ZoomOut | magnifying-glass-plus / -minus |
| Charging | bolt | | Crop | scissors |
| Check | check | | Columns | view-columns |
| Bookmark | bookmark | | Contrast | adjustments-vertical |
| Book | book-open | | Export | arrow-up-on-square |
| Plus / Minus | plus / minus | | Stats | chart-bar |
| Backspace | backspace | | Star | star |
| Shift | arrow-up | | Power | power |
| ShiftLock | chevron-double-up | | Lock | lock-closed |
| Enter | arrow-turn-down-left | | TextSmaller / TextLarger | minus-circle / plus-circle |
| Reader "Go to" tile | Hero("hashtag") (no variant) | | | |

## Adding an icon

- A Heroicon: it is already vendored; use `Icon::Hero("name")` or add a variant and its line in
  `Icon::name` (`icons.rs`) and in the table above, and add it to the test list in `icons.rs`.
- Upgrading Heroicons: replace the two folders from the new tarball, update
  `assets/icons/heroicons/README.md` (tag, sha256) and `THIRD_PARTY_NOTICES.md`.
- Contact sheet: `ICONS_SHEET=/path/sheet.png cargo test -p rosie-ui icons_sheet`.
