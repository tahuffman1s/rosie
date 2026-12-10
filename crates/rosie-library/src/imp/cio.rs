//! File access for phase 2 (book files, sidecars), counted: how many files were opened,
//! how many `read`/`seek` calls reached the kernel and how many bytes came back. The
//! counters are global atomics (a few relaxed adds per call); `tests/iocount.rs` asserts
//! upper bounds on them so reading a book for its metadata and cover cannot quietly
//! grow back into reading the whole file.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

static OPENS: AtomicU64 = AtomicU64::new(0);
static MISSES: AtomicU64 = AtomicU64::new(0);
static READS: AtomicU64 = AtomicU64::new(0);
static SEEKS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);

/// A snapshot of the counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IoStats {
    /// Files opened.
    pub opens: u64,
    /// Opens that failed (a sidecar that is not there).
    pub misses: u64,
    /// `read` calls.
    pub reads: u64,
    /// `seek` calls.
    pub seeks: u64,
    /// Bytes the reads returned.
    pub bytes: u64,
}

pub fn stats() -> IoStats {
    IoStats {
        opens: OPENS.load(Relaxed),
        misses: MISSES.load(Relaxed),
        reads: READS.load(Relaxed),
        seeks: SEEKS.load(Relaxed),
        bytes: BYTES.load(Relaxed),
    }
}

pub fn reset() {
    for c in [&OPENS, &MISSES, &READS, &SEEKS, &BYTES] {
        c.store(0, Relaxed);
    }
}

/// A file whose reads and seeks are counted.
pub struct Counted(File);

impl Read for Counted {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.0.read(buf)?;
        READS.fetch_add(1, Relaxed);
        BYTES.fetch_add(n as u64, Relaxed);
        Ok(n)
    }
}

impl Seek for Counted {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        SEEKS.fetch_add(1, Relaxed);
        self.0.seek(pos)
    }
}

impl Counted {
    /// Reads exactly `buf.len()` bytes at `off` in one call (no seek).
    #[cfg(unix)]
    pub fn read_exact_at(&self, buf: &mut [u8], off: u64) -> io::Result<()> {
        use std::os::unix::fs::FileExt;
        self.0.read_exact_at(buf, off)?;
        READS.fetch_add(1, Relaxed);
        BYTES.fetch_add(buf.len() as u64, Relaxed);
        Ok(())
    }

    pub fn len(&self) -> io::Result<u64> {
        self.0.metadata().map(|m| m.len())
    }
}

pub fn open(path: &Path) -> io::Result<Counted> {
    match File::open(path) {
        Ok(f) => {
            OPENS.fetch_add(1, Relaxed);
            Ok(Counted(f))
        }
        Err(e) => {
            MISSES.fetch_add(1, Relaxed);
            Err(e)
        }
    }
}

/// Buffer for the book files: one read returns a whole 64 KiB of the card at once (the
/// kernel reads ahead on the card anyway, and the central directory is read in one go).
pub const BUF: usize = 64 << 10;

/// The file behind a buffer of `BUF` bytes.
pub fn open_buffered(path: &Path) -> io::Result<io::BufReader<Counted>> {
    Ok(io::BufReader::with_capacity(BUF, open(path)?))
}

/// The whole file in one read call.
pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    let mut f = open(path)?;
    let len = f.len()? as usize;
    let mut buf = vec![0u8; len];
    f.read_exact(&mut buf)?;
    Ok(buf)
}

pub fn read_to_string(path: &Path) -> io::Result<String> {
    String::from_utf8(read(path)?).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// At most the first `max` bytes of the file, in one read call.
pub fn read_head(path: &Path, max: usize) -> io::Result<Vec<u8>> {
    let mut f = open(path)?;
    let mut buf = vec![0u8; max.min(f.len()? as usize)];
    f.read_exact(&mut buf)?;
    Ok(buf)
}
