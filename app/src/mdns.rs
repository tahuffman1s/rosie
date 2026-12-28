//! Printers that announce themselves on the network: DNS-SD over multicast DNS (RFC 6762,
//! RFC 6763; "Bonjour", what AirPrint and IPP Everywhere printers are found by).
//!
//! One question from a port of our own ("one-shot", RFC 6762 section 5.1), which is answered
//! straight to that port: nothing has to be joined or kept running. What a first answer
//! leaves out (many printers send only their name) is asked for in the next round.
//!
//! Whatever comes in is from strangers: nothing here trusts a length, a pointer or a text.
use std::collections::{HashMap, HashSet};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

/// Where every responder on the link listens.
pub const GROUP: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(224, 0, 0, 251)), 5353);

/// When the questions are sent, from the start; Wi-Fi loses multicast easily.
const ROUNDS: [Duration; 4] = [Duration::ZERO, Duration::from_millis(700), Duration::from_millis(1800), Duration::from_millis(3200)];
/// How long answers are waited for in all.
pub const SEARCH: Duration = Duration::from_millis(4500);

const A: u16 = 1;
const PTR: u16 = 12;
const TXT: u16 = 16;
const SRV: u16 = 33;

/// More services than this are not kept.
const MOST: usize = 64;

/// A printer that answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// What it calls itself.
    pub name: String,
    /// Where it stands, if its owner has said so.
    pub place: String,
    pub host: Ipv4Addr,
    /// `ipp://...` or `socket://...`.
    pub addr: String,
    /// It says itself what it takes; otherwise it needs a driver.
    pub driverless: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Ipp,
    Socket,
}

const SERVICES: [(Kind, &[u8]); 2] = [(Kind::Ipp, b"_ipp"), (Kind::Socket, b"_pdl-datastream")];

/// A domain name, label by label (an instance's name may have dots and spaces in it).
type Name = Vec<Vec<u8>>;

fn lower(n: &Name) -> Name {
    n.iter().map(|l| l.to_ascii_lowercase()).collect()
}

fn service(label: &[u8]) -> Name {
    vec![label.to_vec(), b"_tcp".to_vec(), b"local".to_vec()]
}

fn query(questions: &[(Name, u16)]) -> Vec<u8> {
    let mut b = vec![0, 0, 0, 0, 0, questions.len() as u8, 0, 0, 0, 0, 0, 0];
    for (name, ty) in questions {
        for l in name {
            b.push(l.len() as u8); // 63 at most: `read_name` and `service` make no longer ones
            b.extend_from_slice(l);
        }
        b.push(0);
        b.extend_from_slice(&ty.to_be_bytes());
        b.extend_from_slice(&1u16.to_be_bytes());
    }
    b
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?]))
}

/// The name at `at`, and where what follows it starts.
fn read_name(b: &[u8], mut at: usize) -> Option<(Name, usize)> {
    let (mut name, mut end, mut size) = (Name::new(), None, 0);
    loop {
        let n = *b.get(at)? as usize;
        match n {
            0 => return Some((name, end.unwrap_or(at + 1))),
            1..=63 => {
                size += n + 1;
                if size > 255 {
                    return None;
                }
                name.push(b.get(at + 1..at + 1 + n)?.to_vec());
                at += 1 + n;
            }
            0xc0..=0xff => {
                let to = (u16_at(b, at)? & 0x3fff) as usize;
                end.get_or_insert(at + 2);
                // Only ever backwards, so it comes to an end.
                if to >= at {
                    return None;
                }
                at = to;
            }
            _ => return None,
        }
    }
}

/// What has been heard so far.
#[derive(Default)]
struct Heard {
    services: Vec<(Kind, Name)>,
    /// Port, host, and who said so.
    srv: HashMap<Name, (u16, Name, Ipv4Addr)>,
    txt: HashMap<Name, HashMap<String, String>>,
    a: HashMap<Name, Vec<Ipv4Addr>>,
}

impl Heard {
    /// Take in one datagram; a broken one counts as far as it could be read.
    fn take(&mut self, b: &[u8], from: Ipv4Addr) -> Option<()> {
        if b.len() < 12 || b[2] & 0x80 == 0 {
            return None; // not an answer
        }
        let count = |at| u16_at(b, at).map(usize::from);
        let mut at = 12;
        for _ in 0..count(4)? {
            at = read_name(b, at)?.1 + 4;
        }
        for _ in 0..count(6)? + count(8)? + count(10)? {
            let (name, next) = read_name(b, at)?;
            let ty = u16_at(b, next)?;
            let class = u16_at(b, next + 2)? & 0x7fff;
            let start = next + 10;
            let end = start + u16_at(b, next + 8)? as usize;
            let data = b.get(start..end)?;
            at = end;
            // A lifetime of 0: it says goodbye.
            if class != 1 || b[next + 4..next + 8] == [0; 4] {
                continue;
            }
            self.record(b, lower(&name), ty, start, data, from);
        }
        Some(())
    }

    fn record(&mut self, b: &[u8], name: Name, ty: u16, start: usize, data: &[u8], from: Ipv4Addr) -> Option<()> {
        let full = |n: usize| n >= 4 * MOST;
        match ty {
            PTR => {
                let (kind, _) = SERVICES.iter().find(|(_, s)| service(s) == name)?;
                let (inst, _) = read_name(b, start)?;
                let ours = inst.len() == 4 && lower(&inst)[1..] == name[..];
                let known = self.services.iter().any(|(k, n)| k == kind && lower(n) == lower(&inst));
                if ours && !known && self.services.len() < MOST {
                    self.services.push((*kind, inst));
                }
            }
            SRV if !full(self.srv.len()) => {
                let port = u16_at(data, 4)?;
                let (host, _) = read_name(b, start + 6)?;
                self.srv.insert(name, (port, host, from));
            }
            TXT if !full(self.txt.len()) => {
                let (mut rest, mut keys) = (data, HashMap::new());
                while let Some((&n, tail)) = rest.split_first() {
                    let Some(s) = tail.get(..n as usize) else { break };
                    rest = &tail[n as usize..];
                    let s = String::from_utf8_lossy(s);
                    let (k, v) = s.split_once('=').unwrap_or((&s, ""));
                    // The first of a key counts (RFC 6763, section 6.4).
                    keys.entry(k.to_ascii_lowercase()).or_insert_with(|| v.to_string());
                }
                self.txt.insert(name, keys);
            }
            A if !full(self.a.len()) => {
                let ip = Ipv4Addr::from(<[u8; 4]>::try_from(data).ok()?);
                let all = self.a.entry(name).or_default();
                if !all.contains(&ip) && all.len() < 8 {
                    all.push(ip);
                }
            }
            _ => {}
        }
        Some(())
    }

    /// The services, then what is still missing about those that answered. In datagrams
    /// that fit the network.
    fn questions(&self) -> Vec<Vec<u8>> {
        let mut q: Vec<(Name, u16)> = SERVICES.iter().map(|(_, s)| (service(s), PTR)).collect();
        for (_, inst) in &self.services {
            let key = lower(inst);
            match self.srv.get(&key) {
                None => q.push((inst.clone(), SRV)),
                Some((_, host, _)) if !self.a.contains_key(&lower(host)) => q.push((host.clone(), A)),
                Some(_) => {}
            }
            if !self.txt.contains_key(&key) {
                q.push((inst.clone(), TXT));
            }
        }
        q.chunks(5).map(query).collect()
    }

    /// The printers known well enough to be set up; at the `last` look also those that
    /// never said more than where they are.
    fn printers(&self, last: bool) -> Vec<Found> {
        let mut out: Vec<Found> = vec![];
        let mut seen = HashSet::new();
        for kind in [Kind::Ipp, Kind::Socket] {
            for (_, inst) in self.services.iter().filter(|(k, _)| *k == kind) {
                let key = lower(inst);
                let Some((port, host, from)) = self.srv.get(&key) else { continue };
                let txt = self.txt.get(&key);
                // Port 0: the name is taken, the service is not offered.
                if *port == 0 || (txt.is_none() && !last) {
                    continue;
                }
                // The same printer has the same name in every service; IPP is the better way.
                if !seen.insert(key[0].clone()) {
                    continue;
                }
                let said = |k: &str| txt.and_then(|t| t.get(k)).map(String::as_str).unwrap_or("");
                let ip = match self.a.get(&lower(host)) {
                    Some(all) if !all.contains(from) => *all.iter().find(|a| !a.is_link_local()).unwrap_or(&all[0]),
                    _ => *from,
                };
                let (addr, driverless) = match kind {
                    Kind::Ipp => {
                        let port = if *port == 631 { String::new() } else { format!(":{port}") };
                        let path = Some(said("rp").trim_start_matches('/')).filter(|p| !p.is_empty()).unwrap_or("ipp/print");
                        let pdl = said("pdl").to_ascii_lowercase();
                        let takes = ["image/urf", "image/pwg-raster", "application/pdf"].iter().any(|t| pdl.contains(t));
                        (format!("ipp://{ip}{port}/{path}"), takes || pdl.is_empty() || !said("urf").is_empty())
                    }
                    Kind::Socket => (format!("socket://{ip}:{port}"), false),
                };
                out.push(Found { name: shown(&String::from_utf8_lossy(&inst[0])), place: shown(said("note")), host: ip, addr, driverless });
            }
        }
        out.sort_by_key(|f| (f.name.to_lowercase(), f.addr.clone()));
        out
    }
}

/// A text from the network as it can be shown.
fn shown(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(63).collect::<String>().trim().to_string()
}

/// Ask `to` (normally [`GROUP`]) from the address `from`, which also says over which
/// interface, and send the printers known so far each time there is more to say. Takes
/// [`SEARCH`]; ends early when nobody listens to `tx` any more.
pub fn search(from: Ipv4Addr, to: SocketAddr, tx: &Sender<io::Result<Vec<Found>>>) -> io::Result<()> {
    let sock = UdpSocket::bind((from, 0))?;
    sock.set_multicast_ttl_v4(255)?;
    let start = Instant::now();
    let (mut heard, mut told, mut round) = (Heard::default(), vec![], 0);
    let mut buf = [0u8; 9000];
    loop {
        let now = start.elapsed();
        if now >= SEARCH {
            break;
        }
        if ROUNDS.get(round).is_some_and(|t| now >= *t) {
            for q in heard.questions() {
                if let Err(e) = sock.send_to(&q, to) {
                    // Once is a hiccup of the radio; from the start, there is no network.
                    if round == 0 {
                        return Err(e);
                    }
                }
            }
            round += 1;
        }
        let until = ROUNDS.get(round).copied().unwrap_or(SEARCH);
        sock.set_read_timeout(Some(until.saturating_sub(start.elapsed()).max(Duration::from_millis(1))))?;
        match sock.recv_from(&mut buf) {
            Ok((n, SocketAddr::V4(who))) => {
                heard.take(&buf[..n], *who.ip());
                let known = heard.printers(false);
                if known != told {
                    told = known;
                    if tx.send(Ok(told.clone())).is_err() {
                        return Ok(());
                    }
                }
            }
            Ok(_) => {}
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted | io::ErrorKind::ConnectionRefused) => {}
            Err(e) => return Err(e),
        }
    }
    let _ = tx.send(Ok(heard.printers(true)));
    Ok(())
}

#[cfg(test)]
#[path = "mdns_tests.rs"]
pub mod tests;
