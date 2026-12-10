//! Zip-based books (EPUB, CBZ, FBZ, DOCX, ODT) read the way a card wants: the end of the
//! file (end-of-central-directory record and the central directory, one or two reads),
//! then each entry the book needs in one read of exactly its bytes. Nothing is scanned,
//! no local header but the wanted ones is touched, nothing is buffered beyond what is
//! asked for. (The `zip` crate seeks and refills its buffer many times for the same job.)
//!
//! Entries are inflated by the `zip` crate from a tiny archive built in memory around the
//! one entry read (its local header + data, its directory record, an end record), so the
//! CRC is checked as before. Anything unusual (zip64, an archive that is not plain) falls
//! back to `zip::ZipArchive` over a buffered file.

use super::cio::{self, Counted};
use std::io::{BufReader, Cursor, Read};
use std::path::Path;

const EOCD_SIG: u32 = 0x0605_4b50;
const CD_SIG: u32 = 0x0201_4b50;
const LOCAL_SIG: u32 = 0x0403_4b50;
/// The first look at the end of the file: holds the end record and, for a book of up to a
/// couple of hundred entries, the whole central directory.
const TAIL: u64 = 16 << 10;
/// Extra bytes read after each entry's name for the local header's own extra field.
const SLACK: usize = 96;

fn u16at(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?))
}

fn u32at(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?))
}

struct Entry {
    name: String,
    method: u16,
    flags: u16,
    csize: u32,
    size: u32,
    /// Offset of the local header in the file.
    off: u64,
    /// The directory record, `cd[rec.0..rec.1]`.
    rec: (usize, usize),
}

pub struct Dir {
    file: Counted,
    cd: Vec<u8>,
    entries: Vec<Entry>,
}

#[cfg(unix)]
fn read_at(f: &Counted, buf: &mut [u8], off: u64) -> Option<()> {
    f.read_exact_at(buf, off).ok()
}

#[cfg(not(unix))]
fn read_at(_: &Counted, _: &mut [u8], _: u64) -> Option<()> {
    None
}

impl Dir {
    fn open(path: &Path) -> Option<Dir> {
        let file = cio::open(path).ok()?;
        let len = file.len().ok()?;
        let take = len.min(TAIL);
        let mut tail = vec![0u8; take as usize];
        read_at(&file, &mut tail, len - take)?;
        let tail_start = len - take;
        // The end record: the last signature whose comment length reaches the file's end.
        let mut at = None;
        let mut i = tail.len().checked_sub(22);
        while let Some(p) = i {
            if u32at(&tail, p) == Some(EOCD_SIG) && p + 22 + u16at(&tail, p + 20)? as usize == tail.len() {
                at = Some(p);
                break;
            }
            i = p.checked_sub(1);
        }
        let p = match at {
            Some(p) => p,
            None if take < len => {
                // A long archive comment: look further back (at most 64 KiB of it).
                let take = len.min(22 + 65535);
                tail = vec![0u8; take as usize];
                read_at(&file, &mut tail, len - take)?;
                let p = (0..=tail.len().checked_sub(22)?)
                    .rev()
                    .find(|&p| u32at(&tail, p) == Some(EOCD_SIG) && p + 22 + u16at(&tail, p + 20).unwrap_or(0) as usize == tail.len())?;
                return Dir::with_tail(file, len, len - take, tail, p);
            }
            None => return None,
        };
        Dir::with_tail(file, len, tail_start, tail, p)
    }

    fn with_tail(file: Counted, len: u64, tail_start: u64, tail: Vec<u8>, p: usize) -> Option<Dir> {
        let n = u16at(&tail, p + 10)? as usize;
        let cd_size = u32at(&tail, p + 12)? as u64;
        let cd_off = u32at(&tail, p + 16)? as u64;
        if n == 0xFFFF || cd_size == 0xFFFF_FFFF || cd_off == 0xFFFF_FFFF {
            return None; // zip64
        }
        let eocd_at = tail_start + p as u64;
        // Data in front of the archive (a stub) shifts every offset.
        let shift = eocd_at.checked_sub(cd_off + cd_size)?;
        let cd_at = cd_off + shift;
        if cd_at + cd_size > len {
            return None;
        }
        let cd = if cd_at >= tail_start {
            tail[(cd_at - tail_start) as usize..(cd_at - tail_start + cd_size) as usize].to_vec()
        } else {
            let mut cd = vec![0u8; (tail_start - cd_at) as usize];
            read_at(&file, &mut cd, cd_at)?;
            let upto = (cd_size - cd.len() as u64) as usize;
            cd.extend_from_slice(&tail[..upto]);
            cd
        };
        let mut entries = Vec::with_capacity(n);
        let mut pos = 0;
        while pos + 46 <= cd.len() && u32at(&cd, pos) == Some(CD_SIG) {
            let (nl, el, cl) = (u16at(&cd, pos + 28)? as usize, u16at(&cd, pos + 30)? as usize, u16at(&cd, pos + 32)? as usize);
            let end = pos + 46 + nl + el + cl;
            let name = String::from_utf8_lossy(cd.get(pos + 46..pos + 46 + nl)?).into_owned();
            let (csize, size, off) = (u32at(&cd, pos + 20)?, u32at(&cd, pos + 24)?, u32at(&cd, pos + 42)?);
            if csize == 0xFFFF_FFFF || size == 0xFFFF_FFFF || off == 0xFFFF_FFFF {
                return None; // zip64 entry
            }
            entries.push(Entry { name, method: u16at(&cd, pos + 10)?, flags: u16at(&cd, pos + 8)?, csize, size, off: off as u64 + shift, rec: (pos, end.min(cd.len())) });
            pos = end;
        }
        (entries.len() == n).then_some(Dir { file, cd, entries })
    }

    fn read(&self, e: &Entry) -> Option<Vec<u8>> {
        if e.flags & 1 != 0 {
            return None; // encrypted
        }
        // Local header (30 bytes + name + extra), then the data: one read for all of it
        // when the local extra field is no longer than the slack.
        let want = 30 + e.name.len() + SLACK + e.csize as usize;
        let want = want.min((self.file.len().ok()?.checked_sub(e.off)?) as usize);
        let mut buf = vec![0u8; want];
        read_at(&self.file, &mut buf, e.off)?;
        if u32at(&buf, 0)? != LOCAL_SIG {
            return None;
        }
        let head = 30 + u16at(&buf, 26)? as usize + u16at(&buf, 28)? as usize;
        let total = head.checked_add(e.csize as usize)?;
        if buf.len() < total {
            let have = buf.len();
            buf.resize(total, 0);
            read_at(&self.file, &mut buf[have..], e.off + have as u64)?;
        }
        buf.truncate(total);
        match e.method {
            0 => {
                buf.drain(..head);
                Some(buf)
            }
            8 => {
                // A one-entry archive: this local part, this directory record (offset 0), an end record.
                let mut rec = self.cd[e.rec.0..e.rec.1].to_vec();
                rec[42..46].copy_from_slice(&0u32.to_le_bytes());
                let cd_off = buf.len() as u32;
                buf.extend_from_slice(&rec);
                buf.extend_from_slice(&EOCD_SIG.to_le_bytes());
                buf.extend_from_slice(&[0; 4]);
                buf.extend_from_slice(&1u16.to_le_bytes());
                buf.extend_from_slice(&1u16.to_le_bytes());
                buf.extend_from_slice(&(rec.len() as u32).to_le_bytes());
                buf.extend_from_slice(&cd_off.to_le_bytes());
                buf.extend_from_slice(&[0; 2]);
                let mut z = zip::ZipArchive::new(Cursor::new(buf)).ok()?;
                let f = z.by_index(0).ok()?;
                let mut out = Vec::with_capacity(e.size as usize);
                f.take(e.size as u64 + 1).read_to_end(&mut out).ok()?;
                (out.len() == e.size as usize).then_some(out)
            }
            _ => None,
        }
    }
}

/// A zip file's entries and a way to read one.
pub enum Zip {
    Dir(Dir),
    /// What the `zip` crate makes of it, for archives `Dir` does not take.
    Crate(zip::ZipArchive<BufReader<Counted>>),
}

impl Zip {
    pub fn open(path: &Path) -> Option<Zip> {
        if let Some(d) = Dir::open(path) {
            return Some(Zip::Dir(d));
        }
        zip::ZipArchive::new(cio::open_buffered(path).ok()?).ok().map(Zip::Crate)
    }

    /// Every entry's name and uncompressed size, in directory order.
    pub fn names(&mut self) -> Vec<(String, u64)> {
        match self {
            Zip::Dir(d) => d.entries.iter().map(|e| (e.name.clone(), e.size as u64)).collect(),
            Zip::Crate(z) => (0..z.len())
                .filter_map(|i| z.by_index_raw(i).ok().and_then(|f| Some((f.name().ok()?.to_string(), f.size()))))
                .collect(),
        }
    }

    /// The entry's bytes; `None` when it is missing, bigger than `max` once inflated, or
    /// damaged.
    pub fn read(&mut self, name: &str, max: u64) -> Option<Vec<u8>> {
        match self {
            Zip::Dir(d) => {
                let e = d.entries.iter().find(|e| e.name == name)?;
                if e.size as u64 > max {
                    return None;
                }
                d.read(e)
            }
            Zip::Crate(z) => {
                let f = z.by_name(name).ok()?;
                if f.size() > max {
                    return None;
                }
                let mut buf = Vec::new();
                f.take(max).read_to_end(&mut buf).ok()?;
                Some(buf)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    fn build(n: usize, comment: &str) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for i in 0..n {
            let m = if i % 2 == 0 { zip::CompressionMethod::Deflated } else { zip::CompressionMethod::Stored };
            z.start_file(format!("dir/entry-with-a-longish-name-{i:05}.txt"), SimpleFileOptions::default().compression_method(m)).unwrap();
            z.write_all(format!("content of {i} ").repeat(50).as_bytes()).unwrap();
        }
        z.set_comment(comment);
        z.finish().unwrap().into_inner()
    }

    fn check(bytes: &[u8], n: usize) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.zip");
        std::fs::write(&p, bytes).unwrap();
        let mut z = Zip::open(&p).unwrap();
        assert!(matches!(z, Zip::Dir(_)), "the plain reader takes it");
        assert_eq!(z.names().len(), n);
        for i in [0, 1, n / 2, n - 1] {
            let got = z.read(&format!("dir/entry-with-a-longish-name-{i:05}.txt"), 1 << 20).unwrap();
            assert_eq!(got, format!("content of {i} ").repeat(50).into_bytes(), "entry {i}");
        }
        assert!(z.read("missing", 1 << 20).is_none());
        assert!(z.read("dir/entry-with-a-longish-name-00000.txt", 10).is_none(), "over the limit");
    }

    #[test]
    fn small_and_large_directories() {
        check(&build(5, ""), 5);
        // The directory is bigger than the first look at the end of the file.
        check(&build(700, ""), 700);
    }

    #[test]
    fn archive_comment_and_leading_data() {
        check(&build(20, &"c".repeat(300)), 20);
        check(&build(20, &"c".repeat(20_000)), 20);
        let mut stub = vec![7u8; 1234];
        stub.extend(build(20, "x"));
        check(&stub, 20);
    }

    #[test]
    fn not_a_zip() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.zip");
        std::fs::write(&p, vec![1u8; 5000]).unwrap();
        assert!(Zip::open(&p).is_none());
        std::fs::write(&p, b"").unwrap();
        assert!(Zip::open(&p).is_none());
    }
}
