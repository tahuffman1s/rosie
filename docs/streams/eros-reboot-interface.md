# eros: reboot to recovery / FEL / normal (interface for Rosie)

From the eros repository, `docs/recovery.md` has the full text. Written 2026-12-08, not run on the device.

## Command

    /sbin/eros-reboot recovery|fel|normal [--no-reboot]

Root only (Rosie runs as root). Static binary in the system image (`/sbin/eros-reboot` is a link to
`/sbin/eros-bootctl`). Exit 0 and no return when it restarts; non-zero with a message on stderr if the request
could not be recorded (then nothing restarts). `--no-reboot` records the request only.

| mode | effect on the next boot |
|---|---|
| `recovery` | the boot initramfs enters its recovery environment (shell on USB serial, ssh, Wi-Fi from the SD card config, eros-reflash). One time only; the request is bootctl flags bit0 plus RTC GP5 = 0x52435652, so it survives a power cut between the call and the restart. |
| `fel` | boot0 stops in USB download mode (RTC GP2 = 0x5aa5a55a), for the host tools. Same as `eros-fel-restart`. |
| `normal` | plain restart; clears any pending recovery or FEL request (also the bring-up FEL flag stage 2 leaves in GP2). Use this instead of `reboot(2)` while the bring-up safety net is on. |

Rust: `std::process::Command::new("/sbin/eros-reboot").arg("recovery").status()`; check the status
before assuming the device goes down. Do not call `reboot(2)` directly for a normal restart now: until
the stage 2 safety net is removed, the stale GP2 flag sends it to FEL.

## bootctl (after an update, health check)

`/sbin/eros-bootctl` (options `-d DISK` for an image file, `-o BYTES` for the misc offset):

- `show`: key=value lines: `valid copy seq active state tries max_tries flags recovery_pending rollback
  slot_a_len slot_a_serial slot_a_sha256 slot_b_*`; exit 2 and `valid=0` if no valid record.
- `set-active A|B [good|trial]`: after writing the inactive slot: switch to it, trial, tries 0 (default).
- `set-slot A|B LEN SHA256HEX SERIAL`: record what a slot holds.
- `good`: the running trial system is healthy (state good, tries 0). Rosie calls this after its first screen
  and health check.
- `clear-rollback`: clear flags bit1 after reading it (early init sets it when a trial slot used up its
  tries and was rolled back).
- `recovery` / `clear-recovery`: flags bit0 without restarting.

Every write goes to the other copy with seq+1 and is read back (the contract). The record format is the
A2 contract; Rosie can also implement it natively (`tools/emmc/bootctl.py` is the reference): the
misc partition is p4 (MBR type 0xda), found on the eMMC whose `/sys/block/mmcblkN/device/type` is `MMC`.

## Stage 2

The boot menu has a "Recovery" entry (third row): it sets the same RTC GP5 flag and boots on.
