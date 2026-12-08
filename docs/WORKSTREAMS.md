# Workstreams: rules for everyone working on Rosie

Read `docs/DESIGN.md` first. Four workstreams, each with one owner (a coordinator):

| | Workstream | Owns |
|---|---|---|
| A | Platform and system | `crates/rosie-platform/src/eros*`, new platform modules (wifi, storage); the eros repository's `rootfs/buildroot/` (new) |
| B | UI and app | `crates/rosie-ui/`, `app/`, `assets/` |
| C | Library and reader | `crates/rosie-library/`, `crates/rosie-reader/` |
| D | Calibre and updates | `crates/rosie-calibre/`, `crates/rosie-update/` |

## Rules

1. **Stay in your paths.** `crates/rosie-platform/src/lib.rs`, `Cargo.toml` (workspace)
   and `docs/DESIGN.md` are shared contracts: propose changes in your report, don't
   make them. Add dependencies only in your own crates' `Cargo.toml`.
2. **Never touch the device**: no ssh, no `sunxi-fel`, nothing in the eros repository's
   `tools/boot/`, no sudo, no block devices. Device trials are done by the lead.
3. **No git commits or pushes.** The lead reviews and commits.
4. **Build directory:** `export CARGO_TARGET_DIR=target/<A|B|C|D>` so builds don't wait
   on each other.
5. **Done means:** `cargo test -p <your crates>` passes; `cargo build --release --target
   armv7-unknown-linux-musleabihf -p <your crates>` builds (static ARM); no new
   warnings. Screens are checked as PNGs from the sim platform.
6. **Dependencies:** AGPL-3.0-compatible licenses only; prefer pure Rust; C libraries
   only when needed, built from source by the crate's build script for both targets.
   Downloads in scripts are pinned with a sha256.
7. **Notes:** keep `docs/streams/<A|B|C|D>.md` current: what exists, how to test it,
   what is open. Short.
8. **Henchmen:** coordinators hand work to Sonnet agents (Agent tool, `model:
   "sonnet"`) in self-contained tasks: the goal, the files, the interfaces to use, and
   the test that proves it done. Give each henchman only what its task needs. Review
   what comes back (read the diff, run the tests) before accepting it.
9. **Report to the lead** in at most 200 words: what is done and tested, what is not,
   proposed contract changes, questions that need the owner.

## The device in one paragraph

PocketBook InkPad Lite (PB970), Allwinner B288 (2× Cortex-A7, 1 GHz, NEON), 512 MB RAM,
825×1200 portrait e-ink at 150 dpi (16 greys), capacitive multitouch, page keys and a
few more keys, warm and cold frontlight, Wi-Fi, SD card with a FAT partition (books
and Rosie's data at `/mnt/ext1`). eros: mainline Linux 7.4, own e-ink driver; Rosie is
the only program on screen and runs as root for now.
