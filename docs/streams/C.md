# Workstream C: library and reader

## Public API (stable contract for the UI)

**rosie-library** (`crates/rosie-library/src/lib.rs`): `Library::open(Config)`, `scan()`
(incremental), `book(id)`, `continue_reading(n)`, `recently_added(n)`, `all(Sort)`
(`Recent | Title | Author | Added`), `authors()`/`by_author`, `series()`/`by_series`
(series order), `tags()`/`by_tag`, `search(q)`, `set_progress(id, p, location)`,
`location(id)`, `set_status`. `Book`: id, title, sort_title, authors, series (name +
index), tags, language, format, path, cover_thumb / cover_hero (grey PNG paths),
added, last_read, progress 0..1, status New/Reading/Finished. `Config.thumbs`
(`ThumbSizes { grid, hero }`) sets the thumbnail sizes.

**rosie-reader** (`crates/rosie-reader/src/lib.rs`): `Document::open(path, &Reflow)`,
`relayout`, `page_count`, `render(page, w, h) -> GreyImage` (8-bit grey),
`toc`, `location(page) -> Location`, `page_of(&Location)`, `search`, `metadata`.
`Location` is `chapter:offset` as a string; store it with `Library::set_progress`.
`Reflow`: size, dpi, font size, margin, line spacing, font file.

## State

- **rosie-library** works and is tested (11 tests): recursive scan with mtime and size
  change detection; metadata from `metadata.calibre`, then a `metadata.opf`
  sidecar, then EPUB OPF, then FB2; covers from `cover.jpg` next to the book, EPUB,
  CBZ or FB2, saved as grey PNG thumbnails; SQLite (rusqlite, bundled); all queries;
  reading state.
- **rosie-reader** runs on MuPDF 1.26.7, built from source by `build.rs`: the tarball
  is pinned by sha256 and cached in `crates/rosie-reader/.cache/`, or
  `ROSIE_MUPDF_TARBALL` points to a local copy. A C shim in `csrc/` wraps
  `fz_try`. Tested (7 tests): PDF, EPUB and CBZ open; rendering; relayout; TOC;
  locations; search; a user font. The static ARM example
  `examples/render.rs` is 5.4 MB.
- Open:
  - No PDF or MOBI covers yet; they should come through rosie-reader.
  - GIF and WebP covers are not decoded.
  - Editing `metadata.calibre` or a sidecar on its own does not trigger a rescan of
    the book.
  - A sidecar or `cover.jpg` is used only when the book is alone in its folder.
  - Group queries and search filter in Rust after loading all rows; fine for a few
    thousand books.
  - Nothing has run on the device yet.

## Testing

`export CARGO_TARGET_DIR=target/C; cargo test -p rosie-library -p rosie-reader`

ARM: set `CC_/CXX_/AR_armv7_unknown_linux_musleabihf` to
`../eros/third_party/armv7-musl/bin/arm-linux-{gcc,g++,ar}`, then
`cargo build --release --target armv7-unknown-linux-musleabihf -p rosie-reader --example render`.
