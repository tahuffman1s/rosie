# USB drive mode

With a computer on the cable, Rosie can show the device's books to it as USB drives: the
internal storage (`/mnt/ext1`) and the SD card, if one is in. The mechanism is eros's
(`eros-usbdrive`); Rosie decides when and keeps out of the way.

## For the user

Plug the device into a computer. Rosie asks "USB connected" with **Charge** and
**USB storage**, on every plug-in, and the question goes away by itself if the cable is pulled
before an answer. After USB storage the screen says "Connected to computer". Copy books, then eject
the drives on the computer or tap **Disconnect**. Rosie returns to the Library and scans it, so
new books appear. A charger (no computer) never asks.

Settings, Wi-Fi & connections, **USB connection** (tap to change):

| Choice | What happens on plugging in a computer |
|---|---|
| Ask (default) | the dialog above |
| Always USB storage | connects at once, without asking |
| Always charge | nothing |

"Charge" in the dialog applies to that plug-in only; unplug and plug in again to be asked.
If a file system is busy the connection is refused and a message says why; the device keeps
working as before.

## What Rosie does while connected

The storage is unmounted under Rosie, so nothing reads it: the open book is closed (its place is
saved first), library scans and Calibre transfers are stopped (wireless Calibre resumes
afterwards, and works as before when not connected), and the library database, which lives on
the internal storage, is closed. Taps and keys do nothing but Disconnect, and the device does
not sleep. When the state leaves `exported` (Disconnect, eject, unplug) the library is opened
and scanned again; Rosie waits until `/mnt/ext1` is mounted again so a scan never sees an empty
folder.

## Contract with eros

State file `/run/eros/usb` (override `EROS_USB_STATE`), one line: `idle` (unplugged or charger),
`host` (a computer enumerated the device, nothing exported), `exported internal[ sd]`,
`busy REASON`, `error REASON`. Rosie polls it about once a second while a cable is in, every two
seconds otherwise, and acts on changes only.

Commands (override `EROS_USBDRIVE_CMD`): `eros-usbdrive connect` (sync, unmount, export; nonzero
exit with the reason on stderr, or `busy REASON` in the state file, when a file system is busy)
and `eros-usbdrive disconnect`. The eros watch daemon disconnects by itself on unplug or when
the computer ejects the drives; Rosie only sees the state leave `exported`.

## Code

`app/src/usb/machine.rs` is the pure state machine (inputs: state file changes, user choices,
command results; outputs: actions) with its unit tests. `app/src/usb/mod.rs` carries the
actions out and draws the dialog and page; `usb/tests.rs` runs the whole mode on the sim
(`SimState::usb_plug`, `usb_unplug`, `usb_eject`, `usb.busy`). The platform side is
`System::usb_state / usb_connect / usb_disconnect` and `storage::UsbState`. The setting is
`usb.mode` (`ask`, `always`, `charge`) in `<data>/settings.txt`.
