# Updating Rosie independently of the system

Rosie can be updated without a new system image. A release of this repository publishes a
signed *Rosie package*; the device downloads it, the system's launcher (`rosie-launch`, in the
eros repository) installs it next to the built-in Rosie and starts the newest verified version,
falling back to an older one when a new version crashes or hangs.

## The package

Assets of the GitHub release `vX.Y.Z` (built by `.github/workflows/release.yml`):

| asset | what |
|---|---|
| `rosie-package.json` | the signed manifest, the "index": the device fetches `releases/latest/download/rosie-package.json` |
| `rosie-package.json.minisig` | minisign signature over the raw manifest bytes, trusted comment `file:rosie-package.json` |
| `rosie-X.Y.Z-armv7.gz` | gzip of the static armv7 binary (fonts and icons are compiled in) |

The manifest is a flat JSON object: `format` (1), `kind` (`rosie-package`), `version` (X.Y.Z, equal
to the workspace version and the tag), `rev` (git commit), `target`
(`armv7-unknown-linux-musleabihf`), `interface_min`, `interface_max`, `size` and `sha256` (raw
binary), `gz_url`, `gz_size`, `gz_sha256`, `toolchain`, `built`, `notes_md`. Unknown keys are
ignored. The same release key (`keys/rosie-release.pub`, `rosie_update::RELEASE_PUBLIC_KEY`)
signs everything; the mandatory `kind` field and the trusted comment keep other signed files
(`eros-update.json`, the app store index) from being accepted as a package.

A verifier checks the signature over the exact bytes it parses, then refuses: format != 1, kind,
target, a version that is not plain `X.Y.Z`, a sha256 that is not 64 lowercase hex, size 0 or over
64 MiB, an interface range that does not contain the system's level.

## Interface levels

The system provides a single integer, `ROSIE_INTERFACE` (`rosie-launch status` prints
`interface N`). It covers everything a Rosie binary relies on from the system: init's
environment and supervision, the launcher protocol below, the CLIs and output formats of the
`eros-*` tools, device and sysfs paths, the e-ink ioctls, the data-file formats under
`/mnt/ext1/eros`. Any system change an existing Rosie could notice bumps it by one.

A Rosie declares the range it works with: `rosie_update::launch::INTERFACE_MIN` and
`INTERFACE_MAX` (both 1 today), written into the manifest by the packaging tool. A Rosie that
still works with old and new behaviour keeps `INTERFACE_MIN` and raises `INTERFACE_MAX`. When
you change Rosie for a new system level, set both constants to that level in the same commit.
A newer Rosie whose range does not contain the system's level is reported as *incompatible*
(`rosiepkg::CheckOutcome::Incompatible`): the system needs an update first, or Rosie is ahead of it.

## Client flow (all in `rosie-update`, a crate of the SDK)

1. `launch::status(LAUNCH_BIN)` reads `interface`, the built-in version and the packages. A missing
   launcher is `SystemError::Unsupported`: the system cannot take packages.
2. `rosiepkg::check(&rosiepkg::default_base(), &running, interface)` fetches the manifest and
   signature, verifies, and answers `Available`, `UpToDate` or `Incompatible`. `running` is
   `launch::running_version()`, or this crate's own version for the built-in Rosie. The base
   URL is `https://github.com/tahuffman1s/rosie/releases/latest/download`, overridable with
   `ROSIE_PKG_BASE`. Only the user agent `rosie` is sent.
3. `rosiepkg::download(...)` fetches the gz into a staging directory (resumable through a `.part`
   file), checks gz size and sha256, gunzips to `rosie`, checks raw size and sha256, and writes
   `rosie-package.json` and its `.minisig` next to it. The staging directory is
   `/mnt/ext1/eros/update/rosie/`.
4. `launch::install(...)` runs `rosie-launch install MANIFEST SIG BINARY`, streaming its `stage`
   and `progress` lines; a failure returns the launcher's `error` text. On success a restart of
   Rosie runs the new version: call `idle::announce_restart()` and exit.
5. `launch::clear_notice` dismisses the "version X abandoned, running Y" message the launcher
   leaves after a fallback (`LaunchStatus::notice`).

Everything blocks: run it on a worker thread. Nothing on the device's FAT partition is trusted;
the launcher re-verifies each package at every start and runs a RAM copy.

## Heartbeat protocol

The launcher passes a pipe in `ROSIE_LAUNCH_FD` (and `ROSIE_LAUNCH_VERSION`, `ROSIE_LAUNCH_TRIAL=1`
on trial). `launch::Heartbeat` writes one line per message, non-blocking (a full pipe or a gone
reader is ignored): `beat` at the first drawn screen and every 30 s, `good` once 20 s after the
first drawn screen (a package on trial is then confirmed), `restart` right before an intentional
exit. A package that sends nothing for 120 s from start (or `good` on trial), or is silent for
180 s later, is killed and abandoned. Without the environment variable everything is a no-op
(simulator, built-in Rosie started directly). The app drives it from `app/src/idle.rs`
(`next_wake` includes the next due message; `tick` sends it). While a hosted app runs,
`App::run` does not: `apps::wait_child` and the quick settings over the app call `idle::beat`.

## Cutting a Rosie release

1. Bump `version` under `[workspace.package]` in `Cargo.toml` (X.Y.Z; refresh `Cargo.lock`),
   and set `INTERFACE_MIN`/`INTERFACE_MAX` if the system interface it targets changed.
2. Commit, then tag exactly that version: `git tag vX.Y.Z && git push origin vX.Y.Z`.
3. The `release` workflow checks the tag against the workspace version, runs
   `cargo test --workspace --locked`, builds like the eros build (same toolchain, no path remapping,
   so the binary is byte-identical to the one eros CI builds from that commit), packages with
   `examples/rosie-package.rs`, signs `rosie-package.json` with the `ROSIE_SIGNING_KEY` secret,
   verifies against `keys/rosie-release.pub`, and creates the GitHub release with the three assets.
   The release notes are the commit message body.
4. `workflow_dispatch` runs the build and packaging only (the package is a workflow artifact;
   nothing is signed or published).

By hand (for a test key): `cargo run -p rosie-update --example rosie-package -- --bin ... --out DIR`,
then `cargo run -p rosie-update --example sign -- sign KEY DIR/rosie-package.json`, then
`... --example rosie-package -- verify PUBKEY DIR`.
