# Workstream B: UI and app

Design language: `B-design.md` (constants in `rosie_ui::theme`).

## What exists

- **rosie-ui**
  - `canvas`: an 8-bit grey canvas. Shapes come from tiny-skia, composited as coverage. Images are scaled and dithered to 16 levels (Bayer 8×8).
  - `text`: cosmic-text with the bundled Inter and Literata, embedded in the binary. It wraps text and truncates it with an ellipsis.
  - `icons`: 35 vector line icons (incl. backspace, shift, shift-lock, enter, eye, eye-off, chevron-down).
  - `widget/`: a retained tree with layout and widgets. Layout: flex row and column, grid, padding, overlay, tappable. Widgets: button, toggle, slider, segmented, tab bar, status bar, header, list row, progress, image, pager, on-screen keyboard (`keyboard`: QWERTY, shift/caps, symbols page, `KeyboardState::apply`) and one-line `text_field` (focus caret, masked, trailing icon). Each widget does its own hit testing; `page_range` handles paging.
  - `refresh`: the planner. It diffs frames into merged dirty rects and picks a waveform: DU or GL16 by content, A2 for a press, GL16 for a new screen, and GC16 for every 10th screen, every Nth page and leaving a book.
  - `gesture`: tap, long press (500 ms), swipe (80 px) and cancel.
- **assets/fonts**: Inter 4.1 and Literata 3.103 as static TTFs, with their OFL licenses. `fetch.sh` re-downloads them, pinned by sha256.
- **app** (`rosie`), elm-like: `view` → `render` → `plan` → `present`. The pressed control is inverted (A2) before the result is drawn.
  - Screens: Home, Library (grid, list, authors, author, series, series books, sort sheet, filter chips, paging by swipe or page keys), Details, Search, Reader (with its menu and Contents), Settings (light toggle, brightness and warmth sliders through `Light`), Wi-Fi (mock), About.
  - Real data: `App` opens `rosie_library::Library` from `p.system.paths()` (books = `paths.books`; database and thumbnails under `paths.data`; the data, logos and boot-assets folders are excluded from the scan) and scans at start. Screens use the library's `Book`, `BookId`, `Sort` and `Status`; the UI's `Filter` is filtered from `all(sort)`; query results are cached until `App::changed()`. Covers are the grey thumbnails, cached by (id, w, h); no cover gives a placeholder (FILL, title in Literata). Mark as finished uses `set_status`. The status bar clock is `p.clock.local()`.
  - Reader (`screens/reader.rs`): `rosie_reader::Document`, Reflow 825×1200 at 150 dpi, Literata written to `paths.data` once. Tap zones: left third back, right two thirds forward, top band or centre open the menu (back, title, "Page n of m", progress, Contents, text size − / +, which relayouts and keeps the place). Keys and swipes turn pages. A turn is `Change::Book`, leaving is `Change::LeaveBook`. Progress and location are saved with `set_progress` on each turn and on leaving (only if the page moved); reopening restores the place. The next page is rendered ahead while the panel updates. A book that fails to open shows a message, not a panic. Contents is a paged list (no scrolling) that jumps to a chapter's page.
  - Search (`screens/search.rs`): `text_field` and `keyboard` from rosie-ui; `Library::search` runs on each key; results are list rows (cover, title, byline), 5 per page with the keyboard and 8 without (Enter hides it); a tap opens Details.
  - `app/src/mock.rs` is a demo-library generator: `write_demo_library(dir)` writes 36 small valid EPUBs (OPF with title, creator, calibre series, subjects; XHTML chapters; nav and NCX; a procedural cover PNG) with deterministic mtimes; `apply_demo_state` sets reading and finished states.

## Testing

```
export CARGO_TARGET_DIR=target/B
cargo test -p rosie-ui -p rosie
cargo run -p rosie -- --sim target/B/screens        # one PNG per screen, from a demo library in a temp root
cargo build --release --target armv7-unknown-linux-musleabihf -p rosie   # 5.5 MB static
```

The app tests drive taps, swipes and keys through `SimState.script` and check the screen state and the refreshes. Each test has its own platform root (`sim::headless_in`) with the demo library, so they run in parallel. The rosie-ui tests also write sample sheets: `target/B/{ui-sample,icons,widgets,covers}.png`.

## Open

- Wi-Fi is a mock until the platform's Wi-Fi module exists.
- The reader's text size is not saved; the margin and line spacing are fixed. There is no search inside a book yet.
- A page is dithered to 16 levels by the canvas, so reflowed text has a faint pattern; check on the device.
- `added` in the library is the scan time, so the demo's "Recently added" order and the sim's Library order depend on directory order (the PNGs of the Library can differ between runs).
- The series fan shows only slivers of the back covers.
- The grid pager sits tight under the second row.
- Every redraw renders the whole tree: measure it on the device (covers are already cached).
- `rosie-ui` has clippy lints to clean up.
