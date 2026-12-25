# Rosie apps

Apps are separate programs that Rosie starts on demand. They live in their own repository
(`tahuffman1s/rosie-apps`), are installed from a signed store index, and are written
against the `rosie-app` crate (`crates/rosie-app`). Nothing is installed by default.

## Install layout

```
/mnt/ext1/eros/apps/<id>/          app.toml, the exec, icon, assets   (replaced on update)
/mnt/ext1/eros/app-data/<id>/      the app's own data                 (kept across updates,
                                                                       removed with the app)
```

Rosie derives the apps root as `Paths::data.parent()/apps` and the data root as
`Paths::data.parent()/app-data` (`data` is `/mnt/ext1/eros/rosie` on eros). Folders that
start with a dot (`.<id>.tmp`, `.<id>.old`) are install scratch and ignored.

## app.toml

```toml
id          = "dev.example.hello"      # reverse-DNS, [a-z0-9._-], 3..64 chars; also the folder name
name        = "Hello"
version     = "1.2.3"                  # semver
exec        = "bin/hello"              # relative path to a static armv7-unknown-linux-musleabihf binary
icon        = "icon.png"               # optional, relative; square .png (128x128 grey recommended) or .svg
min_rosie   = "0.2.0"                  # semver; the app is offered only to Rosie >= this
description = "A counter."
author      = "Someone"
permissions = ["wifi", "books-read"]   # wifi light power books-read books-write network audio
roles       = ["reader"]               # optional: reader browser email music (see "Default apps")
```

`id`, `name`, `version`, `exec` are required; the rest default (`min_rosie` to `0.0.0`).
Permissions are declared and shown at install; they are advisory for now (not enforced).
Unknown keys are ignored; an unknown permission name is kept as `Unknown`. `exec` and
`icon` must be relative, must not contain `..` and must end in `.png` or `.svg` (an SVG
is rasterised at the size shown, 144 px in the grid, 72 px in the store list; no text or
external images, so convert text to paths). Follow the outlined tile template in
`docs/icons.md` (white tile, dark border, dark Heroicons glyph). Without an icon Rosie shows a generic tile.

## How Rosie starts an app

Rosie runs the exec as a child process: cwd = the app folder, environment:

| Variable | Meaning |
|---|---|
| `ROSIE_APP_ID` | the id |
| `ROSIE_APP_DIR` | `/mnt/ext1/eros/apps/<id>` |
| `ROSIE_APP_DATA` | `/mnt/ext1/eros/app-data/<id>` (created by Rosie) |
| `ROSIE_BOOKS` | books root, `/mnt/ext1` (see "Storage") |
| `ROSIE_REQUEST` | `<app-data>/request.toml`: the file an app writes to ask Rosie for something after it exits (see "Open in reader") |
| `ROSIE_OPEN` | only when the app is started to open something (see "Default apps"): a file's absolute path, or a link |
| `ROSIE_VERSION` | the running Rosie's version |
| `ROSIE_PLATFORM` | `eros` or `sim` |
| `ROSIE_SIM_ROOT`, `ROSIE_SIM_OUT`, `ROSIE_SIM_SCRIPT` | sim only: files root, PNG of the last frame, input script |

(`rosie_app::AppEnv::from_env()` reads them; `AppEnv::to_vars()` is what Rosie sets, so
both sides share one definition.) Rosie also sets `ROSIE_REQUEST` = `<data>/request.toml`: an app that wants a book opened writes `open = "<absolute path>"` there and exits; Rosie deletes the file, adds the book to the library if needed and opens it in the reader. stdout and stderr are appended to `<data>/log.txt`.

While the app runs Rosie neither draws nor reads input: it waits for the child. The app
opens the framebuffer and the input devices itself, through the SDK. When it exits Rosie
discards the queued input and redraws the whole screen with a GC16 full refresh; a
non-zero exit shows a short message.

Conventions, all handled by the SDK by default:

- Home key exits the app (code 0), on the key-down edge.
- Power key suspends: draw nothing new, `Power::suspend`, then redraw full after waking.
  (In Rosie's own screens a short press sleeps and holding the key opens the power menu:
  Sleep, Restart, Power off. The menu is not shown over a running app.)
- Leave within 2 s of SIGTERM.

## SDK

```rust
pub trait RosieApp {
    type Msg: Clone + 'static;
    fn view(&mut self, cx: &Ctx) -> El<Self::Msg>;
    fn update(&mut self, msg: Self::Msg, cx: &mut Ctx) -> Flow;
    fn key(&mut self, key: Key, cx: &mut Ctx) -> Option<Self::Msg> { None }   // first look at every key-down
    fn key_event(&mut self, key: Key, down: bool, time_ms: u64, cx: &mut Ctx) -> Option<Self::Msg>
        { if down { self.key(key, cx) } else { None } }                        // both edges; default as shown
    fn swipe(&mut self, dir: Dir, cx: &mut Ctx) -> Option<Self::Msg> { None }
    fn tick(&mut self, cx: &mut Ctx) -> Option<Self::Msg> { None }
    fn tick_every(&self) -> Option<Duration> { None }
}
pub enum Flow { Redraw(Change), Stay, Exit(i32) }
pub fn run<A: RosieApp>(app: A) -> !                                   // the entry point
pub fn run_with<A: RosieApp>(app: A, platform: Platform, env: AppEnv) -> io::Result<i32>  // tests
```

The model is elm-like: `view` builds a widget tree from your state; a tap on a widget
yields its message; `update` changes state and says what to do next. `Flow::Redraw(change)`
rebuilds the view and presents it; `change` picks the waveform (`rosie_ui::refresh::Change`):
`Screen` (new screen, GL16; every 10th is a GC16 full), `Content` (inside the screen: DU for
pure black/white areas, else GL16), `Pressed`, `Book` (page turn), `LeaveBook` (full).
Only changed areas are refreshed. `Stay` leaves the screen as is (and undoes pressed feedback).

- A touch inverts the touched control at once with A2; on release the message is delivered.
  Long press (500 ms) delivers the widget's long-press message; swipes go to `swipe`
  (>= 80 px, mostly horizontal or vertical); all through `rosie_ui::gesture::Recognizer`.
- `key_event` sees every key edge (down and up, with the event time in ms); its default
  calls `key` for down edges and ignores up edges. Override it for hold-to-repeat or games.
  Home and Power default actions (exit, suspend) happen on the down edge only, and only when
  `key_event` returned `None`.
- `key` sees every key down first (`Key::PageForward`, `PageBack`, `Home`, `Menu`, `Back`,
  `Enter`, `Power`). Return `None` for the default. Returning a message for `Home` or
  `Power` overrides the default; exit then is your job (`Flow::Exit`).
- `Ctx`: `size()` (825x1200), `env()`, `platform_mut()` (light, power, wifi, clock, system, ...),
  `text()` / `text_mut()` (the text engine, see below), `open_in_reader(path)`, `time_text()`, `battery()`, `request_full_refresh()` (next update is GC16),
  `hour24()` and `clock_text(hour, minute)` (the user's 12/24-hour choice: write every time of
  day with `clock_text`), `wifi_connected()`,
  `draw_raw(|canvas| ..)` / `draw_raw_as(change, ..)`: paint pixels yourself (games); the
  result goes through the same planner. The next `Flow::Redraw` shows `view()` again.
- `rosie_app::ui::app_frame(cx, title, close_msg, body)`: Rosie's status bar (time, Wi-Fi,
  an attached keyboard or mouse, battery), a header with a close (X) button and the title in
  Title type, the body below it (full width: pad with `MARGIN` yourself). An app with its own
  frame puts `rosie_app::ui::app_status_bar(cx)` on top.
- Quick settings: a swipe down from the top edge (the top 120 px) or a tap on the status bar
  (the top 40 px) opens Rosie's quick settings over the app (light, Wi-Fi, airplane mode,
  refresh, sleep). Rosie does this for every app: it pauses the app (SIGSTOP), draws the panel
  over the app's picture, puts the picture back and lets the app go on. The app still sees
  that swipe or tap, so keep controls out of the top 40 px and do not bind a swipe down that
  starts at the top edge.
- Widgets, theme constants (grey levels, spacing, type styles) and the design rules:
  `rosie_app::rosie_ui` and `docs/streams/B-design.md`. Targets at least 56 px; no scrolling,
  page your lists; only the panel's 16 greys. `rosie_app::rosie_platform` is re-exported too.
- Build for `armv7-unknown-linux-musleabihf`, static; release profile `opt-level = "s"`,
  `lto`, `panic = "abort"`, `strip`.

### Icons

The whole icon set of Rosie is available to apps: `rosie_app::Icon`, `Style`, `names()`,
`by_name()` (re-exported from `rosie_ui::icons`). Heroicons v2.2.0 (MIT), 24 px, 324 icons,
each in two styles: **outline** (default; use for most things) and **solid** (use for
selected or active state).

- Names: browse https://heroicons.com (the name under each icon, e.g. `command-line`), or the
  vendored files `assets/icons/heroicons/outline/<name>.svg` and `.../solid/`, or call
  `rosie_app::names()` at run time. Rosie's own extras are listed in `docs/icons.md`.
- By name from a string: `Icon::named("command-line") -> Option<Icon>` (None if unknown), usable
  wherever an icon is taken: `icon_button(Icon::named("bolt").unwrap(), Msg::Go)`,
  `button("Run", m).icon(Icon::named(n)?)`, `icon(...)`. With a literal, `Icon::Hero("bolt")`
  does the same without the lookup (a wrong name draws nothing).
- Style: `draw_style(c, icon, Style::Solid, rect, grey)` or `draw_named(c, "bolt", Style::Solid,
  rect, grey)` when drawing on a canvas yourself.

### Example

```rust
use rosie_app::rosie_ui::{refresh::Change, theme::*, widget::*};
use rosie_app::{app_frame, run, Ctx, Flow, RosieApp};

#[derive(Clone)]
enum Msg { Inc, Close }
struct Counter(i32);

impl RosieApp for Counter {
    type Msg = Msg;
    fn view(&mut self, cx: &Ctx) -> El<Msg> {
        let body = column(vec![
            label(format!("Count: {}", self.0), HEADLINE).center().el(),
            primary("+", Msg::Inc).el(),
        ]).gap(XL).padding(Insets::xy(MARGIN, XXL));
        app_frame(cx, "Counter", Msg::Close, body.el())
    }
    fn update(&mut self, m: Msg, _: &mut Ctx) -> Flow {
        match m {
            Msg::Inc => { self.0 += 1; Flow::Redraw(Change::Content) }
            Msg::Close => Flow::Exit(0),
        }
    }
}
fn main() { run(Counter(0)) }
```

Full version: `crates/rosie-app/examples/hello.rs`.

### Running on the computer (sim)

```
ROSIE_PLATFORM=sim ROSIE_SIM_SCRIPT=script.txt ROSIE_SIM_OUT=out.png cargo run --example hello
```

Without `ROSIE_PLATFORM` the SDK uses `sim` off ARM and `eros` on ARM. The run plays the
script, saves the last frame as a grey PNG and exits (also when the script ends). Script,
one line per step, `#` comments: `tap X Y`, `long X Y`, `swipe X0 Y0 X1 Y1`,
`key home|power|back|menu|enter|pageforward|pageback`, `wait MS`, and for a USB keyboard and
mouse `typed CODE CH [shift] [ctrl] [alt] [altgr] [meta] [caps] [up] [repeat]` (evdev CODE; CH the
typed character, `-` for none, `space`), `devices KEYBOARDS POINTERS`, `pointer move DX DY`,
`pointer button left|right|middle down|up`, `pointer wheel DY`. Tests can instead use
`run_with` with `rosie_platform::sim::headless_in(dir)` and set `script` on the handle
(see `crates/rosie-app/tests/hello.rs`).

The sim clock is virtual: the script's. Events carry their times (`tap`, `long`, `swipe`, `key`
advance 200-800 ms), `wait MS` advances it by MS without ending the run (the run ends when the
script is used up), and after every step `tick` is called once for each `tick_every` that fits
in the elapsed script time (the first at start + `tick_every`). So `wait 5000` with a 1 s
`tick_every` gives 5 ticks, deterministically and instantly. A hand-built script (a
`VecDeque<Vec<Event>>` set on the handle) that contains an empty batch still ends the run.

### Keyboard

An app that takes text overrides `RosieApp::typed(&mut self, key: TypedKey, cx)` (`TypedKey`:
`code`, `down`, `repeat`, `mods: Mods`, `ch: Option<char>`, `time_ms`). Its default sends key-downs
through `rosie_platform::nav_key` to `key`, so apps that only implement `key` already turn pages,
press Enter and go Back from a keyboard. `cx.has_keyboard()` / `cx.keyboards()` / `cx.pointers()`
tell whether to hide the on-screen keyboard, and `devices_changed(keyboards, pointers, cx)` is
called on hot-plug (return a message to redraw). `TypedKey::key_press()` turns a key into the on-screen
keyboard's `KeyPress` (`Literal(char)` for typed text, Backspace, Enter, Left, Right), so a field written
for `KeyboardState::apply` takes a hardware keyboard with one line.

### The on-screen keyboard

The on-screen keyboard is Rosie's own, in every app: Rosie draws it over the app, shows the
pressed key, keeps Shift, caps lock and the symbol pages, and sends the app what was typed. An
app never draws a keyboard of its own, so there is one keyboard to keep, and it looks and
behaves the same everywhere.

With the SDK there is nothing to do. Put `keyboard(state, Msg::Key)` in the view as before
(`.enter_label("Find")`, `.cursor_keys(true)`); under Rosie the widget only keeps the room
(`KEYBOARD_H` rows), and its `on_key` gets Rosie's keys: `Char` (already in the right case),
`Space`, `Backspace`, `Enter`, `Left`, `Right`, `Hide`. `KeyboardState::apply` handles them as
ever. Lay the keyboard out over the whole width: Rosie draws it from edge to edge in the rows
the widget takes. Where Rosie offers no keyboard (the simulator, tests, a Rosie before 0.2.6)
the widget draws itself and works as it always did.

For a program that is not made with the SDK (`crates/rosie-app/src/keyboard.rs` is the
reference; the NetSurf app in rosie-apps does this from C):

- Rosie sets `ROSIE_KEYBOARD` to a FIFO. Write a line to ask: `show <top> <0|1> <enter text>`
  (first row of the keyboard, cursor keys or not, the text of the enter key or nothing for
  the return arrow), and `hide` to take the rows back.
- Send `show` after drawing the screen that has the keyboard's room on it. From then until
  `hide`, show nothing on the panel in the rows `top .. top + 400` (the whole width) and
  ignore touches that begin there. After `hide`, draw those rows again yourself.
- The keys come on Rosie's input node (the `event9x` FIFO the mouse comes on) as records of
  type `EV_MSC` (4), code `0x40`, the value being the character typed; 8 is Backspace, 13
  Enter, 2 Left, 6 Right, and 27 the keyboard's own "put away" key (answer it with `hide`).

### Mouse and keyboard in apps

Rosie brings the mouse to every app, whatever SDK it was built with (`app/src/apps/host.rs`).
While an app runs, Rosie keeps reading its own input. It writes the mouse as touch into a
FIFO, `/dev/input/event90`, which the app opens with its other input devices at start:
- a click is a tap and a drag is a swipe;
- the right button is a long press;
- the wheel sends the page keys;
- the middle and side buttons send Back.

Rosie draws the cursor over the app and puts back what was under it. An app gets no
`Event::Pointer` of its own.

USB keyboards:
- An app built with this SDK reads the keyboard itself (`typed`). Its binary carries
  `rosie_app::SDK_INPUT_MARK`, which is how Rosie tells.
- For an older build, Rosie takes the keyboards for the duration of the run and sends what
  that build understands: arrows, Page Up/Down and Space as page keys, Enter, Esc as Back,
  Home, Menu.

### Games: moving pictures

`rosie_app::game` is the screen mode for games (the module text has the reasoning).
`GameScreen::open(cx, area, tile_px, Options::default())` switches the display to its game
mode and cuts `area` into tiles; `changed(rect, now_ms)` says where the game's picture
changed; `show(cx, &mut canvas, now_ms, |canvas, rect, quality| ..)` asks the game to paint
parts of its own canvas (`Quality::Quick`: black and white, greys as a fixed dot pattern;
`Quality::Clean`: the panel's greys) and sends them; `close(cx)` leaves the mode (do that for
menus too: it costs battery).

- A tile that changes goes out at once in the quick mode; nothing waits for the panel. A
  tile that keeps changing is sent again only after `tile_gap_ms` (120, the time the quick
  mode takes at room temperature), so every picture of it that is shown is shown whole;
  other tiles do not wait for it.
- In game mode an update turns pixels that are still being driven around instead of waiting
  for them (`Display::game_mode`, eros `EROS_UPD_TURN`; on a system without it the same
  pictures arrive later), the panel stays powered between updates, and `present` answers
  `WouldBlock` rather than wait when the driver has its 64 updates in flight.
- Where the panel has a direct mode (`DisplayCaps::direct`; eros `EROS_WF_DIRECT`), the
  quick mode is `Waveform::Direct` by itself: each pixel is driven straight to its side, so
  it is seen to move at once and is there in half the time. Where the panel has none (an
  older system, a cold panel, the driver's `direct` setting at 0) the same requests are
  shown as `Waveform::Fast`; a program does nothing for either. Not yet run on the device.
- While anything moves, nothing is cleaned and nothing flashes: a clean-up in the middle of
  play is a shimmer, and a pixel on its way to a grey cannot follow the game. When the whole
  picture has stood still for `still_ms` (1000), what was drawn quick is drawn once in clean
  greys, changed pixels only. `flash_wear` (0: never) makes that a flash for worn tiles.
- The panel's quickest mode (A2) drives a pixel only from black or white; from a grey it
  drives nothing, and the driver then counts the pixel as shown. A tile that was cleaned is
  therefore sent in DU the first time it changes again (`Step::leave`), and in the quick
  mode from then on. A game that presents by itself must do the same.
- `game::Tiles` is the policy alone (pure, time passed in) for a program that presents by
  itself. Rosie switches the mode off when an app ends, also one that died with it on.

Seen on the panel once (Inkboy 0.2.0, which cleaned and flashed tile by tile during play: it
shimmered); the numbers above still want tuning by eye.

### Open in reader

An app that finds a book (a file browser, a download app) hands it to Rosie's reader:

```rust
Msg::OpenBook(path) => cx.open_in_reader(path),   // returns Flow::Exit(0)
```

`open_in_reader` writes `open = "<absolute path>"` into the file named by `ROSIE_REQUEST`
(`<app-data>/request.toml`, folder created if needed) and returns `Flow::Exit(0)`; return it
from `update`. On a write error it logs to stderr and returns `Flow::Stay`.

Rosie side: after the child exits, if `AppEnv::request_path()` (= `<app-data>/request.toml`)
exists, read it, delete it (also when it cannot be parsed), and if it has `open` with an
existing file, open that book in the reader instead of returning to the apps screen (or
hand it to the app chosen for it, see "Default apps"). Only the `open` key exists so far;
unknown keys are ignored. Rosie deletes a file left by a crashed run before starting the
app.

### Default apps

Settings, Default apps lets the user choose which installed app opens a kind of thing. The
roles: `reader` (books), `browser` (links), `email` (`mailto:`), `music` (sound files).
The choice is saved as `default.<role>` = the app's id in Rosie's `settings.txt`; with
nothing chosen Rosie's own reader opens books, and nothing opens the rest (Rosie says so).
Any installed app can be chosen; an app that lists a role in `roles` of its `app.toml` is
shown first in that role's list, as "Made for this".

The chosen app is started like any app, with one more variable: `ROSIE_OPEN`, the absolute
path of the file or the link. `cx.open_target()` (`AppEnv::open`) is `None` on an ordinary
start. Rosie starts it

- when the user opens a book in Rosie (Home, the Library, a book's page) and a reader app
  is chosen. Rosie cannot see the place in the book then: it only marks the book as being
  read. The reader app's end brings the user back to where they started it;
- when another app asks Rosie to open something (`open` in `request.toml`):
  `http://`, `https://` go to the browser, `mailto:` to email, a file ending in `.mp3
  .flac .ogg .oga .opus .m4a .m4b .aac .wav` to music, any other file to the reader (the
  chosen app, else Rosie's own). From the SDK: `cx.open_in_reader(path)` for files and
  `cx.open_link("https://...")` for links; both return `Flow::Exit(0)`.

An app is never handed what it asked for itself (a reader app that asks for a book gets
Rosie's reader), and a chain of apps handing on to each other ends after 8 runs.

### Text

`rosie_ui::theme::Family` has `Sans` (Inter), `Serif` (Literata) and `Mono` (JetBrains Mono NL,
Regular and Bold, no programming ligatures, all glyphs one advance). Pick it with
`BODY.family(Family::Mono)` or use the ready-made `MONO` style (11 pt, line height 1.25);
`TextStyle::weight(w)` gives the Bold cut (700). `label(s, MONO)` works like any label.

Measuring: `cx.text_mut()` is the `rosie_ui::text::Text` the views are laid out with (also
`cx.text()` for scale and the like). On it:
`measure(s, &style, max_width: Option<u32>, max_lines: Option<usize>) -> (w, h)`,
`measure_lines(...) -> (w, h, line_count)` and `width(s, &style)`, all in px. `Text::new()` makes
a private one if you need it outside `Ctx` (it loads the fonts: build it once).

### Text fields

`text_field(value, placeholder)` draws a caret when `.focused(true)` (a 3 px bar at the
cursor). `.cursor(i)` puts it at char index `i` (default: the end; the field scrolls to keep
it visible), `.on_tap_at(|i| Msg::Cursor(i))` delivers the char index nearest the finger.
`keyboard(state, on_key).cursor_keys(true)` adds left/right keys beside the space bar
(`KeyPress::Left` / `Right`); `KeyboardState::apply_at(key, &mut text, &mut cursor)` edits at the
cursor (insert, backspace before it, left, right); `apply(key, &mut text)` is the old
end-of-text version. Without `.cursor`, `.on_tap_at` and `.cursor_keys` everything behaves as before.

### Storage

`ROSIE_BOOKS` (`Paths::books`, `/mnt/ext1`) is the books root and the only data volume eros
mounts: partition 1 of the **eMMC** (FAT32, about 6.7 GB), mounted by init
(`init/init.c` in the eros repository). It is not the SD card. The SD slot is not mounted
automatically on eros, and nothing is mounted at `/mnt/ext2` (that is the stock PocketBook
firmware's path for the SD card; eros uses it only if someone mounts there). Apps should not
assume a second volume. `rosie_platform::storage` lists what is there:

```rust
for m in rosie_app::rosie_platform::storage::mounts() { // vfat/exfat under /mnt, sorted by path
    // m.device "/dev/mmcblk1p1", m.path "/mnt/ext2", m.fstype "vfat",
    // m.medium Internal | Sd | Usb | Other, m.removable()
}
```

Constants `storage::INTERNAL` (`/mnt/ext1`) and `storage::SD_STOCK` (`/mnt/ext2`). The list
can be empty or hold only the internal volume; a removable volume can vanish at any time.

## The store

Packages are `<id>-<version>.tar.gz`: `app.toml`, the exec, icon and assets at the top
level (no leading folder), only regular files and folders. They are published as assets of
GitHub releases of `tahuffman1s/rosie-apps`, together with the index.

Rosie fetches

```
https://github.com/tahuffman1s/rosie-apps/releases/latest/download/index.json
https://github.com/tahuffman1s/rosie-apps/releases/latest/download/index.json.minisig
```

verifies the minisign signature with the Rosie release key (`keys/rosie-release.pub`,
`rosie_update::RELEASE_PUBLIC_KEY`), and for each package checks the sha256 listed in the
signed index. `index.json`:

```json
{"format":1,"generated":"2026-12-09T10:00:00Z",
 "apps":[{"id":"dev.example.hello","name":"Hello","version":"1.2.3","description":"...",
          "author":"...","min_rosie":"0.2.0","permissions":["wifi"],
          "url":"https://github.com/tahuffman1s/rosie-apps/releases/download/hello-1.2.3/dev.example.hello-1.2.3.tar.gz",
          "sha256":"<hex>","size":123456,"icon_png":"<base64 PNG, optional>","icon_svg":"<base64 SVG, optional>"}]}
```

**Install** (`store::install`): download to a temp file; check size and sha256; extract to
`apps/.<id>.tmp` (symlinks, devices and paths that escape are refused); validate `app.toml`
(`id` and `version` must equal the index entry, `exec` must exist); set the exec to 0755;
move any old version to `.<id>.old`, rename the new one into place, then delete the old.
A failure at any step leaves the previous version untouched.
**Remove** (`store::remove`): delete `apps/<id>` and `app-data/<id>`.
**Updates** (`store::updates`): index version > installed version (semver) and
`min_rosie` <= the running Rosie.

The rosie-apps repository builds packages with `store::pack(dir, out)` (returns sha256 and
size for the index) and signs the index with `rosie_update::sign_file`. All of it is in
`rosie-app` behind the `store` feature (off by default; apps do not need it):
`Index`, `IndexEntry`, `verify_index(json, sig, pubkey)`, `install`, `remove`,
`installed(apps_root)`, `updates`, `pack`.

## Rosie side (app/src/apps)

Apps tab: 3-column paged grid of icons (SVG rendered or PNG reduced to grey), tap opens, long press gives
Open / Details / Remove (confirmed). Store (header button): index fetched and verified on a
thread, then Install / Update / Installed per app, details with permissions, progress while
downloading. Offline shows "Connect to Wi-Fi first", a 404 shows "The store is empty for
now", a bad signature shows an error and offers nothing. `apps::launch` waits for the child,
drops queued input, forces a GC16 redraw and reports a non-zero exit. Tests:
`app/src/apps/tests.rs` (local HTTP server, throwaway key); pictures: `rosie --sim`
(`apps-*.png`). Not tested on the device: running a real ARM app, downloads over TLS from
GitHub. Back while the long-press sheet is open leaves the page rather than closing it.
