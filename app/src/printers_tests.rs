use super::*;
use crate::app::Tab;
use rosie_platform::sim;
use std::os::unix::fs::PermissionsExt;

struct Rig {
    p: Platform,
    app: App,
    dir: tempfile::TempDir,
}

/// A stand-in for the system's eros-print. Its folder holds `state` (absent, off or on),
/// `printers` (lines `name<TAB>state<TAB>uri`), `default` and `jobs` (lines
/// `id<TAB>printer`). A printer at an address with "away" in it is never set up.
const FAKE: &str = r#"#!/bin/sh
d=$(dirname "$0")
echo "$*" >>"$d/log"
case $1 in
status)
	s=$(cat "$d/state")
	echo "state=$s"
	[ "$s" = on ] || exit 0
	[ ! -s "$d/default" ] || echo "default=$(cat "$d/default")"
	sed 's/^/printer=/' "$d/printers"
	sed 's/^/job=/' "$d/jobs" ;;
add)
	case $3 in *away*) echo "eros-print: the printer was not set up: Unable to connect: Host is down" >&2; exit 1 ;; esac
	printf '%s\tidle\t%s\n' "$2" "$3" >>"$d/printers"
	echo on >"$d/state"
	[ -s "$d/default" ] || echo "$2" >"$d/default" ;;
models)
	printf 'everywhere\tIPP Everywhere\n'
	printf 'gutenprint.5.3://escp2-et2750/expert\tEpson ET-2750 - CUPS+Gutenprint v5.3.4\n'
	printf 'gutenprint.5.3://escp2-et4750/expert\tEpson ET-4750 - CUPS+Gutenprint v5.3.4\n'
	printf 'gutenprint.5.3://bjc-MX420/expert\tCanon MX420 - CUPS+Gutenprint v5.3.4\n' ;;
remove) grep -v "^$2	" "$d/printers" >"$d/p.new"; mv "$d/p.new" "$d/printers"
	[ "$(cat "$d/default")" != "$2" ] || : >"$d/default" ;;
default) echo "$2" >"$d/default" ;;
cancel) [ "$2" != den-13 ] || { echo "eros-print: could not cancel den-13" >&2; exit 1; }
	grep -v "^$2	" "$d/jobs" >"$d/j.new"; mv "$d/j.new" "$d/jobs" ;;
esac
"#;

fn rig(state: &str) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let (p, _st) = sim::headless_in(dir.path());
    let mut app = App::new(&p, true);
    // The simulator has no such command.
    assert!(!app.printers.available);
    let bin = dir.path().join("printbin");
    std::fs::create_dir_all(&bin).unwrap();
    let cmd = bin.join("eros-print");
    std::fs::write(&cmd, FAKE).unwrap();
    std::fs::set_permissions(&cmd, std::fs::Permissions::from_mode(0o755)).unwrap();
    for (f, text) in [("state", state), ("printers", ""), ("default", ""), ("jobs", "")] {
        std::fs::write(bin.join(f), text).unwrap();
    }
    app.printers.cmd = cmd;
    app.printers.available = true;
    // Never the real network.
    app.printers.finder = Some(|_| Ok(()));
    app.screen = Screen::Root(Tab::Settings);
    Rig { p, app, dir }
}

impl Rig {
    fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join("printbin").join(name)).unwrap_or_default().trim().to_string()
    }
    fn put(&self, name: &str, text: &str) {
        std::fs::write(self.dir.path().join("printbin").join(name), text).unwrap();
    }
    fn send(&mut self, msg: Msg) {
        self.app.dispatch(&mut self.p, m(msg)).unwrap();
    }
    fn open(&mut self, page: Page) {
        self.app.dispatch(&mut self.p, set(SMsg::Open(page.clone()))).unwrap();
        assert_eq!(self.app.screen, Screen::Setting(page));
    }
    fn has(&self, want: &AppMsg) -> bool {
        (0..1200).step_by(3).any(|y| (0..825).step_by(3).any(|x| self.app.hit(x, y).is_some_and(|(m, _)| &m == want)))
    }
    fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            self.send(Msg::Key(KeyPress::Literal(c)));
        }
    }
    /// Let the clock run until the printer being set up is done with.
    fn settle(&mut self) {
        for _ in 0..400 {
            self.app.skew_ms += 600;
            tick(&mut self.app, &mut self.p).unwrap();
            if self.app.printers.adding().is_none() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("it never finished");
    }
    /// Open the find page and let the clock run until the looking is over.
    fn look(&mut self, finder: Finder) {
        self.app.printers.finder = Some(finder);
        self.open(Page::PrinterFind);
        assert!(self.app.printers.finding() && poll_timeout(&self.app).is_some());
        self.found();
    }
    fn found(&mut self) {
        for _ in 0..400 {
            self.app.skew_ms += 600;
            self.app.tick(&mut self.p).unwrap();
            if !self.app.printers.finding() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("it never finished looking");
    }
    fn office_and_den(&mut self) {
        self.put("state", "on");
        self.put("printers", "office\tidle\tipp://10.0.0.9/ipp/print\nden\tprinting\tsocket://192.168.1.50:9100\n");
        self.put("default", "office");
        self.put("jobs", "den-12\tden\nden-13\tden\n");
        refresh(&mut self.app);
    }
}

#[test]
fn status_is_parsed_as_the_command_prints_it() {
    let s = parse_status("state=on\ndefault=office\nprinter=office\tidle\tipp://10.0.0.9/ipp/print\nprinter=Den\tprinting\tsocket://192.168.1.50:9100\nprinter=bad name\tidle\tipp://x/\njob=Den-12\tDen\nfuture=1\nnoise\n");
    assert_eq!(s.default.as_deref(), Some("office"));
    assert_eq!(s.printers.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Den", "office"]);
    assert_eq!(s.printers[0], Printer { name: "Den".into(), state: "printing".into(), uri: "socket://192.168.1.50:9100".into() });
    assert_eq!(s.jobs, [("Den-12".to_string(), "Den".to_string())]);
    assert!(parse_status("state=absent\n").absent);
    assert_eq!(parse_status("state=off\n"), Status::default());
    assert_eq!(parse_status(""), Status::default());
}

#[test]
fn names_and_addresses_are_checked_before_the_system_sees_them() {
    for ok in ["office", "Den_2", "a-b"] {
        assert_eq!(name_error(ok), None, "{ok}");
    }
    for bad in ["", "my printer", "-x", "a;reboot", "caf\u{e9}", &"x".repeat(41)] {
        assert!(name_error(bad).is_some(), "{bad}");
    }
    for ok in ["ipp://192.168.1.20/ipp/print", "socket://192.168.1.50:9100", "lpd://printer.local/queue", "http://10.0.0.9:631/printers/x?a=b"] {
        assert_eq!(addr_error(ok), None, "{ok}");
    }
    for bad in ["", "ipp://", "192.168.1.20", "file:///etc/passwd", "usb://Canon/MX420", "ipp://10.0.0.9/a b", "ipp://10.0.0.9/$(reboot)", "ipp://10.0.0.9/'x'"] {
        assert!(addr_error(bad).is_some(), "{bad}");
    }
}

#[test]
fn a_system_that_cannot_print_shows_and_runs_nothing() {
    // No command at all (the simulator, an older eros).
    let dir = tempfile::tempdir().unwrap();
    let (mut p, _st) = sim::headless_in(dir.path());
    let mut app = App::new(&p, true);
    assert!(settings_row(&app).is_none());
    assert!(!refresh(&mut app));
    assert_eq!(poll_timeout(&app), None);
    app.dispatch(&mut p, m(Msg::Add)).unwrap();
    assert_eq!(app.printers.note, None);
    // The command, in an image without CUPS.
    let mut r = rig("absent");
    start(&mut r.app, &mut r.p);
    assert!(!r.app.printers.available);
    assert!(settings_row(&r.app).is_none());
    r.send(Msg::Tap("office".into()));
    assert_eq!(r.file("log"), "status", "nothing more is run");
}

#[test]
fn the_row_is_with_the_connections_and_says_the_default() {
    let mut r = rig("off");
    start(&mut r.app, &mut r.p);
    assert!(r.app.printers.available);
    assert_eq!(row_value(&r.app.printers), "None");
    r.app.dispatch(&mut r.p, set(SMsg::Open(Page::Group(crate::settings::Group::Connections)))).unwrap();
    assert!(r.has(&set(SMsg::Open(Page::Printers))));
    r.office_and_den();
    assert_eq!(row_value(&r.app.printers), "office");
    r.put("default", "");
    refresh(&mut r.app);
    assert_eq!(row_value(&r.app.printers), "2");
}

#[test]
fn a_printer_is_set_up_from_a_name_and_an_address() {
    let mut r = rig("off");
    start(&mut r.app, &mut r.p);
    r.open(Page::Printers);
    assert!(r.has(&set(SMsg::Open(Page::PrinterFind))));
    r.open(Page::PrinterAdd);
    assert_eq!(r.app.printers.draft.addr, "ipp://");

    // Nothing typed: said on the page, nothing run.
    let log = r.file("log");
    r.send(Msg::Add);
    assert_eq!(r.app.printers.draft.err.as_deref(), Some("Give the printer a name."));
    r.type_text("my printer");
    r.send(Msg::Add);
    assert!(r.app.printers.draft.err.as_deref().unwrap().contains("no spaces"));
    assert_eq!(r.file("log"), log);

    for _ in 0..8 {
        r.send(Msg::Key(KeyPress::Backspace));
    }
    r.type_text("Office");
    assert_eq!(r.app.printers.draft.name, "myOffice");
    assert_eq!(r.app.printers.draft.err, None, "typing clears the complaint");
    // Enter in the name goes on to the address; Enter there adds.
    r.send(Msg::Key(KeyPress::Enter));
    assert_eq!(r.app.printers.draft.focus, Field::Addr);
    r.send(Msg::Key(KeyPress::Enter));
    assert!(r.app.printers.draft.err.as_deref().unwrap().contains("Type the printer's address"));
    r.type_text("10.0.0.9/ipp/print");
    r.send(Msg::Key(KeyPress::Enter));

    // Back on the list, which says it is being set up; a second one has to wait.
    assert_eq!(r.app.screen, Screen::Setting(Page::Printers));
    assert_eq!(r.app.printers.adding(), Some("myOffice"));
    assert_eq!(poll_timeout(&r.app), Some(Duration::ZERO));
    r.app.redraw(&mut r.p, Change::Content).unwrap();
    assert!(!r.has(&set(SMsg::Open(Page::PrinterFind))));
    r.settle();
    assert!(r.file("log").ends_with("add myOffice ipp://10.0.0.9/ipp/print everywhere\nstatus"));
    assert_eq!(r.app.printers.note, None);
    assert_eq!(r.app.printers.st.printers.len(), 1);
    assert_eq!(r.app.printers.st.default.as_deref(), Some("myOffice"));

    // The same name again is refused here.
    r.open(Page::PrinterAdd);
    r.type_text("myOffice");
    r.send(Msg::Focus(Field::Addr));
    r.type_text("10.0.0.10/ipp/print");
    r.send(Msg::Add);
    assert_eq!(r.app.printers.draft.err.as_deref(), Some("There is a printer called myOffice already."));
}

#[test]
fn a_printer_that_does_not_answer_is_said_on_the_list() {
    let mut r = rig("off");
    r.open(Page::Printers);
    r.open(Page::PrinterAdd);
    r.type_text("far");
    r.send(Msg::Focus(Field::Addr));
    r.type_text("away.example/ipp/print");
    r.send(Msg::Add);
    r.settle();
    assert_eq!(r.app.printers.note.as_deref(), Some("far was not set up: Unable to connect: Host is down"));
    assert!(r.app.printers.st.printers.is_empty());
    r.app.redraw(&mut r.p, Change::Content).unwrap();
    assert!(r.has(&set(SMsg::Open(Page::PrinterFind))), "and another try is offered");
}

#[test]
fn a_driver_is_found_by_typing_and_used() {
    let mut r = rig("off");
    r.open(Page::Printers);
    r.open(Page::PrinterAdd);
    r.type_text("den");
    r.send(Msg::Focus(Field::Addr));
    for _ in 0.."ipp://".len() {
        r.send(Msg::Key(KeyPress::Backspace));
    }
    r.type_text("socket://192.168.1.50:9100");
    r.open(Page::PrinterModels);
    assert_eq!(r.app.printers.models.len(), 3, "the driverless one has its own row");
    assert!(r.has(&m(Msg::Model(DRIVERLESS.into()))));
    for c in "epson 47".chars() {
        r.send(Msg::QueryKey(KeyPress::Literal(c)));
    }
    assert_eq!(matching(&r.app.printers.models, &r.app.printers.query).len(), 1);
    assert_eq!(matching(&r.app.printers.models, "EPSON").len(), 2);
    assert!(matching(&r.app.printers.models, "brother").is_empty());
    r.app.redraw(&mut r.p, Change::Content).unwrap();
    let pick = Msg::Model("gutenprint.5.3://escp2-et4750/expert".into());
    assert!(r.has(&m(pick.clone())) && !r.has(&m(Msg::Model(DRIVERLESS.into()))));
    // A model that is not in the list is not taken.
    r.send(Msg::Model("raw -o x".into()));
    assert_eq!(r.app.screen, Screen::Setting(Page::PrinterModels));
    r.send(pick);
    // Back on the add page, with what was typed still there.
    assert_eq!(r.app.screen, Screen::Setting(Page::PrinterAdd));
    assert_eq!(r.app.printers.draft.model.1, "Epson ET-4750");
    assert_eq!(r.app.printers.draft.name, "den");
    // The list is read once.
    let n = r.file("log").matches("models").count();
    r.open(Page::PrinterModels);
    assert_eq!(r.file("log").matches("models").count(), n);
    r.app.dispatch(&mut r.p, AppMsg::Back).unwrap();
    r.send(Msg::Add);
    r.settle();
    assert!(r.file("log").contains("add den socket://192.168.1.50:9100 gutenprint.5.3://escp2-et4750/expert"));
}

#[test]
fn the_list_sets_the_default_removes_and_cancels() {
    let mut r = rig("on");
    r.office_and_den();
    r.open(Page::Printers);
    assert!(r.has(&m(Msg::Tap("den".into()))) && r.has(&m(Msg::Cancel("den-12".into()))));

    // A tap on the default does nothing; on another makes it the default.
    let log = r.file("log");
    r.send(Msg::Tap("office".into()));
    assert_eq!(r.file("log"), log);
    r.send(Msg::Tap("den".into()));
    assert_eq!(r.file("default"), "den");
    assert_eq!(r.app.printers.st.default.as_deref(), Some("den"));
    // A name that is not listed is never passed on.
    r.send(Msg::Tap("den; reboot".into()));
    r.send(Msg::Ask("attic".into()));
    assert_eq!(r.app.printers.pending, None);
    assert!(!r.file("log").contains("reboot"));

    r.send(Msg::Cancel("den-12".into()));
    assert_eq!(r.app.printers.st.jobs.len(), 1);
    r.send(Msg::Cancel("den-13".into()));
    assert_eq!(r.app.printers.note.as_deref(), Some("Could not cancel it: could not cancel den-13"));
    r.send(Msg::Cancel("den-99".into()));
    assert!(!r.file("log").contains("den-99"));

    // Hold, then tap: removed. Hold, then a tap elsewhere: not.
    r.send(Msg::Ask("office".into()));
    r.send(Msg::Tap("den".into()));
    assert_eq!(r.app.printers.st.printers.len(), 2);
    r.send(Msg::Ask("office".into()));
    r.send(Msg::Tap("office".into()));
    assert_eq!(r.app.printers.st.printers.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["den"]);
    assert!(r.file("log").contains("remove office"));
}

#[test]
fn the_list_follows_the_printers_while_the_page_is_open() {
    let mut r = rig("on");
    r.office_and_den();
    assert_eq!(poll_timeout(&r.app), None, "not watched anywhere else");
    r.open(Page::Printers);
    assert!(poll_timeout(&r.app).is_some());
    r.put("jobs", "");
    assert_eq!(tick(&mut r.app, &mut r.p).unwrap(), None, "not due yet");
    r.app.skew_ms += POLL.as_millis() as u64 + 1;
    assert_eq!(tick(&mut r.app, &mut r.p).unwrap(), Some(Change::Content));
    assert!(r.app.printers.st.jobs.is_empty());
}

#[test]
fn a_keyboard_types_into_the_fields() {
    let mut r = rig("off");
    r.open(Page::PrinterAdd);
    assert!(crate::hwkeys::has_field(&r.app));
    assert_eq!(crate::hwkeys::field_msg(&r.app, KeyPress::Literal('a')), Some(m(Msg::Key(KeyPress::Literal('a')))));
    r.open(Page::PrinterModels);
    assert_eq!(crate::hwkeys::field_msg(&r.app, KeyPress::Literal('a')), Some(m(Msg::QueryKey(KeyPress::Literal('a')))));
}

fn seen(name: &str, model: &str, uri: &str, driverless: bool) -> Found {
    Found { name: name.into(), model: model.into(), place: String::new(), uri: uri.into(), driverless }
}

/// Two printers, the second heard later; one with an address that is not one.
fn two(on: &mut dyn FnMut(Vec<Found>) -> bool) -> io::Result<()> {
    let hall = seen("Hall (EPSON)", "EPSON ET-2750", "ipp://10.0.0.20/ipp/print", true);
    on(vec![hall.clone(), seen("evil", "", "ipp://10.0.0.1/$(reboot)", true)]);
    on(vec![seen("Attic", "Canon MX420", "socket://10.0.0.44:9100", false), hall]);
    Ok(())
}

#[test]
fn a_printer_found_on_the_network_is_set_up_with_a_tap() {
    let mut r = rig("off");
    r.open(Page::Printers);
    r.look(two);
    // In the order they answered.
    assert_eq!(r.app.printers.found.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Hall (EPSON)", "Attic"]);
    assert_eq!(poll_timeout(&r.app), None, "nothing left to wait for");
    let pick = Msg::Pick("Hall (EPSON)".into());
    assert!(r.has(&m(pick.clone())) && r.has(&m(Msg::Find)) && r.has(&set(SMsg::Open(Page::PrinterAdd))));
    r.send(Msg::Pick("nobody".into()));
    assert_eq!(r.app.screen, Screen::Setting(Page::PrinterFind));
    r.send(pick.clone());
    assert_eq!(r.app.screen, Screen::Setting(Page::PrinterAdd));
    r.send(Msg::Add);
    // Straight to the list, not to the find page.
    assert_eq!(r.app.screen, Screen::Setting(Page::Printers));
    r.settle();
    assert!(r.file("log").contains("add Hall_EPSON ipp://10.0.0.20/ipp/print everywhere"));
    // Found again, it is not offered again.
    r.look(two);
    assert!(!r.has(&m(pick)) && r.has(&m(Msg::Pick("Attic".into()))));
    // And a page opened to type an address starts empty.
    r.open(Page::PrinterAdd);
    assert_eq!(r.app.printers.draft, Draft::default());
}

#[test]
fn a_found_printer_that_needs_a_driver_asks_for_one() {
    let mut r = rig("off");
    r.open(Page::Printers);
    r.look(two);
    r.send(Msg::Pick("Attic".into()));
    assert!(r.app.printers.draft.hint.as_deref().unwrap().contains("Canon MX420"));
    r.send(Msg::Add);
    assert_eq!(r.app.printers.draft.err.as_deref(), Some("Choose the printer's driver first."));
    assert!(!r.file("log").contains("add "));
    r.open(Page::PrinterModels);
    r.send(Msg::Model("gutenprint.5.3://bjc-MX420/expert".into()));
    r.send(Msg::Add);
    r.settle();
    assert!(r.file("log").contains("add Attic socket://10.0.0.44:9100 gutenprint.5.3://bjc-MX420/expert"));
}

#[test]
fn finding_nothing_is_said_and_can_be_tried_again() {
    let mut r = rig("off");
    r.look(|_| Err(io::Error::other("not connected to a network")));
    assert_eq!(r.app.printers.find_err.as_deref(), Some("not connected to a network"));
    r.app.printers.finder = Some(two);
    r.send(Msg::Find);
    assert_eq!(r.app.printers.find_err, None);
    r.found();
    assert_eq!(r.app.printers.found.len(), 2);
    // A thread that dies ends the looking as well.
    r.app.printers.finder = Some(|_| panic!("on purpose"));
    r.send(Msg::Find);
    r.found();
    assert!(r.app.printers.found.is_empty());
}

#[test]
fn a_name_is_made_of_what_a_printer_calls_itself() {
    let taken = [Printer { name: "office".into(), ..Default::default() }, Printer { name: "Office_2".into(), ..Default::default() }];
    for (from, want) in [("EPSON ET-2750 Series", "EPSON_ET-2750_Series"), ("Brother HL [30:05]", "Brother_HL_30_05"), ("Office", "Office_3"), ("--\u{e9}", "Printer"), ("", "Printer")] {
        assert_eq!(name_from(from, &taken), want);
    }
    let long = name_from(&"x".repeat(80), &taken);
    assert_eq!((long.len(), name_error(&long)), (36, None));
}
