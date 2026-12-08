//! The PocketBook InkPad Lite running eros. Owned by the platform workstream.
//!
//! Facts it rests on (checked against khome's eros device layer, which runs on the
//! device):
//! - `/dev/fb0` is the panel as wired: 1200 wide, 825 high, 8-bit grey. Portrait pixel
//!   (x, y), x in 0..825 and y in 0..1200, is panel pixel (y, 824 - x).
//! - Updates go through `EROS_IOC_UPDATE` / `EROS_IOC_WAIT` / `EROS_IOC_INFO`
//!   (eros repository: driver/kernel/eros_eink_uapi.h). The first update after start
//!   must be a full GC16 of the whole screen.
//! - Touch (ft5x06) already arrives in portrait coordinates: the kernel swaps and
//!   flips it (touchscreen-swapped-x-y, touchscreen-inverted-y).
//! - Keys: 104 KEY_PAGEUP and 115 KEY_VOLUMEUP page back, 109 KEY_PAGEDOWN and 114
//!   KEY_VOLUMEDOWN page forward, 102 Home, 139 Menu, 158 Back, 28 Enter, 116 Power.
//! - Frontlight: /sys/class/backlight, bank A warm, bank B cold, exponential codes;
//!   see khome's frontend/device/eros/powerd.lua for the current split.

use crate::Platform;
use std::io;

/// Open the device. Fails off the device.
pub fn open() -> io::Result<Platform> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "eros platform: not written yet"))
}
