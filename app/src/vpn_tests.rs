use super::*;
use crate::app::Tab;
use rosie_platform::sim;
use std::os::unix::fs::PermissionsExt;

struct Rig {
    p: Platform,
    app: App,
    dir: tempfile::TempDir,
}

/// A stand-in for the system's eros-vpn: tunnels are files `*.conf` in its folder, the one
/// that is up is named in `up`, the automatic one in `auto`; `up bad` fails with a reason.
const FAKE: &str = r#"#!/bin/sh
d=$(dirname "$0")
case $1 in
list) for f in "$d"/*.conf; do [ -e "$f" ] && basename "$f" .conf; done ;;
killswitch) case $2 in '') [ -e "$d/ks" ] && echo on || echo off ;; on) : >"$d/ks" ;; off) rm -f "$d/ks" ;; esac ;;
status)
	[ -e "$d/ks" ] && echo killswitch=on || echo killswitch=off
	if [ -s "$d/up" ]; then
		echo state=up; echo "name=$(cat "$d/up")"; echo endpoint=203.0.113.7:51820
		echo "handshake=$(cat "$d/handshake" 2>/dev/null || echo 0)"; echo rx=10; echo tx=20
	else echo state=off; fi ;;
up) [ "$2" != bad ] || { echo "eros-vpn: bad was refused: Key is not the correct length" >&2; exit 1; }
	echo "$2" >"$d/up" ;;
down) rm -f "$d/up" ;;
auto) case $2 in '') cat "$d/auto" 2>/dev/null ;; off) rm -f "$d/auto" ;; *) echo "$2" >"$d/auto" ;; esac ;;
esac
"#;

fn rig(tunnels: &[&str]) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let (p, _st) = sim::headless_in(dir.path());
    let mut app = App::new(&p, true);
    let bin = dir.path().join("vpnbin");
    std::fs::create_dir_all(&bin).unwrap();
    let cmd = bin.join("eros-vpn");
    std::fs::write(&cmd, FAKE).unwrap();
    std::fs::set_permissions(&cmd, std::fs::Permissions::from_mode(0o755)).unwrap();
    for t in tunnels {
        std::fs::write(bin.join(format!("{t}.conf")), "").unwrap();
    }
    app.vpn.cmd = cmd;
    app.vpn.available = true;
    app.screen = Screen::Root(Tab::Settings);
    Rig { p, app, dir }
}

fn open(r: &mut Rig) {
    r.app.dispatch(&mut r.p, AppMsg::Set(SMsg::Open(Page::Vpn))).unwrap();
}

/// Run ticks until the tunnel that was coming up has been collected.
fn settle(r: &mut Rig) {
    for _ in 0..200 {
        r.app.vpn.next_poll = 0;
        tick(&mut r.app, &mut r.p).unwrap();
        if r.app.vpn.connecting().is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the tunnel never finished coming up");
}

#[test]
fn status_text_is_parsed() {
    assert_eq!(parse_status("state=off\n"), None);
    let up = parse_status("state=up\nname=home\nendpoint=1.2.3.4:51820\nhandshake=1765000000\nrx=5\ntx=7\n").unwrap();
    assert_eq!(up, Up { name: "home".into(), endpoint: "1.2.3.4:51820".into(), handshake: 1765000000, rx: 5, tx: 7 });
    assert_eq!(parse_status("state=up\n"), None, "up without a name is not a state");
}

#[test]
fn a_tunnel_row_says_how_the_server_is_doing() {
    let up = |handshake| Up { name: "home".into(), handshake, ..Default::default() };
    assert_eq!(state_text(&up(0), 1000), "On, no answer from the server yet");
    assert_eq!(state_text(&up(990), 1000), "Connected");
    assert_eq!(state_text(&up(1000 - 600), 1000), "On, but the server has been silent for 10 min");
}

#[test]
fn without_the_system_command_the_page_says_what_is_needed() {
    let mut r = rig(&[]);
    r.app.vpn.available = false;
    open(&mut r);
    view(&mut r.app);
    assert_eq!(row_value(&r.app.vpn), "Not available");
    assert_eq!(poll_timeout(&r.app), None);
    // nothing is run
    r.app.dispatch(&mut r.p, AppMsg::Set(SMsg::Vpn(Msg::Toggle("home".into())))).unwrap();
    assert!(r.app.vpn.connecting().is_none());
}

#[test]
fn no_tunnels_tells_where_to_put_one() {
    let mut r = rig(&[]);
    open(&mut r);
    assert!(r.app.vpn.tunnels.is_empty());
    view(&mut r.app);
    assert_eq!(row_value(&r.app.vpn), "Off");
}

#[test]
fn a_tap_connects_and_another_disconnects() {
    let mut r = rig(&["home", "Office"]);
    open(&mut r);
    assert_eq!(r.app.vpn.tunnels, ["home", "Office"]);
    assert!(r.app.vpn.up.is_none());

    r.app.dispatch(&mut r.p, AppMsg::Set(SMsg::Vpn(Msg::Toggle("home".into())))).unwrap();
    assert_eq!(r.app.vpn.connecting(), Some("home"));
    settle(&mut r);
    assert_eq!(r.app.vpn.up.as_ref().map(|u| u.name.as_str()), Some("home"));
    assert!(r.app.vpn.note.is_none());
    view(&mut r.app);

    r.app.dispatch(&mut r.p, AppMsg::Set(SMsg::Vpn(Msg::Toggle("home".into())))).unwrap();
    assert!(r.app.vpn.up.is_none());
    assert!(!r.dir.path().join("vpnbin/up").exists());
}

#[test]
fn a_tunnel_that_fails_says_why() {
    let mut r = rig(&["bad"]);
    open(&mut r);
    assert_eq!(row_value(&r.app.vpn), "Off");
    r.app.dispatch(&mut r.p, AppMsg::Set(SMsg::Vpn(Msg::Toggle("bad".into())))).unwrap();
    settle(&mut r);
    assert!(r.app.vpn.up.is_none());
    assert_eq!(r.app.vpn.note.as_deref(), Some("bad did not come up: bad was refused: Key is not the correct length"));
}

#[test]
fn automatic_cycles_off_then_each_tunnel() {
    let mut r = rig(&["a", "b"]);
    open(&mut r);
    let auto = |r: &mut Rig| {
        r.app.dispatch(&mut r.p, AppMsg::Set(SMsg::Vpn(Msg::Auto))).unwrap();
        r.app.vpn.auto.clone()
    };
    assert_eq!(auto(&mut r).as_deref(), Some("a"));
    assert_eq!(std::fs::read_to_string(r.dir.path().join("vpnbin/auto")).unwrap().trim(), "a");
    assert_eq!(auto(&mut r).as_deref(), Some("b"));
    assert_eq!(auto(&mut r), None);
    assert!(!r.dir.path().join("vpnbin/auto").exists());
}

#[test]
fn a_tunnel_the_system_brought_up_is_seen_at_start_and_by_the_poll() {
    let mut r = rig(&["home"]);
    std::fs::write(r.dir.path().join("vpnbin/auto"), "home\n").unwrap();
    start(&mut r.app, &mut r.p);
    assert_eq!(r.app.vpn.auto.as_deref(), Some("home"));
    assert!(r.app.vpn.up.is_none());
    assert!(poll_timeout(&r.app).is_some(), "an automatic tunnel is watched");
    // the DHCP script brings it up behind Rosie's back
    std::fs::write(r.dir.path().join("vpnbin/up"), "home\n").unwrap();
    r.app.vpn.next_poll = 0;
    assert_eq!(tick(&mut r.app, &mut r.p).unwrap(), Some(Change::Status), "the status bar gets its VPN mark");
    assert!(r.app.vpn.up.is_some());
}

#[test]
fn nothing_up_nothing_automatic_nothing_runs() {
    let mut r = rig(&["home"]);
    start(&mut r.app, &mut r.p);
    assert_eq!(poll_timeout(&r.app), None);
}

#[test]
fn the_row_in_connections_shows_the_tunnel() {
    let mut r = rig(&["home"]);
    std::fs::write(r.dir.path().join("vpnbin/up"), "home\n").unwrap();
    start(&mut r.app, &mut r.p);
    assert_eq!(row_value(&r.app.vpn), "home");
    r.app.dispatch(&mut r.p, AppMsg::Set(SMsg::Open(Page::Group(crate::settings::Group::Connections)))).unwrap();
    assert!(matches!(r.app.screen, Screen::Setting(Page::Group(_))));
}

#[test]
fn the_kill_switch_is_the_systems_and_says_when_it_blocks() {
    let mut r = rig(&["home"]);
    open(&mut r);
    assert!(!r.app.vpn.kill);
    assert_eq!(blocked_text(&r.app.vpn), None);

    r.app.dispatch(&mut r.p, AppMsg::Set(SMsg::Vpn(Msg::Kill))).unwrap();
    assert!(r.app.vpn.kill);
    assert!(r.dir.path().join("vpnbin/ks").exists(), "the system was told");
    assert!(blocked_text(&r.app.vpn).is_some(), "on with no tunnel: no internet, and the page says so");
    assert_eq!(row_value(&r.app.vpn), "Off, internet blocked");
    view(&mut r.app);

    // a tunnel up: nothing is blocked any more
    r.app.dispatch(&mut r.p, AppMsg::Set(SMsg::Vpn(Msg::Toggle("home".into())))).unwrap();
    settle(&mut r);
    assert_eq!(blocked_text(&r.app.vpn), None);
    assert_eq!(row_value(&r.app.vpn), "home");

    // a fresh look at the system (Rosie restarted) still knows it is on
    r.app.vpn.kill = false;
    refresh(&mut r.app);
    assert!(r.app.vpn.kill);

    r.app.dispatch(&mut r.p, AppMsg::Set(SMsg::Vpn(Msg::Kill))).unwrap();
    assert!(!r.app.vpn.kill);
    assert!(!r.dir.path().join("vpnbin/ks").exists());
}
