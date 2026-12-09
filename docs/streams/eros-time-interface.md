# eros: time zone and clock format (interface between Rosie and the system image)

Written 2026-12-09. Rosie side done; the eros side (below) is a proposal, not applied (Rosie must not edit `../eros`).

## What Rosie does

Settings, Date & time (also the "Date & time" tile in quick settings; the status-bar clock tap opens quick settings) lets the user pick a time zone (region, city or search) and the 12/24 hour clock.

- Rosie computes local time itself: the zone's POSIX rule from its bundled table (`crates/rosie-platform/src/tz_table.rs`, from `tools/gen-tz-table.py`) gives the UTC offset including daylight saving; it is re-evaluated at start-up (`timeset::start`) and about once a minute. It does not use `TZ`.
- Rosie's own settings: `/mnt/ext1/eros/rosie/settings.txt` keys `time.zone` (IANA name), `time.h24`, `time.auto`.
- Apps started by Rosie read the offset from `/mnt/ext1/eros/rosie/utc_offset` (seconds) and the format from `/mnt/ext1/eros/rosie/time_format` (`12` or `24`) through `Platform::clock` (`time_text()`).
- System-wide zone, written on every pick and again at every Rosie start (atomic rename, FAT):
  - `/mnt/ext1/eros/timezone`: the IANA name, one line, e.g. `Europe/Berlin`.
  - `/mnt/ext1/eros/localtime`: the POSIX TZ rule, one line, e.g. `CET-1CEST,M3.5.0,M10.5.0/3` (UTC zones: `UTC0`).

## What eros must add

The image has no zoneinfo, and musl reads `TZ` (or a TZif `/etc/localtime`), so the shell, `date`, logs and ssh sessions stay in UTC until `TZ` is set from the file. `rc.sys` runs as a child of init, so what it exports does not reach init's other children; it has to leave the value where both a login shell and init can read it.

1. In `rootfs/overlay-own/etc/eros/rc.sys`, after the "System clock from the RTC" block (and after `/mnt/ext1` is mounted; if init mounts it later, put this in `rc.local` or the init code that mounts it):

```sh
# Time zone chosen in Rosie (Settings, Date & time): POSIX TZ rule on the data partition.
if [ -r /mnt/ext1/eros/localtime ]; then
	tz=$(head -n 1 /mnt/ext1/eros/localtime 2>/dev/null)
	case $tz in
	"" | *[!A-Za-z0-9+,./:\<\>-]*) say "bad /mnt/ext1/eros/localtime" ;;
	*) echo "$tz" >/run/eros-tz && say "time zone rule $tz" ;;
	esac
fi
```

2. Shells: add to `rootfs/overlay-own/etc/profile` (create it if there is none; busybox `ash` reads it for login shells, getty on ttyGS0 and dropbear):

```sh
[ -r /run/eros-tz ] && export TZ="$(cat /run/eros-tz)"
```

3. Rosie and its children (optional, Rosie itself does not need it; apps that call `localtime()` do): in `init/init.c` (`-DEROS_SYSTEM`) after `rc.sys` returns, read `/run/eros-tz` and `setenv("TZ", value, 1)` before starting Rosie.

A zone changed while the system runs is seen by new shells after the next boot only (Rosie rewrites the files at once; `/run/eros-tz` is made at boot). If wanted sooner, Rosie can run `sh -c 'cp /mnt/ext1/eros/localtime /run/eros-tz'` after a pick (not done).

Failure mode: missing or unreadable files leave `TZ` unset (UTC), which is what the system did before.
