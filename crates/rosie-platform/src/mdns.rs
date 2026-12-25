//! Printers on the local network, by multicast DNS and DNS service discovery (RFC 6762 and
//! 6763): what AirPrint and IPP Everywhere printers, and nearly every other network
//! printer, announce themselves with.
//!
//! One question goes out on every network the device is on, from a port of its own, so the
//! answers come straight back to it (RFC 6762, 6.7) and nothing has to listen on port 5353.
//! IPv4 only. Everything that comes back is from strangers: names and lengths are checked,
//! and what is kept is bounded.
use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

const GROUP: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(224, 0, 0, 251)), 5353);

const A: u16 = 1;
const PTR: u16 = 12;
const TXT: u16 = 16;
const SRV: u16 = 33;
/// Class IN, with the bit that asks for an answer to the asker only.
const IN_UNICAST: u16 = 0x8001;

/// Most records of one kind that are kept.
const MAX: usize = 256;
/// Most questions in one packet.
const MAX_ASK: usize = 20;
/// When the question is asked again: a packet over Wi-Fi is easily lost.
const ASK_AT: [Duration; 3] = [Duration::ZERO, Duration::from_millis(1000), Duration::from_millis(2500)];
/// Time between questions for what is still missing about a printer.
const FOLLOW_UP: Duration = Duration::from_millis(400);

/// A printer that answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// What it calls itself; unique on the network.
    pub name: String,
    /// Make and model, when it says so.
    pub model: String,
    /// Where it stands, when its owner filled that in.
    pub place: String,
    /// `ipp://`, `socket://` or `lpd://`, with its address in numbers (nothing on the
    /// device has to be able to look up a `.local` name).
    pub uri: String,
    /// It takes pages without a driver made for it.
    pub driverless: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Service {
    Ipp,
    Socket,
    Lpd,
}

const SERVICES: [(Service, &str); 3] = [(Service::Ipp, "_ipp"), (Service::Socket, "_pdl-datastream"), (Service::Lpd, "_printer")];

/// A DNS name by its labels: a printer's own name may have dots in it.
type Name = Vec<String>;

fn key(n: &[String]) -> Name {
    n.iter().map(|l| l.to_lowercase()).collect()
}

fn service_name(label: &str) -> Name {
    vec![label.into(), "_tcp".into(), "local".into()]
}

/// The printer's own name and the service, from `NAME._ipp._tcp.local`.
fn instance(n: &[String]) -> Option<(Service, &str)> {
    let [name, service, tcp, local] = n else { return None };
    let s = SERVICES.iter().find(|s| s.1.eq_ignore_ascii_case(service))?.0;
    (!name.is_empty() && tcp.eq_ignore_ascii_case("_tcp") && local.eq_ignore_ascii_case("local")).then_some((s, name))
}

// ------------------------------------------------------------------ packets

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?]))
}

/// The name at `at`, and where what follows it starts.
fn read_name(b: &[u8], mut at: usize) -> Option<(Name, usize)> {
    let mut name = vec![];
    let mut after = None;
    let mut len = 0;
    loop {
        let n = *b.get(at)? as usize;
        match n {
            0 => return Some((name, after.unwrap_or(at + 1))),
            1..=63 => {
                len += n + 1;
                if len > 255 {
                    return None;
                }
                name.push(String::from_utf8_lossy(b.get(at + 1..at + 1 + n)?).into_owned());
                at += 1 + n;
            }
            0xc0..=0xff => {
                let to = (u16_at(b, at)? & 0x3fff) as usize;
                // Only ever backwards, so it ends.
                if to >= at {
                    return None;
                }
                after.get_or_insert(at + 2);
                at = to;
            }
            _ => return None,
        }
    }
}

fn query(asks: &[(Name, u16)]) -> Vec<u8> {
    let mut b = vec![0, 0, 0, 0, 0, asks.len() as u8, 0, 0, 0, 0, 0, 0];
    for (name, kind) in asks {
        for l in name {
            // Labels come from `read_name`; only a mangled one can have grown over 63.
            let l = &l.as_bytes()[..l.len().min(63)];
            b.push(l.len() as u8);
            b.extend_from_slice(l);
        }
        b.push(0);
        b.extend_from_slice(&kind.to_be_bytes());
        b.extend_from_slice(&IN_UNICAST.to_be_bytes());
    }
    b
}

struct Srv {
    host: Name,
    port: u16,
    /// Who said so.
    from: Option<Ipv4Addr>,
}

/// Everything heard so far.
#[derive(Default)]
struct Heard {
    instances: BTreeMap<Name, Name>,
    srv: BTreeMap<Name, Srv>,
    txt: BTreeMap<Name, BTreeMap<String, String>>,
    addrs: BTreeMap<Name, Vec<Ipv4Addr>>,
}

fn keep<V>(map: &mut BTreeMap<Name, V>, k: Name, v: V) {
    if map.len() < MAX || map.contains_key(&k) {
        map.insert(k, v);
    }
}

/// `key=value` strings; the first of a key counts, keys in lower case.
fn read_txt(mut d: &[u8]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    while let Some((&n, rest)) = d.split_first() {
        let Some(s) = rest.get(..n as usize) else { break };
        d = &rest[n as usize..];
        let s = String::from_utf8_lossy(s);
        let (k, v) = s.split_once('=').unwrap_or((&s, ""));
        if !k.is_empty() {
            out.entry(k.to_lowercase()).or_insert_with(|| v.to_string());
        }
    }
    out
}

impl Heard {
    /// Take in a packet. A broken one counts up to where it breaks.
    fn packet(&mut self, b: &[u8], from: Option<Ipv4Addr>) -> Option<()> {
        // An answer, not somebody else's question.
        if u16_at(b, 2)? & 0x8000 == 0 {
            return None;
        }
        let records = u16_at(b, 6)? as usize + u16_at(b, 8)? as usize + u16_at(b, 10)? as usize;
        let mut at = 12;
        for _ in 0..u16_at(b, 4)? {
            at = read_name(b, at)?.1 + 4;
        }
        for _ in 0..records {
            let (name, a) = read_name(b, at)?;
            let kind = u16_at(b, a)?;
            let gone = b.get(a + 4..a + 8)? == [0; 4];
            let start = a + 10;
            at = start + u16_at(b, a + 8)? as usize;
            let data = b.get(start..at)?;
            if gone {
                continue;
            }
            match kind {
                PTR => {
                    let (to, _) = read_name(b, start)?;
                    if instance(&to).is_some() {
                        keep(&mut self.instances, key(&to), to);
                    }
                }
                SRV => {
                    let (host, _) = read_name(b, start + 6)?;
                    keep(&mut self.srv, key(&name), Srv { host, port: u16_at(b, start + 4)?, from });
                }
                TXT => keep(&mut self.txt, key(&name), read_txt(data)),
                A => {
                    if let Ok(ip) = <[u8; 4]>::try_from(data) {
                        let k = key(&name);
                        let mut all = self.addrs.get(&k).cloned().unwrap_or_default();
                        if !all.contains(&ip.into()) && all.len() < 8 {
                            all.push(ip.into());
                        }
                        keep(&mut self.addrs, k, all);
                    }
                }
                _ => {}
            }
        }
        Some(())
    }

    /// Questions for what a printer named but did not send along.
    fn missing(&self) -> Vec<(Name, u16)> {
        let mut ask: Vec<(Name, u16)> = vec![];
        for (k, name) in &self.instances {
            match self.srv.get(k) {
                None => ask.push((name.clone(), SRV)),
                Some(s) if s.port != 0 && !self.addrs.contains_key(&key(&s.host)) => {
                    if !ask.iter().any(|(n, _)| *n == s.host) {
                        ask.push((s.host.clone(), A));
                    }
                }
                _ => {}
            }
            if !self.txt.contains_key(k) {
                ask.push((name.clone(), TXT));
            }
        }
        ask
    }

    /// The printers of which enough is known to set them up, by name.
    fn printers(&self) -> Vec<Found> {
        // The same printer has the same name in each service it offers (RFC 6763, 4.1.1).
        let mut by_name: BTreeMap<String, BTreeMap<Service, Name>> = BTreeMap::new();
        for (k, full) in &self.instances {
            if let Some((service, name)) = instance(full) {
                by_name.entry(name.to_lowercase()).or_default().insert(service, k.clone());
            }
        }
        by_name.values().filter_map(|services| self.printer(services)).collect()
    }

    fn printer(&self, services: &BTreeMap<Service, Name>) -> Option<Found> {
        let none = BTreeMap::new();
        let mut best: Option<(u8, Found)> = None;
        for (service, k) in services {
            let Some(srv) = self.srv.get(k) else { continue };
            // Port 0: "this service is not here", only the name is taken.
            if srv.port == 0 {
                continue;
            }
            let Some(ip) = self.address(srv) else { continue };
            // What it takes is in the TXT record: wait for that.
            let Some(txt) = self.txt.get(k).or(if *service == Service::Ipp { None } else { Some(&none) }) else { continue };
            let get = |key: &str| txt.get(key).map(|v| tidy(v)).unwrap_or_default();
            let queue = |or: &str| path(txt.get("rp").map(String::as_str).filter(|r| !r.trim_matches('/').is_empty()).unwrap_or(or));
            let driverless = *service == Service::Ipp && speaks_for_itself(txt);
            let uri = match service {
                Service::Ipp if srv.port == 631 => format!("ipp://{ip}/{}", queue("ipp/print")),
                Service::Ipp => format!("ipp://{ip}:{}/{}", srv.port, queue("ipp/print")),
                Service::Socket => format!("socket://{ip}:{}", srv.port),
                Service::Lpd if srv.port == 515 => format!("lpd://{ip}/{}", queue("auto")),
                Service::Lpd => format!("lpd://{ip}:{}/{}", srv.port, queue("auto")),
            };
            // Without a driver when it can; else the plainest way for a driver's pages.
            let rank = match service {
                Service::Ipp if driverless => 3,
                Service::Socket => 2,
                Service::Ipp => 1,
                Service::Lpd => 0,
            };
            if best.as_ref().is_none_or(|(r, _)| rank > *r) {
                let name = self.instances.get(k).and_then(|n| instance(n)).map(|(_, n)| tidy(n)).unwrap_or_default();
                best = Some((rank, Found { name, model: get("ty"), place: get("note"), uri, driverless }));
            }
        }
        best.map(|(_, f)| f)
    }

    /// The address that answered if it is one of the printer's, else its first real one.
    fn address(&self, srv: &Srv) -> Option<Ipv4Addr> {
        let all = self.addrs.get(&key(&srv.host))?;
        let usable = |ip: &&Ipv4Addr| !ip.is_loopback() && !ip.is_unspecified() && !ip.is_multicast() && !ip.is_broadcast();
        srv.from.filter(|f| all.contains(f)).or_else(|| all.iter().filter(usable).min_by_key(|ip| ip.is_link_local()).copied())
    }
}

/// It takes a page format every driverless printer has to know. One that does not say is
/// given the benefit of the doubt: it is asked again when it is set up.
fn speaks_for_itself(txt: &BTreeMap<String, String>) -> bool {
    let urf = txt.get("urf").is_some_and(|u| !u.is_empty() && !u.eq_ignore_ascii_case("none"));
    let Some(pdl) = txt.get("pdl") else { return true };
    urf || pdl.split(',').any(|f| ["image/urf", "image/pwg-raster", "application/pdf"].iter().any(|k| f.trim().eq_ignore_ascii_case(k)))
}

/// Text for a row: no control characters, not endless.
fn tidy(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).take(80).collect();
    s.trim().to_string()
}

/// A queue's path as it can stand in an address.
fn path(rp: &str) -> String {
    let mut out = String::new();
    for b in rp.trim_start_matches('/').bytes() {
        if b.is_ascii_alphanumeric() || b"/._~%?=&@+-:".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

// ------------------------------------------------------------------ asking

/// This device's address on each network that takes multicast.
fn own_addresses() -> io::Result<Vec<Ipv4Addr>> {
    let mut out = vec![];
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `list`, which is walked while it is alive and freed once.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut at = list;
        while let Some(i) = at.as_ref() {
            at = i.ifa_next;
            let flags = i.ifa_flags as libc::c_int;
            let want = libc::IFF_UP | libc::IFF_MULTICAST;
            if flags & want != want || flags & (libc::IFF_LOOPBACK | libc::IFF_POINTOPOINT) != 0 || i.ifa_addr.is_null() {
                continue;
            }
            if (*i.ifa_addr).sa_family as libc::c_int == libc::AF_INET {
                let sin = std::ptr::read_unaligned(i.ifa_addr as *const libc::sockaddr_in);
                out.push(Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr)));
            }
        }
        libc::freeifaddrs(list);
    }
    Ok(out)
}

/// Look for printers for `time`. `on` gets the whole list each time it has changed, and
/// answers whether to go on. An error when there is no network to ask on.
pub fn printers(time: Duration, on: &mut dyn FnMut(Vec<Found>) -> bool) -> io::Result<()> {
    // Linux sends multicast out where the socket's own address is.
    let socks: Vec<UdpSocket> = own_addresses()?.into_iter().filter_map(|ip| UdpSocket::bind((ip, 0)).ok()).collect();
    browse(&socks, GROUP, time, on)
}

fn browse(socks: &[UdpSocket], to: SocketAddr, time: Duration, on: &mut dyn FnMut(Vec<Found>) -> bool) -> io::Result<()> {
    let send = |asks: &[(Name, u16)]| {
        let q = query(asks);
        socks.iter().filter(|s| s.send_to(&q, to).is_ok()).count()
    };
    for s in socks {
        s.set_read_timeout(Some(Duration::from_millis(20)))?;
    }
    let services: Vec<(Name, u16)> = SERVICES.iter().map(|s| (service_name(s.1), PTR)).collect();
    let start = Instant::now();
    let (mut asked, mut sent) = (0, 0);
    let mut follow_up = FOLLOW_UP;
    let mut heard = Heard::default();
    let mut last = vec![];
    let mut buf = [0u8; 9000];
    while start.elapsed() < time {
        if ASK_AT.get(asked).is_some_and(|t| start.elapsed() >= *t) {
            sent += send(&services);
            asked += 1;
            if sent == 0 {
                return Err(io::Error::new(io::ErrorKind::NotConnected, "not connected to a network"));
            }
        }
        if start.elapsed() >= follow_up {
            follow_up = start.elapsed() + FOLLOW_UP;
            for asks in heard.missing().chunks(MAX_ASK) {
                // A few long names at most fill a packet; what is lost is asked again.
                send(asks);
            }
        }
        for s in socks {
            match s.recv_from(&mut buf) {
                Ok((n, from)) => {
                    let from = match from.ip() {
                        IpAddr::V4(ip) => Some(ip),
                        IpAddr::V6(_) => None,
                    };
                    heard.packet(&buf[..n], from);
                }
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
                // The network went away, or a refusal: these come back at once.
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        let now = heard.printers();
        if now != last {
            last.clone_from(&now);
            if !on(now) {
                return Ok(());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "mdns_tests.rs"]
mod tests;
