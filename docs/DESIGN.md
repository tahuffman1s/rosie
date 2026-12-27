# Rosie: design

Rosie (Rust Open Source Interactive E-reader) is the interface of **eros**, the owner's
own system for the PocketBook InkPad Lite (PB970: Allwinner B288, 1200×825 e-ink panel
held in portrait at 825×1200, 150 dpi, touch, page keys, warm and cold frontlight,
Wi-Fi). It is the only program the person holding the device sees.

What it must be, in the owner's words: easy to use, attractive, supporting eros fully,
updating itself and the system, with a very nice library layout and first-class
Calibre support.

## 1. Principles

- **One program, no stock parts.** A single statically linked binary (Rust, musl,
  ARMv7 hard-float). It needs nothing from the root filesystem except the kernel's
  interfaces and a few eros tools (Wi-Fi). Nothing of PocketBook's firmware.
- **Made for e-ink.** Every screen is drawn for 16 greys and slow refresh: high
  contrast, no animation, large targets (at least 9 mm), and each change refreshed with
  the right waveform for what changed (section 4).
- **Typography and covers first.** The library is built around book covers and good
  type; chrome is quiet.
- **Never strand the reader.** Updates keep the previous version and fall back on their
  own (section 8). A crash restarts Rosie; repeated crashes fall back to the last good
  version.
- **Tested off the device first.** Everything above the platform layer runs on the
  computer, headless (pictures of each screen, scripted taps) or in a window.

## 2. Pieces

```
rosie (binary)          the app: screens, navigation, settings, start-up
  rosie-ui              drawing (8-bit grey canvas), text, layout, widgets and the parts
                        pages are made of (rows, sheets, chips), turning, the refresh planner
  rosie-app             what apps are made with; Rosie's settings file and the button map
                        are read there too, so that apps see what the user chose
  rosie-markdown        Markdown drawn with rosie-ui (release notes)
  rosie-platform        what differs between devices: Display, Input, Light, Power,
                        Battery, Clock, Wi-Fi, Storage. Two implementations:
                          eros  the device (framebuffer + eros ioctls, evdev, sysfs, wpa_supplicant)
                          sim   the computer (headless PNG, or a window)
  rosie-library         (M2) books on the card: scanning, metadata, covers, the database
  rosie-reader          (M3) opening and laying out books (MuPDF)
  rosie-calibre         (M5) wireless device protocol, content server, USB
  rosie-update          (M6) signed packages, app and system updates
```

## 3. Platform layer (eros)

| What | How |
|---|---|
| Screen | `/dev/fb0` mmap'ed, 1200×825 8-bit grey, rotated a quarter turn to portrait in software; updates with `EROS_IOC_UPDATE` / `EROS_IOC_WAIT` (`driver/kernel/eros_eink_uapi.h` in eros) |
| Touch, keys, power key | `/dev/input/event*` (evdev): ft5x06 multitouch, gpio-keys page keys, lradc key ladder, axp20x power key |
| Frontlight | `/sys/class/backlight/lm3630a_led{a,b}`: bank A warm, bank B cold, exponential codes (as worked out for khome's `powerd.lua`) |
| Battery | `/sys/class/power_supply/axp20x-battery` |
| Clock | `/dev/rtc0`, set from the network when Wi-Fi is up |
| Wi-Fi | wpa_supplicant's control socket (scan, connect, saved networks), DHCP with udhcpc |
| Power | poweroff / reboot; suspend once the kernel has it |
| Storage | the SD card's FAT partition (books, settings, cache) |

## 4. Drawing and refresh

Rosie keeps the whole screen as an 8-bit grey canvas. A change marks rectangles dirty;
the **refresh planner** merges them and picks a waveform per rectangle:

| What changed | Waveform |
|---|---|
| UI with black and white only (text, icons, highlights) | DU, or A2 for the fastest feedback (a pressed button) |
| Covers, greys, a new screen | GL16 |
| Page turn in a book | GL16; GC16 (flashing) every N pages or on request, to clear ghosting |
| Leaving a book, opening a full-screen view | GC16 full |

The planner is one policy (`rosie_ui::refresh`, decision table at the top of that file):
screens only say what kind of change they made (`Change`: Screen, Content, Pressed, Book,
LeaveBook, and the hints Typing, Menu, Scroll, Drag, Image, Status; `app/src/eink.rs` maps
messages to hints), and it picks the mode from that, the changed area (a 1/16 sample of the
changed rectangles), how often an area changed lately (bursts) and the ghosting each 32-px
tile has accumulated since its last flash:

- key feedback, typing, menus, sliders, bursts of small changes: **Fast** (the eros driver's
  two-level mode, `EROS_WF_FAST`; A2/DU/GL16 where the kernel has none), and a quality
  update (GL16) over every fast area 400-900 ms after its activity stops (`Planner::tick`;
  the app's event loop wakes for it). Hysteresis: an area stays Fast until that clean-up.
- page turns: GL16; GC16 full when the mean accumulated ghosting passes a budget, or when
  the user's "Full refresh every N pages" is reached (always an upper bound). A page turned
  within 0.7 s of the last one (leafing through a book; 1.5 s with Speed, never with
  Quality or on a cold panel) goes Fast, and the page that is stopped at is drawn in greys
  by the clean-up.
- pictures in a Fast area: the panel shows such an area in two levels, so a cover would be
  a blot until its clean-up. What goes out Fast is sent with its middle greys as black and
  white dots of [Tusche](https://github.com/tahuffman1s/tusche)'s 4 x 4 pattern, fixed to
  the screen (`rosie_ui::refresh::dots`): a cover is a picture at once, and what does not
  change keeps its dots. Text and lines are left as they are. Settings > Screen, "Pictures
  as dots" switches it off.
- images: GC16 partial; clock and status ticks: the smallest quiet update.
- Settings > Screen: Screen speed (Speed / Balanced / Quality biases all thresholds), and
  switches for Fast mode, Black/white mode and Auto clear ghosting.
- shadow tracking (Settings > Screen, off as it comes; an experiment): the clean-up of a
  Fast area is a grey update, or a flash of the area when it has been through much. As it
  comes, "much" is a count of updates per tile. With the switch on it is what Tusche's
  count of shadows (`tusche::ghost`, `Planner::set_foresee`) says the quick modes left
  there, pixel by pixel, from what was really sent: a pixel turned there and back owes
  nothing, and a shadow counts twice where the picture is flat. Its weights are guesses
  until fitted to the panel. `ui.refresh.foresee_flash` in `settings.txt` is the bound from
  which an area is flashed (2000 if not set; 0 never), and the refresh log prints what was
  foreseen at every clean-up, to choose it by. The flashes while reading are not touched.
- `ROSIE_REFRESH_LOG=1`: one stderr line per refresh with mode, area and reason.
- The simulator shows Fast areas thresholded (`SimState::fast_pixels`), so tests check that
  the clean-up always follows (`app/src/eink.rs` tests, `refresh` tests).

Text is shaped and rasterised by `cosmic-text` (HarfBuzz-compatible shaping, any
script); shapes by `tiny-skia`. Both work on RGBA, which Rosie reduces to grey and
dithers to the panel's 16 levels.

## 5. Library (M2)

- Books are files on the card (EPUB, PDF, CBZ/CBR, FB2, MOBI, DjVu later). A scanner
  reads each one's metadata (OPF in EPUB; Calibre's own `metadata.calibre` and OPF
  sidecars when the books came from Calibre) and cover, into a SQLite database
  (`rusqlite`, bundled) with thumbnails cached at the sizes the layouts use.
  Scanning has two phases: a fast one lists the files and creates the entries (titles from
  `metadata.calibre`, parsed once per change, else file names), then a low-priority
  background thread reads metadata and makes covers,
  newest requests first (`want_cover`) and paused while the user touches the device
  (`hold_background`). The Library shows "Finding books… N found", then "Reading covers
  N of M"; changes are redrawn at most every 5 seconds, never while reading, never as a
  full refresh.
- **Listing never blocks the screen.** The library is drawn from the saved index at once;
  the walk of the storage runs on a background thread and commits new books in batches
  (about every 200 files or 500 ms), so a fresh card fills progressively. Vanished books
  are removed only after a complete walk; a walk is cancelled by an eject, a new scan or
  closing the library. Folders that cannot hold books (`Android/data`, `Android/obb`,
  `LOST.DIR`, recycle bins, eros's `eros-log/` crash logs, `node_modules`, ...) are not entered; only files with a book
  extension are stat'ed, and none is opened. The screen builds widgets and decodes
  covers for the page shown only.
- **Not-a-book filter** (`imp/filter.rs`): a score over path, name, extension and size,
  with no extra I/O. EPUB, MOBI/AZW, FB2, CBZ/CBR and DjVu are kept unless empty; TXT,
  HTML, RTF, DOCX, ODT and PDF are dropped when the name is boilerplate (README, LICENSE,
  CHANGELOG, ...), a log or an Office lock file, when tiny, inside media/app folders, or
  one page of an HTML dump. Filtered files stay in the database (`books.junk`) and are
  listed under Library > options > Hidden books, where a tap shows them again.
- **Hide and delete** (long-press a book). Hiding (`books.hidden`: 0 follow the filter,
  1 hidden by the user, 2 shown by the user) leaves the file alone and survives rescans.
  Delete asks first, then removes the file, its KOReader `.sdr` folder, a same-named
  Calibre cover/OPF, its folder's `metadata.opf`/`cover.jpg` if it was the only book
  there, folders left empty, and the entry; if removing the file fails (read-only or
  failing card) nothing changes and the error is shown. A `metadata.calibre` written by
  Calibre's USB driver is not rewritten: Calibre drops books missing from the device when
  it next connects, and the scan lists files, not Calibre entries, so a stale entry cannot
  bring a book back (it can still describe a later file of the same name, as for a moved
  book). Rosie's own wireless-Calibre store (`.rosie-calibre.json`) is updated on delete.
- **Layouts:** a home screen with the book being read (large cover, progress, one tap
  to continue) and recently added; the library as a cover grid, a list, or grouped by
  author, series (in series order) or Calibre collection/tag; search; sort by recent,
  title, author, added. Read status: new, reading (with progress), finished.

## 6. Reading (M3)

MuPDF, built from source into the binary (via the `mupdf` crate), opens EPUB, PDF,
CBZ, FB2, MOBI and XPS. EPUB is laid out by MuPDF's HTML/CSS engine with Rosie's font,
size, margin and line-spacing settings. Then: table of contents, go to page/percentage,
bookmarks, highlights and notes, dictionary lookup, page-turn by tap zones and keys.

**License:** MuPDF is AGPL-3.0, so Rosie is AGPL-3.0 as a whole.

## 7. Calibre (M5, in this order)

1. **Wireless device:** Calibre's "Connect/share → Start wireless device connection".
   Rosie answers Calibre's discovery broadcast (UDP) and speaks its JSON-over-TCP
   protocol as a "smart device": Calibre sends books, covers and metadata; read status
   and progress go back to Calibre's columns.
2. **USB drive:** a USB gadget (configfs) that shows the card to the computer, laid out
   so Calibre's device driver recognises it (driveinfo, metadata cache), with Rosie
   pausing while it is lent out and rescanning after.
3. **Browse a Calibre library:** the content server's API over Wi-Fi: browse, search by
   author/series/tag, download with metadata and cover.

Status: (1) and (3) are built and tested off-device (fake Calibre / fake HTTP server);
not yet tried against a real Calibre or on the device. Settings > Calibre has Connect /
Disconnect with live status, options (name, password, read and last-read columns, folder,
auto-connect) and the content server browser (newest, titles, authors, series, tags,
search, details with cover, download with progress, then a library rescan). Books land in
the configured folder with `metadata.calibre` and `.driveinfo.calibre`; the library reads
them (tags and series from Calibre also appear as Library > Sets, i.e. collections). (2) USB
drive is not started. Not done: OPDS (the JSON `/ajax` API is used), digest auth, Calibre
collections via `SEND_BOOKLISTS`.

## 8. Updates (M6)

- **Packages** are published as GitHub releases and signed (ed25519, minisign format);
  Rosie only installs what verifies against the key built into it.
- **App updates:** the new binary goes next to the current one; the next start tries
  it; if it does not reach its first drawn screen (or crashes three times), the
  launcher goes back to the previous one.
- **System updates** (kernel + root filesystem): the card already holds two boot
  package slots (sectors 32800 and 24576, which boot0 tries in that order). An update
  writes the slot not in use and a small marker; the boot stub counts tries, so a
  system that never comes up falls back to the other slot. This needs the stub change
  first; it touches the boot path, so each step is tried on a spare card.

## 9. Root filesystem

eros's root filesystem stops taking anything from PocketBook's partitions: busybox,
dropbear, wpa_supplicant, libnl, OpenSSL and the C library are built from source
(Buildroot, musl). Kept from the vendor: only hardware firmware (the Wi-Fi radio's
three `B100.bin` files, the e-ink waveform file).

## 10. Milestones

| | What | Done when |
|---|---|---|
| M0 | Repository, platform layer (eros screen + input, sim), drawing, text, a first screen | The home screen mock draws on the device and answers taps |
| M1 | UI toolkit: layout, widgets, navigation, refresh planner; status bar, light, battery, clock | Settings screen works on the device |
| M2 | Library: scanning, metadata, covers, database, layouts | Real books on the card shown in every layout |
| M3 | Reader on MuPDF | Read an EPUB and a PDF to the end |
| M4 | Wi-Fi, frontlight, power, about; Rosie replaces khome at start | Rosie is the interface of eros |
| M5 | Calibre: wireless, then USB, then content server | Calibre sends a book and gets read status back |
| M6 | Updates: app, then system | An update installs, and a broken one rolls back |
| M7 | Root filesystem from source, no stock parts | `rootfs/check.sh` shows nothing from p7/p8 |
