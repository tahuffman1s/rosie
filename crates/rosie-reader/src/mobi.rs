//! MOBI/AZW header metadata (MuPDF reads only the text): the EXTH records give title,
//! authors, language, publisher, description. Reads just the first record of the file.

use crate::Meta;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(o..o + 4)?.try_into().ok()?))
}

fn decode(b: &[u8], utf8: bool) -> String {
    if utf8 {
        String::from_utf8_lossy(b).trim().to_string()
    } else {
        b.iter().map(|&c| c as char).collect::<String>().trim().to_string()
    }
}

/// True if the file starts like a PalmDB MOBI book (BOOKMOBI).
pub fn is_mobi(head: &[u8]) -> bool {
    head.get(60..68) == Some(b"BOOKMOBI")
}

pub fn read_meta(path: &Path) -> Option<Meta> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut head = [0u8; 96];
    f.read_exact(&mut head).ok()?;
    if !is_mobi(&head) {
        return None;
    }
    let count = u16::from_be_bytes([head[76], head[77]]) as usize;
    let off0 = u32_at(&head, 78)? as u64;
    let off1 = if count > 1 { u32_at(&head, 86)? as u64 } else { off0 + 8192 };
    let len = off1.checked_sub(off0)?.min(1 << 20) as usize;
    f.seek(SeekFrom::Start(off0)).ok()?;
    let mut rec = vec![0u8; len];
    let n = f.read(&mut rec).ok()?;
    rec.truncate(n);
    if rec.get(16..20) != Some(b"MOBI") {
        return None;
    }
    let hlen = u32_at(&rec, 20)? as usize;
    let utf8 = u32_at(&rec, 28)? == 65001;
    let mut m = Meta::default();
    let (no, nl) = (u32_at(&rec, 84)? as usize, u32_at(&rec, 88)? as usize);
    if let Some(name) = rec.get(no..no.saturating_add(nl)) {
        let t = decode(name, utf8);
        if !t.is_empty() {
            m.title = Some(t);
        }
    }
    let exth = 16 + hlen;
    if rec.get(exth..exth + 4) == Some(b"EXTH") && u32_at(&rec, exth + 4).is_some() {
        let n = u32_at(&rec, exth + 8)? as usize;
        let mut p = exth + 12;
        for _ in 0..n {
            let (Some(t), Some(l)) = (u32_at(&rec, p), u32_at(&rec, p + 4)) else { break };
            let l = l as usize;
            if l < 8 {
                break;
            }
            let Some(data) = rec.get(p + 8..p + l) else { break };
            let s = decode(data, utf8);
            match t {
                100 => m.authors.extend(s.split(" & ").map(|a| a.trim().to_string()).filter(|a| !a.is_empty())),
                101 => m.publisher = Some(s),
                103 => m.description = Some(s),
                503 if !s.is_empty() => m.title = Some(s),
                524 => m.language = Some(s),
                _ => {}
            }
            p += l;
        }
    }
    Some(m)
}
