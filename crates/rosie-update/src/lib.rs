//! Application updates for Rosie.
//!
//! Releases are published on GitHub as a `.tar.gz` package (a `manifest.json`
//! plus the files it lists, each with a sha256) and a detached minisign
//! signature `<package>.minisig`. The package is verified against a public key
//! supplied by the caller (a compiled-in `const` in the app, a test key in
//! tests) before anything is extracted.
//!
//! # Layout under the install root (`/mnt/ext1/rosie` on the device)
//!
//! ```text
//! versions/<version>/rosie        the binary (plus assets/ and manifest.json)
//! versions/<version>.tmp/         staging while installing, renamed when complete
//! state.json                      rollback state, written atomically
//! ```
//!
//! # State machine (`state.json`)
//!
//! Fields: `current`, `previous`, `pending` (a version), `pending_tries`, `bad`.
//!
//! * `Updater::install` verifies, extracts to `<version>.tmp`, fsyncs, renames to
//!   `<version>`, then prunes every version that is not current, previous or
//!   pending.
//! * `Updater::stage(v)`: `pending = v`, `pending_tries = 0`.
//! * `launch_choice(root)`, called by the launcher before each start:
//!   - `pending` set and `pending_tries < MAX_TRIES`: `pending_tries += 1`
//!     (persisted first), returns the pending binary;
//!   - `pending` set and `pending_tries >= MAX_TRIES`: the pending version never
//!     proved healthy, so `pending = None`, it is added to `bad` (never offered
//!     again), and the current binary is returned;
//!   - otherwise the current binary is returned. `None` means no installed
//!     version: run the factory binary. State errors also fall back to current.
//! * `mark_healthy(root, running)`, called by the app after its first drawn
//!   screen: if `running == pending` then `previous = current`,
//!   `current = pending`, `pending = None`, `pending_tries = 0`, and old
//!   versions are pruned. Otherwise nothing changes.
//! * `rollback(root)`: manual; `current` and `previous` swap, `pending` is
//!   cleared. Fails if there is no `previous`.

mod error;
mod fetch;
mod install;
pub mod launch;
mod keys;
mod package;
pub mod rosiepkg;
mod state;
pub mod system;

pub use error::{Error, Result};
pub use fetch::{download, latest_release, Asset, Release};
pub use install::{install, prune, Updater};
pub use keys::{keygen, sign_file, verify_file};
pub use package::{pack, FileEntry, Manifest};
pub use state::{launch_choice, mark_healthy, rollback, State, MAX_TRIES};

/// The public key Rosie's releases are signed with (minisign, key id 6A9CD19CF1D57778;
/// also `keys/rosie-release.pub`). CI signs with the `ROSIE_SIGNING_KEY` secret.
pub const RELEASE_PUBLIC_KEY: &str = "RWR4d9XxnNGcagfOSTaKRaUyBgTtaMvHEDH0d/St+UVjyI9B6euWrN5u";
