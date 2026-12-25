use super::*;

/// Builds an answer, names written out in full.
#[derive(Default)]
struct Answer {
    n: u8,
    body: Vec<u8>,
}

fn name(n: &[&str]) -> Vec<u8> {
    let mut b = vec![];
    for l in n {
        b.push(l.len() as u8);
        b.extend_from_slice(l.as_bytes());
    }
    b.push(0);
    b
}

impl Answer {
    fn rec(mut self, n: &[&str], kind: u16, ttl: u32, data: &[u8]) -> Self {
        self.n += 1;
        self.body.extend(name(n));
        self.body.extend(kind.to_be_bytes());
        self.body.extend([0x80, 1]);
        self.body.extend(ttl.to_be_bytes());
        self.body.extend((data.len() as u16).to_be_bytes());
        self.body.extend_from_slice(data);
        self
    }
    fn ptr(self, who: &str, service: &str) -> Self {
        self.rec(&[service, "_tcp", "local"], PTR, 120, &name(&[who, service, "_tcp", "local"]))
    }
    fn srv(self, who: &str, service: &str, host: &str, port: u16) -> Self {
        let mut d = vec![0, 0, 0, 0];
        d.extend(port.to_be_bytes());
        d.extend(name(&[host, "local"]));
        self.rec(&[who, service, "_tcp", "local"], SRV, 120, &d)
    }
    fn txt(self, who: &str, service: &str, items: &[&str]) -> Self {
        self.rec(&[who, service, "_tcp", "local"], TXT, 120, &name(items)[..items.iter().map(|i| i.len() + 1).sum()])
    }
    fn a(self, host: &str, ip: [u8; 4]) -> Self {
        self.rec(&[host, "local"], A, 120, &ip)
    }
    fn done(self) -> Vec<u8> {
        let mut b = vec![0, 0, 0x84, 0, 0, 0, 0, self.n, 0, 0, 0, 0];
        b.extend(self.body);
        b
    }
}

fn heard(packets: &[Vec<u8>]) -> Heard {
    let mut h = Heard::default();
    for p in packets {
        h.packet(p, None);
    }
    h
}

#[test]
fn a_driverless_printer_is_named_with_its_address() {
    let p = Answer::default()
        .ptr("EPSON ET-2750 v1.2", "_ipp")
        .srv("EPSON ET-2750 v1.2", "_ipp", "EPSON1", 631)
        .txt("EPSON ET-2750 v1.2", "_ipp", &["txtvers=1", "rp=ipp/print", "TY=EPSON ET-2750 Series", "note=Hall", "pdl=application/octet-stream,image/urf", "ty=second"])
        .a("epson1", [192, 168, 1, 20])
        .done();
    let want = Found { name: "EPSON ET-2750 v1.2".into(), model: "EPSON ET-2750 Series".into(), place: "Hall".into(), uri: "ipp://192.168.1.20/ipp/print".into(), driverless: true };
    assert_eq!(heard(&[p]).printers(), [want]);
}

#[test]
fn one_printer_with_many_services_is_one_and_an_old_one_needs_a_driver() {
    let all = |pdl: &str| {
        let mut a = Answer::default().a("h", [10, 0, 0, 9]);
        for (s, port) in [("_ipp", 8631), ("_pdl-datastream", 9100), ("_printer", 515)] {
            a = a.ptr("Den", s).srv("Den", s, "h", port).txt("Den", s, &["rp=/a queue", pdl]);
        }
        heard(&[a.done()]).printers()
    };
    let new = all("pdl=image/pwg-raster");
    assert_eq!((new.len(), new[0].uri.as_str(), new[0].driverless), (1, "ipp://10.0.0.9:8631/a%20queue", true));
    let old = all("pdl=application/postscript");
    assert_eq!((old.len(), old[0].uri.as_str(), old[0].driverless), (1, "socket://10.0.0.9:9100", false));
    let lpd = heard(&[Answer::default().ptr("L", "_printer").srv("L", "_printer", "h", 515).a("h", [10, 0, 0, 9]).done()]).printers();
    assert_eq!((lpd[0].uri.as_str(), lpd[0].driverless), ("lpd://10.0.0.9/auto", false));
}

#[test]
fn what_is_missing_is_asked_for() {
    let mut h = heard(&[Answer::default().ptr("Den", "_ipp").done()]);
    assert!(h.printers().is_empty());
    let den: Name = ["Den", "_ipp", "_tcp", "local"].map(String::from).into();
    assert_eq!(h.missing(), [(den.clone(), SRV), (den.clone(), TXT)]);
    h.packet(&Answer::default().srv("Den", "_ipp", "h", 631).done(), None);
    assert_eq!(h.missing(), [(vec!["h".into(), "local".into()], A), (den, TXT)]);
    h.packet(&Answer::default().txt("Den", "_ipp", &["pdl=image/urf"]).a("h", [10, 0, 0, 9]).done(), None);
    assert!(h.missing().is_empty());
    assert_eq!(h.printers()[0].uri, "ipp://10.0.0.9/ipp/print");
}

#[test]
fn the_address_that_answers_is_preferred_and_a_made_up_one_is_not() {
    let p = |ip| Answer::default().ptr("D", "_ipp").srv("D", "_ipp", "h", 631).txt("D", "_ipp", &["a"]).a("h", [169, 254, 1, 1]).a("h", ip).a("h", [10, 0, 0, 7]).done();
    let uri = |from| {
        let mut h = Heard::default();
        h.packet(&p([127, 0, 0, 1]), from);
        h.printers()[0].uri.clone()
    };
    assert_eq!(uri(None), "ipp://10.0.0.7/ipp/print");
    assert_eq!(uri(Some(Ipv4Addr::new(169, 254, 1, 1))), "ipp://169.254.1.1/ipp/print");
    assert_eq!(uri(Some(Ipv4Addr::new(10, 9, 9, 9))), "ipp://10.0.0.7/ipp/print");
}

#[test]
fn other_things_and_goodbyes_are_not_printers() {
    let web = Answer::default().ptr("Site", "_http").srv("Site", "_http", "h", 80).a("h", [10, 0, 0, 9]).done();
    assert!(heard(&[web]).instances.is_empty());
    let bye = Answer::default().rec(&["_ipp", "_tcp", "local"], PTR, 0, &name(&["Den", "_ipp", "_tcp", "local"])).done();
    assert!(heard(&[bye]).instances.is_empty());
    let absent = Answer::default().ptr("Den", "_printer").srv("Den", "_printer", "h", 0).txt("Den", "_printer", &["a"]).a("h", [10, 0, 0, 9]).done();
    let h = heard(&[absent]);
    assert!(h.printers().is_empty() && h.missing().is_empty());
    // A question is not an answer.
    assert!(heard(&[query(&[(service_name("_ipp"), PTR)])]).instances.is_empty());
}

#[test]
fn broken_packets_do_no_harm() {
    let good = Answer::default().ptr("Den", "_ipp").srv("Den", "_ipp", "h", 631).txt("Den", "_ipp", &["pdl=image/urf"]).a("h", [10, 0, 0, 9]).done();
    for n in 0..good.len() {
        heard(&[good[..n].to_vec()]).printers();
    }
    for at in 0..good.len() {
        for v in [0, 1, 63, 64, 0xc0, 0xff] {
            let mut b = good.clone();
            b[at] = v;
            heard(&[b]).printers();
        }
    }
    // Names that point at themselves or forward end; one that points back is read.
    assert_eq!(read_name(&[0xc0, 0], 0), None);
    assert_eq!(read_name(&[0xc0, 2, 0], 0), None);
    assert_eq!(read_name(&[1, b'a', 0, 1, b'b', 0xc0, 0, 9], 3), Some((vec!["b".into(), "a".into()], 7)));
}

#[test]
fn it_asks_and_asks_on_over_a_socket() {
    let printer = UdpSocket::bind("127.0.0.1:0").unwrap();
    let to = printer.local_addr().unwrap();
    let h = std::thread::spawn(move || {
        printer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut b = [0u8; 1500];
        // The services first: only the name is told. Then what was missing.
        let (n, from) = printer.recv_from(&mut b).unwrap();
        let first = b[..n].to_vec();
        printer.send_to(b"noise", from).unwrap();
        printer.send_to(&Answer::default().ptr("Den", "_ipp").done(), from).unwrap();
        let (n, from) = printer.recv_from(&mut b).unwrap();
        let second = b[..n].to_vec();
        printer.send_to(&Answer::default().srv("Den", "_ipp", "h", 631).txt("Den", "_ipp", &["pdl=image/urf"]).a("h", [127, 0, 0, 1]).done(), from).unwrap();
        (first, second)
    });
    let me = [UdpSocket::bind("127.0.0.1:0").unwrap()];
    let mut got = vec![];
    browse(&me, to, Duration::from_secs(5), &mut |l| {
        got = l;
        false
    })
    .unwrap();
    assert_eq!(got.iter().map(|f| f.uri.as_str()).collect::<Vec<_>>(), ["ipp://127.0.0.1/ipp/print"]);
    let (first, second) = h.join().unwrap();
    assert_eq!(first, query(&SERVICES.map(|s| (service_name(s.1), PTR))));
    let den: Name = ["Den", "_ipp", "_tcp", "local"].map(String::from).into();
    assert_eq!(second, query(&[(den.clone(), SRV), (den, TXT)]));
}

#[test]
fn without_a_network_it_says_so() {
    let e = browse(&[], GROUP, Duration::from_secs(5), &mut |_| true).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::NotConnected);
}
