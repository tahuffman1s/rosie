use super::*;
use crate::app::Tab;
use rosie_platform::sim;
use std::os::unix::fs::PermissionsExt;

struct Rig {
    p: Platform,
    app: App,
    dir: tempfile::TempDir,
}

/// A stand-in for the system's eros-firewall: the choice is the file `enabled`, the rules
/// are the lines of `rules`; it refuses port 666 the way the system refuses a bad rule.
const FAKE: &str = r#"#!/bin/sh
d=$(dirname "$0")
case $1 in
status) [ -e "$d/enabled" ] && echo enabled=on || echo enabled=off
	[ -e "$d/enabled" ] && [ ! -e "$d/broken" ] && echo active=yes || echo active=no ;;
on) [ ! -e "$d/broken" ] || { echo "eros-firewall: the rules were refused: the kernel has no packet filter" >&2; exit 1; }
	[ -e "$d/rules" ] || echo "in tcp 22 any" >"$d/rules"; : >"$d/enabled" ;;
off) rm -f "$d/enabled" ;;
list) [ -e "$d/rules" ] && awk '{print NR, $0}' "$d/rules" ;;
add) [ "$4" != 666 ] || { echo "eros-firewall: not a rule: $2 $3 $4 $5" >&2; exit 1; }
	echo "$2 $3 $4 ${5:-any}" >>"$d/rules" ;;
del) sed -i "$2d" "$d/rules" ;;
esac
"#;

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let (p, _st) = sim::headless_in(dir.path());
    let mut app = App::new(&p, true);
    let bin = dir.path().join("fwbin");
    std::fs::create_dir_all(&bin).unwrap();
    let cmd = bin.join("eros-firewall");
    std::fs::write(&cmd, FAKE).unwrap();
    std::fs::set_permissions(&cmd, std::fs::Permissions::from_mode(0o755)).unwrap();
    app.firewall.cmd = cmd;
    app.firewall.available = true;
    app.screen = Screen::Root(Tab::Settings);
    Rig { p, app, dir }
}

impl Rig {
    fn open(&mut self, page: Page) {
        self.app.dispatch(&mut self.p, AppMsg::Set(SMsg::Open(page))).unwrap();
    }
    fn send(&mut self, msg: Msg) {
        self.app.dispatch(&mut self.p, AppMsg::Set(SMsg::Firewall(msg))).unwrap();
    }
    fn rules_file(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("fwbin/rules")).unwrap_or_default()
    }
    fn type_port(&mut self, text: &str) {
        for c in text.chars() {
            self.send(Msg::Key(KeyPress::Literal(c)));
        }
    }
}

#[test]
fn a_listed_rule_is_parsed() {
    assert_eq!(parse_rule("3 in tcp 22 lan"), Some(Rule { n: 3, dir: Dir::In, proto: "tcp".into(), port: "22".into(), who: "lan".into() }));
    assert_eq!(parse_rule("1 out both 25"), Some(Rule { n: 1, dir: Dir::Out, proto: "both".into(), port: "25".into(), who: "any".into() }));
    assert_eq!(parse_rule("x in tcp 22 any"), None);
    assert_eq!(parse_rule("1 sideways tcp 22 any"), None);
}

#[test]
fn a_rule_reads_like_a_sentence() {
    let r = |dir, proto: &str, port: &str, who: &str| rule_text(&Rule { n: 1, dir, proto: proto.into(), port: port.into(), who: who.into() });
    assert_eq!(r(Dir::In, "tcp", "22", "any"), ("Allow in: SSH (TCP 22)".to_string(), "From anywhere".to_string()));
    assert_eq!(r(Dir::In, "tcp", "9090", "lan"), ("Allow in: TCP port 9090".to_string(), "From the local network only".to_string()));
    assert_eq!(r(Dir::Out, "both", "25", "any"), ("Block out: Mail sending (TCP and UDP 25)".to_string(), "To anywhere".to_string()));
    assert_eq!(r(Dir::In, "udp", "5000-5010", "192.168.1.0/24"), ("Allow in: UDP ports 5000-5010".to_string(), "From 192.168.1.0/24".to_string()));
    assert_eq!(r(Dir::Out, "tcp", "any", "203.0.113.9"), ("Block out: all TCP ports".to_string(), "To 203.0.113.9".to_string()));
}

#[test]
fn the_port_field_takes_a_port_or_a_range() {
    assert_eq!(port_arg(" 22 "), Ok("22".to_string()));
    assert_eq!(port_arg("8000-8100"), Ok("8000-8100".to_string()));
    for bad in ["", "0", "65536", "abc", "22-21", "22-", "-22", "022", "22;x", "1 2"] {
        assert!(port_arg(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn without_the_system_command_nothing_runs() {
    let mut r = rig();
    r.app.firewall.available = false;
    r.open(Page::Firewall);
    view(&mut r.app);
    assert_eq!(row_value(&r.app.firewall), "Not available");
    r.send(Msg::Toggle);
    assert!(!r.dir.path().join("fwbin/enabled").exists());
}

#[test]
fn the_switch_turns_it_on_and_off_and_keeps_the_rules() {
    let mut r = rig();
    r.open(Page::Firewall);
    assert_eq!(row_value(&r.app.firewall), "Off");
    r.send(Msg::Toggle);
    assert!(r.app.firewall.enabled && r.app.firewall.active);
    assert_eq!(r.app.firewall.rules.len(), 1, "the system starts it with SSH allowed");
    assert_eq!(row_value(&r.app.firewall), "On, 1 rule");
    view(&mut r.app);
    r.send(Msg::Toggle);
    assert!(!r.app.firewall.enabled && !r.app.firewall.active);
    assert_eq!(r.app.firewall.rules.len(), 1, "off keeps the rules");
}

#[test]
fn a_system_that_cannot_load_it_says_so_and_stays_off() {
    let mut r = rig();
    std::fs::write(r.dir.path().join("fwbin/broken"), "").unwrap();
    r.open(Page::Firewall);
    r.send(Msg::Toggle);
    assert!(!r.app.firewall.enabled);
    assert_eq!(r.app.firewall.note.as_deref(), Some("Could not switch it on: the rules were refused: the kernel has no packet filter"));
}

#[test]
fn adding_a_rule_goes_to_the_system_and_back_to_the_list() {
    let mut r = rig();
    r.open(Page::Firewall);
    r.open(Page::FirewallAdd);
    add_view(&mut r.app);
    r.send(Msg::CycleWho);
    r.type_port("9090");
    r.send(Msg::Add);
    assert_eq!(r.rules_file(), "in tcp 9090 lan\n");
    assert!(matches!(r.app.screen, Screen::Setting(Page::Firewall)), "back on the list: {:?}", r.app.screen);
    assert_eq!(r.app.firewall.rules.len(), 1);

    // block outgoing, both protocols, by the keyboard's Enter
    r.open(Page::FirewallAdd);
    assert_eq!(r.app.firewall.draft, Draft::default(), "a fresh form each time");
    r.send(Msg::CycleDir);
    r.send(Msg::CycleProto);
    r.send(Msg::CycleProto);
    r.type_port("25");
    r.send(Msg::Key(KeyPress::Enter));
    assert_eq!(r.rules_file(), "in tcp 9090 lan\nout both 25 any\n");
}

#[test]
fn well_known_ports_step_through_and_set_the_protocol() {
    let mut r = rig();
    r.open(Page::FirewallAdd);
    r.send(Msg::CycleCommon);
    assert_eq!((r.app.firewall.draft.port.as_str(), r.app.firewall.draft.proto), ("22", "tcp"));
    for _ in 0..4 {
        r.send(Msg::CycleCommon);
    }
    assert_eq!((r.app.firewall.draft.port.as_str(), r.app.firewall.draft.proto), ("53", "both"));
    for _ in 0..3 {
        r.send(Msg::CycleCommon);
    }
    assert_eq!(r.app.firewall.draft.port, "22", "and round again");
}

#[test]
fn a_bad_port_stays_on_the_form_with_the_reason() {
    let mut r = rig();
    r.open(Page::FirewallAdd);
    r.send(Msg::Add);
    assert!(r.app.firewall.draft.err.as_deref().is_some_and(|e| e.contains("port number")));
    r.type_port("70000");
    assert!(r.app.firewall.draft.err.is_none(), "typing clears the complaint");
    r.send(Msg::Add);
    assert!(r.app.firewall.draft.err.is_some());
    assert!(matches!(r.app.screen, Screen::Setting(Page::FirewallAdd)));
    assert_eq!(r.rules_file(), "", "nothing reached the system");
    // one the system itself refuses
    r.app.firewall.draft.port = "666".into();
    r.send(Msg::Add);
    assert_eq!(r.app.firewall.draft.err.as_deref(), Some("not a rule: in tcp 666 any"));
    add_view(&mut r.app);
}

#[test]
fn removing_a_rule_takes_two_taps() {
    let mut r = rig();
    std::fs::write(r.dir.path().join("fwbin/rules"), "in tcp 22 any\nin tcp 80 any\nout tcp 25 any\n").unwrap();
    r.open(Page::Firewall);
    assert_eq!(r.app.firewall.rules.len(), 3);
    r.send(Msg::Rule(2));
    assert_eq!(r.app.firewall.pending, Some(2));
    assert_eq!(r.app.firewall.rules.len(), 3, "the first tap only asks");
    view(&mut r.app);
    r.send(Msg::Rule(3));
    assert_eq!(r.app.firewall.pending, Some(3), "a tap on another rule asks about that one");
    r.send(Msg::Rule(3));
    assert_eq!(r.app.firewall.pending, None);
    assert_eq!(r.rules_file(), "in tcp 22 any\nin tcp 80 any\n");
    assert_eq!(r.app.firewall.rules.len(), 2);
}

#[test]
fn a_usb_keyboard_types_into_the_port_field() {
    let mut r = rig();
    r.open(Page::FirewallAdd);
    assert_eq!(crate::firewall::key(KeyPress::Literal('8')), AppMsg::Set(SMsg::Firewall(Msg::Key(KeyPress::Literal('8')))));
    r.app.dispatch(&mut r.p, crate::firewall::key(KeyPress::Literal('8'))).unwrap();
    r.app.dispatch(&mut r.p, crate::firewall::key(KeyPress::Literal('0'))).unwrap();
    r.app.dispatch(&mut r.p, crate::firewall::key(KeyPress::Backspace)).unwrap();
    assert_eq!(r.app.firewall.draft.port, "8");
}
