//! USB drive mode as a pure state machine: no I/O, no platform. Inputs are what happened
//! (the state file changed, the user chose, a command finished); outputs are actions for
//! `usb/mod.rs` to carry out. Every rule of the mode is here and unit-tested below.
use rosie_platform::storage::UsbState;

/// The setting "USB connection" (`usb.mode` in the prefs).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    /// Ask when a computer is plugged in.
    #[default]
    Ask,
    /// Connect without asking.
    Always,
    /// Only charge.
    Charge,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Ask, Mode::Always, Mode::Charge];

    pub fn key(self) -> &'static str {
        match self {
            Mode::Ask => "ask",
            Mode::Always => "always",
            Mode::Charge => "charge",
        }
    }

    pub fn parse(s: Option<&str>) -> Mode {
        Mode::ALL.into_iter().find(|m| Some(m.key()) == s).unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            Mode::Ask => "Ask",
            Mode::Always => "Always USB storage",
            Mode::Charge => "Always charge",
        }
    }

    pub fn next(self) -> Mode {
        Mode::ALL[(Mode::ALL.iter().position(|m| *m == self).unwrap_or(0) + 1) % Mode::ALL.len()]
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Phase {
    /// Nothing to show.
    #[default]
    Off,
    /// The "USB connected" dialog (Charge / USB storage) is open.
    Asking,
    /// `eros-usbdrive connect` is running.
    Connecting,
    /// Exported: the full-screen page. The note is why the last Disconnect failed.
    Connected(Option<String>),
    /// `eros-usbdrive disconnect` is running.
    Disconnecting,
    /// Connecting failed (busy, error): the message and an OK button.
    Notice(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    /// The state file changed to this.
    State(UsbState),
    /// Dialog: USB storage.
    Connect,
    /// Dialog: Charge.
    ChargeOnly,
    /// Connected page: Disconnect.
    Disconnect,
    /// Notice: OK.
    Dismiss,
    /// `connect` finished (the error is the reason).
    ConnectDone(Result<(), String>),
    DisconnectDone(Result<(), String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    ShowAsk,
    HideAsk,
    /// Close the open book (saving the place), stop what touches the library (scans,
    /// Calibre transfers) and let go of the library files.
    Prepare,
    RunConnect,
    ShowConnected,
    ShowNotice(String),
    RunDisconnect,
    /// Open the library again and scan it: new books from the computer, covers, metadata.
    Rescan,
    ReturnToLibrary,
}

#[derive(Debug, Default)]
pub struct Machine {
    pub phase: Phase,
    /// A computer or charger is on the cable (the state is not `idle`).
    plugged: bool,
    /// This plug-in has been dealt with: asked, connected, or declined. Cleared on unplug.
    handled: bool,
    /// We just disconnected: ignore an `exported` the state file still shows.
    stale: bool,
}

impl Machine {
    /// The mode holds the books: Connecting, Connected or Disconnecting. The UI shows only
    /// the full-screen page and nothing may read the storage.
    pub fn locked(&self) -> bool {
        matches!(self.phase, Phase::Connecting | Phase::Connected(_) | Phase::Disconnecting)
    }

    /// A computer is on the cable (for the poll interval).
    pub fn plugged(&self) -> bool {
        self.plugged
    }

    pub fn handle(&mut self, input: Input, mode: Mode) -> Vec<Action> {
        use Action::*;
        match input {
            Input::State(s) => self.on_state(s, mode),
            Input::Connect if self.phase == Phase::Asking => {
                self.phase = Phase::Connecting;
                vec![Prepare, RunConnect]
            }
            Input::ChargeOnly if self.phase == Phase::Asking => {
                self.phase = Phase::Off;
                vec![HideAsk]
            }
            Input::Disconnect if matches!(self.phase, Phase::Connected(_)) => {
                self.phase = Phase::Disconnecting;
                vec![RunDisconnect]
            }
            Input::Dismiss if matches!(self.phase, Phase::Notice(_)) => {
                self.phase = Phase::Off;
                vec![HideAsk]
            }
            Input::ConnectDone(r) if self.phase == Phase::Connecting => match r {
                Ok(()) => {
                    self.phase = Phase::Connected(None);
                    vec![ShowConnected]
                }
                Err(e) => {
                    self.phase = Phase::Notice(e.clone());
                    vec![Rescan, ReturnToLibrary, ShowNotice(e)]
                }
            },
            Input::DisconnectDone(r) if self.phase == Phase::Disconnecting => match r {
                Ok(()) => {
                    self.phase = Phase::Off;
                    self.stale = true;
                    self.handled = true;
                    vec![Rescan, ReturnToLibrary]
                }
                Err(e) => {
                    self.phase = Phase::Connected(Some(e));
                    vec![ShowConnected]
                }
            },
            _ => vec![],
        }
    }

    fn on_state(&mut self, s: UsbState, mode: Mode) -> Vec<Action> {
        use Action::*;
        if !s.plugged() {
            // Unplugged (or a charger): the end of this plug-in, whatever was going on.
            self.plugged = false;
            self.handled = false;
            self.stale = false;
            return match std::mem::take(&mut self.phase) {
                Phase::Asking | Phase::Notice(_) => vec![HideAsk],
                Phase::Connected(_) => vec![Rescan, ReturnToLibrary],
                // The commands run to the end before the next input; keep the phase.
                p @ (Phase::Connecting | Phase::Disconnecting) => {
                    self.phase = p;
                    vec![]
                }
                Phase::Off => vec![],
            };
        }
        if !self.plugged {
            self.plugged = true;
            self.handled = false;
        }
        if s.is_exported() {
            if self.stale {
                return vec![];
            }
            return match self.phase {
                // Exported by someone else (ssh) or before Rosie started: show it.
                Phase::Off | Phase::Asking | Phase::Notice(_) => {
                    let hide = !matches!(self.phase, Phase::Off);
                    self.phase = Phase::Connected(None);
                    self.handled = true;
                    let mut a = if hide { vec![HideAsk] } else { vec![] };
                    a.extend([Prepare, ShowConnected]);
                    a
                }
                _ => vec![],
            };
        }
        self.stale = false;
        match self.phase {
            // Ejected on the computer: the daemon has taken the drives back.
            Phase::Connected(_) => {
                self.phase = Phase::Off;
                self.handled = true;
                vec![Rescan, ReturnToLibrary]
            }
            Phase::Off if s == UsbState::Host && !self.handled => {
                self.handled = true;
                match mode {
                    Mode::Ask => {
                        self.phase = Phase::Asking;
                        vec![ShowAsk]
                    }
                    Mode::Always => {
                        self.phase = Phase::Connecting;
                        vec![Prepare, RunConnect]
                    }
                    Mode::Charge => vec![],
                }
            }
            _ => vec![],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Action::*;
    use super::*;

    fn st(s: UsbState) -> Input {
        Input::State(s)
    }
    fn exported() -> UsbState {
        UsbState::Exported { internal: true, sd: true }
    }

    /// Plug in, choose Connect, connected.
    fn connected(mode: Mode) -> Machine {
        let mut m = Machine::default();
        m.handle(st(UsbState::Host), mode);
        if mode == Mode::Ask {
            m.handle(Input::Connect, mode);
        }
        m.handle(Input::ConnectDone(Ok(())), mode);
        m.handle(st(exported()), mode);
        assert_eq!(m.phase, Phase::Connected(None));
        m
    }

    #[test]
    fn mode_names_and_cycle() {
        assert_eq!(Mode::parse(None), Mode::Ask);
        assert_eq!(Mode::parse(Some("always")), Mode::Always);
        assert_eq!(Mode::parse(Some("junk")), Mode::Ask);
        assert_eq!(Mode::Ask.next(), Mode::Always);
        assert_eq!(Mode::Always.next(), Mode::Charge);
        assert_eq!(Mode::Charge.next(), Mode::Ask);
        assert!(Mode::ALL.iter().all(|m| Mode::parse(Some(m.key())) == *m));
    }

    #[test]
    fn idle_and_charger_do_nothing() {
        let mut m = Machine::default();
        for _ in 0..3 {
            assert!(m.handle(st(UsbState::Idle), Mode::Ask).is_empty());
        }
        assert_eq!(m.phase, Phase::Off);
        assert!(!m.plugged());
    }

    #[test]
    fn host_asks_once_per_plug_in() {
        let mut m = Machine::default();
        assert_eq!(m.handle(st(UsbState::Host), Mode::Ask), vec![ShowAsk]);
        assert_eq!(m.phase, Phase::Asking);
        // Repeated polls of the same state: no second dialog.
        assert!(m.handle(st(UsbState::Host), Mode::Ask).is_empty());
        assert!(m.plugged());
    }

    #[test]
    fn asks_on_every_plug_in_and_goes_away_on_unplug() {
        let mut m = Machine::default();
        for round in 0..5 {
            assert_eq!(m.handle(st(UsbState::Host), Mode::Ask), vec![ShowAsk], "plug-in {round}");
            match round % 3 {
                // pulled before an answer: the dialog goes by itself
                0 => assert_eq!(m.handle(st(UsbState::Idle), Mode::Ask), vec![HideAsk]),
                // Charge, then pulled
                1 => {
                    assert_eq!(m.handle(Input::ChargeOnly, Mode::Ask), vec![HideAsk]);
                    assert!(m.handle(st(UsbState::Idle), Mode::Ask).is_empty());
                }
                // USB storage, connected, pulled
                _ => {
                    m.handle(Input::Connect, Mode::Ask);
                    m.handle(Input::ConnectDone(Ok(())), Mode::Ask);
                    m.handle(st(exported()), Mode::Ask);
                    assert_eq!(m.handle(st(UsbState::Idle), Mode::Ask), vec![Rescan, ReturnToLibrary]);
                }
            }
            assert_eq!(m.phase, Phase::Off);
        }
    }

    #[test]
    fn mode_labels() {
        assert_eq!(Mode::Ask.label(), "Ask");
        assert_eq!(Mode::Always.label(), "Always USB storage");
        assert_eq!(Mode::Charge.label(), "Always charge");
    }

    #[test]
    fn charge_only_is_remembered_for_this_plug_in() {
        let mut m = Machine::default();
        m.handle(st(UsbState::Host), Mode::Ask);
        assert_eq!(m.handle(Input::ChargeOnly, Mode::Ask), vec![HideAsk]);
        assert_eq!(m.phase, Phase::Off);
        for _ in 0..3 {
            assert!(m.handle(st(UsbState::Host), Mode::Ask).is_empty());
        }
        // Even through a busy/error blip of the state file.
        m.handle(st(UsbState::Busy("x".into())), Mode::Ask);
        assert!(m.handle(st(UsbState::Host), Mode::Ask).is_empty());
        // A new plug-in asks again.
        m.handle(st(UsbState::Idle), Mode::Ask);
        assert_eq!(m.handle(st(UsbState::Host), Mode::Ask), vec![ShowAsk]);
    }

    #[test]
    fn connect_from_the_dialog() {
        let mut m = Machine::default();
        m.handle(st(UsbState::Host), Mode::Ask);
        assert_eq!(m.handle(Input::Connect, Mode::Ask), vec![Prepare, RunConnect]);
        assert_eq!(m.phase, Phase::Connecting);
        assert!(m.locked());
        assert_eq!(m.handle(Input::ConnectDone(Ok(())), Mode::Ask), vec![ShowConnected]);
        assert_eq!(m.phase, Phase::Connected(None));
        // The state file then says exported: nothing more.
        assert!(m.handle(st(exported()), Mode::Ask).is_empty());
        assert!(m.handle(st(exported()), Mode::Ask).is_empty());
    }

    #[test]
    fn always_connects_without_asking() {
        let mut m = Machine::default();
        assert_eq!(m.handle(st(UsbState::Host), Mode::Always), vec![Prepare, RunConnect]);
        assert_eq!(m.phase, Phase::Connecting);
        // Not again on the next poll.
        assert!(m.handle(st(UsbState::Host), Mode::Always).is_empty());
        m.handle(Input::ConnectDone(Ok(())), Mode::Always);
        assert!(m.locked());
    }

    #[test]
    fn charge_only_mode_does_nothing() {
        let mut m = Machine::default();
        assert!(m.handle(st(UsbState::Host), Mode::Charge).is_empty());
        assert_eq!(m.phase, Phase::Off);
        // Changing the setting later does not ask for a plug-in already handled.
        assert!(m.handle(st(UsbState::Host), Mode::Ask).is_empty());
    }

    #[test]
    fn busy_shows_a_message_and_returns() {
        let mut m = Machine::default();
        m.handle(st(UsbState::Host), Mode::Ask);
        m.handle(Input::Connect, Mode::Ask);
        let a = m.handle(Input::ConnectDone(Err("/mnt/ext1 is busy".into())), Mode::Ask);
        assert_eq!(a, vec![Rescan, ReturnToLibrary, ShowNotice("/mnt/ext1 is busy".into())]);
        assert!(!m.locked());
        assert_eq!(m.phase, Phase::Notice("/mnt/ext1 is busy".into()));
        // The state file goes busy, then back to host: no new dialog for this plug-in.
        assert!(m.handle(st(UsbState::Busy("/mnt/ext1".into())), Mode::Ask).is_empty());
        assert!(m.handle(st(UsbState::Host), Mode::Ask).is_empty());
        assert_eq!(m.handle(Input::Dismiss, Mode::Ask), vec![HideAsk]);
        assert_eq!(m.phase, Phase::Off);
        assert!(m.handle(st(UsbState::Host), Mode::Ask).is_empty());
    }

    #[test]
    fn busy_with_always_also_ends_in_a_notice() {
        let mut m = Machine::default();
        m.handle(st(UsbState::Host), Mode::Always);
        let a = m.handle(Input::ConnectDone(Err("busy".into())), Mode::Always);
        assert!(a.contains(&ShowNotice("busy".into())));
        assert!(m.handle(st(UsbState::Host), Mode::Always).is_empty());
    }

    #[test]
    fn disconnect_button() {
        let mut m = connected(Mode::Ask);
        assert_eq!(m.handle(Input::Disconnect, Mode::Ask), vec![RunDisconnect]);
        assert_eq!(m.phase, Phase::Disconnecting);
        assert!(m.locked());
        assert_eq!(m.handle(Input::DisconnectDone(Ok(())), Mode::Ask), vec![Rescan, ReturnToLibrary]);
        assert_eq!(m.phase, Phase::Off);
        // A stale `exported` before the file catches up is ignored, host does not ask again.
        assert!(m.handle(st(exported()), Mode::Ask).is_empty());
        assert_eq!(m.phase, Phase::Off);
        assert!(m.handle(st(UsbState::Host), Mode::Ask).is_empty());
        // Exported really means exported again after that.
        assert_eq!(m.handle(st(exported()), Mode::Ask), vec![Prepare, ShowConnected]);
    }

    #[test]
    fn failed_disconnect_stays_connected_with_a_note() {
        let mut m = connected(Mode::Ask);
        m.handle(Input::Disconnect, Mode::Ask);
        assert_eq!(m.handle(Input::DisconnectDone(Err("nope".into())), Mode::Ask), vec![ShowConnected]);
        assert_eq!(m.phase, Phase::Connected(Some("nope".into())));
        assert!(m.handle(st(exported()), Mode::Ask).is_empty());
    }

    #[test]
    fn eject_on_the_computer_returns_and_does_not_ask_again() {
        let mut m = connected(Mode::Ask);
        assert_eq!(m.handle(st(UsbState::Host), Mode::Ask), vec![Rescan, ReturnToLibrary]);
        assert_eq!(m.phase, Phase::Off);
        assert!(m.handle(st(UsbState::Host), Mode::Ask).is_empty());
        // Until the cable is pulled and plugged again.
        m.handle(st(UsbState::Idle), Mode::Ask);
        assert_eq!(m.handle(st(UsbState::Host), Mode::Ask), vec![ShowAsk]);
    }

    #[test]
    fn unplug_while_connected_returns() {
        let mut m = connected(Mode::Ask);
        assert_eq!(m.handle(st(UsbState::Idle), Mode::Ask), vec![Rescan, ReturnToLibrary]);
        assert_eq!(m.phase, Phase::Off);
        assert!(!m.plugged());
    }

    #[test]
    fn unplug_while_the_dialog_is_open_dismisses_it() {
        let mut m = Machine::default();
        m.handle(st(UsbState::Host), Mode::Ask);
        assert_eq!(m.handle(st(UsbState::Idle), Mode::Ask), vec![HideAsk]);
        assert_eq!(m.phase, Phase::Off);
        // Replug: asks again.
        assert_eq!(m.handle(st(UsbState::Host), Mode::Ask), vec![ShowAsk]);
    }

    #[test]
    fn unplug_while_a_notice_is_up_dismisses_it() {
        let mut m = Machine::default();
        m.handle(st(UsbState::Host), Mode::Always);
        m.handle(Input::ConnectDone(Err("busy".into())), Mode::Always);
        assert_eq!(m.handle(st(UsbState::Idle), Mode::Always), vec![HideAsk]);
        assert_eq!(m.phase, Phase::Off);
    }

    #[test]
    fn charger_then_computer_is_a_new_plug_in_only_after_idle() {
        // idle is both "unplugged" and "charger"; host only comes from a computer.
        let mut m = Machine::default();
        m.handle(st(UsbState::Idle), Mode::Ask);
        assert_eq!(m.handle(st(UsbState::Host), Mode::Ask), vec![ShowAsk]);
    }

    #[test]
    fn exported_by_someone_else_is_shown() {
        // Rosie started while exported, or an ssh session ran the command.
        let mut m = Machine::default();
        assert_eq!(m.handle(st(exported()), Mode::Ask), vec![Prepare, ShowConnected]);
        assert_eq!(m.phase, Phase::Connected(None));
        // With the dialog open: it goes away.
        let mut m = Machine::default();
        m.handle(st(UsbState::Host), Mode::Ask);
        assert_eq!(m.handle(st(exported()), Mode::Ask), vec![HideAsk, Prepare, ShowConnected]);
    }

    #[test]
    fn stray_inputs_are_ignored() {
        let mut m = Machine::default();
        for i in [Input::Connect, Input::ChargeOnly, Input::Disconnect, Input::Dismiss, Input::ConnectDone(Ok(())), Input::DisconnectDone(Ok(()))] {
            assert!(m.handle(i, Mode::Ask).is_empty());
        }
        assert_eq!(m.phase, Phase::Off);
    }

    #[test]
    fn busy_or_error_state_alone_never_asks() {
        let mut m = Machine::default();
        assert!(m.handle(st(UsbState::Busy("x".into())), Mode::Ask).is_empty());
        assert!(m.handle(st(UsbState::Error("y".into())), Mode::Ask).is_empty());
        assert_eq!(m.phase, Phase::Off);
    }

    #[test]
    fn leaving_exported_through_an_error_state_returns() {
        let mut m = connected(Mode::Ask);
        assert_eq!(m.handle(st(UsbState::Error("gadget".into())), Mode::Ask), vec![Rescan, ReturnToLibrary]);
        assert_eq!(m.phase, Phase::Off);
    }
}
