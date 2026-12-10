//! `Wifi` for eros: an adapter over `wifi.rs` (`WpaCtrl`, `run_dhcp`).
//!
//! The control socket is opened lazily and dropped when it fails, because
//! wpa_supplicant may not be running (radio off) or may restart. The radio is switched
//! with rfkill (`/sys/class/rfkill/*/type` = `wlan`, `soft`), or with the commands
//! `EROS_WIFI_ON_CMD` / `EROS_WIFI_OFF_CMD` (run with `sh -c`; they should also start
//! and stop the supplicant, e.g. `eros-wifi`). With neither, "enabled" is whether the
//! interface is up.
//!
//! Environment: `EROS_WIFI_IFACE` (default `wlan0`), `EROS_RFKILL_DIR`,
//! `EROS_NET_DIR`, `EROS_WPA_CTRL`, `EROS_WPA_LOCAL_DIR`, `EROS_DHCP_CMD` (see `wifi`).
//!
//! Firmware: eros keeps the chip's firmware per device and `eros-wififw` reports its state
//! in `EROS_WIFI_FW_STATE` (default `/run/eros/wifi-firmware`: line 1 `ok`, `missing`,
//! `invalid` or `error`, line 2 a detail). When it is not `ok` there is no `wlan0`, and
//! `open` still returns the adapter so the UI can explain it and offer
//! `EROS_WIFI_FW_IMPORT_CMD` (default `/sbin/eros-wififw import`, when that exists).
//!
//! `connect` selects the network, which makes the supplicant disable the others until
//! the next `RECONNECT`; saved networks stay saved.

use super::wifi::{best_per_ssid, dhcp_command, Network, Security, WpaCtrl};
use crate::{FirmwareState, Wifi, WifiNetwork, WifiState, WifiStatus};
use std::io;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

/// How long a join may take before it counts as failed.
const JOIN_TIMEOUT: Duration = Duration::from_secs(40);

pub struct WifiConfig {
    pub iface: String,
    pub ctrl: PathBuf,
    pub local_dir: PathBuf,
    pub rfkill_dir: PathBuf,
    pub net_dir: PathBuf,
    pub on_cmd: Option<String>,
    pub off_cmd: Option<String>,
    pub dhcp_cmd: String,
    pub reply_timeout: Duration,
    /// The firmware state file (absent on an older eros).
    pub fw_state: PathBuf,
    /// Imports the firmware; its last stdout line is `STATE DETAIL`.
    pub fw_import_cmd: Option<String>,
}

/// Parse the state file: line 1 the state word, line 2 the detail. `None` for an empty
/// file or an unknown word (then Wi-Fi behaves as without the mechanism).
pub fn parse_fw_state(text: &str) -> Option<FirmwareState> {
    let mut lines = text.lines();
    let word = lines.next()?.trim();
    let detail = lines.next().unwrap_or("").trim();
    fw_state_from(word, detail)
}

fn fw_state_from(word: &str, detail: &str) -> Option<FirmwareState> {
    let d = detail.to_string();
    match word {
        "ok" => Some(FirmwareState::Ok(d)),
        "missing" => Some(FirmwareState::Missing(d)),
        "invalid" => Some(FirmwareState::Invalid(d)),
        "error" => Some(FirmwareState::Error(d)),
        _ => None,
    }
}

/// The outcome of an import from its exit status and stdout: the last non-empty line is
/// `STATE DETAIL`. Only a zero exit with `ok` counts as success.
pub fn parse_import_output(success: bool, stdout: &str) -> FirmwareState {
    let last = stdout.lines().rev().map(str::trim).find(|l| !l.is_empty());
    let parsed = last.and_then(|l| {
        let (word, detail) = l.split_once(char::is_whitespace).unwrap_or((l, ""));
        fw_state_from(word, detail.trim())
    });
    match (parsed, success) {
        (Some(s @ FirmwareState::Ok(_)), true) => s,
        (Some(FirmwareState::Ok(d)), false) => {
            FirmwareState::Error(format!("the import failed after reporting ok {d}").trim().into())
        }
        (Some(s), _) => s,
        (None, true) => FirmwareState::Error("the import gave no result".into()),
        (None, false) => FirmwareState::Error("the import failed".into()),
    }
}

impl WifiConfig {
    pub fn from_env() -> Self {
        use super::{env_or, env_path};
        let cmd = |n: &str| Some(env_or(n, "")).filter(|s| !s.trim().is_empty());
        // The eros system has no rfkill; its `eros-wifi` starts the supplicant.
        let tool = |a: &str| {
            std::path::Path::new("/usr/sbin/eros-wifi")
                .exists()
                .then(|| format!("/usr/sbin/eros-wifi {a}"))
        };
        WifiConfig {
            iface: env_or("EROS_WIFI_IFACE", "wlan0"),
            ctrl: env_path("EROS_WPA_CTRL", "/run/wpa_supplicant/wlan0"),
            local_dir: env_path("EROS_WPA_LOCAL_DIR", "/tmp"),
            rfkill_dir: env_path("EROS_RFKILL_DIR", "/sys/class/rfkill"),
            net_dir: env_path("EROS_NET_DIR", "/sys/class/net"),
            on_cmd: cmd("EROS_WIFI_ON_CMD").or_else(|| tool("on")),
            off_cmd: cmd("EROS_WIFI_OFF_CMD").or_else(|| tool("down")),
            dhcp_cmd: env_or("EROS_DHCP_CMD", ""),
            reply_timeout: Duration::from_secs(4),
            fw_state: env_path("EROS_WIFI_FW_STATE", "/run/eros/wifi-firmware"),
            fw_import_cmd: cmd("EROS_WIFI_FW_IMPORT_CMD").or_else(|| {
                std::path::Path::new("/sbin/eros-wififw")
                    .exists()
                    .then(|| "/sbin/eros-wififw import".to_string())
            }),
        }
    }
}

struct Pending {
    ssid: String,
    since: Instant,
    /// The entry was created by this connect; remove it if the join fails.
    new_id: Option<u32>,
}

pub struct ErosWifi {
    cfg: WifiConfig,
    ctrl: Option<WpaCtrl>,
    pending: Option<Pending>,
    failed: Option<String>,
    dhcp: Option<Child>,
    /// BSSID the DHCP client was started for.
    dhcp_for: Option<String>,
    dhcp_failed: bool,
    /// The on/off command is running (it never blocks the caller): target state and process.
    switching: Option<(bool, Child)>,
    /// The firmware import is running (stdout piped).
    importing: Option<Child>,
    /// Its finished result, until `poll_import` hands it out.
    imported: Option<FirmwareState>,
}

/// dBm to 0..=100: -50 and better is 100, -100 and worse is 0.
pub fn signal_percent(dbm: i32) -> u8 {
    (2 * (dbm + 100)).clamp(0, 100) as u8
}

fn conn_lost(e: &io::Error) -> bool {
    use io::ErrorKind::*;
    matches!(
        e.kind(),
        NotFound | ConnectionRefused | NotConnected | TimedOut | ConnectionReset | BrokenPipe
    )
}

impl ErosWifi {
    /// `Some` when the interface exists, or when the system says the firmware is
    /// unusable (then there is no interface, and the page explains why).
    pub fn open() -> Option<ErosWifi> {
        let cfg = WifiConfig::from_env();
        let fw_bad = read_fw_state(&cfg.fw_state).is_some_and(|s| !s.is_ok());
        (cfg.net_dir.join(&cfg.iface).exists() || fw_bad).then(|| ErosWifi::new(cfg))
    }

    pub fn new(cfg: WifiConfig) -> ErosWifi {
        ErosWifi {
            cfg,
            ctrl: None,
            pending: None,
            failed: None,
            dhcp: None,
            dhcp_for: None,
            dhcp_failed: false,
            switching: None,
            importing: None,
            imported: None,
        }
    }

    fn fw_problem(&self) -> Option<FirmwareState> {
        read_fw_state(&self.cfg.fw_state).filter(|s| !s.is_ok())
    }

    /// Reap the finished on/off command. A failure lands in `failed`; a finished
    /// switch-on starts the first scan (the supplicant is only now listening).
    fn reap_switch(&mut self) {
        let Some((on, child)) = self.switching.as_mut() else { return };
        let on = *on;
        let Ok(Some(status)) = child.try_wait() else { return };
        let (_, mut child) = self.switching.take().unwrap();
        if status.success() {
            if on {
                let _ = self.with_ctrl(|c| c.scan());
            }
            return;
        }
        let mut err = String::new();
        if let Some(mut e) = child.stderr.take() {
            use std::io::Read;
            let _ = e.read_to_string(&mut err);
        }
        let err = err.trim();
        let start = err.char_indices().rev().nth(199).map_or(0, |(i, _)| i);
        self.failed = Some(format!("Wi-Fi switch failed: {status}: {}", &err[start..]));
    }

    /// Start `cmd` without waiting for it.
    fn spawn_switch(&mut self, on: bool, cmd: &str) -> io::Result<()> {
        use std::process::Stdio;
        if let Some((_, mut old)) = self.switching.take() {
            let _ = old.kill();
            let _ = old.wait();
        }
        let child = Command::new("sh")
            .arg("-c")
            .arg(cmd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        self.switching = Some((on, child));
        Ok(())
    }

    fn with_ctrl<T>(&mut self, f: impl FnOnce(&mut WpaCtrl) -> io::Result<T>) -> io::Result<T> {
        if self.ctrl.is_none() {
            let mut c = WpaCtrl::open(&self.cfg.ctrl, &self.cfg.local_dir)?;
            c.set_timeout(self.cfg.reply_timeout);
            self.ctrl = Some(c);
        }
        let r = f(self.ctrl.as_mut().unwrap());
        if let Err(e) = &r {
            if conn_lost(e) {
                self.ctrl = None;
            }
        }
        r
    }

    fn rfkill_soft(&self) -> Option<PathBuf> {
        for e in std::fs::read_dir(&self.cfg.rfkill_dir).ok()?.flatten() {
            let p = e.path();
            let ty = std::fs::read_to_string(p.join("type")).unwrap_or_default();
            if ty.trim() == "wlan" {
                return Some(p.join("soft"));
            }
        }
        None
    }

    fn iface_up(&self) -> bool {
        let f = std::fs::read_to_string(self.cfg.net_dir.join(&self.cfg.iface).join("flags"))
            .unwrap_or_default();
        u32::from_str_radix(f.trim().trim_start_matches("0x"), 16)
            .map(|v| v & 1 != 0)
            .unwrap_or(false)
    }

    fn stop_dhcp(&mut self) {
        if let Some(mut c) = self.dhcp.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        self.dhcp_for = None;
        self.dhcp_failed = false;
    }

    fn mac(&self) -> Option<String> {
        std::fs::read_to_string(self.cfg.net_dir.join(&self.cfg.iface).join("address"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    fn networks(&mut self) -> io::Result<Vec<Network>> {
        self.with_ctrl(|c| c.list_networks())
    }

    fn fail(&mut self, msg: &str) {
        if let Some(p) = self.pending.take() {
            if let Some(id) = p.new_id {
                let _ = self.with_ctrl(|c| c.remove_network(id));
            }
            // Leave the supplicant idle instead of retrying a bad password for ever.
            let _ = self.with_ctrl(|c| c.disconnect());
        }
        self.failed = Some(msg.to_string());
    }
}

fn read_fw_state(path: &std::path::Path) -> Option<FirmwareState> {
    parse_fw_state(&std::fs::read_to_string(path).ok()?)
}

impl Wifi for ErosWifi {
    fn firmware(&self) -> Option<FirmwareState> {
        read_fw_state(&self.cfg.fw_state)
    }

    fn can_import_firmware(&self) -> bool {
        self.cfg.fw_import_cmd.is_some()
    }

    fn import_firmware(&mut self) -> io::Result<()> {
        use std::process::Stdio;
        let Some(cmd) = self.cfg.fw_import_cmd.clone() else {
            return Err(io::Error::from(io::ErrorKind::Unsupported));
        };
        if self.importing.is_some() {
            return Ok(());
        }
        self.imported = None;
        let child = Command::new("sh")
            .arg("-c")
            .arg(cmd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        self.importing = Some(child);
        Ok(())
    }

    fn poll_import(&mut self) -> Option<FirmwareState> {
        if let Some(child) = self.importing.as_mut() {
            if let Ok(Some(status)) = child.try_wait() {
                let mut child = self.importing.take().unwrap();
                let mut out = String::new();
                if let Some(mut o) = child.stdout.take() {
                    use std::io::Read;
                    let _ = o.read_to_string(&mut out);
                }
                self.imported = Some(parse_import_output(status.success(), &out));
            }
        }
        self.imported.take()
    }

    fn enabled(&self) -> bool {
        if let Some((on, _)) = &self.switching {
            return *on;
        }
        match self.rfkill_soft() {
            Some(soft) => std::fs::read_to_string(soft)
                .map(|s| s.trim() == "0")
                .unwrap_or(false),
            None => self.iface_up(),
        }
    }

    fn set_enabled(&mut self, on: bool) -> io::Result<()> {
        // No firmware, no interface: starting the radio would only fail (and be retried).
        if on {
            if self.fw_problem().is_some() {
                return Err(io::Error::other("The Wi-Fi firmware is missing or unusable"));
            }
        }
        self.ctrl = None;
        if !on {
            self.stop_dhcp();
            self.pending = None;
            self.failed = None;
        }
        let cmd = if on {
            &self.cfg.on_cmd
        } else {
            &self.cfg.off_cmd
        };
        if let Some(c) = cmd.clone() {
            // Returns at once; `status` reports the progress and any failure.
            return self.spawn_switch(on, &c);
        }
        if let Some((_, mut old)) = self.switching.take() {
            let _ = old.kill();
            let _ = old.wait();
        }
        match self.rfkill_soft() {
            Some(soft) => std::fs::write(soft, if on { "0" } else { "1" }),
            None => Err(io::Error::from(io::ErrorKind::Unsupported)),
        }
    }

    fn scan(&mut self) -> io::Result<()> {
        if self.fw_problem().is_some() {
            return Ok(());
        }
        self.reap_switch();
        if self.switching.as_ref().is_some_and(|s| s.0) {
            return Ok(()); // the first scan starts when the switch-on finishes
        }
        self.with_ctrl(|c| c.scan())
    }

    fn results(&mut self) -> io::Result<Vec<WifiNetwork>> {
        self.reap_switch();
        if self.switching.is_some() || !self.enabled() {
            return Ok(Vec::new());
        }
        let found = self.with_ctrl(|c| c.scan_results())?;
        let saved = self.saved()?;
        Ok(best_per_ssid(found)
            .into_iter()
            .map(|r| WifiNetwork {
                secured: r.secured(),
                signal: signal_percent(r.signal),
                saved: saved.contains(&r.ssid),
                ssid: r.ssid,
            })
            .collect())
    }

    fn status(&mut self) -> io::Result<WifiStatus> {
        let mac = self.mac();
        if self.fw_problem().is_some() {
            return Ok(WifiStatus { state: WifiState::Off, ssid: None, ip: None, mac, signal: None });
        }
        let mut out = WifiStatus {
            state: WifiState::Off,
            ssid: None,
            ip: None,
            mac,
            signal: None,
        };
        self.reap_switch();
        if let Some((on, _)) = &self.switching {
            out.state = if *on { WifiState::Connecting } else { WifiState::Off };
            return Ok(out);
        }
        if !self.enabled() {
            return Ok(out);
        }
        let st = match self.with_ctrl(|c| c.status()) {
            Ok(s) => s,
            Err(e) if conn_lost(&e) => {
                out.state = WifiState::Disconnected;
                return Ok(out);
            }
            Err(e) => return Err(e),
        };
        out.ssid = st.ssid.clone();
        out.ip = st.ip_address.clone();
        let completed = st.wpa_state == "COMPLETED";
        if !completed {
            self.stop_dhcp();
        }
        out.state = match st.wpa_state.as_str() {
            "COMPLETED" => {
                if st.ip_address.is_some() {
                    self.stop_dhcp(); // reap a finished client (no zombie)
                    self.pending = None;
                    self.failed = None;
                    WifiState::Connected
                } else {
                    let bssid = st.bssid.clone().unwrap_or_default();
                    // eros-wifi owns DHCP: only an explicitly configured command runs one.
                    if self.cfg.dhcp_cmd.trim().is_empty() {
                    } else if self.dhcp_for.as_deref() != Some(&bssid) {
                        self.stop_dhcp();
                        let cmd = dhcp_command(&self.cfg.dhcp_cmd, &self.cfg.iface);
                        self.dhcp = Command::new("sh").arg("-c").arg(cmd).spawn().ok();
                        self.dhcp_for = Some(bssid);
                    } else if let Some(c) = self.dhcp.as_mut() {
                        if let Ok(Some(s)) = c.try_wait() {
                            self.dhcp = None;
                            self.dhcp_failed = !s.success();
                        }
                    }
                    if self.dhcp_failed {
                        self.fail("No address from the router");
                        WifiState::Failed("No address from the router".into())
                    } else {
                        WifiState::GettingAddress
                    }
                }
            }
            "AUTHENTICATING" | "ASSOCIATING" | "ASSOCIATED" | "4WAY_HANDSHAKE"
            | "GROUP_HANDSHAKE" => WifiState::Connecting,
            "SCANNING" if self.pending.is_some() => WifiState::Connecting,
            "SCANNING" => WifiState::Scanning,
            _ => {
                if self.pending.is_some() {
                    // A join in progress ends in failure when the supplicant gives up on
                    // the network (wrong key) or nothing answers in time.
                    let ssid = self.pending.as_ref().map(|p| p.ssid.clone()).unwrap();
                    let bad = self
                        .networks()
                        .map(|n| {
                            n.iter().any(|n| {
                                n.ssid == ssid
                                    && (n.flags.contains("TEMP-DISABLED")
                                        || n.flags.contains("DISABLED"))
                            })
                        })
                        .unwrap_or(false);
                    if bad {
                        self.fail("Wrong password");
                    } else if self
                        .pending
                        .as_ref()
                        .is_some_and(|p| p.since.elapsed() > JOIN_TIMEOUT)
                    {
                        self.fail("No answer");
                    }
                }
                match &self.failed {
                    Some(m) => WifiState::Failed(m.clone()),
                    None if self.pending.is_some() => WifiState::Connecting,
                    None => WifiState::Disconnected,
                }
            }
        };
        if out.state == WifiState::Connected {
            out.signal = self
                .with_ctrl(|c| c.request("SIGNAL_POLL"))
                .ok()
                .and_then(|r| {
                    r.lines().find_map(|l| {
                        l.strip_prefix("RSSI=")
                            .and_then(|v| v.trim().parse::<i32>().ok())
                    })
                })
                .map(signal_percent);
        }
        if matches!(out.state, WifiState::Failed(_)) {
            out.ssid = None;
        }
        Ok(out)
    }

    fn saved(&mut self) -> io::Result<Vec<String>> {
        Ok(self.networks()?.into_iter().map(|n| n.ssid).collect())
    }

    fn connect(&mut self, ssid: &str, psk: Option<&str>) -> io::Result<()> {
        self.failed = None;
        self.stop_dhcp();
        let ssid = ssid.to_string();
        let psk = psk.map(str::to_string);
        let (id, new_id) = self.with_ctrl(|c| {
            let existing = c.list_networks()?.into_iter().find(|n| n.ssid == ssid);
            let (id, new) = match (existing, &psk) {
                (Some(n), None) => (n.id, None),
                (old, p) => {
                    let sec = match p {
                        Some(p) => Security::Psk(p.clone()),
                        None => Security::Open,
                    };
                    // Validates the passphrase before touching the old entry.
                    let id = c.add_network(&ssid, sec)?;
                    if let Some(o) = old {
                        c.remove_network(o.id)?;
                    }
                    (id, Some(id))
                }
            };
            c.select_network(id)?;
            c.enable_network(id)?;
            c.save_config()?;
            Ok((id, new))
        })?;
        let _ = id;
        self.pending = Some(Pending {
            ssid,
            since: Instant::now(),
            new_id,
        });
        Ok(())
    }

    fn forget(&mut self, ssid: &str) -> io::Result<()> {
        if self.pending.as_ref().is_some_and(|p| p.ssid == ssid) {
            self.pending = None;
            self.failed = None;
        }
        self.with_ctrl(|c| {
            for n in c.list_networks()?.into_iter().filter(|n| n.ssid == ssid) {
                c.remove_network(n.id)?;
            }
            c.save_config()
        })
    }

    fn disconnect(&mut self) -> io::Result<()> {
        self.pending = None;
        self.failed = None;
        self.stop_dhcp();
        self.with_ctrl(|c| c.disconnect())
    }
}

impl Drop for ErosWifi {
    fn drop(&mut self) {

        self.stop_dhcp();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixDatagram;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};

    static N: AtomicU32 = AtomicU32::new(0);

    /// A scripted supplicant: `handler(cmd)` returns the reply to each command.
    struct Fake {
        dir: PathBuf,
        log: Arc<Mutex<Vec<String>>>,
        stop: Arc<AtomicBool>,
        th: Option<std::thread::JoinHandle<()>>,
    }

    impl Fake {
        fn new(mut handler: impl FnMut(&str) -> String + Send + 'static) -> Fake {
            let n = N.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("rosie-wad-{}-{}", std::process::id(), n));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("net/wlan0")).unwrap();
            std::fs::create_dir_all(dir.join("rfkill/rfkill0")).unwrap();
            std::fs::write(dir.join("rfkill/rfkill0/type"), "wlan\n").unwrap();
            std::fs::write(dir.join("rfkill/rfkill0/soft"), "0\n").unwrap();
            std::fs::write(dir.join("net/wlan0/address"), "02:00:00:00:00:01\n").unwrap();
            let sock = UnixDatagram::bind(dir.join("ctrl")).unwrap();
            sock.set_read_timeout(Some(Duration::from_millis(20)))
                .unwrap();
            let log = Arc::new(Mutex::new(Vec::new()));
            let stop = Arc::new(AtomicBool::new(false));
            let (l2, s2) = (log.clone(), stop.clone());
            let th = std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while !s2.load(Ordering::Relaxed) {
                    let Ok((n, from)) = sock.recv_from(&mut buf) else {
                        continue;
                    };
                    let cmd = String::from_utf8_lossy(&buf[..n]).into_owned();
                    l2.lock().unwrap().push(cmd.clone());
                    let r = handler(&cmd);
                    if let Some(p) = from.as_pathname() {
                        let _ = sock.send_to(r.as_bytes(), p);
                    }
                }
            });
            Fake {
                dir,
                log,
                stop,
                th: Some(th),
            }
        }

        fn wifi(&self) -> ErosWifi {
            ErosWifi::new(WifiConfig {
                iface: "wlan0".into(),
                ctrl: self.dir.join("ctrl"),
                local_dir: self.dir.clone(),
                rfkill_dir: self.dir.join("rfkill"),
                net_dir: self.dir.join("net"),
                on_cmd: None,
                off_cmd: None,
                dhcp_cmd: format!("touch {}/dhcp-{{iface}}", self.dir.display()),
                reply_timeout: Duration::from_secs(2),
                fw_state: self.dir.join("wifi-firmware"),
                fw_import_cmd: None,
            })
        }

        fn cmds(&self) -> Vec<String> {
            self.log.lock().unwrap().clone()
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(t) = self.th.take() {
                let _ = t.join();
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    const SCAN: &str = "bssid / frequency / signal level / flags / ssid\n\
        aa:aa:aa:aa:aa:01\t2412\t-60\t[WPA2-PSK-CCMP][ESS]\tHearth\n\
        aa:aa:aa:aa:aa:02\t2437\t-80\t[WPA2-PSK-CCMP][ESS]\tHearth\n\
        aa:aa:aa:aa:aa:03\t2462\t-45\t[ESS]\tLibrary Guest\n\
        aa:aa:aa:aa:aa:04\t2462\t-70\t[WPA2-PSK-CCMP][ESS]\tCorner Cafe\n\
        aa:aa:aa:aa:aa:05\t2462\t-70\t[ESS]\t\n";

    #[test]
    fn signal_mapping() {
        assert_eq!(
            [
                signal_percent(-30),
                signal_percent(-60),
                signal_percent(-75),
                signal_percent(-120)
            ],
            [100, 80, 50, 0]
        );
    }

    #[test]
    fn results_are_best_per_ssid_with_saved() {
        let f = Fake::new(|c| match c {
            "SCAN_RESULTS" => SCAN.to_string(),
            "LIST_NETWORKS" => {
                "network id / ssid / bssid / flags\n0\tHearth\tany\t[CURRENT]\n".into()
            }
            _ => "FAIL\n".into(),
        });
        let mut w = f.wifi();
        let r = w.results().unwrap();
        let v: Vec<_> = r
            .iter()
            .map(|n| (n.ssid.as_str(), n.signal, n.secured, n.saved))
            .collect();
        assert_eq!(
            v,
            [
                ("Library Guest", 100, false, false),
                ("Hearth", 80, true, true),
                ("Corner Cafe", 60, true, false)
            ]
        );
        w.scan().unwrap_err(); // the fake answers FAIL
    }

    #[test]
    fn no_supplicant_means_disconnected_and_lazy_open() {
        let f = Fake::new(|_| "FAIL\n".into());
        let mut w = f.wifi();
        std::fs::remove_file(f.dir.join("ctrl")).unwrap();
        assert!(w.enabled());
        assert_eq!(w.status().unwrap().state, WifiState::Disconnected);
        assert!(w.scan().is_err());
    }

    #[test]
    fn enable_and_disable_through_rfkill() {
        let f = Fake::new(|_| "FAIL\n".into());
        let mut w = f.wifi();
        assert!(w.enabled());
        w.set_enabled(false).unwrap();
        assert_eq!(
            std::fs::read_to_string(f.dir.join("rfkill/rfkill0/soft")).unwrap(),
            "1"
        );
        assert!(!w.enabled());
        assert_eq!(w.status().unwrap().state, WifiState::Off);
        assert!(w.results().unwrap().is_empty());
        w.set_enabled(true).unwrap();
        assert!(w.enabled());
    }

    #[test]
    fn enable_through_commands_and_interface_flags() {
        let f = Fake::new(|_| "FAIL\n".into());
        std::fs::remove_dir_all(f.dir.join("rfkill")).unwrap();
        std::fs::write(f.dir.join("net/wlan0/flags"), "0x1003\n").unwrap();
        let mut w = f.wifi();
        assert!(w.enabled());
        std::fs::write(f.dir.join("net/wlan0/flags"), "0x1002\n").unwrap();
        assert!(!w.enabled());
        assert_eq!(
            w.set_enabled(true).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        w.cfg.on_cmd = Some(format!("touch {}/on", f.dir.display()));
        let t = Instant::now();
        w.set_enabled(true).unwrap();
        assert!(t.elapsed() < Duration::from_millis(500));
        for _ in 0..100 {
            let _ = w.status();
            if f.dir.join("on").exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(f.dir.join("on").exists());
    }

    #[test]
    fn switching_does_not_block_and_reports_target_state() {
        let f = Fake::new(|_| "FAIL\n".into());
        let mut w = f.wifi();
        w.cfg.off_cmd = Some("sleep 1".into());
        let t = Instant::now();
        w.set_enabled(false).unwrap();
        assert!(t.elapsed() < Duration::from_millis(500));
        assert!(!w.enabled());
        assert_eq!(w.status().unwrap().state, WifiState::Off);
        w.cfg.on_cmd = Some("echo boom >&2; exit 3".into());
        w.set_enabled(true).unwrap();
        assert!(w.enabled());
        w.scan().unwrap(); // deferred while switching on
        assert!(w.results().unwrap().is_empty());
        for _ in 0..100 {
            if w.switching.is_none() {
                break;
            }
            let _ = w.status();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(w.switching.is_none());
        assert!(w.failed.as_deref().unwrap().contains("boom"));
    }

    #[test]
    fn firmware_state_file_parsing() {
        use FirmwareState::*;
        let p = parse_fw_state;
        assert_eq!(p("ok\nfrom the eMMC\n"), Some(Ok("from the eMMC".into())));
        assert_eq!(p("ok"), Some(Ok(String::new())));
        assert_eq!(p("missing\n"), Some(Missing(String::new())));
        assert_eq!(
            p("invalid\nfw_B100.bin: CRC mismatch\n"),
            Some(Invalid("fw_B100.bin: CRC mismatch".into()))
        );
        assert_eq!(p("error\n driver did not start \n"), Some(Error("driver did not start".into())));
        assert_eq!(p(""), None);
        assert_eq!(p("\n\n"), None);
        assert_eq!(p("banana\nok\n"), None);
        assert_eq!(p("\0\u{1}garbage"), None);
    }

    #[test]
    fn import_output_last_line_decides() {
        use FirmwareState::*;
        let p = parse_import_output;
        assert_eq!(p(true, "checking\nok from /mnt/sd/b288wifi\n"), Ok("from /mnt/sd/b288wifi".into()));
        assert_eq!(p(false, "missing\n"), Missing(String::new()));
        assert_eq!(p(false, "x\ninvalid fw_B100.bin: CRC mismatch\n\n"), Invalid("fw_B100.bin: CRC mismatch".into()));
        assert_eq!(p(false, "error driver did not start"), Error("driver did not start".into()));
        assert!(matches!(p(true, ""), Error(_)));
        assert!(matches!(p(false, "  \n"), Error(_)));
        assert!(matches!(p(true, "unknown thing\n"), Error(_)));
        // Non-zero exit never counts as ok.
        assert!(matches!(p(false, "ok fine\n"), Error(_)));
    }

    #[test]
    fn open_needs_the_interface_or_a_bad_firmware_state() {
        let f = Fake::new(|_| "FAIL\n".into());
        let w = f.wifi();
        assert_eq!(w.firmware(), None);
        assert!(!w.can_import_firmware());
        std::fs::write(f.dir.join("wifi-firmware"), "ok\n").unwrap();
        assert_eq!(w.firmware(), Some(FirmwareState::Ok(String::new())));
        assert!(w.fw_problem().is_none());
        std::fs::write(f.dir.join("wifi-firmware"), "missing\n").unwrap();
        assert!(w.fw_problem().is_some());
    }

    #[test]
    fn switch_on_without_firmware_fails_at_once_and_spawns_nothing() {
        let f = Fake::new(|_| "FAIL\n".into());
        let mut w = f.wifi();
        w.cfg.on_cmd = Some(format!("touch {}/on-ran", f.dir.display()));
        std::fs::write(f.dir.join("wifi-firmware"), "missing\n").unwrap();
        assert!(w.set_enabled(true).is_err());
        assert!(w.switching.is_none());
        w.scan().unwrap();
        assert_eq!(w.status().unwrap().state, WifiState::Off);
        std::thread::sleep(Duration::from_millis(100));
        assert!(!f.dir.join("on-ran").exists());
        assert!(f.cmds().is_empty());
    }

    fn import_with(f: &Fake, cmd: &str) -> (Option<FirmwareState>, ErosWifi) {
        let mut w = f.wifi();
        w.cfg.fw_import_cmd = Some(cmd.into());
        assert!(w.can_import_firmware());
        let t = Instant::now();
        w.import_firmware().unwrap();
        assert!(t.elapsed() < Duration::from_millis(500));
        for _ in 0..200 {
            if let Some(r) = w.poll_import() {
                return (Some(r), w);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        (None, w)
    }

    #[test]
    fn import_runs_in_the_background_and_reports_the_last_line() {
        let f = Fake::new(|_| "FAIL\n".into());
        let (r, mut w) = import_with(&f, "echo found it; sleep 0.2; echo ok from /mnt/sd/b288wifi");
        assert_eq!(r, Some(FirmwareState::Ok("from /mnt/sd/b288wifi".into())));
        assert_eq!(w.poll_import(), None); // handed out once
        let (r, _) = import_with(&f, "echo missing; exit 1");
        assert_eq!(r, Some(FirmwareState::Missing(String::new())));
        let (r, _) = import_with(&f, "echo 'invalid fw_B100.bin: CRC mismatch'; exit 1");
        assert_eq!(r, Some(FirmwareState::Invalid("fw_B100.bin: CRC mismatch".into())));
        let (r, _) = import_with(&f, "echo error driver did not start; exit 1");
        assert_eq!(r, Some(FirmwareState::Error("driver did not start".into())));
        let (r, _) = import_with(&f, "true");
        assert!(matches!(r, Some(FirmwareState::Error(_))));
        let (r, _) = import_with(&f, "exit 4");
        assert!(matches!(r, Some(FirmwareState::Error(_))));
    }

    #[test]
    fn connect_new_network_then_status_walks_to_connected() {
        let state = Arc::new(Mutex::new("ASSOCIATING".to_string()));
        let s2 = state.clone();
        let f = Fake::new(move |c| match c.split(' ').next().unwrap() {
            "LIST_NETWORKS" => "network id / ssid / bssid / flags\n".into(),
            "ADD_NETWORK" => "3\n".into(),
            "SET_NETWORK" | "SELECT_NETWORK" | "ENABLE_NETWORK" | "SAVE_CONFIG" => "OK\n".into(),
            "STATUS" => {
                let st = s2.lock().unwrap().clone();
                if st == "IP" {
                    "wpa_state=COMPLETED\nssid=Hearth\nbssid=aa:aa:aa:aa:aa:01\nip_address=192.168.1.9\n".into()
                } else if st == "NOIP" {
                    "wpa_state=COMPLETED\nssid=Hearth\nbssid=aa:aa:aa:aa:aa:01\n".into()
                } else {
                    format!("wpa_state={st}\n")
                }
            }
            "SIGNAL_POLL" => "RSSI=-60\nLINKSPEED=54\n".into(),
            _ => "FAIL\n".into(),
        });
        let mut w = f.wifi();
        w.connect("Hearth", Some("password1")).unwrap();
        let cmds = f.cmds();
        assert!(cmds.contains(&"SET_NETWORK 3 ssid 486561727468".to_string()));
        assert!(cmds.contains(&"SET_NETWORK 3 psk \"password1\"".to_string()));
        assert!(cmds.contains(&"SELECT_NETWORK 3".to_string()));
        assert!(cmds.contains(&"SAVE_CONFIG".to_string()));
        assert_eq!(w.status().unwrap().state, WifiState::Connecting);
        *state.lock().unwrap() = "NOIP".into();
        assert_eq!(w.status().unwrap().state, WifiState::GettingAddress);
        for _ in 0..100 {
            if f.dir.join("dhcp-wlan0").exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(f.dir.join("dhcp-wlan0").exists(), "DHCP was started");
        *state.lock().unwrap() = "IP".into();
        let s = w.status().unwrap();
        assert_eq!(s.state, WifiState::Connected);
        assert_eq!(
            (s.ssid.as_deref(), s.ip.as_deref(), s.signal),
            (Some("Hearth"), Some("192.168.1.9"), Some(80))
        );
        assert_eq!(s.mac.as_deref(), Some("02:00:00:00:00:01"));
    }

    #[test]
    fn completed_without_ip_spawns_no_dhcp_when_none_configured() {
        let f = Fake::new(|c| match c.split(' ').next().unwrap() {
            "STATUS" => "wpa_state=COMPLETED\nssid=Hearth\nbssid=aa:aa:aa:aa:aa:01\n".into(),
            _ => "FAIL\n".into(),
        });
        let mut w = f.wifi();
        w.cfg.dhcp_cmd = String::new();
        assert_eq!(w.status().unwrap().state, WifiState::GettingAddress);
        std::thread::sleep(Duration::from_millis(100));
        assert!(!f.dir.join("dhcp-wlan0").exists());
        assert!(w.dhcp.is_none());
    }

    #[test]
    fn connect_saved_network_only_selects() {
        let f = Fake::new(|c| match c.split(' ').next().unwrap() {
            "LIST_NETWORKS" => "network id / ssid / bssid / flags\n7\tHome\tany\t\n".into(),
            "SELECT_NETWORK" | "ENABLE_NETWORK" | "SAVE_CONFIG" => "OK\n".into(),
            _ => "FAIL\n".into(),
        });
        let mut w = f.wifi();
        w.connect("Home", None).unwrap();
        assert!(f.cmds().contains(&"SELECT_NETWORK 7".to_string()));
        assert!(!f.cmds().iter().any(|c| c.starts_with("ADD_NETWORK")));
    }

    #[test]
    fn wrong_password_fails_and_removes_the_new_entry() {
        let list = Arc::new(Mutex::new(
            "network id / ssid / bssid / flags\n".to_string(),
        ));
        let l2 = list.clone();
        let f = Fake::new(move |c| match c.split(' ').next().unwrap() {
            "LIST_NETWORKS" => l2.lock().unwrap().clone(),
            "ADD_NETWORK" => "1\n".into(),
            "SET_NETWORK" | "SELECT_NETWORK" | "ENABLE_NETWORK" | "SAVE_CONFIG"
            | "REMOVE_NETWORK" | "DISCONNECT" => "OK\n".into(),
            "STATUS" => "wpa_state=DISCONNECTED\n".into(),
            _ => "FAIL\n".into(),
        });
        let mut w = f.wifi();
        w.connect("Hearth", Some("wrongwrong")).unwrap();
        assert_eq!(w.status().unwrap().state, WifiState::Connecting);
        *list.lock().unwrap() =
            "network id / ssid / bssid / flags\n1\tHearth\tany\t[TEMP-DISABLED]\n".into();
        assert_eq!(
            w.status().unwrap().state,
            WifiState::Failed("Wrong password".into())
        );
        assert!(f.cmds().contains(&"REMOVE_NETWORK 1".to_string()));
        // The failure stays until the next action.
        assert_eq!(
            w.status().unwrap().state,
            WifiState::Failed("Wrong password".into())
        );
        w.disconnect().unwrap();
        assert_eq!(w.status().unwrap().state, WifiState::Disconnected);
    }

    #[test]
    fn forget_removes_every_entry_with_the_ssid() {
        let f = Fake::new(|c| match c.split(' ').next().unwrap() {
            "LIST_NETWORKS" => {
                "network id / ssid / bssid / flags\n0\tA\tany\t\n1\tB\tany\t\n2\tA\tany\t\n".into()
            }
            "REMOVE_NETWORK" | "SAVE_CONFIG" => "OK\n".into(),
            _ => "FAIL\n".into(),
        });
        let mut w = f.wifi();
        assert_eq!(w.saved().unwrap(), ["A", "B", "A"]);
        w.forget("A").unwrap();
        let c = f.cmds();
        assert!(
            c.contains(&"REMOVE_NETWORK 0".to_string())
                && c.contains(&"REMOVE_NETWORK 2".to_string())
        );
        assert!(!c.contains(&"REMOVE_NETWORK 1".to_string()));
        assert_eq!(c.last().unwrap(), "SAVE_CONFIG");
    }
}
