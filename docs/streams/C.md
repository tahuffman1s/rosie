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
`toc`, `location(page) -> Location`, `page_of(&Location)`, `search`, `metadata`,
`meta() -> Meta { title, authors, language, publisher, description }`,
`cover(w, h) -> GreyImage` (first page with ink, fit to w x h), and
`supported_extensions()`.
`Location` is `chapter:offset` as a string; store it with `Library::set_progress`.
`Reflow`: size, dpi, font size, margin, line spacing, font file.

## What exists: reader controls (`crates/rosie-reader/src/view.rs`, "Reader controls" in csrc/shim.c)

All on `Document`; rects are pixels of a plain `render(page, w, h)`. Words, links and
views need MuPDF text (PDF, EPUB, ...); DjVu and comics give empty lists, and for DjVu
`render_view` only applies gamma, contrast and landscape.

- `words(page, w, h) -> Vec<Word { text, rect }>` (reading order), `word_at(.., x, y)`,
  `text_in(.., from, to) -> (text, line rects)` for selection highlights.
- `links(..) -> Vec<Link { rect, target: Page(n) | Uri(s), target_y }>` (`target_y`: 0..1 of
  the target page height, set for footnote-like destinations); `link_text(&link, max_chars)`
  reads the text from there (footnote popup; empty for `Uri`).
- `content_bbox(page) -> (left, top, right, bottom)` fractions of the page (auto-crop,
  measured on a 400 px render, small padding).
- `render_view(page, w, h, &View) -> GreyImage`, exactly w x h. `View { fit: Page|Width|Height,
  zoom, pan, crop: None|Auto|Manual{left,top,right,bottom}, columns 1|2, column 0|1, gamma,
  contrast, landscape }`. `pan` is 0..1 of the scrollable distance (0,0 = top left) and only
  matters where the zoomed page is larger than the screen. `columns = 2` splits the cropped
  page in halves, one per screen, zoomed to width. `gamma`: v^(1/gamma); `contrast` about
  mid grey. `landscape`: laid out for h x w, rotated 90 degrees clockwise. `View::default()`
  equals `render`.
- `is_fixed_layout()`; `Document::open_pdf_reflowed(path, &Reflow)`: text lines to simple HTML
  (paragraphs from blocks, gaps and indents; headings by font size against the body size;
  running heads and page numbers dropped; hyphenation joined; images not kept), then laid
  out like an EPUB (relayout, Locations, search, words work). Refuses PDFs without text.
- Tests: `tests/view.rs` (fixture PDFs built in the test); `ROSIE_SCREENS=<dir>` writes PNGs.

## State

- **rosie-library** works and is tested (20 tests): recursive scan (skips hidden folders
  and `Config.exclude`) with mtime and size change detection. `Format`: Epub, Pdf, Cbz,
  Cbr, Fb2, Fbz (.fbz, .fb2.zip), Mobi, Azw3 (.azw, .azw3), Txt, Html, Rtf, Docx, Odt,
  Djvu. Metadata: `metadata.calibre`, `metadata.opf` sidecar, then the file (EPUB OPF,
  FB2/FBZ, MOBI/AZW3 EXTH, DOCX core.xml, ODT meta.xml, HTML title/meta, RTF info, CBZ
  ComicInfo.xml); TXT, CBR, DJVU by file name ("Author - Title", underscores).
  Covers: `cover.jpg` next to the book, EPUB, CBZ, FB2/FBZ, MOBI/AZW3 EXTH, DOCX/ODT
  thumbnails (JPEG, PNG, GIF, WebP); otherwise the first page through rosie-reader
  (not for TXT, HTML, RTF). Saved as grey PNG thumbnails; SQLite; all queries; reading state.
- **rosie-reader** runs on MuPDF 1.26.7, built from source by `build.rs`: the tarball
  is pinned by sha256 and cached in `crates/rosie-reader/.cache/`, or
  `ROSIE_MUPDF_TARBALL` points to a local copy. A C shim in `csrc/` wraps
  `fz_try`. libarchive 3.8.1 (BSD-2-Clause, pinned the same way,
  `ROSIE_LIBARCHIVE_TARBALL`) is built by its own `configure` with only the RAR4/RAR5
  readers (no zlib, crypto, iconv, xml) and linked into MuPDF for CBR. Tested (14
  tests): PDF, EPUB, CBZ, CBR (RAR4 stored), MOBI (+ `.azw`/`.azw3` names, EXTH
  metadata), FB2, FBZ / `.fb2.zip`, TXT, HTML/XHTML, DOCX, ODT, RTF, KF8; rendering; relayout;
  TOC; locations; search; covers; a user font. The static ARM example
  `examples/render.rs` is 5.6 MB.
- How a file is opened (`src/imp.rs`, `plans`): by extension first (RTF goes through
  `src/rtf.rs`, a pure-Rust RTF to HTML converter, then MuPDF from memory; FBZ takes
  the `.fb2` entry out of the zip in the shim; Kindle names and CBR force MuPDF's
  `mobi` / `cbz` handler), then MuPDF's own extension and content sniffing, then RTF
  and zip-with-fb2 sniffing. MOBI title, author, language, publisher, description come
  from EXTH (`src/mobi.rs`) because MuPDF ignores them.
- Backends: `Document` wraps `enum Backend` in `src/lib.rs`; a DjVu backend
  (`rosie-djvu`) adds a variant there and one arm per method of `impl Document`
  (the `backend!` macro for `&self` methods, `relayout` by hand), plus an extension
  check at the top of `Document::open`.
- Format limits:
  - AZW3 / KF8 (`src/kf8.rs`, derived from KindleUnpack, GPL-3.0; see the attribution at the top of the file): PalmDOC text with
    trailing entries stripped, FDST flows, SKEL/FRAG indexes rebuild the XHTML parts,
    `kindle:embed/flow/pos` links rewritten, EXTH to OPF, NCX index to the TOC; the
    result is a stored-zip EPUB opened by MuPDF from memory. Used for pure KF8 files and
    for the KF8 half of combined files (falls back to the MOBI6 half if that fails).
    Not supported, with a clear `Error::Open`: HUFF/CDIC compression and DRM. Dropped:
    embedded fonts, KF8 TOC nesting (flat), `kindle:pos` offsets inside a part (links go
    to the part). Tested only on a generated KF8 file, not on a real Kindle book.
  - ODT (`src/odt.rs`): content.xml to HTML (paragraphs, headings, bold/italic from
    styles, lists as bullets, tables, links, images as data URIs), meta.xml metadata.
    XLSX/PPTX: whatever MuPDF's office handler does. DOCX needs
    `word/_rels/document.xml.rels` to exist.
  - CB7 (7-zip) is not built (needs lzma). Compressed RAR4/RAR5 is read by libarchive's
    own decoders; the test fixture uses stored entries.
  - FB2 starts with a blank page; `cover()` skips it.
- Open:
  - Page-render covers are the full 825x1200 page scaled down (white margins included).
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
