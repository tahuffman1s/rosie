//! The Rosie side of the system's launcher (`/usr/sbin/rosie-launch`, in the eros repository).
//!
//! The launcher starts Rosie (the built-in one or an installed package), watches it through a
//! pipe (`ROSIE_LAUNCH_FD`) and falls back to another version when a package crashes or hangs.
//! This module has: the interface levels Rosie was built for, the [`Heartbeat`] the running
//! Rosie sends, the parser for `rosie-launch status`, and runners for `status`, `install`
//! and `clear-notice`. Everything here blocks: run the runners on a worker thread.
//!
//! Heartbeat protocol (one line per message, written to the fd): `beat` every [`BEAT_SECS`],
//! `good` once [`CONFIRM_SECS`] after the first screen was drawn, `restart` right before an
//! intentional exit. Times are monotonic (they stop in suspend, like the launcher's).

use crate::system::{InstallEvent, SystemError};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

type Result<T> = std::result::Result<T, SystemError>;

/// Lowest system Rosie-interface level this Rosie works with.
pub const INTERFACE_MIN: u32 = 1;
/// Highest system Rosie-interface level this Rosie was built and tested for.
pub const INTERFACE_MAX: u32 = 1;
/// Where the launcher is installed.
pub const LAUNCH_BIN: &str = "/usr/sbin/rosie-launch";
pub const BEAT_SECS: u64 = 30;
pub const CONFIRM_SECS: u64 = 20;

// ---------------------------------------------------------------- heartbeat

/// Sends `beat` / `good` / `restart` to the launcher. Without `ROSIE_LAUNCH_FD` it is inert
/// ([`is_active`](Heartbeat::is_active) is false, every method does nothing).
pub struct Heartbeat {
    out: Option<Box<dyn Write + Send>>,
    first: Option<Instant>,
    last_beat: Option<Instant>,
    good_sent: bool,
}

impl Heartbeat {
    /// No launcher: everything is a no-op.
    pub fn inactive() -> Heartbeat {
        Heartbeat {
            out: None,
            first: None,
            last_beat: None,
            good_sent: false,
        }
    }

    /// Heartbeat writing to `w` (tests, or an fd opened elsewhere).
    pub fn with_writer(w: Box<dyn Write + Send>) -> Heartbeat {
        Heartbeat {
            out: Some(w),
            ..Heartbeat::inactive()
        }
    }

    /// From `ROSIE_LAUNCH_FD`. The fd is switched to non-blocking and owned from now on
    /// (call once per process). A missing, unparsable or closed fd gives an inactive heartbeat.
    pub fn from_env() -> Heartbeat {
        let fd = match std::env::var("ROSIE_LAUNCH_FD")
            .ok()
            .and_then(|v| v.trim().parse::<i32>().ok())
        {
            Some(fd) if fd > 2 => fd,
            _ => return Heartbeat::inactive(),
        };
        unsafe {
            let fl = libc::fcntl(fd, libc::F_GETFL);
            if fl < 0 || libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK) < 0 {
                return Heartbeat::inactive();
            }
            // Store apps and helpers Rosie starts must not inherit the launcher's pipe (an app
            // could otherwise speak for Rosie, e.g. send "good").
            let fdfl = libc::fcntl(fd, libc::F_GETFD);
            if fdfl < 0 || libc::fcntl(fd, libc::F_SETFD, fdfl | libc::FD_CLOEXEC) < 0 {
                return Heartbeat::inactive();
            }
            use std::os::unix::io::FromRawFd;
            Heartbeat::with_writer(Box::new(File::from_raw_fd(fd)))
        }
    }

    pub fn is_active(&self) -> bool {
        self.out.is_some()
    }

    fn send(&mut self, line: &str) {
        if let Some(w) = self.out.as_mut() {
            // A full pipe (EAGAIN) or a gone launcher (EPIPE) must never disturb the UI.
            let _ = w.write_all(line.as_bytes());
            let _ = w.flush();
        }
    }

    /// Time until the next message is due (zero when due, or before the first tick);
    /// `None` when inactive.
    pub fn next_due(&self, now: Instant) -> Option<Duration> {
        self.out.as_ref()?;
        let (Some(first), Some(last)) = (self.first, self.last_beat) else {
            return Some(Duration::ZERO);
        };
        let mut due = last + Duration::from_secs(BEAT_SECS);
        if !self.good_sent {
            due = due.min(first + Duration::from_secs(CONFIRM_SECS));
        }
        Some(due.saturating_duration_since(now))
    }

    /// Send what is due at `now`. The first call is the first drawn screen: it sends `beat`
    /// and starts the `good` timer.
    pub fn tick(&mut self, now: Instant) {
        if self.out.is_none() {
            return;
        }
        let first = *self.first.get_or_insert(now);
        match self.last_beat {
            Some(last) if now.saturating_duration_since(last) < Duration::from_secs(BEAT_SECS) => {}
            _ => {
                self.last_beat = Some(now);
                self.send("beat\n");
            }
        }
        if !self.good_sent
            && now.saturating_duration_since(first) >= Duration::from_secs(CONFIRM_SECS)
        {
            self.good_sent = true;
            self.send("good\n");
        }
    }

    /// Announce an intentional exit (restart, update); call right before exiting.
    pub fn restart(&mut self) {
        self.send("restart\n");
    }
}

/// The version the launcher started: `None` for the built-in Rosie, without a launcher, or
/// when unparsable (use `env!("CARGO_PKG_VERSION")` then).
pub fn running_version() -> Option<semver::Version> {
    running_version_from(std::env::var("ROSIE_LAUNCH_VERSION").ok().as_deref())
}

pub fn running_version_from(v: Option<&str>) -> Option<semver::Version> {
    let v = v?.trim();
    if v.is_empty() || v == "builtin" {
        return None;
    }
    semver::Version::parse(v).ok()
}

// ---------------------------------------------------------------- status

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageState {
    Good,
    Trial,
    Bad,
    Untried,
    Invalid,
    Incompatible,
    Older,
    /// A word this Rosie does not know.
    Other(String),
}

impl PackageState {
    fn parse(w: &str) -> PackageState {
        match w {
            "good" => PackageState::Good,
            "trial" => PackageState::Trial,
            "bad" => PackageState::Bad,
            "untried" => PackageState::Untried,
            "invalid" => PackageState::Invalid,
            "incompatible" => PackageState::Incompatible,
            "older" => PackageState::Older,
            o => PackageState::Other(o.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageEntry {
    pub version: String,
    pub state: PackageState,
    pub reason: Option<String>,
}

/// Parsed `rosie-launch status`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LaunchStatus {
    /// The system's Rosie-interface level.
    pub interface: u32,
    pub builtin_version: Option<String>,
    /// `None` when the launcher says `unknown`.
    pub builtin_rev: Option<String>,
    /// `builtin` or a version: what the launcher would start now.
    pub selected: String,
    pub packages: Vec<PackageEntry>,
    /// Last fallback event, if the user has not cleared it.
    pub notice: Option<String>,
    pub force_builtin: bool,
}

/// Parse the `key value` lines of `rosie-launch status`. Unknown keys and bad lines are
/// ignored; no `interface` line is an error (not a launcher this Rosie understands).
pub fn parse_status(text: &str) -> Result<LaunchStatus> {
    let mut s = LaunchStatus::default();
    let mut have_interface = false;
    for line in text.lines() {
        let line = line.trim();
        let (key, rest) = line
            .split_once(char::is_whitespace)
            .map_or((line, ""), |(k, r)| (k, r.trim()));
        match key {
            "interface" => {
                if let Ok(n) = rest.parse() {
                    s.interface = n;
                    have_interface = true;
                }
            }
            "builtin_version" if !rest.is_empty() => s.builtin_version = Some(rest.to_string()),
            "builtin_rev" if !rest.is_empty() && rest != "unknown" => {
                s.builtin_rev = Some(rest.to_string())
            }
            "selected" if !rest.is_empty() => s.selected = rest.to_string(),
            "package" => {
                let mut w = rest.splitn(3, char::is_whitespace);
                if let (Some(v), Some(st)) = (w.next(), w.next()) {
                    let reason = w
                        .next()
                        .map(str::trim)
                        .filter(|r| !r.is_empty())
                        .map(String::from);
                    s.packages.push(PackageEntry {
                        version: v.into(),
                        state: PackageState::parse(st),
                        reason,
                    });
                }
            }
            "notice" if !rest.is_empty() => s.notice = Some(rest.to_string()),
            "force_builtin" => s.force_builtin = rest == "1",
            _ => {}
        }
    }
    if !have_interface {
        return Err(SystemError::Unsupported(
            "rosie-launch status has no interface line".into(),
        ));
    }
    Ok(s)
}

fn tail(lines: &[String]) -> String {
    lines[lines.len().saturating_sub(8)..].join("; ")
}

fn spawn(cmd: &mut Command) -> Result<std::process::Child> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                SystemError::Unsupported("this system has no rosie-launch".into())
            } else {
                SystemError::Io(e)
            }
        })
}

/// Run `bin status`. `Err(Unsupported)` when the binary is missing (a system without the
/// launcher: the built-in Rosie always runs, packages cannot be installed).
pub fn status(bin: &Path) -> Result<LaunchStatus> {
    let out = spawn(Command::new(bin).arg("status"))?.wait_with_output()?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stdout);
        let err = text
            .lines()
            .rev()
            .find_map(|l| l.trim().strip_prefix("error "))
            .map(String::from);
        return Err(SystemError::Install(err.unwrap_or_else(|| {
            format!("status exit {}", out.status.code().unwrap_or(-1))
        })));
    }
    parse_status(&String::from_utf8_lossy(&out.stdout))
}

// ---------------------------------------------------------------- install

/// `rosie-launch install MANIFEST SIG BINARY`: `stage`/`progress` lines go to `events`
/// (progress kept monotonic); on failure the launcher's `error` text is
/// [`SystemError::Install`]. On success a restart of Rosie is needed to run the new version.
pub fn install(
    bin: &Path,
    manifest: &Path,
    sig: &Path,
    binary: &Path,
    events: &mut dyn FnMut(InstallEvent),
) -> Result<()> {
    install_with(bin, manifest, sig, binary, false, events)
}

/// As [`install`]; `retry` passes `--retry` (reinstall a version marked bad).
pub fn install_with(
    bin: &Path,
    manifest: &Path,
    sig: &Path,
    binary: &Path,
    retry: bool,
    events: &mut dyn FnMut(InstallEvent),
) -> Result<()> {
    let mut cmd = Command::new(bin);
    cmd.arg("install").arg(manifest).arg(sig).arg(binary);
    if retry {
        cmd.arg("--retry");
    }
    let mut child = spawn(&mut cmd)?;
    let mut err = child.stderr.take().unwrap();
    let errt = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    let (mut other, mut error, mut top) = (Vec::new(), None, 0u8);
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        if let Some(n) = line
            .strip_prefix("progress ")
            .and_then(|n| n.trim().parse::<u32>().ok())
        {
            top = top.max(n.min(100) as u8);
            events(InstallEvent::Progress(top));
        } else if let Some(name) = line
            .strip_prefix("stage ")
            .map(str::trim)
            .filter(|n| !n.is_empty())
        {
            events(InstallEvent::Stage(name.to_string()));
        } else if let Some(msg) = line.strip_prefix("error ") {
            error = Some(msg.trim().to_string());
        } else if !line.is_empty() && !line.starts_with("info ") && !line.starts_with("done") {
            other.push(line.to_string());
        }
    }
    let status = child.wait()?;
    let stderr = errt.join().unwrap_or_default();
    other.extend(
        stderr
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| l.trim().to_string()),
    );
    if status.success() {
        return Ok(());
    }
    Err(SystemError::Install(error.unwrap_or_else(|| {
        format!("exit {}: {}", status.code().unwrap_or(-1), tail(&other))
    })))
}

/// `rosie-launch clear-notice`: forget the last fallback event.
pub fn clear_notice(bin: &Path) -> Result<()> {
    let out = spawn(Command::new(bin).arg("clear-notice"))?.wait_with_output()?;
    if out.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let msg = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("error "))
        .map(String::from);
    Err(SystemError::Install(msg.unwrap_or_else(|| {
        format!("exit {}", out.status.code().unwrap_or(-1))
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Sink(Arc<Mutex<Vec<u8>>>);
    impl Write for Sink {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl Sink {
        fn take(&self) -> String {
            String::from_utf8(std::mem::take(&mut *self.0.lock().unwrap())).unwrap()
        }
    }

    fn s(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn inactive_does_nothing() {
        let t0 = Instant::now();
        let mut h = Heartbeat::inactive();
        assert!(!h.is_active());
        assert_eq!(h.next_due(t0), None);
        h.tick(t0 + s(100));
        h.restart();
    }

    #[test]
    fn beats_good_and_next_due() {
        let (sink, t0) = (Sink::default(), Instant::now());
        let mut h = Heartbeat::with_writer(Box::new(sink.clone()));
        assert!(h.is_active());
        assert_eq!(
            h.next_due(t0),
            Some(Duration::ZERO),
            "before the first screen"
        );
        h.tick(t0);
        assert_eq!(sink.take(), "beat\n");
        assert_eq!(h.next_due(t0), Some(s(20)));
        h.tick(t0 + s(19));
        assert_eq!(sink.take(), "");
        assert_eq!(h.next_due(t0 + s(19)), Some(s(1)));
        h.tick(t0 + s(20));
        assert_eq!(sink.take(), "good\n");
        assert_eq!(h.next_due(t0 + s(20)), Some(s(10)));
        h.tick(t0 + s(29));
        assert_eq!(sink.take(), "");
        h.tick(t0 + s(30));
        assert_eq!(sink.take(), "beat\n");
        assert_eq!(h.next_due(t0 + s(30)), Some(s(30)));
        // a late wake: overdue is zero, one beat only, good never again
        assert_eq!(h.next_due(t0 + s(100)), Some(Duration::ZERO));
        h.tick(t0 + s(100));
        assert_eq!(sink.take(), "beat\n");
        h.tick(t0 + s(130));
        h.tick(t0 + s(160));
        assert_eq!(sink.take(), "beat\nbeat\n");
        h.restart();
        assert_eq!(sink.take(), "restart\n");
    }

    #[test]
    fn good_once_even_if_first_tick_is_late() {
        let (sink, t0) = (Sink::default(), Instant::now());
        let mut h = Heartbeat::with_writer(Box::new(sink.clone()));
        h.tick(t0);
        h.tick(t0 + s(25));
        h.tick(t0 + s(26));
        assert_eq!(sink.take(), "beat\ngood\n");
    }

    #[test]
    fn write_errors_are_ignored() {
        struct Broken;
        impl Write for Broken {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Err(std::io::Error::from(std::io::ErrorKind::WouldBlock))
            }
        }
        let t0 = Instant::now();
        let mut h = Heartbeat::with_writer(Box::new(Broken));
        h.tick(t0);
        h.tick(t0 + s(40));
        h.restart();
    }

    #[test]
    fn fd_from_env_is_nonblocking_and_full_pipe_is_ignored() {
        use std::os::unix::io::AsRawFd;
        // a pipe nobody reads: the writer must not block when it fills up
        let mut fds = [0i32; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let (r, w) = (fds[0], fds[1]);
        std::env::set_var("ROSIE_LAUNCH_FD", w.to_string());
        let mut h = Heartbeat::from_env();
        std::env::remove_var("ROSIE_LAUNCH_FD");
        assert!(h.is_active());
        let t0 = Instant::now();
        for i in 0..20_000u64 {
            h.tick(t0 + s(i * BEAT_SECS)); // far more than a pipe holds
        }
        let fl = unsafe { libc::fcntl(w.as_raw_fd(), libc::F_GETFL) };
        assert!(fl & libc::O_NONBLOCK != 0);
        let mut buf = [0u8; 8];
        assert_eq!(unsafe { libc::read(r, buf.as_mut_ptr().cast(), 5) }, 5);
        assert_eq!(&buf[..5], b"beat\n");
        unsafe { libc::close(r) };
        bad_env_gives_inactive(); // same test: the environment is process-wide
    }

    fn bad_env_gives_inactive() {
        assert!(!Heartbeat::from_env().is_active());
        std::env::set_var("ROSIE_LAUNCH_FD", "nonsense");
        assert!(!Heartbeat::from_env().is_active());
        std::env::set_var("ROSIE_LAUNCH_FD", "987");
        assert!(!Heartbeat::from_env().is_active());
        std::env::remove_var("ROSIE_LAUNCH_FD");
    }

    #[test]
    fn versions() {
        assert_eq!(running_version_from(None), None);
        assert_eq!(running_version_from(Some("builtin")), None);
        assert_eq!(
            running_version_from(Some("0.3.1")),
            semver::Version::parse("0.3.1").ok()
        );
        assert_eq!(running_version_from(Some("junk")), None);
    }

    #[test]
    fn parses_status() {
        let st = parse_status(
            "interface 1\nbuiltin_version 0.1.0\nbuiltin_rev unknown\nselected 0.3.0\n\
             package 0.3.0 trial\npackage 0.2.0 good\npackage 0.2.5 bad crashed-at-start\n\
             package 0.9.0 incompatible\npackage 0.4.0 weird x y\nnotice 0.3.0 abandoned: crashed at start; running 0.2.0\n\
             force_builtin 1\nfuture key\nbroken\n",
        )
        .unwrap();
        assert_eq!(st.interface, 1);
        assert_eq!(st.builtin_version.as_deref(), Some("0.1.0"));
        assert_eq!(st.builtin_rev, None);
        assert_eq!(st.selected, "0.3.0");
        assert_eq!(st.packages.len(), 5);
        assert_eq!(
            st.packages[0],
            PackageEntry {
                version: "0.3.0".into(),
                state: PackageState::Trial,
                reason: None
            }
        );
        assert_eq!(st.packages[2].reason.as_deref(), Some("crashed-at-start"));
        assert_eq!(st.packages[4].state, PackageState::Other("weird".into()));
        assert_eq!(st.packages[4].reason.as_deref(), Some("x y"));
        assert_eq!(
            st.notice.as_deref(),
            Some("0.3.0 abandoned: crashed at start; running 0.2.0")
        );
        assert!(st.force_builtin);
        assert!(parse_status("selected builtin\n").is_err());
        let min = parse_status("interface 2\nselected builtin\n").unwrap();
        assert!(!min.force_builtin && min.notice.is_none() && min.packages.is_empty());
    }
}
