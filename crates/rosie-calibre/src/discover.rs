use std::collections::HashSet;
use std::io;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use crate::proto::ZEROCONF_CLIENT_STRING;
use crate::Config;

/// A Calibre instance that answered the probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub host: IpAddr,
    /// Calibre machine's host name, from the reply.
    pub name: String,
    /// TCP port of the smart device listener.
    pub port: u16,
}

/// Parse driver.py's reply: `calibre wireless device client (on HOST);CONTENTPORT,PORT`
/// (see `ConnectionListener.run`). The content server port may be empty.
fn parse_reply(msg: &str) -> Option<(String, u16)> {
    let rest = msg.strip_prefix(ZEROCONF_CLIENT_STRING)?;
    let (head, ports) = rest.split_once(';')?;
    let name = head.trim().strip_prefix("(on ").and_then(|h| h.strip_suffix(')')).unwrap_or("").to_owned();
    let port = ports.rsplit(',').next()?.trim().parse().ok()?;
    Some((name, port))
}

/// UDP discovery: send a probe to each broadcast port (any datagram works; we
/// send "hello" like KOReader) and collect replies until `timeout` elapses.
pub fn discover(cfg: &Config, timeout: Duration) -> io::Result<Vec<Found>> {
    let bind: SocketAddr = if cfg.broadcast_addr.is_ipv4() { ([0, 0, 0, 0], 0).into() } else { ([0u16; 8], 0).into() };
    let sock = UdpSocket::bind(bind)?;
    sock.set_broadcast(true)?;
    for port in &cfg.broadcast_ports {
        // A port with no listener or no route is not fatal; others may work.
        let _ = sock.send_to(b"hello", (cfg.broadcast_addr, *port));
    }
    let deadline = Instant::now() + timeout;
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    let mut buf = [0u8; 512];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        sock.set_read_timeout(Some(left))?;
        match sock.recv_from(&mut buf) {
            Ok((n, from)) => {
                let Some((name, port)) = std::str::from_utf8(&buf[..n]).ok().and_then(parse_reply) else { continue };
                if seen.insert((from.ip(), port)) {
                    found.push(Found { host: from.ip(), name, port });
                }
            }
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => break,
            // ICMP "port unreachable" from a probe shows up as a recv error on Linux.
            Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reply_parsing() {
        assert_eq!(
            parse_reply("calibre wireless device client (on desk);8080,9090"),
            Some(("desk".into(), 9090))
        );
        assert_eq!(parse_reply("calibre wireless device client (on x);,41000"), Some(("x".into(), 41000)));
        assert_eq!(parse_reply("something else;1,2"), None);
        assert_eq!(parse_reply("calibre wireless device client (on x);1,abc"), None);
    }
}
