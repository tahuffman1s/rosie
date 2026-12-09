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
icon        = "icon.png"               # optional, relative; square PNG, 128x128 grey recommended
min_rosie   = "0.2.0"                  # semver; the app is offered only to Rosie >= this
description = "A counter."
author      = "Someone"
permissions = ["wifi", "books-read"]   # wifi light power books-read books-write network
```

`id`, `name`, `version`, `exec` are required; the rest default (`min_rosie` to `0.0.0`).
Permissions are declared and shown at install; they are advisory for now (not enforced).
Unknown keys are ignored; an unknown permission name is kept as `Unknown`. `exec` and
`icon` must be relative and must not contain `..`.

## How Rosie starts an app

Rosie runs the exec as a child process: cwd = the app folder, environment:

| Variable | Meaning |
|---|---|
| `ROSIE_APP_ID` | the id |
| `ROSIE_APP_DIR` | `/mnt/ext1/eros/apps/<id>` |
| `ROSIE_APP_DATA` | `/mnt/ext1/eros/app-data/<id>` (created by Rosie) |
| `ROSIE_BOOKS` | books root, `/mnt/ext1` |
| `ROSIE_VERSION` | the running Rosie's version |
| `ROSIE_PLATFORM` | `eros` or `sim` |
| `ROSIE_SIM_ROOT`, `ROSIE_SIM_OUT`, `ROSIE_SIM_SCRIPT` | sim only: files root, PNG of the last frame, input script |

(`rosie_app::AppEnv::from_env()` reads them; `AppEnv::to_vars()` is what Rosie sets, so
both sides share one definition.) stdout and stderr are appended to `<data>/log.txt`.

While the app runs Rosie neither draws nor reads input: it waits for the child. The app
opens the framebuffer and the input devices itself, through the SDK. When it exits Rosie
discards the queued input and redraws the whole screen with a GC16 full refresh; a
non-zero exit shows a short message.

Conventions, all handled by the SDK by default:

- Home key exits the app (code 0).
- Power key suspends: draw nothing new, `Power::suspend`, then redraw full after waking.
- Leave within 2 s of SIGTERM.

## SDK

```rust
pub trait RosieApp {
    type Msg: Clone + 'static;
    fn view(&mut self, cx: &Ctx) -> El<Self::Msg>;
    fn update(&mut self, msg: Self::Msg, cx: &mut Ctx) -> Flow;
    fn key(&mut self, key: Key, cx: &mut Ctx) -> Option<Self::Msg> { None }   // first look at every key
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
- `key` sees every key down first (`Key::PageForward`, `PageBack`, `Home`, `Menu`, `Back`,
  `Enter`, `Power`). Return `None` for the default. Returning a message for `Home` or
  `Power` overrides the default; exit then is your job (`Flow::Exit`).
- `Ctx`: `size()` (825x1200), `env()`, `platform_mut()` (light, power, wifi, clock, system, ...),
  `text_mut()`, `time_text()`, `battery()`, `request_full_refresh()` (next update is GC16),
  `draw_raw(|canvas| ..)` / `draw_raw_as(change, ..)`: paint pixels yourself (games); the
  result goes through the same planner. The next `Flow::Redraw` shows `view()` again.
- `rosie_app::ui::app_frame(cx, title, close_msg, body)`: Rosie's status bar (time, battery),
  a header with a close (X) button and the title in Title type, the body below it (full
  width: pad with `MARGIN` yourself).
- Widgets, theme constants (grey levels, spacing, type styles) and the design rules:
  `rosie_app::rosie_ui` and `docs/streams/B-design.md`. Targets at least 56 px; no scrolling,
  page your lists; only the panel's 16 greys. `rosie_app::rosie_platform` is re-exported too.
- Build for `armv7-unknown-linux-musleabihf`, static; release profile `opt-level = "s"`,
  `lto`, `panic = "abort"`, `strip`.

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
`key home|power|back|menu|enter|pageforward|pageback`, `wait MS`. Tests can instead use
`run_with` with `rosie_platform::sim::headless_in(dir)` and set `script` on the handle
(see `crates/rosie-app/tests/hello.rs`). In the sim `tick` does not fire.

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
          "sha256":"<hex>","size":123456,"icon_png":"<base64 PNG, optional>"}]}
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
