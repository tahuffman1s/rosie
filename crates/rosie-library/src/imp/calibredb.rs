//! Calibre library (`metadata.db`) reader: read-only, set-based queries.

use super::meta::{clean, CalEntry, CalMap, Meta};
use rusqlite::types::Value;
use rusqlite::{Connection, OpenFlags};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Reads `dir/metadata.db` (a Calibre library) read-only; entries keyed by the absolute
/// path of each format file: `dir / books.path / (data.name + "." + lowercase data.format)`.
/// Empty map when there is no database or it cannot be read (an error yields an empty or
/// partial map, never a panic). Nothing is ever written next to the database.
pub fn load(dir: &Path) -> CalMap {
    let db = dir.join("metadata.db");
    if !db.is_file() {
        return CalMap::new();
    }
    let Some(conn) = open(&db) else { return CalMap::new() };
    read(dir, &conn).unwrap_or_default()
}

/// Percent-encodes a path for a `file:` URI (everything but unreserved characters and `/`).
fn encode_uri_path(p: &Path) -> String {
    #[cfg(unix)]
    let bytes: Vec<u8> = {
        use std::os::unix::ffi::OsStrExt;
        p.as_os_str().as_bytes().to_vec()
    };
    #[cfg(not(unix))]
    let bytes: Vec<u8> = p.to_string_lossy().replace('\\', "/").into_bytes();
    let mut out = String::with_capacity(bytes.len() + 8);
    for b in bytes {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn open(db: &Path) -> Option<Connection> {
    let abs = std::path::absolute(db).unwrap_or_else(|_| db.to_path_buf());
    let mut enc = encode_uri_path(&abs);
    if !enc.starts_with('/') {
        enc.insert(0, '/');
    }
    let uri = format!("file:{enc}?immutable=1");
    Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()
}

fn s(v: &Value) -> Option<String> {
    match v {
        Value::Text(t) => clean(t),
        Value::Integer(i) => Some(i.to_string()),
        Value::Real(r) => Some(r.to_string()),
        _ => None,
    }
}

fn f(v: &Value) -> Option<f64> {
    match v {
        Value::Real(r) => Some(*r),
        Value::Integer(i) => Some(*i as f64),
        Value::Text(t) => t.trim().parse().ok(),
        _ => None,
    }
}

/// Runs the first query of `sqls` that prepares; rows (each `n` values) that fail are skipped.
fn rows(conn: &Connection, sqls: &[&str], n: usize) -> Option<Vec<Vec<Value>>> {
    for sql in sqls {
        let Ok(mut st) = conn.prepare(sql) else { continue };
        let Ok(it) = st.query_map([], |r| (0..n).map(|i| r.get::<_, Value>(i)).collect::<Result<Vec<_>, _>>()) else {
            continue;
        };
        return Some(it.filter_map(|r| r.ok()).collect());
    }
    None
}

/// book id -> values of a link query (`book`, `text`), in query order, no empty values.
fn by_book(conn: &Connection, sqls: &[&str]) -> HashMap<i64, Vec<String>> {
    let mut m: HashMap<i64, Vec<String>> = HashMap::new();
    for r in rows(conn, sqls, 2).unwrap_or_default() {
        let (Value::Integer(b), Some(v)) = (&r[0], s(&r[1])) else { continue };
        m.entry(*b).or_default().push(v);
    }
    m
}

/// A relative path from the database that stays inside the library.
fn safe_rel(p: &str) -> Option<PathBuf> {
    let p = p.trim();
    if p.is_empty() || p.starts_with('/') || p.starts_with('\\') || p.contains('\0') {
        return None;
    }
    let mut out = PathBuf::new();
    for c in p.split('/') {
        if c.split('\\').any(|x| x == "..") {
            return None;
        }
        if c.is_empty() || c == "." {
            continue;
        }
        out.push(c);
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

struct Book {
    title: Option<String>,
    sort: Option<String>,
    path: String,
    uuid: Option<String>,
    series_index: Option<f64>,
}

fn read(dir: &Path, conn: &Connection) -> Option<CalMap> {
    let books_rows = rows(
        conn,
        &[
            "SELECT id, title, sort, path, uuid, series_index FROM books",
            "SELECT id, title, sort, path, uuid, NULL FROM books",
            "SELECT id, title, sort, path, NULL, NULL FROM books",
        ],
        6,
    )?;
    let data_rows = rows(
        conn,
        &[
            "SELECT book, format, uncompressed_size, name FROM data",
            "SELECT book, format, NULL, name FROM data",
        ],
        4,
    )?;
    let mut books: HashMap<i64, Book> = HashMap::new();
    for r in books_rows {
        let Value::Integer(id) = r[0] else { continue };
        let Some(path) = s(&r[3]) else { continue };
        books.insert(
            id,
            Book { title: s(&r[1]), sort: s(&r[2]), path, uuid: s(&r[4]), series_index: f(&r[5]) },
        );
    }
    let authors = by_book(
        conn,
        &["SELECT l.book, a.name FROM books_authors_link l JOIN authors a ON a.id = l.author ORDER BY l.id"],
    );
    let series = by_book(
        conn,
        &["SELECT l.book, s.name FROM books_series_link l JOIN series s ON s.id = l.series ORDER BY l.id"],
    );
    let mut tags = by_book(
        conn,
        &["SELECT l.book, t.name FROM books_tags_link l JOIN tags t ON t.id = l.tag ORDER BY l.id"],
    );
    let langs = by_book(
        conn,
        &[
            "SELECT l.book, g.lang_code FROM books_languages_link l JOIN languages g ON g.id = l.lang_code \
             ORDER BY l.item_order, l.id",
            "SELECT l.book, g.lang_code FROM books_languages_link l JOIN languages g ON g.id = l.lang_code \
             ORDER BY l.id",
        ],
    );
    for (b, cols) in collections(conn) {
        let t = tags.entry(b).or_default();
        for c in cols {
            if !t.contains(&c) {
                t.push(c);
            }
        }
    }

    let mut map = CalMap::new();
    for r in data_rows {
        let Value::Integer(bid) = r[0] else { continue };
        let Some(book) = books.get(&bid) else { continue };
        let (Some(fmt), Some(name)) = (s(&r[1]), s(&r[3])) else { continue };
        let (Some(rel), Some(name_rel)) = (safe_rel(&book.path), safe_rel(&name)) else { continue };
        let file = format!("{}.{}", name_rel.to_string_lossy(), fmt.to_lowercase());
        let path = dir.join(rel).join(file);
        let ser = series.get(&bid).and_then(|v| v.first()).cloned();
        let meta = Meta {
            title: book.title.clone(),
            sort_title: book.sort.clone(),
            authors: authors.get(&bid).cloned().unwrap_or_default(),
            series_index: if ser.is_some() { book.series_index } else { None },
            series: ser,
            tags: tags.get(&bid).cloned().unwrap_or_default(),
            language: langs.get(&bid).and_then(|v| v.first()).cloned(),
            ..Default::default()
        };
        let size = match &r[2] {
            Value::Integer(i) if *i > 0 => Some(*i as u64),
            _ => None,
        };
        map.insert(path, CalEntry { meta, thumb_b64: None, uuid: book.uuid.clone(), size });
    }
    Some(map)
}

/// Values of the custom column labelled "collections" / "collection", by book id.
fn collections(conn: &Connection) -> HashMap<i64, Vec<String>> {
    let mut out: HashMap<i64, Vec<String>> = HashMap::new();
    let cols = rows(
        conn,
        &["SELECT id FROM custom_columns WHERE lower(label) IN ('collections', 'collection') ORDER BY id"],
        1,
    )
    .unwrap_or_default();
    for c in cols {
        let Value::Integer(n) = c[0] else { continue };
        let linked = format!(
            "SELECT l.book, c.value FROM books_custom_column_{n}_link l JOIN custom_column_{n} c ON c.id = l.value \
             ORDER BY l.id"
        );
        let direct = format!("SELECT book, value FROM custom_column_{n}");
        for (b, vals) in by_book(conn, &[&linked, &direct]) {
            let e = out.entry(b).or_default();
            for v in vals {
                if !e.contains(&v) {
                    e.push(v);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMA: &str = "
        CREATE TABLE books (id INTEGER PRIMARY KEY, title TEXT, sort TEXT, timestamp TEXT, pubdate TEXT,
            series_index REAL DEFAULT 1.0, path TEXT, uuid TEXT);
        CREATE TABLE authors (id INTEGER PRIMARY KEY, name TEXT, sort TEXT);
        CREATE TABLE books_authors_link (id INTEGER PRIMARY KEY, book INTEGER, author INTEGER);
        CREATE TABLE data (id INTEGER PRIMARY KEY, book INTEGER, format TEXT, uncompressed_size INTEGER, name TEXT);
    ";
    const OPTIONAL: &str = "
        CREATE TABLE series (id INTEGER PRIMARY KEY, name TEXT);
        CREATE TABLE books_series_link (id INTEGER PRIMARY KEY, book INTEGER, series INTEGER);
        CREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT);
        CREATE TABLE books_tags_link (id INTEGER PRIMARY KEY, book INTEGER, tag INTEGER);
        CREATE TABLE languages (id INTEGER PRIMARY KEY, lang_code TEXT);
        CREATE TABLE books_languages_link (id INTEGER PRIMARY KEY, book INTEGER, lang_code INTEGER, item_order INTEGER);
        CREATE TABLE custom_columns (id INTEGER PRIMARY KEY, label TEXT, name TEXT, datatype TEXT, is_multiple TEXT);
        CREATE TABLE custom_column_1 (id INTEGER PRIMARY KEY, value TEXT);
        CREATE TABLE books_custom_column_1_link (id INTEGER PRIMARY KEY, book INTEGER, value INTEGER);
    ";

    fn base(dir: &Path, optional: bool) -> Connection {
        let c = Connection::open(dir.join("metadata.db")).unwrap();
        c.execute_batch(SCHEMA).unwrap();
        if optional {
            c.execute_batch(OPTIONAL).unwrap();
        }
        c
    }

    fn fill(c: &Connection) {
        c.execute_batch(
            "INSERT INTO books VALUES (1,'Moon Garden','Moon Garden',NULL,NULL,1.5,'Ann Lee/Moon Garden (1)','u-1');
             INSERT INTO books VALUES (2,'Plain Tale','Plain Tale, The',NULL,NULL,7.0,'Bob Roe/Plain Tale (2)','u-2');
             INSERT INTO authors VALUES (1,'Ann Lee','Lee, Ann'),(2,'Cy Poe','Poe, Cy'),(3,'Bob Roe','Roe, Bob');
             INSERT INTO books_authors_link VALUES (1,1,2),(2,1,1),(3,2,3);
             INSERT INTO data VALUES (1,1,'EPUB',1000,'Moon Garden - Ann Lee'),(2,1,'MOBI',2000,'Moon Garden - Ann Lee'),
                (3,2,'EPUB',300,'Plain Tale - Bob Roe');",
        )
        .unwrap();
    }

    fn fill_optional(c: &Connection) {
        c.execute_batch(
            "INSERT INTO series VALUES (1,'Lunar Tales');
             INSERT INTO books_series_link VALUES (1,1,1);
             INSERT INTO tags VALUES (1,'Fantasy'),(2,'Calm');
             INSERT INTO books_tags_link VALUES (1,1,1),(2,1,2);
             INSERT INTO languages VALUES (1,'eng'),(2,'deu');
             INSERT INTO books_languages_link VALUES (1,1,1,1),(2,1,2,0),(3,2,1,0);
             INSERT INTO custom_columns VALUES (1,'collections','Collections','text','{}');
             INSERT INTO custom_column_1 VALUES (1,'Night'),(2,'Fantasy');
             INSERT INTO books_custom_column_1_link VALUES (1,1,1),(2,1,2),(3,2,1);",
        )
        .unwrap();
    }

    #[test]
    fn full_library() {
        let d = tempfile::tempdir().unwrap();
        let c = base(d.path(), true);
        fill(&c);
        fill_optional(&c);
        drop(c);
        let m = load(d.path());
        assert_eq!(m.len(), 3);
        let p = d.path().join("Ann Lee/Moon Garden (1)/Moon Garden - Ann Lee.epub");
        let e = m.get_exact(&p).expect("epub entry");
        let mobi = m
            .get_exact(&d.path().join("Ann Lee/Moon Garden (1)/Moon Garden - Ann Lee.mobi"))
            .expect("mobi entry");
        assert_eq!(e.meta.title, mobi.meta.title);
        assert_eq!(e.meta.authors, mobi.meta.authors);
        assert_eq!(e.meta.authors, vec!["Cy Poe", "Ann Lee"]);
        assert_eq!(e.meta.series.as_deref(), Some("Lunar Tales"));
        assert_eq!(e.meta.series_index, Some(1.5));
        assert_eq!(e.meta.tags, vec!["Fantasy", "Calm", "Night"]);
        assert_eq!(e.meta.language.as_deref(), Some("deu"));
        assert_eq!(e.uuid.as_deref(), Some("u-1"));
        assert_eq!(e.size, Some(1000));
        assert_eq!(mobi.size, Some(2000));

        let q = m.get_exact(&d.path().join("Bob Roe/Plain Tale (2)/Plain Tale - Bob Roe.epub")).unwrap();
        assert_eq!(q.meta.series, None);
        assert_eq!(q.meta.series_index, None);
        assert_eq!(q.meta.tags, vec!["Night"]);
        assert_eq!(q.meta.language.as_deref(), Some("eng"));
        assert_eq!(q.meta.sort_title.as_deref(), Some("Plain Tale, The"));
    }

    #[test]
    fn missing_optional_tables() {
        let d = tempfile::tempdir().unwrap();
        let c = base(d.path(), false);
        fill(&c);
        drop(c);
        let m = load(d.path());
        assert_eq!(m.len(), 3);
        let e = m.get_exact(&d.path().join("Bob Roe/Plain Tale (2)/Plain Tale - Bob Roe.epub")).unwrap();
        assert_eq!(e.meta.authors, vec!["Bob Roe"]);
        assert!(e.meta.tags.is_empty() && e.meta.series.is_none() && e.meta.language.is_none());
    }

    #[test]
    fn non_normalized_collections_column() {
        let d = tempfile::tempdir().unwrap();
        let c = base(d.path(), false);
        fill(&c);
        c.execute_batch(
            "CREATE TABLE custom_columns (id INTEGER PRIMARY KEY, label TEXT, name TEXT, datatype TEXT, is_multiple TEXT);
             INSERT INTO custom_columns VALUES (4,'collection','Collection','text','{}');
             CREATE TABLE custom_column_4 (id INTEGER PRIMARY KEY, book INTEGER, value TEXT);
             INSERT INTO custom_column_4 VALUES (1,2,'Shelf A');",
        )
        .unwrap();
        drop(c);
        let m = load(d.path());
        let e = m.get_exact(&d.path().join("Bob Roe/Plain Tale (2)/Plain Tale - Bob Roe.epub")).unwrap();
        assert_eq!(e.meta.tags, vec!["Shelf A"]);
    }

    #[test]
    fn missing_or_garbage_db() {
        let d = tempfile::tempdir().unwrap();
        assert!(load(d.path()).is_empty());
        std::fs::write(d.path().join("metadata.db"), b"this is not a database at all, really not").unwrap();
        assert!(load(d.path()).is_empty());
        std::fs::write(d.path().join("metadata.db"), b"").unwrap();
        assert!(load(d.path()).is_empty());
        // A valid database without the Calibre tables.
        let d2 = tempfile::tempdir().unwrap();
        Connection::open(d2.path().join("metadata.db")).unwrap().execute_batch("CREATE TABLE x (a)").unwrap();
        assert!(load(d2.path()).is_empty());
    }

    #[test]
    fn writes_nothing_and_handles_odd_dir_names() {
        let d = tempfile::tempdir().unwrap();
        let lib = d.path().join("my lib #1 100%?");
        std::fs::create_dir(&lib).unwrap();
        let c = base(&lib, true);
        fill(&c);
        fill_optional(&c);
        drop(c);
        let m = load(&lib);
        assert_eq!(m.len(), 3);
        let names: Vec<_> = std::fs::read_dir(&lib).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, vec![std::ffi::OsString::from("metadata.db")]);
    }

    #[test]
    fn rejects_escaping_paths() {
        let d = tempfile::tempdir().unwrap();
        let c = base(d.path(), false);
        fill(&c);
        c.execute_batch(
            "INSERT INTO books VALUES (3,'Evil','Evil',NULL,NULL,1.0,'../outside','u-3');
             INSERT INTO books VALUES (4,'Abs','Abs',NULL,NULL,1.0,'/etc','u-4');
             INSERT INTO books VALUES (5,'Name','Name',NULL,NULL,1.0,'ok/dir','u-5');
             INSERT INTO data VALUES (4,3,'EPUB',1,'x'),(5,4,'EPUB',1,'x'),(6,5,'EPUB',1,'../x');",
        )
        .unwrap();
        drop(c);
        let m = load(d.path());
        assert_eq!(m.len(), 3);
        assert!(m.iter().all(|(p, _)| p.starts_with(d.path()) && !p.to_string_lossy().contains("..")));
    }
}
