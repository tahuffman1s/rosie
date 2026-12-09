# Workstream D: Calibre and updates

Build with `export CARGO_TARGET_DIR=target/D`.

## rosie-calibre (wireless device, round 1: done)

Device side of Calibre's smart-device protocol (calibre
`src/calibre/devices/smart_device_app/driver.py`; KOReader's `calibre.koplugin` as second
reference). Blocking std sockets, no async.

- `discover(cfg, timeout)`: UDP probe to driver.py's `BROADCAST_PORTS`, parses
  `calibre wireless device client (on host);csport,port`.
- `run_session(addr, cfg, store, stop, on_event)`: handshake (SHA-1 password hash),
  device info, space, book count/list (cached by lpath, read status for the
  `isReadSyncCol`/`isReadDateSyncCol` columns), SEND_BOOK (+ cover from the thumbnail),
  SEND_BOOK_METADATA, DELETE_BOOK, GET_BOOK_FILE_SEGMENT, NOOP sub-requests, ejecting.
  `appName` "Rosie", ccVersion 128.
- Storage is the `DeviceStorage` trait (`src/storage.rs`), for workstream C to implement
  over `rosie-library`. `CalibreBook { lpath, metadata }` keeps Calibre's JSON verbatim.
  `DirStorage` is a directory-backed implementation (tests, fallback).
- Tests: `cargo test -p rosie-calibre`. `tests/fake_calibre.py` is a fake Calibre server
  following driver.py (stdlib Python, run with `-I`); `tests/session.rs` runs a full
  session against it (discovery, list with seeded read state, send two books, update
  metadata, fetch a book back, delete, eject) and a wrong-password session.
- Open: collections; `willAskForUpdateBooks`; sync type 2 (first column sync); cover
  generation for books without a Calibre thumbnail; not yet tried against a real Calibre
  (the lead can: Calibre → Connect/share → Start wireless device connection, then
  `discover` + `run_session` from a sim build).

## Calibre round 2 (B3): content server, app page

- `rosie-calibre::Server` (`src/server.rs`, ureq): `/ajax/library-info`, `/ajax/categories`,
  category items, `/ajax/search` + `/ajax/books`, `/get/thumb|cover`, `/get/<FMT>/<id>`;
  `download` streams the best format (EPUB, KEPUB, AZW3, FB2, MOBI, PDF...) into a
  `DirStorage` with Calibre metadata and cover. Basic auth only. Test: `tests/server.rs`
  (std TCP fake server).
- `DirStorage` writes `metadata.calibre` and `.driveinfo.calibre`; `Event::Receiving`
  gives "title n of m"; `set_read_states` hands the app's reading state to a session.
- rosie-library: `metadata.calibre` is also read from a folder directly below the books
  root, and changed sidecar metadata updates unchanged books on scan.
- App: `app/src/cal.rs` + `cal/` (state, worker threads polled by `tick`, pages, sim shots,
  tests). Prefs `calibre.*`. Read flags changed in Calibre are applied to the library after
  a session; finished books are sent to Calibre as read.
- Open: OPDS, digest auth, collections through `SEND_BOOKLISTS`, progress has no Calibre
  column (only read flag and date), real-Calibre and on-device tests.

## rosie-update (app updates, round 1: done)

- Package: `rosie-<ver>-<target>.tar.gz`, `manifest.json` first (name, version, target,
  files with sha256, optional min_previous), plus a minisign detached signature
  `<pkg>.minisig` (crate `minisign`, ISC). Verified before extracting; rejects `..`,
  absolute paths, links, unlisted files, sha256 mismatches.
- Fetch: `latest_release(api_base, repo)` (GitHub REST), `download`. ureq 2 + rustls
  (ring) + webpki-roots; builds static for armv7 musl (set
  `CC_armv7_unknown_linux_musleabihf`/`AR_...` to the eros Bootlin `arm-linux-gcc`/`-ar`
  to be explicit).
- Layout under a root (device: `/mnt/ext1/rosie`): `versions/<ver>/`, `state.json`
  (atomic writes). Keeps current, previous, pending; prunes the rest.
- Release key: `RELEASE_PUBLIC_KEY` (secret in the GH secret `ROSIE_SIGNING_KEY`).
- Rollback: `Updater::stage` → `launch_choice` (launcher, before each start; pending
  gets `MAX_TRIES` = 3 starts, then is marked bad and current runs) → `mark_healthy`
  (app, after its first drawn screen) promotes; `rollback` swaps back manually.
- Tool: `cargo run -p rosie-update --example sign -- keygen <dir> | sign <key> <pkg> |
  pack <dir> <ver> <target> <out>`. Secret key is unencrypted.
- Tests: `cargo test -p rosie-update` (local HTTP fixture, test key, tamper, wrong key,
  traversal, rollback, pruning).
- Open: the launcher (owned by A);
  `/mnt/ext1` is FAT, so exec bits come from mount options (`showexec` or an fmask), not
  from the package; check `.minisig` files with the real `minisign` tool.

## System updates

Design only: `docs/streams/D-system-update.md`.

## Bootloader analysis (round 2: done, analysis only)

`../eros/docs/re/bootloader.md`: stock chain (BROM → boot0 → toc1 package → u-boot →
kernel), nothing signed, recovery paths, DRAM table (device DDR3 672 MHz vs vendor
LPDDR3 552), options ranked (stock boot0 + own second stage first). Open: hardware checks
listed there (SD boot cause, strap `0x01c00024` bit 8).

## Later rounds

- **USB drive** (DESIGN 7.2): needs from A a USB gadget (configfs mass storage over the
  FAT partition, UDC on the B288 OTG port) and a "lend the card" platform call that
  unmounts and remounts; from C a pause/rescan hook. D writes what Calibre's USBMS
  driver looks for: `driveinfo.calibre` and `metadata.calibre` at the card root (same
  JSON the wireless driver uses, so `DirStorage`'s cache format can be shared), plus a
  device-recognition plan (USB vendor/product ids Calibre maps to a driver, or a custom
  Calibre device plugin).
- **Content server** (DESIGN 7.3): HTTP client to calibre-server's JSON API
  (`/ajax/library-info`, `/ajax/search`, `/ajax/books`, `/get/<fmt>/<id>`, covers),
  optional digest/basic auth; reuse rosie-update's ureq client; needs from B browse and
  search screens, from C an import call taking file + Calibre metadata (the same
  `CalibreBook` shape).

## XR819 Wi-Fi firmware (round 3: done, analysis only)

`../eros/docs/re/xr819-firmware.md`: format (`XR01` records, word-sum check, unsigned),
ARM9-class core, WSM dispatch map, TX power path, build diffs, SDD decode, a table of
regulatory control points (channels 1-11, power at or below certified), feasibility.
Recommendation: keep stock firmware/SDD, enforce US rules in the host driver. Open: the
device's FCC ID and certified power; frequency/PLL path; SDD calibration blobs.
