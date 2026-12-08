# Stream A: platform and system

## What exists

`crates/rosie-platform/src/eros.rs` + `eros/`:

| File | What |
|---|---|
| `eros.rs` | `open()` assembles the Platform; env overrides table in its doc comment |
| `eros/ioctl.rs` | eros uapi structs and ioctl numbers; `EinkIoctl` trait, `FdIoctl` (real), `RecordingIoctl` (fake) |
| `eros/display.rs` | mmap'ed /dev/fb0, portrait -> panel rotation (tiled copy), first update forced full GC16, EBUSY wait + retry |
| `eros/input.rs` | all /dev/input/event*, MT protocol B -> Touch with tracking ids, key map, EROS_TOUCH adjust, SYN_DROPPED resync |
| `eros/light.rs` | powerd.lua port: current-space warm/cold split, LM3630A exponential codes, EROS_FL_SWAP |
| `eros/battery.rs` | axp20x-battery (or first supply of type Battery) |
| `eros/power.rs` | EROS_POWEROFF_CMD / EROS_REBOOT_CMD, else sync + reboot(2) |
| `eros/wifi.rs` | wpa_supplicant control socket (`WpaCtrl`): scan, results, status, networks, add/select/remove, disconnect, save; `run_dhcp` (EROS_DHCP_CMD, default udhcpc) |

eros repository: `rootfs/buildroot/` builds busybox, dropbear, wpa_supplicant, iw,
zlib from source (Buildroot, musl) into `build/eros-rootfs-buildroot.tar`.

eros repository, round 2: own waveform format EWF (`docs/waveform.md`), tools in
`tools/waveform/` (wbf -> `waveform/src/` text -> .ewf, DC-balance checker), driver
reader takes .ewf or .wbf by magic (default still .wbf). Tests:
`python3 tools/waveform/test_roundtrip.py`, `sh driver/test/run.sh`.

## How to test

    export CARGO_TARGET_DIR=target/A
    cargo test -p rosie-platform
    cargo build --release --target armv7-unknown-linux-musleabihf -p rosie-platform

Fakes: framebuffer = regular file + `RecordingIoctl`; evdev = fifos; sysfs = temp
dirs; wpa_supplicant = a datagram socket thread. Light tests match khome's
test_device.lua numbers (129/0, 105/105, 255/0, 7, 0).

## Open

- Nothing tried on the device yet (lead).
- `eros::open()` needs a real eros fb (EROS_IOC_INFO); there is no end-to-end test of
  it on the computer, only of each part.
- Power: no unmount / remount-ro of /mnt/ext1 before reboot(2), only sync.
- Proposed for lib.rs: a `Wifi` trait and `Platform.wifi` (see the report).
- Suspend: nothing until the kernel can sleep.
