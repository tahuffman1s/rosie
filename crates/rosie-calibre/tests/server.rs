//! Content server client against a tiny fake HTTP server (std TCP only).

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::AtomicBool;
use std::thread;

use rosie_calibre::{exact_query, Category, DeviceStorage, DirStorage, Order, Server};

fn book_json(id: u64) -> String {
    let (title, authors, series, idx, tags) = match id {
        1 => ("Alpha", "Ann Author", "\"Saga\"", "1.0", "[\"fantasy\"]"),
        2 => ("Beta", "Ann Author", "\"Saga\"", "2.0", "[\"fantasy\",\"epic\"]"),
        _ => ("Gamma", "Bob Writer", "null", "1.0", "[]"),
    };
    let formats = if id == 3 { "[\"PDF\"]" } else { "[\"MOBI\",\"EPUB\"]" };
    format!(
        "{{\"title\":\"{title}\",\"authors\":[\"{authors}\"],\"series\":{series},\"series_index\":{idx},\"tags\":{tags},\"formats\":{formats},\"uuid\":\"uuid-{id}\",\"sort\":\"{title}\",\"comments\":\"<p>About <i>{title}</i></p>\",\"last_modified\":\"2026-01-01T00:00:00+00:00\"}}"
    )
}

fn respond(s: &mut TcpStream, status: &str, ctype: &str, body: &[u8]) {
    let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    let _ = s.write_all(body);
}

fn handle(mut s: TcpStream, seen: &std::sync::Mutex<Vec<String>>) {
    let mut r = BufReader::new(s.try_clone().unwrap());
    let mut line = String::new();
    r.read_line(&mut line).unwrap();
    loop {
        let mut h = String::new();
        r.read_line(&mut h).unwrap();
        if h.trim().is_empty() {
            break;
        }
    }
    let path = line.split(' ').nth(1).unwrap_or("/").to_owned();
    seen.lock().unwrap().push(path.clone());
    let j = "application/json";
    let (p, q) = path.split_once('?').unwrap_or((&path, ""));
    match p {
        "/ajax/library-info" => respond(&mut s, "200 OK", j, br#"{"library_map":{"main":"Main Library","other":"Other"},"default_library":"main"}"#),
        "/ajax/categories/main" => respond(
            &mut s,
            "200 OK",
            j,
            br#"[{"name":"Authors","url":"/ajax/category/61/main","is_category":true},{"name":"Series","url":"/ajax/category/73/main"},{"name":"Tags","url":"/ajax/category/74/main"},{"name":"Formats","url":"/ajax/category/66/main"}]"#,
        ),
        "/ajax/category/61/main" => respond(
            &mut s,
            "200 OK",
            j,
            br#"{"total_num":2,"offset":0,"items":[{"name":"Ann Author","count":2,"url":"x"},{"name":"Bob Writer","count":1,"url":"y"}]}"#,
        ),
        "/ajax/search/main" => {
            let query = q.split('&').find_map(|kv| kv.strip_prefix("query=")).unwrap_or("");
            let ids = if query.contains("Ann%20Author") || query.contains("Saga") { "[1,2]" } else if query.is_empty() { "[3,2,1]" } else { "[]" };
            let n = if ids == "[]" { 0 } else if ids == "[3,2,1]" { 3 } else { 2 };
            respond(&mut s, "200 OK", j, format!("{{\"total_num\":{n},\"offset\":0,\"book_ids\":{ids}}}").as_bytes());
        }
        "/ajax/books/main" => {
            let ids: Vec<u64> = q.strip_prefix("ids=").unwrap_or("").split(',').filter_map(|x| x.parse().ok()).collect();
            let items: Vec<String> = ids.iter().map(|i| format!("\"{i}\":{}", book_json(*i))).collect();
            respond(&mut s, "200 OK", j, format!("{{{}}}", items.join(",")).as_bytes());
        }
        "/get/thumb/2/main" => respond(&mut s, "200 OK", "image/jpeg", b"\xff\xd8\xff\xe0FAKE\xff\xd9"),
        "/get/EPUB/2/main" => {
            let data: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
            respond(&mut s, "200 OK", "application/epub+zip", &data);
        }
        _ => respond(&mut s, "404 Not Found", "text/plain", b"no"),
    }
}

fn serve() -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("127.0.0.1:{}", l.local_addr().unwrap().port());
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let s2 = seen.clone();
    thread::spawn(move || {
        for c in l.incoming().flatten() {
            let s3 = s2.clone();
            thread::spawn(move || handle(c, &s3));
        }
    });
    (url, seen)
}

#[test]
fn browse_search_and_download() {
    let (url, seen) = serve();
    let srv = Server::new(&url, None, None).unwrap();
    let libs = srv.libraries().unwrap();
    assert_eq!(libs.default, "main");
    assert_eq!(libs.list.len(), 2);

    let cats = srv.categories("main").unwrap();
    assert_eq!(cats.iter().map(|c| c.0).collect::<Vec<_>>(), [Category::Authors, Category::Series, Category::Tags]);
    let authors = srv.category_items(&cats[0].1, 0, 20).unwrap();
    assert_eq!(authors.items[0].name, "Ann Author");
    assert_eq!(authors.items[0].count, 2);

    let newest = srv.search("main", "", Order::Newest, 0, 10).unwrap();
    assert_eq!(newest.total, 3);
    assert_eq!(newest.items.iter().map(|b| b.title.as_str()).collect::<Vec<_>>(), ["Gamma", "Beta", "Alpha"]);
    assert!(seen.lock().unwrap().iter().any(|p| p.contains("sort=timestamp&sort_order=desc")));

    let by_author = srv.search("main", &exact_query("authors", "Ann Author"), Order::Series, 0, 10).unwrap();
    assert_eq!(by_author.items.len(), 2);
    let beta = &by_author.items[1];
    assert_eq!((beta.series.as_deref(), beta.series_index), (Some("Saga"), Some(2.0)));
    assert_eq!(beta.comments, "About Beta");
    assert_eq!(srv.search("main", "zzz", Order::Title, 0, 10).unwrap().items.len(), 0);

    assert!(srv.thumb("main", 2, 300, 450).unwrap().starts_with(b"\xff\xd8"));
    assert!(srv.thumb("main", 99, 300, 450).is_err());

    let dir = std::env::temp_dir().join(format!("rosie-cal-srv-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut store = DirStorage::new(&dir).unwrap();
    let mut last = (0, 0);
    let lpath = srv.download("main", beta, &mut store, &AtomicBool::new(false), &mut |d, t| last = (d, t)).unwrap();
    assert_eq!(lpath, "Ann Author/Beta - Ann Author.epub");
    assert_eq!(last, (300_000, 300_000));
    let data = std::fs::read(dir.join(&lpath)).unwrap();
    assert_eq!(data.len(), 300_000);
    assert_eq!(data[251], 0);
    assert!(store.cover_path(&lpath).is_file());
    let b = store.books().unwrap();
    assert_eq!((b[0].uuid(), b[0].series()), (Some("uuid-2"), Some(("Saga".into(), 2.0))));
    let mc = std::fs::read_to_string(dir.join("metadata.calibre")).unwrap();
    assert!(mc.contains("Ann Author/Beta - Ann Author.epub") && mc.contains("epic"));

    // no readable format, cancel
    let gamma = &newest.items[0];
    assert!(srv.download("main", gamma, &mut store, &AtomicBool::new(false), &mut |_, _| {}).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bad_address_and_unreachable() {
    assert!(Server::new("", None, None).is_err());
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    let srv = Server::new(&format!("127.0.0.1:{port}"), Some("u"), Some("p")).unwrap();
    let e = srv.libraries().unwrap_err();
    assert!(e.0.contains("cannot reach"), "{e}");
}
