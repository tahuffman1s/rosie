//! A minimal "stored" (uncompressed) zip writer, enough to hand MuPDF an in-memory EPUB.

pub fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                (c >> 1) ^ 0xEDB8_8320
            } else {
                c >> 1
            };
        }
    }
    !c
}

#[derive(Default)]
pub struct ZipWriter {
    out: Vec<u8>,
    central: Vec<u8>,
    count: u16,
}

impl ZipWriter {
    pub fn add(&mut self, name: &str, data: &[u8]) {
        let crc = crc32(data);
        let off = self.out.len() as u32;
        let le16 = |v: &mut Vec<u8>, x: u16| v.extend_from_slice(&x.to_le_bytes());
        let le32 = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
        // local header
        let o = &mut self.out;
        le32(o, 0x0403_4B50);
        le16(o, 20);
        le16(o, 0x0800); // UTF-8 names
        le16(o, 0); // stored
        le32(o, 0); // time, date
        le32(o, crc);
        le32(o, data.len() as u32);
        le32(o, data.len() as u32);
        le16(o, name.len() as u16);
        le16(o, 0);
        o.extend_from_slice(name.as_bytes());
        o.extend_from_slice(data);
        // central directory entry
        let c = &mut self.central;
        le32(c, 0x0201_4B50);
        le16(c, 20);
        le16(c, 20);
        le16(c, 0x0800);
        le16(c, 0);
        le32(c, 0);
        le32(c, crc);
        le32(c, data.len() as u32);
        le32(c, data.len() as u32);
        le16(c, name.len() as u16);
        le16(c, 0);
        le16(c, 0);
        le16(c, 0);
        le16(c, 0);
        le32(c, 0);
        le32(c, off);
        c.extend_from_slice(name.as_bytes());
        self.count += 1;
    }

    pub fn finish(mut self) -> Vec<u8> {
        let start = self.out.len() as u32;
        let size = self.central.len() as u32;
        self.out.extend_from_slice(&self.central);
        let o = &mut self.out;
        o.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
        o.extend_from_slice(&[0, 0, 0, 0]);
        o.extend_from_slice(&self.count.to_le_bytes());
        o.extend_from_slice(&self.count.to_le_bytes());
        o.extend_from_slice(&size.to_le_bytes());
        o.extend_from_slice(&start.to_le_bytes());
        o.extend_from_slice(&[0, 0]);
        self.out
    }
}
