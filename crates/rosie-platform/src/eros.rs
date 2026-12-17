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
//! - Keys: 104 KEY_PAGEUP, 115 KEY_VOLUMEUP and 402 KEY_CHANNELUP page back; 109
//!   KEY_PAGEDOWN, 114 KEY_VOLUMEDOWN and 403 KEY_CHANNELDOWN page forward; 102 Home,
//!   139 Menu, 158 Back, 28 Enter, 116 Power.
//! - Frontlight: /sys/class/backlight, bank A warm, bank B cold, exponential codes;
//!   see khome's frontend/device/eros/powerd.lua for the current split.
//!
//! Every path can be moved with an environment variable, which is how the tests run
//! this code on the computer against fakes:
//!
//! | Variable | Default |
//! |---|---|
//! | `EROS_FB_DEV` | `/dev/fb0` |
//! | `EROS_INPUT_DIR` | `/dev/input` |
//! | `EROS_TOUCH` | empty; `swap`, `mirror_x`, `mirror_y` correct touch positions |
//! | `EROS_BACKLIGHT_DIR` | `/sys/class/backlight` |
//! | `EROS_FL_SWAP` | `1` swaps the warm and cold banks |
//! | `EROS_POWER_SUPPLY_DIR` | `/sys/class/power_supply` |
//! | `EROS_POWEROFF_CMD`, `EROS_REBOOT_CMD` | unset: sync and the reboot system call |
//! | `EROS_WPA_CTRL` | `/run/wpa_supplicant/wlan0` (see `wifi`) |
//! | `EROS_WIFI_IFACE`, `EROS_NET_DIR`, `EROS_RFKILL_DIR` | `wlan0`, `/sys/class/net`, `/sys/class/rfkill` (see `wifi_adapter`) |
//! | `EROS_WIFI_ON_CMD`, `EROS_WIFI_OFF_CMD` | unset: `/usr/sbin/eros-wifi on` / `down` if present, else rfkill `soft` |
//! | `EROS_DEVMEM` | `/dev/mem`; `reboot_to` writes the RTC flags there (see `power`) |
//! | `EROS_POWER_STATE`, `EROS_MEM_SLEEP` | `/sys/power/state`, `/sys/power/mem_sleep` |
//! | `EROS_SD_STATE`, `EROS_SD_MOUNT` | `<sys root>/run/eros/sd`, `/mnt/sd` (the SD card; see `system`) |
//! | `EROS_SDMOUNT_CMD`, `EROS_LED_CMD` | `eros-sdmount` (`eject` / `mount`), `eros-led` (`apply`) |
//! | `EROS_USB_STATE`, `EROS_USBDRIVE_CMD` | `<sys root>/run/eros/usb`, `eros-usbdrive` (`connect` / `disconnect`; USB drive mode, see `system`) |
//! | `EROS_IIO_DIR` | `/sys/bus/iio/devices` (the accelerometer; see `accel`) |
//! | `EROS_USBHOST_ALLOW` | `/sys/module/wusb3801/parameters/allow_source` (USB host gate; absent: no host mode; see `usbhost`) |
//! | `EROS_TYPEC_DIR` | `/sys/class/typec` (`port0/power_role`, `port0/port0-partner`; see `usbhost`) |
//! | `EROS_DATA_ROOT` | `/mnt/ext1` (books; Rosie's data in `eros/rosie`) |
//! | `EROS_SYS_ROOT` | empty; prefix for `/proc`, `/sys`, `/etc`, `/var`, `/run` reads |
//! | `EROS_RTC_DEV` | `/dev/rtc0` |
//! | `EROS_SSH_CMD` | `eros-ssh` (`apply`; SSH over Wi-Fi, key login only) |
//! | `EROS_QUICKSTART_CMD` | `eros-quickstart` (`arm`; the next start is a quick one, see `system`) |

use crate::Platform;
use std::io;
use std::path::PathBuf;

pub mod accel;
pub mod battery;
pub mod display;
pub mod input;
pub mod ioctl;
pub mod light;
pub mod power;
pub mod system;
pub mod usbhost;
pub mod wifi;
pub mod wifi_adapter;

/// `name` from the environment if set and not empty, else `default`.
pub(crate) fn env_or(name: &str, default: &str) -> String {
    match std::env::var(name) {
        Ok(v) if !v.is_empty() => v,
        _ => default.to_string(),
    }
}

pub(crate) fn env_path(name: &str, default: &str) -> PathBuf {
    PathBuf::from(env_or(name, default))
}

/// Open the device. Fails off the device (unless the environment points at fakes).
pub fn open() -> io::Result<Platform> {
    let display = display::ErosDisplay::open(&env_path("EROS_FB_DEV", "/dev/fb0"))?;
    let input = input::ErosInput::open_dir(&env_path("EROS_INPUT_DIR", "/dev/input"), &env_or("EROS_TOUCH", ""))?;
    let light = light::ErosLight::open(
        &env_path("EROS_BACKLIGHT_DIR", "/sys/class/backlight"),
        env_or("EROS_FL_SWAP", "0") == "1",
    )
    .ok()
    .map(|l| Box::new(l) as Box<dyn crate::Light>);
    let battery = battery::ErosBattery::open(&env_path("EROS_POWER_SUPPLY_DIR", "/sys/class/power_supply"))
        .map(|b| Box::new(b) as Box<dyn crate::Battery>);
    let power = Some(Box::new(power::ErosPower::from_env()) as Box<dyn crate::Power>);
    let system = system::ErosSystem::from_env();
    Ok(Platform {
        name: "eros",
        display: Box::new(display),
        input: Box::new(input),
        light,
        accel: accel::ErosAccel::open(&env_path("EROS_IIO_DIR", "/sys/bus/iio/devices")).map(|a| Box::new(a) as Box<dyn crate::Accel>),
        usbhost: usbhost::ErosUsbHost::from_env().map(|u| Box::new(u) as Box<dyn crate::UsbHost>),
        battery,
        power,
        clock: Box::new(system::ErosClock::from_env()),
        wifi: wifi_adapter::ErosWifi::open().map(|w| Box::new(w) as Box<dyn crate::Wifi>),
        wifi_probe: Some(Box::new(|| wifi_adapter::ErosWifi::open().map(|w| Box::new(w) as Box<dyn crate::Wifi>))),
        system: Box::new(system),
    })
}
