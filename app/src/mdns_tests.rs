use super::*;
use std::sync::mpsc::channel;

fn name(text: &[&str]) -> Name {
    text.iter().map(|l| l.as_bytes().to_vec()).collect()
}

fn wire(n: &Name) -> Vec<u8> {
    let mut b = vec![];
    for l in n {
        b.push(l.len() as u8);
        b.extend_from_slice(l);
    }
    b.push(0);
    b
}

type Rec = (Name, u16, Vec<u8>);

fn answer(recs: &[Rec]) -> Vec<u8> {
    let mut b = vec![0, 0, 0x84, 0, 0, 0, 0, recs.len() as u8, 0, 0, 0, 0];
    for (n, ty, data) in recs {
        b.extend(wire(n));
        b.extend(ty.to_be_bytes());
        b.extend([0x80, 1, 0, 0, 0, 120]); // with the cache-flush bit
        b.extend((data.len() as u16).to_be_bytes());
        b.extend(data);
    }
    b
}

fn inst(who: &str, svc: &str) -> Name {
    name(&[who, svc, "_tcp", "local"])
}
fn ptr(who: &str, svc: &str) -> Rec {
    (name(&[svc, "_tcp", "local"]), PTR, wire(&inst(who, svc)))
}
fn srv(who: &str, svc: &str, port: u16) -> Rec {
    let mut d = vec![0, 0, 0, 0];
    d.extend(port.to_be_bytes());
    d.extend(wire(&name(&["prn", "local"])));
    (inst(who, svc), SRV, d)
}
fn txt(who: &str, svc: &str, keys: &[&str]) -> Rec {
    (inst(who, svc), TXT, keys.iter().flat_map(|k| std::iter::once(k.len() as u8).chain(k.bytes())).collect())
}
fn a(ip: [u8; 4]) -> Rec {
    (name(&["PRN", "local"]), A, ip.to_vec())
}

const FROM: Ipv4Addr = Ipv4Addr::new(10, 0, 0, 9);
const AIRPRINT: &[&str] = &["txtvers=1", "rp=ipp/print", "note=Hall", "pdl=application/octet-stream,image/urf"];

fn heard(recs: &[Rec]) -> Heard {
    let mut h = Heard::default();
    h.take(&answer(recs), FROM).unwrap();
    h
}

#[test]
fn a_printer_that_says_everything_at_once() {
    let who = "EPSON ET-2750 v1.2";
    let h = heard(&[ptr(who, "_ipp"), srv(who, "_ipp", 631), txt(who, "_ipp", AIRPRINT), a([10, 0, 0, 9])]);
    assert_eq!(h.printers(false), [Found { name: who.into(), place: "Hall".into(), host: FROM, addr: "ipp://10.0.0.9/ipp/print".into(), driverless: true }]);
    assert_eq!(h.questions().len(), 1, "only the services are asked for again");
}

#[test]
fn the_better_way_to_one_printer_is_kept() {
    let h = heard(&[
        ptr("Den", "_pdl-datastream"),
        srv("Den", "_pdl-datastream", 9100),
        txt("Den", "_pdl-datastream", &["ty=Den"]),
        ptr("Den", "_ipp"),
        srv("Den", "_ipp", 8631),
        txt("Den", "_ipp", &["rp=/printers/den", "pdl=application/postscript"]),
        ptr("Attic", "_pdl-datastream"),
        srv("Attic", "_pdl-datastream", 9100),
        txt("Attic", "_pdl-datastream", &[]),
        ptr("Gone", "_ipp"),
        srv("Gone", "_ipp", 0),
        txt("Gone", "_ipp", &[]),
        a([10, 0, 0, 77]),
    ]);
    let got: Vec<_> = h.printers(true).into_iter().map(|f| (f.name, f.addr, f.driverless)).collect();
    // The host's own address counts, not that of who passed it on.
    assert_eq!(got, [("Attic".into(), "socket://10.0.0.77:9100".into(), false), ("Den".to_string(), "ipp://10.0.0.77:8631/printers/den".to_string(), false)]);
}

#[test]
fn broken_answers_do_no_harm() {
    let whole = answer(&[ptr("Den", "_ipp"), srv("Den", "_ipp", 631), txt("Den", "_ipp", AIRPRINT), a([10, 0, 0, 9])]);
    for n in 0..whole.len() {
        Heard::default().take(&whole[..n], FROM);
    }
    for i in 0..whole.len() {
        for v in [0, 1, 0x3f, 0x40, 0xc0, 0xff] {
            let mut b = whole.clone();
            b[i] = v;
            let mut h = Heard::default();
            h.take(&b, FROM);
            h.printers(true);
            h.questions();
        }
    }
    // Names that point at themselves or at each other.
    assert_eq!(read_name(&[0xc0, 0], 0), None);
    assert_eq!(read_name(&[1, b'a', 0xc0, 0], 2).map(|n| n.1), None);
    // A question, such as another searcher's (or our own), is no answer.
    assert!(Heard::default().take(&query(&[(service(b"_ipp"), PTR)]), FROM).is_none());
}

/// A printer on this machine that answers only what it is asked, one kind at a time.
pub fn fake_printer() -> SocketAddr {
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = sock.local_addr().unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    std::thread::spawn(move || {
        let mut b = [0; 1500];
        while let Ok((n, who)) = sock.recv_from(&mut b) {
            let mut at = 12;
            for _ in 0..u16_at(&b, 4).unwrap() {
                let (q, next) = read_name(&b[..n], at).unwrap();
                let rec = match u16_at(&b, next).unwrap() {
                    PTR if q[0] == b"_ipp" => Some(ptr("Hall Printer", "_ipp")),
                    SRV => Some(srv("Hall Printer", "_ipp", 631)),
                    TXT => Some(txt("Hall Printer", "_ipp", AIRPRINT)),
                    A => Some(a([127, 0, 0, 1])),
                    _ => None,
                };
                if let Some(r) = rec {
                    sock.send_to(&answer(&[r]), who).unwrap();
                }
                at = next + 4;
            }
        }
    });
    addr
}

#[test]
fn what_an_answer_leaves_out_is_asked_for() {
    let (tx, rx) = channel();
    let to = fake_printer();
    let t = std::thread::spawn(move || search(Ipv4Addr::LOCALHOST, to, &tx));
    // Before the search is over.
    let first = rx.recv_timeout(SEARCH).unwrap().unwrap();
    assert_eq!(first[0].addr, "ipp://127.0.0.1/ipp/print");
    drop(rx);
    t.join().unwrap().unwrap();
}
