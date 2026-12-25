use super::*;
use crate::app::Tab;
use rosie_platform::sim;
use std::os::unix::fs::PermissionsExt;

struct Rig {
    p: Platform,
    app: App,
    dir: tempfile::TempDir,
}

/// A stand-in for the system's eros-audio. Its folder holds `state` (off, none or ready),
/// `volume`, `muted` (exists: muted), `outputs` (lines `id<TAB>name`) and `use` (the id in
/// use); `volume 13` fails with a reason.
const FAKE: &str = r#"#!/bin/sh
d=$(dirname "$0")
echo "$*" >>"$d/log"
case $1 in
status)
	s=$(cat "$d/state")
	echo "state=$s"
	[ "$s" = ready ] || exit 0
	echo "volume=$(cat "$d/volume")"
	[ -e "$d/muted" ] && echo muted=1 || echo muted=0
	u=$(cat "$d/use")
	while IFS='	' read -r id name; do
		[ "$id" = "$u" ] && m='*' || m='-'
		printf 'output=%s\t%s\t%s\n' "$id" "$m" "$name"
	done <"$d/outputs" ;;
volume) [ "$2" != 13 ] || { echo "eros-audio: could not set the volume" >&2; exit 1; }
	echo "$2" >"$d/volume" ;;
mute) case $2 in on) : >"$d/muted" ;; off) rm -f "$d/muted" ;; esac ;;
output) echo "$2" >"$d/use" ;;
play)
	case $2 in *bad*) echo "eros-audio: not a sound file" >&2; exit 1 ;; esac
	[ ! -e "$d/hold" ] || exec sleep 30 ;;
bt)
	case $2 in
	status)
		b=$(cat "$d/bt" 2>/dev/null || echo none)
		echo "bluetooth=$b"
		[ "$b" != on ] || sed 's/^/device=/' "$d/devices" ;;
	power) echo "$3" >"$d/bt" ;;
	scan) printf 'AA:BB:CC:00:00:02\t0\t0\tKitchen speaker\n' >>"$d/devices" ;;
	pair | connect)
		case $3 in *:13) echo "eros-audio: it did not pair; put it in pairing mode and try again" >&2; exit 1 ;; esac
		awk -F'\t' -v a="$3" 'BEGIN{OFS="\t"} $1==a{$2=1;$3=1} {print}' "$d/devices" >"$d/devices.new" && mv "$d/devices.new" "$d/devices"
		printf '70\tBluetooth headphones\n' >>"$d/outputs" ;;
	disconnect) awk -F'\t' -v a="$3" 'BEGIN{OFS="\t"} $1==a{$3=0} {print}' "$d/devices" >"$d/devices.new" && mv "$d/devices.new" "$d/devices" ;;
	forget) grep -v "^$3" "$d/devices" >"$d/devices.new"; mv "$d/devices.new" "$d/devices" ;;
	esac ;;
esac
"#;

fn rig(state: &str) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let (p, _st) = sim::headless_in(dir.path());
    let mut app = App::new(&p, true);
    // The simulator, like the PocketBook, has no sound.
    assert!(!app.audio.available);
    let bin = dir.path().join("audiobin");
    std::fs::create_dir_all(&bin).unwrap();
    let cmd = bin.join("eros-audio");
    std::fs::write(&cmd, FAKE).unwrap();
    std::fs::set_permissions(&cmd, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(bin.join("state"), state).unwrap();
    std::fs::write(bin.join("volume"), "40").unwrap();
    std::fs::write(bin.join("outputs"), "51\tHeadphones\n62\tBluetooth speaker [Kitchen]\n").unwrap();
    std::fs::write(bin.join("use"), "51").unwrap();
    app.audio.cmd = cmd;
    app.audio.available = true;
    app.screen = Screen::Root(Tab::Settings);
    Rig { p, app, dir }
}

impl Rig {
    fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join("audiobin").join(name)).unwrap_or_default().trim().to_string()
    }
    fn send(&mut self, msg: Msg) {
        self.app.dispatch(&mut self.p, m(msg)).unwrap();
    }
    fn open(&mut self) {
        self.app.dispatch(&mut self.p, set(SMsg::Open(Page::Sound))).unwrap();
        assert_eq!(self.app.screen, Screen::Setting(Page::Sound));
    }
    fn has(&self, want: &AppMsg) -> bool {
        (0..1200).step_by(3).any(|y| (0..825).step_by(3).any(|x| self.app.hit(x, y).is_some_and(|(m, _)| &m == want)))
    }
}

#[test]
fn status_is_parsed_as_the_command_prints_it() {
    let s = parse_status("state=ready\nvolume=41\nmuted=0\noutput=53\t-\tNavi 31 HDMI/DP Audio Digital Stereo (HDMI) [OMEN 27i IPS]\noutput=55\t*\tBuilt-in Audio Analog Stereo\nnoise\nfuture=1\n");
    assert!(s.ready && s.running && !s.muted);
    assert_eq!(s.volume, 41);
    assert_eq!(s.outputs.len(), 2);
    assert_eq!(s.outputs[0], Output { id: "53".into(), name: "Navi 31 HDMI/DP Audio Digital Stereo (HDMI) [OMEN 27i IPS]".into(), in_use: false });
    assert!(s.outputs[1].in_use);
    assert_eq!(parse_status("state=ready\nvolume=900\nmuted=1\noutput=1\t*\tX\n").volume, 100);
    // No output, not running, nonsense.
    let none = parse_status("state=none\n");
    assert!(none.running && !none.ready);
    assert_eq!(parse_status("state=off\n"), Status::default());
    assert_eq!(parse_status(""), Status::default());
    assert!(!parse_status("state=ready\nvolume=5\n").ready, "ready needs an output");
}

#[test]
fn a_device_without_sound_shows_and_runs_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (mut p, _st) = sim::headless_in(dir.path());
    let mut app = App::new(&p, true);
    assert!(!app.audio.available && !app.audio.ready());
    assert!(settings_row(&app).is_none());
    assert!(quick_row(&app).is_none());
    assert!(!refresh(&mut app));
    assert_eq!(poll_timeout(&app), None);
    // A stray message changes nothing and runs nothing.
    app.dispatch(&mut p, m(Msg::Volume(70))).unwrap();
    assert_eq!(app.audio.st, Status::default());
    assert_eq!(app.audio.note, None);
}

#[test]
fn a_system_whose_kernel_has_no_sound_is_a_device_without_sound() {
    // eros on the PocketBook: the command is there and says so.
    let mut r = rig("absent");
    r.put("bt", "on");
    assert!(parse_status("state=absent\n").absent);
    start(&mut r.app, &mut r.p);
    assert!(!r.app.audio.available && !r.app.audio.ready());
    assert!(settings_row(&r.app).is_none() && quick_row(&r.app).is_none());
    assert!(!r.app.audio.bt.adapter, "Bluetooth is not even asked about");
    assert_eq!(r.file("log"), "status");
    r.send(Msg::Volume(70));
    assert_eq!(r.file("log"), "status", "nothing more is run");
}

#[test]
fn the_page_sets_volume_mute_and_output() {
    let mut r = rig("ready");
    start(&mut r.app, &mut r.p);
    assert!(r.app.audio.ready());
    assert_eq!(summary(&r.app), "40 %");
    r.app.redraw(&mut r.p, Change::Screen).unwrap();
    assert!(r.has(&set(SMsg::Open(Page::Sound))), "the Settings tab has the Sound row");
    r.open();
    assert!(r.has(&m(Msg::Mute)) && r.has(&m(Msg::Output("62".into()))));

    r.send(Msg::Volume(65));
    assert_eq!(r.file("volume"), "65");
    assert_eq!(r.app.audio.st.volume, 65);

    r.send(Msg::Mute);
    assert!(r.app.audio.st.muted);
    assert_eq!(summary(&r.app), "Muted");
    // Moving the volume while muted switches the sound back on.
    r.send(Msg::Volume(70));
    assert!(!r.app.audio.st.muted);
    assert_eq!(r.file("volume"), "70");
    // To nothing: it stays as it is, muted or not.
    r.send(Msg::Mute);
    r.send(Msg::Volume(0));
    assert!(r.app.audio.st.muted);

    r.send(Msg::Output("62".into()));
    assert_eq!(r.file("use"), "62");
    assert!(r.app.audio.st.outputs.iter().any(|o| o.id == "62" && o.in_use));
    // An id that is not in the list is never passed on.
    r.send(Msg::Output("51; reboot".into()));
    assert_eq!(r.file("use"), "62");
    assert!(!r.file("log").contains("reboot"));
}

#[test]
fn a_refusal_is_said_and_the_state_stays_true() {
    let mut r = rig("ready");
    r.open();
    r.send(Msg::Volume(13));
    assert_eq!(r.app.audio.note.as_deref(), Some("Could not set the volume: could not set the volume"));
    assert_eq!(r.app.audio.st.volume, 40);
    r.send(Msg::Volume(20));
    assert_eq!(r.app.audio.note, None);
}

#[test]
fn outputs_that_come_and_go_are_seen_while_the_page_is_open() {
    let mut r = rig("none");
    start(&mut r.app, &mut r.p);
    assert!(!r.app.audio.ready());
    assert_eq!(summary(&r.app), "No output");
    assert!(quick_row(&r.app).is_none());
    // Not polled anywhere but on the page.
    assert_eq!(poll_timeout(&r.app), None);
    r.open();
    assert!(!r.has(&m(Msg::Mute)), "no controls without an output");
    assert_eq!(poll_timeout(&r.app), Some(POLL));
    // Headphones go in.
    std::fs::write(r.dir.path().join("audiobin/state"), "ready").unwrap();
    assert_eq!(tick(&mut r.app, &mut r.p).unwrap(), None, "not due yet");
    r.app.skew_ms += POLL.as_millis() as u64 + 1;
    assert_eq!(tick(&mut r.app, &mut r.p).unwrap(), Some(Change::Content));
    assert!(r.app.audio.ready());
    r.app.redraw(&mut r.p, Change::Content).unwrap();
    assert!(r.has(&m(Msg::Mute)));
    assert!(quick_row(&r.app).is_some());
}

#[test]
fn the_quick_settings_have_the_volume_when_there_is_an_output() {
    let mut r = rig("ready");
    // Opening the panel reads the state fresh.
    std::fs::write(r.dir.path().join("audiobin/volume"), "55").unwrap();
    r.app.dispatch(&mut r.p, AppMsg::Quick(crate::quick::Msg::Toggle)).unwrap();
    assert!(r.app.quick.open);
    assert_eq!(r.app.audio.st.volume, 55);
    let has_volume = |r: &Rig| (0..1200).step_by(3).any(|y| (0..825).step_by(3).any(|x| r.app.hit(x, y).is_some_and(|(m, _)| matches!(m, AppMsg::Set(SMsg::Audio(Msg::Volume(_)))))));
    assert!(has_volume(&r));
    // The output is gone: so is the slider.
    r.app.dispatch(&mut r.p, AppMsg::Quick(crate::quick::Msg::Close)).unwrap();
    std::fs::write(r.dir.path().join("audiobin/state"), "off").unwrap();
    r.app.dispatch(&mut r.p, AppMsg::Quick(crate::quick::Msg::Toggle)).unwrap();
    assert!(!has_volume(&r));
}

// ------------------------------------------------------------------ keys

#[test]
fn volume_keys_step_and_mute_only_where_there_is_sound() {
    use crate::keymap::Action;
    let mut r = rig("ready");
    start(&mut r.app, &mut r.p);
    crate::keymap::run(&mut r.app, &mut r.p, Action::VolumeUp).unwrap();
    assert_eq!(r.file("volume"), "45");
    crate::keymap::run(&mut r.app, &mut r.p, Action::VolumeDown).unwrap();
    crate::keymap::run(&mut r.app, &mut r.p, Action::VolumeDown).unwrap();
    assert_eq!(r.file("volume"), "35");
    crate::keymap::run(&mut r.app, &mut r.p, Action::ToggleMute).unwrap();
    assert!(r.app.audio.st.muted);
    // Not past the ends.
    std::fs::write(r.dir.path().join("audiobin/volume"), "98").unwrap();
    r.send(Msg::Step(KEY_STEP));
    assert_eq!(r.file("volume"), "100");
    // A keyboard's media keys.
    assert_eq!(media_key(&r.app, 114), Some(m(Msg::Step(-KEY_STEP))));
    assert_eq!(media_key(&r.app, 115), Some(m(Msg::Step(KEY_STEP))));
    assert_eq!(media_key(&r.app, 113), Some(m(Msg::Mute)));
    assert_eq!(media_key(&r.app, 30), None);
    // Without an output the keys do nothing and run nothing.
    std::fs::write(r.dir.path().join("audiobin/state"), "none").unwrap();
    refresh(&mut r.app);
    let log = r.file("log");
    assert_eq!(media_key(&r.app, 115), None);
    crate::keymap::run(&mut r.app, &mut r.p, Action::VolumeUp).unwrap();
    assert_eq!(r.file("log"), log);
}

// ------------------------------------------------------------------ bluetooth

use crate::bluetooth::{self as bt, Job};

impl Rig {
    fn bt(&mut self, msg: bt::Msg) {
        self.send(Msg::Bt(msg));
    }
    fn put(&self, name: &str, text: &str) {
        std::fs::write(self.dir.path().join("audiobin").join(name), text).unwrap();
    }
    /// Let the clock run until the job (or the file playing) is over.
    fn settle(&mut self) {
        for _ in 0..400 {
            self.app.skew_ms += 600;
            tick(&mut self.app, &mut self.p).unwrap();
            if self.app.audio.bt.job().is_none() && !crate::player::playing(&self.app) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("it never finished");
    }
}

#[test]
fn bluetooth_status_is_parsed() {
    let (adapter, on, devs) = bt::parse_status("bluetooth=on\ndevice=AA:BB:CC:00:00:01\t0\t0\tZed\ndevice=AA:BB:CC:00:00:03\t1\t0\tBuds\ndevice=AA:BB:CC:00:00:04\t1\t1\tSpeaker\ndevice=rubbish\t1\t1\tX\ndevice=AA:BB:CC:00:00:05; reboot\t1\t1\tY\n");
    assert!(adapter && on);
    assert_eq!(devs.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["Speaker", "Buds", "Zed"], "connected, paired, seen");
    assert_eq!(bt::parse_status("bluetooth=off\n"), (true, false, vec![]));
    assert_eq!(bt::parse_status("bluetooth=none\n"), (false, false, vec![]));
    // A command from before Bluetooth: its usage text, or nothing.
    assert_eq!(bt::parse_status(""), (false, false, vec![]));
}

#[test]
fn no_adapter_no_bluetooth() {
    let mut r = rig("none");
    start(&mut r.app, &mut r.p);
    assert!(!r.app.audio.bt.adapter);
    assert!(bt::settings_row(&r.app).is_none());
    let log = r.file("log");
    r.bt(bt::Msg::Power);
    r.bt(bt::Msg::Scan);
    assert_eq!(r.file("log"), log, "nothing is run");
}

#[test]
fn headphones_are_found_paired_and_become_the_output() {
    let mut r = rig("none");
    r.put("outputs", "");
    r.put("bt", "off");
    r.put("devices", "");
    start(&mut r.app, &mut r.p);
    assert!(r.app.audio.bt.adapter && !r.app.audio.bt.on);
    // The Sound page offers Bluetooth although there is no output.
    r.open();
    assert!(r.has(&set(SMsg::Open(Page::Bluetooth))));
    r.app.dispatch(&mut r.p, set(SMsg::Open(Page::Bluetooth))).unwrap();
    assert_eq!(bt::row_value(&r.app), "Off");
    // Off: nothing to look for.
    r.bt(bt::Msg::Scan);
    assert!(r.app.audio.bt.job().is_none());

    r.bt(bt::Msg::Power);
    assert!(r.app.audio.bt.on);
    r.bt(bt::Msg::Scan);
    assert_eq!(r.app.audio.bt.job(), Some(&Job::Scan));
    r.settle();
    assert_eq!(r.app.audio.bt.devices.len(), 1);
    let addr = r.app.audio.bt.devices[0].addr.clone();
    assert!(!r.app.audio.bt.devices[0].paired);
    r.app.redraw(&mut r.p, Change::Content).unwrap();
    assert!(r.has(&m(Msg::Bt(bt::Msg::Tap(addr.clone())))));

    // An address that was not listed is never passed on.
    r.bt(bt::Msg::Tap("AA:BB:CC:00:00:99".into()));
    assert!(r.app.audio.bt.job().is_none());

    r.bt(bt::Msg::Tap(addr.clone()));
    assert_eq!(r.app.audio.bt.job(), Some(&Job::Pair("Kitchen speaker".into())));
    // One thing at a time.
    r.bt(bt::Msg::Power);
    assert!(r.app.audio.bt.on);
    r.settle();
    assert_eq!(r.app.audio.bt.note, None);
    let d = r.app.audio.bt.devices[0].clone();
    assert!(d.paired && d.connected);
    assert_eq!(bt::row_value(&r.app), "Kitchen speaker");
    // ... and the outputs were read again: there is one now.
    r.put("state", "ready");
    r.bt(bt::Msg::Tap(addr.clone()));
    assert!(!r.app.audio.bt.devices[0].connected, "a tap on a connected one disconnects");
    assert!(r.app.audio.ready());

    r.bt(bt::Msg::Tap(addr.clone()));
    assert_eq!(r.app.audio.bt.job(), Some(&Job::Connect("Kitchen speaker".into())));
    r.settle();
    assert!(r.app.audio.bt.devices[0].connected);

    r.bt(bt::Msg::Forget(addr));
    assert!(r.app.audio.bt.devices.is_empty());
}

#[test]
fn a_device_that_will_not_pair_is_said() {
    let mut r = rig("none");
    r.put("bt", "on");
    r.put("devices", "AA:BB:CC:00:00:13\t0\t0\tStubborn buds\n");
    start(&mut r.app, &mut r.p);
    r.app.show(Screen::Setting(Page::Bluetooth));
    r.bt(bt::Msg::Tap("AA:BB:CC:00:00:13".into()));
    r.settle();
    assert_eq!(r.app.audio.bt.note.as_deref(), Some("Stubborn buds was not paired: it did not pair; put it in pairing mode and try again"));
    assert!(!r.app.audio.bt.devices[0].paired);
    // Forgetting is for paired devices.
    let log = r.file("log");
    r.bt(bt::Msg::Forget("AA:BB:CC:00:00:13".into()));
    assert_eq!(r.file("log"), log);
}

// ------------------------------------------------------------------ the player

use crate::player::{self, Msg as PMsg};

fn album(r: &Rig) -> std::path::PathBuf {
    let dir = r.p.system.paths().books.join("Album");
    std::fs::create_dir_all(&dir).unwrap();
    for f in ["01 one.mp3", "02 two.MP3", "03 bad.ogg", "04 four.flac", "cover.jpg", "notes.txt"] {
        std::fs::write(dir.join(f), b"x").unwrap();
    }
    dir
}

#[test]
fn a_folder_is_played_file_after_file() {
    let mut r = rig("ready");
    start(&mut r.app, &mut r.p);
    let dir = album(&r);
    r.open();
    assert!(r.has(&set(SMsg::Open(Page::Player))));
    r.app.dispatch(&mut r.p, set(SMsg::Open(Page::Player))).unwrap();
    r.send(Msg::Play(PMsg::Enter("Album".into())));
    r.app.redraw(&mut r.p, Change::Content).unwrap();
    assert!(r.has(&m(Msg::Play(PMsg::Play("01 one.mp3".into())))));
    assert!(!r.has(&m(Msg::Play(PMsg::Play("cover.jpg".into())))), "only sound files");
    // A name that is not listed (a path out of the folder) is not played.
    r.send(Msg::Play(PMsg::Play("../../etc/passwd".into())));
    r.send(Msg::Play(PMsg::Play("notes.txt".into())));
    assert!(!player::playing(&r.app));

    // Held: it plays until stopped, and the device stays awake meanwhile.
    r.put("hold", "");
    r.send(Msg::Play(PMsg::Play("01 one.mp3".into())));
    assert_eq!(r.app.audio.player.now(), Some(dir.join("01 one.mp3").as_path()));
    assert_eq!(poll_timeout(&r.app), Some(player::POLL));
    r.app.redraw(&mut r.p, Change::Content).unwrap();
    assert!(r.has(&m(Msg::Play(PMsg::Stop))));
    r.send(Msg::Play(PMsg::Stop));
    assert!(!player::playing(&r.app));

    // To the end: one, two, then the file the system cannot play stops it, and says so.
    std::fs::remove_file(r.dir.path().join("audiobin/hold")).unwrap();
    r.send(Msg::Play(PMsg::Play("01 one.mp3".into())));
    r.settle();
    assert_eq!(r.app.audio.player.note.as_deref(), Some("Could not play 03 bad.ogg: not a sound file"));
    let log = r.file("log");
    assert!(log.contains("01 one.mp3") && log.contains("02 two.MP3") && log.contains("03 bad.ogg"));
    assert!(!log.contains("04 four.flac"));
    // The last file is followed by silence.
    r.send(Msg::Play(PMsg::Play("04 four.flac".into())));
    r.settle();
    assert_eq!(r.app.audio.player.note, None);

    // Up, but never out of the storage.
    r.send(Msg::Play(PMsg::Up));
    r.send(Msg::Play(PMsg::Up));
    r.send(Msg::Play(PMsg::Up));
    r.app.redraw(&mut r.p, Change::Content).unwrap();
    assert!(r.has(&m(Msg::Play(PMsg::Enter("Album".into())))));
}

#[test]
fn nothing_plays_without_an_output() {
    let mut r = rig("none");
    start(&mut r.app, &mut r.p);
    let dir = album(&r);
    assert!(player::settings_row(&r.app).is_none());
    assert!(!player::play_path(&mut r.app, &dir.join("01 one.mp3")));
    assert!(!player::playing(&r.app));
    assert!(!r.file("log").contains("play"));
}
