# Workstream B: UI and app

Design language: `B-design.md` (constants in `rosie_ui::theme`).

## What exists

- **rosie-ui**
  - `canvas`: an 8-bit grey canvas. Shapes come from tiny-skia, composited as coverage. Images are scaled and dithered to 16 levels (Bayer 8×8).
  - `text`: cosmic-text with the bundled Inter and Literata, embedded in the binary. It wraps text and truncates it with an ellipsis.
  - `icons`: 28 vector line icons.
  - `widget/`: a retained tree with layout and widgets. Layout: flex row and column, grid, padding, overlay, tappable. Widgets: button, toggle, slider, segmented, tab bar, status bar, header, list row, progress, image, pager. Each widget does its own hit testing; `page_range` handles paging.
  - `refresh`: the planner. It diffs frames into merged dirty rects and picks a waveform: DU or GL16 by content, A2 for a press, GL16 for a new screen, and GC16 for every 10th screen, every Nth page and leaving a book.
  - `gesture`: tap, long press (500 ms), swipe (80 px) and cancel.
- **assets/fonts**: Inter 4.1 and Literata 3.103 as static TTFs, with their OFL licenses. `fetch.sh` re-downloads them, pinned by sha256.
- **app** (`rosie`), elm-like: `view` → `render` → `plan` → `present`. The pressed control is inverted (A2) before the result is drawn.
  - Screens: Home, Library (grid, list, authors, author, series, series books, sort sheet, filter chips, paging by swipe or page keys), Details, Settings (light toggle, brightness and warmth sliders through `Light`), Wi-Fi (mock), About, and a Reader placeholder.
  - All mock data is in `app/src/mock.rs` (books, queries, procedural covers), except the Wi-Fi networks, which are in `app.rs`.

## Testing

```
export CARGO_TARGET_DIR=target/B
cargo test -p rosie-ui -p rosie
cargo run -p rosie -- --sim target/B/screens        # one PNG per screen
cargo build --release --target armv7-unknown-linux-musleabihf -p rosie   # 5.5 MB static
```

The app tests drive taps, swipes and keys through `SimState.script` and check the screen state and the refreshes. The rosie-ui tests also write sample sheets: `target/B/{ui-sample,icons,widgets,covers}.png`.

## Open

- Swap `mock` for the rosie-library types once workstream C publishes them.
- Wi-Fi is a mock until the platform's Wi-Fi module exists.
- Search does nothing yet.
- The clock is UTC on the device: there is no Clock trait in the contract yet.
- The series fan shows only slivers of the back covers.
- The grid pager sits tight under the second row.
- Every redraw renders the whole tree: measure it on the device (covers are already cached).
- `rosie-ui` has clippy lints to clean up.
- Proposed contract additions: a `Clock` (local time, zone) in `Platform`.
