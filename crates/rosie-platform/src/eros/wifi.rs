//! wpa_supplicant control-socket client. Task "wifi".
//!
//! Speaks the supplicant's datagram protocol on its per-interface Unix socket
//! (`/var/run/wpa_supplicant/wlan0`). Our end is bound to a unique path in a scratch
//! directory, because the supplicant answers to the sender's address.
//!
//! Environment: `EROS_WPA_CTRL` (socket), `EROS_WPA_LOCAL_DIR` (where to bind, default
//! `/tmp`), `EROS_DHCP_CMD` (default `udhcpc -i {iface} -q -n -t 5`).

use std::collections::{BTreeMap, HashSet};
use std::io;
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use crate::eros::env_or;

static COUNTER: AtomicU32 = AtomicU32::new(0);

fn other(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::Other, msg.into())
}

/// How a saved network is secured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Security {
    Open,
    /// WPA/WPA2-PSK: an 8..=63 character ASCII passphrase, or 64 hex digits (raw key).
    Psk(String),
}

/// One access point from `SCAN_RESULTS`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanResult {
    pub bssid: String,
    pub freq: u32,
    /// Signal level in dBm.
    pub signal: i32,
    pub flags: String,
    pub ssid: String,
}

impl ScanResult {
    /// Whether joining needs a key (WPA, WEP or SAE in the flags).
    pub fn secured(&self) -> bool {
        self.flags.contains("WPA") || self.flags.contains("WEP") || self.flags.contains("SAE")
    }
}

/// Strongest access point per non-empty SSID, strongest first.
pub fn best_per_ssid(mut list: Vec<ScanResult>) -> Vec<ScanResult> {
    list.sort_by(|a, b| b.signal.cmp(&a.signal));
    let mut seen = HashSet::new();
    list.into_iter().filter(|r| !r.ssid.is_empty() && seen.insert(r.ssid.clone())).collect()
}

/// Reply of `STATUS`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    pub wpa_state: String,
    pub ssid: Option<String>,
    pub bssid: Option<String>,
    pub ip_address: Option<String>,
    pub id: Option<u32>,
    pub key_mgmt: Option<String>,
    /// Every key=value pair as sent.
    pub pairs: BTreeMap<String, String>,
}

/// One saved network from `LIST_NETWORKS`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Network {
    pub id: u32,
    pub ssid: String,
    pub bssid: String,
    pub flags: String,
}

impl Network {
    pub fn current(&self) -> bool {
        self.flags.contains("[CURRENT]")
    }
    pub fn disabled(&self) -> bool {
        self.flags.contains("[DISABLED]")
    }
}

/// A connection to the supplicant's control socket.
pub struct WpaCtrl {
    sock: UnixDatagram,
    local: PathBuf,
    timeout: Duration,
}

impl Drop for WpaCtrl {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.local);
    }
}

impl WpaCtrl {
    /// `ctrl`: the interface socket; `local_dir`: where to bind our end.
    pub fn open(ctrl: &Path, local_dir: &Path) -> io::Result<Self> {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let local = local_dir.join(format!("rosie-wpa-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_file(&local);
        let sock = UnixDatagram::bind(&local)?;
        // From here on Drop would clean up; build the value first.
        let mut me = WpaCtrl { sock, local, timeout: Duration::from_secs(10) };
        me.sock.connect(ctrl)?;
        me.set_timeout(Duration::from_secs(10));
        Ok(me)
    }

    pub fn from_env() -> io::Result<Self> {
        let ctrl = env_or("EROS_WPA_CTRL", "/var/run/wpa_supplicant/wlan0");
        let dir = env_or("EROS_WPA_LOCAL_DIR", "/tmp");
        Self::open(Path::new(&ctrl), Path::new(&dir))
    }

    /// Time to wait for each reply (default 10 s).
    pub fn set_timeout(&mut self, t: Duration) {
        self.timeout = t;
    }

    /// Send a command and return the raw reply, skipping unsolicited `<N>` events.
    pub fn request(&mut self, cmd: &str) -> io::Result<String> {
        self.sock.send(cmd.as_bytes())?;
        let deadline = Instant::now() + self.timeout;
        let mut buf = vec![0u8; 65536];
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "wpa_supplicant did not answer"));
            }
            self.sock.set_read_timeout(Some(left))?;
            match self.sock.recv(&mut buf) {
                Ok(n) => {
                    if buf[..n].first() == Some(&b'<') {
                        continue;
                    }
                    return Ok(String::from_utf8_lossy(&buf[..n]).into_owned());
                }
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "wpa_supplicant did not answer"));
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }

    /// Request whose reply must not be a failure; returns the reply.
    fn checked(&mut self, cmd: &str) -> io::Result<String> {
        let r = self.request(cmd)?;
        let t = r.trim();
        if t.starts_with("FAIL") || t.starts_with("UNKNOWN COMMAND") {
            let name = cmd.split(' ').next().unwrap_or(cmd);
            return Err(other(format!("{name}: {t}")));
        }
        Ok(r)
    }

    fn ok(&mut self, cmd: &str) -> io::Result<()> {
        let r = self.checked(cmd)?;
        if r.trim() == "OK" {
            Ok(())
        } else {
            Err(other(format!("{}: unexpected reply {:?}", cmd.split(' ').next().unwrap_or(cmd), r.trim())))
        }
    }

    pub fn ping(&mut self) -> io::Result<()> {
        let r = self.checked("PING")?;
        if r.trim() == "PONG" {
            Ok(())
        } else {
            Err(other(format!("PING: unexpected reply {:?}", r.trim())))
        }
    }

    /// Start a scan. A scan already running (`FAIL-BUSY`) is fine.
    pub fn scan(&mut self) -> io::Result<()> {
        let r = self.request("SCAN")?;
        let t = r.trim();
        if t == "OK" || t == "FAIL-BUSY" {
            Ok(())
        } else {
            Err(other(format!("SCAN: {t}")))
        }
    }

    /// Access points found, strongest first.
    pub fn scan_results(&mut self) -> io::Result<Vec<ScanResult>> {
        let r = self.checked("SCAN_RESULTS")?;
        let mut out: Vec<ScanResult> = r.lines().skip(1).filter_map(parse_scan_row).collect();
        out.sort_by(|a, b| b.signal.cmp(&a.signal));
        Ok(out)
    }

    pub fn status(&mut self) -> io::Result<Status> {
        let r = self.checked("STATUS")?;
        let mut st = Status::default();
        for line in r.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            st.pairs.insert(k.to_string(), v.to_string());
        }
        st.wpa_state = st.pairs.get("wpa_state").cloned().unwrap_or_default();
        st.ssid = st.pairs.get("ssid").cloned();
        st.bssid = st.pairs.get("bssid").cloned();
        st.ip_address = st.pairs.get("ip_address").cloned();
        st.id = st.pairs.get("id").and_then(|v| v.parse().ok());
        st.key_mgmt = st.pairs.get("key_mgmt").cloned();
        Ok(st)
    }

    pub fn list_networks(&mut self) -> io::Result<Vec<Network>> {
        let r = self.checked("LIST_NETWORKS")?;
        Ok(r.lines()
            .skip(1)
            .filter_map(|l| {
                let mut p = l.splitn(4, '\t');
                let id = p.next()?.trim().parse().ok()?;
                let ssid = String::from_utf8_lossy(&unescape(p.next().unwrap_or(""))).into_owned();
                let bssid = p.next().unwrap_or("").to_string();
                let flags = p.next().unwrap_or("").to_string();
                Some(Network { id, ssid, bssid, flags })
            })
            .collect())
    }

    /// Create a network entry; removes it again if any setting is refused.
    pub fn add_network(&mut self, ssid: &str, security: Security) -> io::Result<u32> {
        let psk_arg = match &security {
            Security::Open => None,
            Security::Psk(p) => Some(psk_setting(p)?),
        };
        let r = self.checked("ADD_NETWORK")?;
        let id: u32 = r.trim().parse().map_err(|_| other(format!("ADD_NETWORK: bad reply {:?}", r.trim())))?;
        let mut cmds = vec![format!("SET_NETWORK {id} ssid {}", hex(ssid.as_bytes()))];
        match psk_arg {
            None => cmds.push(format!("SET_NETWORK {id} key_mgmt NONE")),
            Some(v) => cmds.push(format!("SET_NETWORK {id} psk {v}")),
        }
        for c in cmds {
            if let Err(e) = self.ok(&c) {
                let _ = self.request(&format!("REMOVE_NETWORK {id}"));
                return Err(e);
            }
        }
        Ok(id)
    }

    pub fn select_network(&mut self, id: u32) -> io::Result<()> {
        self.ok(&format!("SELECT_NETWORK {id}"))
    }
    pub fn enable_network(&mut self, id: u32) -> io::Result<()> {
        self.ok(&format!("ENABLE_NETWORK {id}"))
    }
    pub fn disable_network(&mut self, id: u32) -> io::Result<()> {
        self.ok(&format!("DISABLE_NETWORK {id}"))
    }
    pub fn remove_network(&mut self, id: u32) -> io::Result<()> {
        self.ok(&format!("REMOVE_NETWORK {id}"))
    }
    pub fn disconnect(&mut self) -> io::Result<()> {
        self.ok("DISCONNECT")
    }
    pub fn reconnect(&mut self) -> io::Result<()> {
        self.ok("RECONNECT")
    }
    pub fn save_config(&mut self) -> io::Result<()> {
        self.ok("SAVE_CONFIG")
    }
}

fn psk_setting(p: &str) -> io::Result<String> {
    if p.len() == 64 && p.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(p.to_string());
    }
    if !(8..=63).contains(&p.len()) || !p.bytes().all(|b| (0x20..0x7f).contains(&b)) || p.contains('"') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "passphrase must be 8 to 63 printable ASCII characters without a double quote",
        ));
    }
    Ok(format!("\"{p}\""))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn parse_scan_row(line: &str) -> Option<ScanResult> {
    let mut p = line.splitn(5, '\t');
    let bssid = p.next()?.trim().to_string();
    let freq = p.next()?.trim().parse().ok()?;
    let signal = p.next()?.trim().parse().ok()?;
    let flags = p.next().unwrap_or("").to_string();
    let ssid = String::from_utf8_lossy(&unescape(p.next().unwrap_or(""))).into_owned();
    if bssid.is_empty() {
        return None;
    }
    Some(ScanResult { bssid, freq, signal, flags, ssid })
}

/// Undo wpa_supplicant's printf escaping.
fn unescape(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' || i + 1 >= b.len() {
            out.push(b[i]);
            i += 1;
            continue;
        }
        i += 1;
        match b[i] {
            b'\\' => out.push(b'\\'),
            b'"' => out.push(b'"'),
            b'e' => out.push(0x1b),
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'x' if i + 2 < b.len() + 0 && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() => {
                let v = (hexval(b[i + 1]) << 4) | hexval(b[i + 2]);
                out.push(v);
                i += 2;
            }
            c => {
                out.push(b'\\');
                out.push(c);
            }
        }
        i += 1;
    }
    out
}

fn hexval(c: u8) -> u8 {
    (c as char).to_digit(16).unwrap_or(0) as u8
}

/// The DHCP command line for `iface`.
pub fn dhcp_command(template: &str, iface: &str) -> String {
    template.replace("{iface}", iface)
}

/// Start the DHCP client (`EROS_DHCP_CMD`) via `sh -c`; the caller waits for it.
pub fn run_dhcp(iface: &str) -> io::Result<Child> {
    let t = env_or("EROS_DHCP_CMD", "udhcpc -i {iface} -q -n -t 5");
    Command::new("sh").arg("-c").arg(dhcp_command(&t, iface)).spawn()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;

    static FAKE_N: AtomicU32 = AtomicU32::new(0);

    /// Canned replies per command prefix; each reply is a list of datagrams.
    /// An empty list means: stay silent.
    struct Fake {
        path: PathBuf,
        log: Arc<Mutex<Vec<String>>>,
        stop: Arc<AtomicBool>,
        th: Option<JoinHandle<()>>,
    }

    impl Fake {
        fn new(table: Vec<(&'static str, Vec<&'static str>)>) -> Fake {
            let n = FAKE_N.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("rosie-fakewpa-{}-{}", std::process::id(), n));
            let _ = std::fs::remove_file(&path);
            let sock = UnixDatagram::bind(&path).unwrap();
            sock.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
            let log = Arc::new(Mutex::new(Vec::new()));
            let stop = Arc::new(AtomicBool::new(false));
            let (l2, s2) = (log.clone(), stop.clone());
            let th = std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while !s2.load(Ordering::Relaxed) {
                    let Ok((n, from)) = sock.recv_from(&mut buf) else { continue };
                    let cmd = String::from_utf8_lossy(&buf[..n]).into_owned();
                    l2.lock().unwrap().push(cmd.clone());
                    let replies: Vec<&str> = table
                        .iter()
                        .find(|(k, _)| cmd == *k || cmd.starts_with(&format!("{k} ")))
                        .map(|(_, v)| v.clone())
                        .unwrap_or_else(|| vec!["UNKNOWN COMMAND\n"]);
                    if let Some(p) = from.as_pathname() {
                        for r in replies {
                            let _ = sock.send_to(r.as_bytes(), p);
                        }
                    }
                }
            });
            Fake { path, log, stop, th: Some(th) }
        }
        fn client(&self) -> WpaCtrl {
            let mut c = WpaCtrl::open(&self.path, &std::env::temp_dir()).unwrap();
            c.set_timeout(Duration::from_secs(2));
            c
        }
        fn commands(&self) -> Vec<String> {
            self.log.lock().unwrap().clone()
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(t) = self.th.take() {
                let _ = t.join();
            }
            let _ = std::fs::remove_file(&self.path);
        }
    }

    #[test]
    fn ping_works_and_socket_is_cleaned_up() {
        let f = Fake::new(vec![("PING", vec!["PONG\n"])]);
        let mut c = f.client();
        let local = c.local.clone();
        assert!(local.exists());
        c.ping().unwrap();
        drop(c);
        assert!(!local.exists());
        assert_eq!(f.commands(), vec!["PING"]);
    }

    #[test]
    fn scan_results_parse_decode_and_sort() {
        let f = Fake::new(vec![(
            "SCAN_RESULTS",
            vec!["bssid / frequency / signal level / flags / ssid\n\
                  aa:bb:cc:00:00:01\t2412\t-70\t[WPA2-PSK-CCMP][ESS]\tcaf\\xc3\\xa9\n\
                  aa:bb:cc:00:00:02\t5180\t-40\t[ESS]\topen\\\"net\\\\\n\
                  aa:bb:cc:00:00:03\t2437\t-55\t[WPA2-PSK-CCMP][ESS]\n\
                  aa:bb:cc:00:00:04\t2437\t-60\t[ESS]\t\n"],
        )]);
        let r = f.client().scan_results().unwrap();
        assert_eq!(r.len(), 4);
        let sig: Vec<i32> = r.iter().map(|x| x.signal).collect();
        assert_eq!(sig, vec![-40, -55, -60, -70]);
        assert_eq!(r[0].ssid, "open\"net\\");
        assert!(!r[0].secured());
        assert_eq!(r[1].ssid, "");
        assert!(r[1].secured());
        assert_eq!(r[3].ssid, "café");
        assert_eq!(r[3].freq, 2412);
        assert_eq!(r[3].bssid, "aa:bb:cc:00:00:01");
    }

    #[test]
    fn best_per_ssid_keeps_strongest_and_drops_hidden() {
        let mk = |b: &str, s: i32, ssid: &str| ScanResult {
            bssid: b.into(),
            freq: 2412,
            signal: s,
            flags: String::new(),
            ssid: ssid.into(),
        };
        let out = best_per_ssid(vec![mk("1", -80, "a"), mk("2", -50, "a"), mk("3", -60, ""), mk("4", -70, "b")]);
        let ids: Vec<&str> = out.iter().map(|r| r.bssid.as_str()).collect();
        assert_eq!(ids, vec!["2", "4"]);
    }

    #[test]
    fn status_parses() {
        let f = Fake::new(vec![(
            "STATUS",
            vec!["bssid=aa:bb:cc:00:00:01\nfreq=2412\nssid=home\nid=3\nkey_mgmt=WPA2-PSK\nwpa_state=COMPLETED\nip_address=192.168.1.5\n"],
        )]);
        let s = f.client().status().unwrap();
        assert_eq!(s.wpa_state, "COMPLETED");
        assert_eq!(s.ssid.as_deref(), Some("home"));
        assert_eq!(s.bssid.as_deref(), Some("aa:bb:cc:00:00:01"));
        assert_eq!(s.ip_address.as_deref(), Some("192.168.1.5"));
        assert_eq!(s.id, Some(3));
        assert_eq!(s.key_mgmt.as_deref(), Some("WPA2-PSK"));
        assert_eq!(s.pairs.get("freq").map(String::as_str), Some("2412"));
    }

    #[test]
    fn status_without_connection() {
        let f = Fake::new(vec![("STATUS", vec!["wpa_state=DISCONNECTED\n"])]);
        let s = f.client().status().unwrap();
        assert_eq!(s.wpa_state, "DISCONNECTED");
        assert_eq!(s.ssid, None);
        assert_eq!(s.id, None);
    }

    #[test]
    fn list_networks_flags() {
        let f = Fake::new(vec![(
            "LIST_NETWORKS",
            vec!["network id / ssid / bssid / flags\n0\thome\tany\t[CURRENT]\n1\tcaf\\xc3\\xa9\tany\t[DISABLED]\n2\tx\tany\t\n"],
        )]);
        let n = f.client().list_networks().unwrap();
        assert_eq!(n.len(), 3);
        assert!(n[0].current() && !n[0].disabled());
        assert!(n[1].disabled());
        assert_eq!(n[1].ssid, "café");
        assert!(!n[2].current() && !n[2].disabled());
        assert_eq!(n[2].id, 2);
    }

    #[test]
    fn add_network_psk_sends_exact_commands() {
        let f = Fake::new(vec![("ADD_NETWORK", vec!["0\n"]), ("SET_NETWORK", vec!["OK\n"])]);
        let id = f.client().add_network("hi", Security::Psk("secret123".into())).unwrap();
        assert_eq!(id, 0);
        assert_eq!(f.commands(), vec!["ADD_NETWORK", "SET_NETWORK 0 ssid 6869", "SET_NETWORK 0 psk \"secret123\""]);
    }

    #[test]
    fn add_network_open_uses_key_mgmt_none() {
        let f = Fake::new(vec![("ADD_NETWORK", vec!["4\n"]), ("SET_NETWORK", vec!["OK\n"])]);
        assert_eq!(f.client().add_network("caf\u{e9}", Security::Open).unwrap(), 4);
        assert_eq!(f.commands(), vec!["ADD_NETWORK", "SET_NETWORK 4 ssid 636166c3a9", "SET_NETWORK 4 key_mgmt NONE"]);
    }

    #[test]
    fn add_network_raw_hex_key_is_unquoted() {
        let key = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let f = Fake::new(vec![("ADD_NETWORK", vec!["1\n"]), ("SET_NETWORK", vec!["OK\n"])]);
        f.client().add_network("n", Security::Psk(key.into())).unwrap();
        assert_eq!(f.commands()[2], format!("SET_NETWORK 1 psk {key}"));
    }

    #[test]
    fn invalid_passphrase_sends_nothing() {
        let f = Fake::new(vec![("ADD_NETWORK", vec!["0\n"])]);
        let mut c = f.client();
        for bad in ["short", "has\"quote12", "tab\there12", &"x".repeat(64), &"y".repeat(70), "naïve-passw0rd"] {
            let e = c.add_network("n", Security::Psk(bad.into())).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidInput, "{bad}");
        }
        assert!(f.commands().is_empty());
    }

    #[test]
    fn set_failure_removes_network() {
        let f = Fake::new(vec![
            ("ADD_NETWORK", vec!["2\n"]),
            ("SET_NETWORK", vec!["FAIL\n"]),
            ("REMOVE_NETWORK", vec!["OK\n"]),
        ]);
        assert!(f.client().add_network("n", Security::Psk("secret123".into())).is_err());
        assert_eq!(f.commands(), vec!["ADD_NETWORK", "SET_NETWORK 2 ssid 6e", "REMOVE_NETWORK 2"]);
    }

    #[test]
    fn unsolicited_messages_are_skipped() {
        let f = Fake::new(vec![("PING", vec!["<3>CTRL-EVENT-SCAN-STARTED", "<3>CTRL-EVENT-BSS-ADDED 1 aa", "PONG\n"])]);
        f.client().ping().unwrap();
    }

    #[test]
    fn fail_and_unknown_are_errors_but_busy_scan_is_ok() {
        let f = Fake::new(vec![
            ("SELECT_NETWORK", vec!["FAIL\n"]),
            ("SCAN", vec!["FAIL-BUSY\n"]),
            ("SAVE_CONFIG", vec!["OK\n"]),
        ]);
        let mut c = f.client();
        assert!(c.select_network(7).is_err());
        c.scan().unwrap();
        c.save_config().unwrap();
        assert!(c.reconnect().is_err()); // unknown to the fake: UNKNOWN COMMAND
        assert_eq!(c.request("SELECT_NETWORK 1").unwrap(), "FAIL\n");
    }

    #[test]
    fn timeout_when_silent() {
        let f = Fake::new(vec![("PING", vec![])]);
        let mut c = f.client();
        c.set_timeout(Duration::from_millis(150));
        let t = Instant::now();
        let e = c.ping().unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::TimedOut);
        assert!(t.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn unescape_cases() {
        assert_eq!(unescape("a\\tb\\n\\e\\x41\\x"), b"a\tb\n\x1bA\\x");
    }

    #[test]
    fn dhcp_command_substitutes() {
        assert_eq!(dhcp_command("udhcpc -i {iface} -q -n -t 5", "wlan0"), "udhcpc -i wlan0 -q -n -t 5");
        assert_eq!(dhcp_command("a {iface} b {iface}", "x"), "a x b x");
        assert_eq!(dhcp_command("true", "x"), "true");
    }
}
