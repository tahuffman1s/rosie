//! SNTP client (RFC 4330) over `std::net::UdpSocket`.
//!
//! `sync(DEFAULT_SERVERS, timeout)` asks the servers in turn and returns the first
//! answer that passes the checks: server mode, stratum 1..=15, not "alarm" (LI 3), the
//! reply carries our transmit time, and the time is plausible (2020 .. 2100).

use std::io;
use std::net::{ToSocketAddrs, UdpSocket};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const DEFAULT_SERVERS: &[&str] = &["pool.ntp.org:123", "time.google.com:123", "time.cloudflare.com:123"];

/// Seconds between 1900-01-01 (NTP era 0) and 1970-01-01.
const NTP_TO_UNIX: u64 = 2_208_988_800;
const MIN_UNIX: i64 = 1_577_836_800; // 2020-01-01
const MAX_UNIX: i64 = 4_102_444_800; // 2100-01-01

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reply {
    /// The server's time, Unix seconds (rounded to the nearest second).
    pub unix: i64,
    /// Server time minus our clock, in milliseconds (positive: our clock is behind).
    pub offset_ms: i64,
    /// Round trip in milliseconds.
    pub delay_ms: i64,
    pub stratum: u8,
}

/// Unix time in 2^-32 s units as an NTP timestamp (era 0).
fn to_ntp(t: Duration) -> u64 {
    ((t.as_secs() + NTP_TO_UNIX) << 32) | ((t.subsec_nanos() as u64) << 32) / 1_000_000_000
}

/// NTP timestamp to milliseconds since the Unix epoch (may be negative before 1970).
fn ntp_ms(ts: u64) -> i64 {
    let secs = (ts >> 32) as i64 - NTP_TO_UNIX as i64;
    secs * 1000 + (((ts & 0xffff_ffff) * 1000) >> 32) as i64
}

fn now() -> Duration {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default()
}

fn be64(b: &[u8]) -> u64 {
    u64::from_be_bytes(b[..8].try_into().unwrap())
}

/// A request packet carrying `transmit` (NTP timestamp), and the check of a reply.
pub fn request(transmit: u64) -> [u8; 48] {
    let mut p = [0u8; 48];
    p[0] = (4 << 3) | 3; // LI 0, VN 4, mode 3 (client)
    p[40..48].copy_from_slice(&transmit.to_be_bytes());
    p
}

/// Check a reply to the request sent at `t1` (NTP timestamp) and received at `t4`
/// (Unix ms); compute the offset.
pub fn parse_reply(buf: &[u8], t1: u64, t4_ms: i64) -> io::Result<Reply> {
    let bad = |m: &str| io::Error::new(io::ErrorKind::InvalidData, m.to_string());
    if buf.len() < 48 {
        return Err(bad("short reply"));
    }
    let (li, mode, stratum) = (buf[0] >> 6, buf[0] & 7, buf[1]);
    if mode != 4 && mode != 5 {
        return Err(bad("not a server reply"));
    }
    if li == 3 {
        return Err(bad("server clock not synchronized"));
    }
    if stratum == 0 || stratum > 15 {
        return Err(bad("server refused or unsynchronized (stratum)"));
    }
    if be64(&buf[24..]) != t1 {
        return Err(bad("reply to another request"));
    }
    let (rx, tx) = (be64(&buf[32..]), be64(&buf[40..]));
    if rx == 0 || tx == 0 {
        return Err(bad("reply without time"));
    }
    let (t1_ms, t2, t3) = (ntp_ms(t1), ntp_ms(rx), ntp_ms(tx));
    let offset_ms = ((t2 - t1_ms) + (t3 - t4_ms)) / 2;
    let delay_ms = (t4_ms - t1_ms) - (t3 - t2);
    let unix = (t4_ms + offset_ms + 500).div_euclid(1000);
    if !(MIN_UNIX..MAX_UNIX).contains(&unix) {
        return Err(bad("implausible time"));
    }
    Ok(Reply { unix, offset_ms, delay_ms, stratum })
}

/// One query to `server` ("host:port").
pub fn query(server: &str, timeout: Duration) -> io::Result<Reply> {
    let addrs: Vec<_> = server.to_socket_addrs()?.collect();
    let mut last = io::Error::new(io::ErrorKind::NotFound, "no address");
    // IPv4 first: the device has no IPv6.
    for addr in addrs.iter().filter(|a| a.is_ipv4()).chain(addrs.iter().filter(|a| a.is_ipv6())) {
        let sock = UdpSocket::bind(if addr.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" })?;
        sock.set_read_timeout(Some(timeout))?;
        sock.set_write_timeout(Some(timeout))?;
        sock.connect(addr)?;
        let t1 = to_ntp(now());
        let r = sock.send(&request(t1)).and_then(|_| {
            let mut buf = [0u8; 128];
            let n = sock.recv(&mut buf)?;
            let t4 = now().as_millis() as i64;
            parse_reply(&buf[..n], t1, t4)
        });
        match r {
            Ok(r) => return Ok(r),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Ask the servers in turn; the first good answer wins, else the last error.
pub fn sync(servers: &[&str], timeout: Duration) -> io::Result<Reply> {
    let mut last = io::Error::new(io::ErrorKind::NotFound, "no servers");
    for s in servers {
        match query(s, timeout) {
            Ok(r) => return Ok(r),
            Err(e) => last = e,
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    /// A fake server answering `n` requests with a clock `skew_ms` ahead of ours.
    fn serve(n: usize, skew_ms: i64, mutate: fn(&mut [u8; 48])) -> (String, thread::JoinHandle<()>) {
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = sock.local_addr().unwrap().to_string();
        let h = thread::spawn(move || {
            for _ in 0..n {
                let mut buf = [0u8; 128];
                let Ok((len, from)) = sock.recv_from(&mut buf) else { return };
                assert_eq!(len, 48);
                assert_eq!(buf[0] & 7, 3);
                let mut r = [0u8; 48];
                r[0] = (4 << 3) | 4;
                r[1] = 2;
                r[24..32].copy_from_slice(&buf[40..48]);
                let t = to_ntp(Duration::from_millis((now().as_millis() as i64 + skew_ms) as u64));
                r[32..40].copy_from_slice(&t.to_be_bytes());
                r[40..48].copy_from_slice(&t.to_be_bytes());
                mutate(&mut r);
                sock.send_to(&r, from).unwrap();
            }
        });
        (addr, h)
    }

    #[test]
    fn query_against_a_fake_server() {
        let (addr, h) = serve(1, 3_600_000, |_| {});
        let r = query(&addr, Duration::from_secs(2)).unwrap();
        h.join().unwrap();
        assert_eq!(r.stratum, 2);
        assert!((r.offset_ms - 3_600_000).abs() < 100, "{r:?}");
        assert!((r.unix - (now().as_secs() as i64 + 3600)).abs() <= 1);
    }

    #[test]
    fn bad_replies_are_refused() {
        let (a, h) = serve(1, 0, |r| r[1] = 0); // kiss-o'-death
        assert!(query(&a, Duration::from_secs(2)).is_err());
        h.join().unwrap();
        let (a, h) = serve(1, 0, |r| r[24] ^= 1); // another request's reply
        assert!(query(&a, Duration::from_secs(2)).is_err());
        h.join().unwrap();
        let (a, h) = serve(1, 0, |r| r[0] |= 0xc0); // alarm
        assert!(query(&a, Duration::from_secs(2)).is_err());
        h.join().unwrap();
        let (a, h) = serve(1, -1_000_000_000_000, |_| {}); // 1970s
        assert!(query(&a, Duration::from_secs(2)).is_err());
        h.join().unwrap();
    }

    #[test]
    fn sync_skips_a_dead_server() {
        let dead = UdpSocket::bind("127.0.0.1:0").unwrap(); // never answers
        let dead_addr = dead.local_addr().unwrap().to_string();
        let (good, h) = serve(1, 0, |_| {});
        let r = sync(&[&dead_addr, &good], Duration::from_millis(300)).unwrap();
        h.join().unwrap();
        assert!(r.offset_ms.abs() < 100);
        assert!(sync(&[&dead_addr], Duration::from_millis(200)).is_err());
    }
}
