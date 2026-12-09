# System updates: A/B boot slots (design only)

Status: design, nothing implemented. No eros boot code has been changed. Every step that
touches the boot path is tried on a spare card by the lead first.

Note (round 2, `eros/docs/re/bootloader.md`): the boot ROM does not boot from the SD slot
on this device, so in practice the slots are the eMMC's (same sectors, both currently hold
the identical stock package). Nothing in the chain is signed, and boot0 keeps two copies at
eMMC sectors 384 and 512.

## What the hardware path gives us (from eros `docs/boot.md`, `boot/stub.S`)

- boot0 reads a sunxi-package from sector **32800**; if its additive checksum is bad it
  tries **24576**. That checksum test is the *only* selection boot0 makes: a valid
  package at 32800 always wins.
- Slot sizes on the card: 24576..32800 = 8224 sectors (**~4.0 MiB**), 32800..49152 =
  16352 sectors (~8 MiB). A package (stub + zImage + DTB + built-in initramfs) must fit
  in 4 MiB to be usable in either slot.
- The stub arms the watchdog (16 s, full reset) and writes RTC general purpose register 2
  (`0x01c20508`). RTC GP registers survive a watchdog reset (that is how the FEL fallback
  works today) but not a power loss.
- The stub cannot write the card; it has no SD driver. boot0 leaves SMHC0 initialised
  and the card in transfer state when it jumps to the stub.

Names used below: slot **P** (primary, 32800) and slot **F** (fallback, 24576).

## Plan 1 (no stub SD access): "invalidate P to fall back"

The known-good system always ends up in F before P is replaced.

Update, done by Rosie (root, raw access to the card's block device):

1. Download and verify the system package (same minisign key and manifest as app
   updates, `kind: "system"`, containing `boot.pkg` and optionally `rootfs.img`).
2. If F is not byte-identical to P, copy P to F, read F back and compare. Now F = running
   system.
3. Write the new package into P **with its checksum word zeroed** (all data first, then
   `fsync`/`BLKFLSBUF`), read back and compare, then write the one sector holding the
   correct checksum last. A power cut at any point before that last sector leaves P
   invalid, so boot0 boots F (good). The last write is a single 512-byte sector, which
   SD cards write atomically in practice.
4. Write the marker (below) with `state = trial, tries = 0`, then reboot.

Trial and tries counter:

- The marker lives in a reserved sector, e.g. **sector 49150** (just below the raw log
  area at 49152; needs agreeing with workstream A / the eros layout), two copies with a
  sequence number and CRC32 so a torn write leaves the older copy valid:
  `magic "EROSAB01", seq u32, state {good, trial}, tries u8, max_tries u8,
  p_sha256, f_sha256, crc32`.
- eros `init` (pid 1, in the initramfs, which runs before anything else) reads the
  marker. If `state = trial`: increments `tries` and writes the marker; if `tries >
  max_tries` (3), it zeroes P's checksum word and reboots, so boot0 takes F, then
  sets `state = good` for F's view (F's init sees P invalid and the marker in trial
  and records the rollback for Rosie to report).
- Rosie, after its first drawn screen *and* after the app-level health check, sets
  `state = good` (the same "healthy" call that app updates use). From then on the next
  update copies this P into F.
- Hangs before init: the stub's watchdog resets the device after 16 s. The RTC GP
  register then holds the FEL flag, so boot0 stops in USB download mode: recovery needs
  the computer. This is the one hole of Plan 1 (a kernel that never reaches init), and
  it is why Plan 2 exists. Kernel and DTB changes are the rare part of a system update;
  rootfs-only updates (below) never hit it.

## Plan 2 (recommended end state): the stub chooses

The stub gains a tiny read-only SD path: SMHC0 is already set up by boot0, so the stub
only needs CMD18 (multi-block read) with PIO FIFO reads, about 100 lines of assembly or
freestanding C, and no writes.

- The stub in P becomes a selector. It reads the marker sector and an RTC GP register
  used as the tries counter (a different register from the FEL flag, and stops arming
  the FEL flag in normal builds):
  - `state = good`: boot the kernel image it carries (or the one named "active").
  - `state = trial` and RTC tries < max: increment the RTC counter, load the *trial*
    kernel + DTB from the inactive slot with CMD18 into RAM (low 128 MiB, as for FEL
    loads; reuses the existing `kernel_abs`/`dtb_abs` path), boot it.
  - `state = trial` and RTC tries >= max: boot the known-good image, pass
    `eros.rollback=1` on the command line (or a DT chosen property) so Rosie can tell
    the user.
- The watchdog stays armed until the kernel's watchdog driver takes over, so a kernel
  hang ends in a reset that the counter catches: no computer needed.
- The counter is in RTC (no card writes in the stub). On power loss mid-trial the
  counter restarts at 0, which only costs extra tries.
- Rosie clears trial by writing the marker `state = good, active = <new slot>`.
- The checksum trick from Plan 1 stays as the last resort: a P that does not load at all
  still falls to F through boot0.

## Root filesystem

The boot package currently carries the built-in initramfs. If the root filesystem
becomes a separate image (eros `rootfs/`), it gets the same A/B treatment as two image
files or partitions (`rootfs-a`, `rootfs-b`) on the card; init mounts the one the marker
names for the slot that booted, and a rootfs-only update needs no boot-path writes at
all: write the inactive image to a temp file, fsync, verify sha256, rename, flip the
marker to trial. That is the safe, common case and should come first.

## How Rosie writes the inactive slot safely (both plans)

- Only after the package's minisign signature and every sha256 verify.
- Refuse unless on mains/battery above 50 % (platform battery API, workstream A).
- Open the card's raw block device `O_SYNC`; never touch sectors outside
  [24576, 32800) / [32800, 49152) / the marker sectors; check the package fits the slot
  (F: 4 MiB) before writing anything.
- Read back and compare every write; write the commit sector (checksum or marker) last.
- Keep the downloaded package on the FAT partition until the new system reports good,
  so a rollback can be retried without a download.

## Needs and open questions

- eros changes (workstream A / lead, spare card): marker sector reservation in the card
  layout; init reading/writing the marker (Plan 1); stub SD read + selector (Plan 2);
  a normal build that does not set the FEL flag on every boot.
- Confirm on hardware that RTC GP registers other than #2 survive watchdog reset and
  are not used by boot0.
- Confirm boot0 really falls back on a bad checksum at 32800 (vendor source says so;
  `boot/test_image.py` could model it).
- Platform API for Rosie: `raw_card_device()`, battery level, `reboot()`.

## Implemented flow: eros firmware update (`rosie_update::system`)

Backend for updating the eros OS itself (not Rosie). All calls block; the UI runs them on
a worker thread. Releases are published in the public repo `tahuffman1s/eros-releases`
(`system::EROS_RELEASES_REPO`).

1. **Check.** `check(api_base, current)` GETs `{api_base}/repos/tahuffman1s/eros-releases/releases/latest`
   (unauthenticated, User-Agent `rosie`) and returns `UpToDate` or `Available(SystemRelease)`
   (version from tag `vX.Y.Z`, `published_at`, Markdown notes, assets). Errors are distinct:
   `Offline` (DNS/connect failure), `RateLimited` (403 with `X-RateLimit-Remaining: 0` or
   `Retry-After`, or 429; reset time included), `NoReleases` (404), `Http`. The running
   version comes from `running_version(root)`: `/etc/eros-release` (bare `X.Y.Z` or
   `VERSION=`/`VERSION_ID=`), else `/etc/os-release` `VERSION_ID`; unknown counts as older
   than any release. `should_auto_check(last, now, enabled, on_wifi)` gives the daily
   automatic check.
2. **Manifest.** Assets `eros-update.json` + `eros-update.json.minisig` are downloaded to
   the staging dir, verified with the Rosie release key (same as app updates), then parsed
   (`format` must be 1; unknown fields ignored). `version` must equal the release tag and
   `min_rosie` must be <= the running Rosie, else `MinRosie`.
3. **Download.** `download_image` writes `eros-system-vX.Y.Z.img.gz.part`, first checking
   free space (size + 16 MiB margin, `NoSpace`). An existing `.part` is resumed with a
   `Range` header (a 200 reply restarts from zero). The sha256 is checked against the
   manifest; on mismatch the file is deleted. Then the file is renamed to its final name.
   The boot package is fetched the same way when `boot.changed`. Cancelling keeps the
   `.part` for the next resume.
4. **Install.** `install()` runs `/usr/sbin/eros-update install <manifest> <sig> <img.gz>`;
   stdout `progress N` lines drive the progress bar, other output becomes the error text.
   On success the inactive slot is armed as a trial slot.
5. **Restart.** The UI offers a restart: `reboot()` = `eros-bootctl reboot normal` (unmounts
   the FAT volumes first).
6. **Trial and confirm.** The new system boots in state `trial`. After Rosie's first healthy
   start, `confirm_boot_good()` reads `eros-bootctl show` and only if `state=trial` runs
   `eros-bootctl good` (state=good, tries=0).
7. **Fallback.** If the new system never calls `good`, the boot code counts tries and
   falls back to the previous slot by itself (`rollback=1` in `show`, see `boot_state()`);
   Rosie can tell the user the update was rolled back.
