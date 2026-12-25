# eros: sound (interface between Rosie and the system image)

Written 2026-12-25. Both sides are written; neither has run on a device. The PocketBook InkPad Lite has no sound hardware, so on
it nothing changes: this is for a device that has sound (a Kindle with Bluetooth audio, a
board with a headphone jack or a USB sound card).

## What Rosie does

Rosie does not talk to PipeWire. It runs one command of the system, `/usr/sbin/eros-audio`
(`EROS_AUDIO_CMD` overrides the path), and shows what it prints (`app/src/audio.rs`).

- The command does not exist, or answers `state=absent`: Rosie has no sound anywhere. No Settings row, no slider in
  the quick settings, nothing is run. This is every system today.
- The command exists: Settings gets a "Sound" row (after Light) with a page: volume, mute
  and the list of outputs, the one in use ticked. The quick settings get a volume slider
  under the light sliders while there is an output (also over a running app).
- `status` is run at start, when the Sound page or the quick settings open, every 3 s
  while the Sound page is open, and after every change. Nothing is polled otherwise.
- **Bluetooth** (Sound, Bluetooth; only where `bt status` reports an adapter): on and
  off, "Look for devices", a tap pairs a new device, connects a paired one or disconnects
  a connected one, a long press forgets. Offered even with no output, since on a device
  without a socket this is how one gets an output (`app/src/bluetooth.rs`).
- **Play a file** (Sound, Play a file; only with an output): a folder browser over the
  storage listing sound files. A tap plays one and the next file of the folder follows.
  Playing goes on while reading and keeps the device from sleeping by itself. No pause,
  no place within a file. A sound file an app asks Rosie to open plays here when no
  Music default app is chosen (`app/src/player.rs`).
- **Keys**: key-map actions `volume_up`, `volume_down` (steps of 5) and `toggle_mute`,
  bound to nothing by default (the PocketBook has no such keys; a port binds them in
  `keymap.toml`), and the volume and mute keys of a USB keyboard. Nothing without an output.
- Apps may declare the `audio` permission in `app.toml` ("Play sound"); like the others
  it is shown at install and not enforced.

## The command

```
eros-audio status       print the state, see below; exit 0
eros-audio volume N     N = 0..100, volume of the output in use
eros-audio mute on|off
eros-audio output ID    use this output from now on (an id from status)
eros-audio play FILE    play the file to the end, then exit 0; Rosie ends it with SIGKILL
                        to stop. A file it cannot play: non-zero and the reason.
eros-audio bt status    see below; exit 0
eros-audio bt power on|off
eros-audio bt scan      look for devices for about 10 s, then exit; what is found shows
                        in bt status meanwhile (Rosie reads it every 0.3 s)
eros-audio bt pair ADDR         pair, trust and connect; may take half a minute
eros-audio bt connect ADDR      a paired device
eros-audio bt disconnect ADDR
eros-audio bt forget ADDR
```

`bt status` prints `bluetooth=none` (no adapter: Rosie shows no Bluetooth), `off` or `on`,
and for `on` one line per device known or seen:

```
device=AA:BB:CC:DD:EE:FF<TAB>1<TAB>0<TAB>Travel earbuds     address, paired, connected, name
```

A command that does not know `bt` at all (prints anything else, or fails) is taken as no
adapter. Rosie runs one slow request at a time (scan, pair, connect) and only passes an
address that `bt status` listed. Pairing is "just works" only: a device that wants a
PIN typed or confirmed is not supported.

`status` prints `key=value` lines; Rosie ignores keys it does not know:

```
state=ready             ready: there is an output. none: sound runs, nothing to play
                        through. off: sound is not running. absent: this system cannot
                        have sound. Only for ready do the other lines follow.
volume=41               0..100
muted=0                 0 or 1
output=55<TAB>*<TAB>Built-in Audio Analog Stereo      one line per output:
output=54<TAB>-<TAB>FiiO K11 Analog Stereo            id, * for the one in use, name
```

A request that cannot be carried out exits non-zero with the reason as the last line on
stderr, after `eros-audio: `; Rosie shows it ("Could not set the volume: ...").

Rosie raises the volume in steps of 5 from the slider's buttons and to any value from its
track, sends `mute off` when the volume is moved above 0 while muted, and only ever passes
an output id that `status` listed.

## The system side

In eros since 2026-12-25: `rootfs/overlay-own/usr/sbin/eros-audio` (this contract, plus
`start` and `stop` for the daemons), PipeWire, WirePlumber and BlueZ in the image, and
`docs/audio.md` there for how they are started and what is kept. The command is in every
eros image; on a kernel with neither sound nor Bluetooth (the PocketBook's) `status`
answers `state=absent`, which Rosie takes, once at start, as no command at all. Checked
off-device only, on both sides (`rootfs/test/test-eros-audio.sh` there, `audio_tests.rs`
here, each against stand-ins); no device has made a sound yet.

Failure modes: no command or `state=absent`, no sound in Rosie (as before). The command
without a running PipeWire prints `state=off` and the Sound page says sound is not
running. PipeWire without a device prints `state=none` and the page asks for headphones
or a speaker.

## Not done

- No pause, seeking or remembered place in the file player; no text to speech; no input
  (microphone) side; no Bluetooth devices that need a PIN.
- Sleep stops the sound (the device suspends); whether a Bluetooth link comes back by
  itself after waking is the system's matter and not looked at.
- MP3 and AAC files: eros' `pw-play` reads WAV, FLAC, Ogg Vorbis and Opus; others are
  refused with the reason shown.
- The Music default app (`docs/apps.md`, "Default apps") is where a player would plug in.
