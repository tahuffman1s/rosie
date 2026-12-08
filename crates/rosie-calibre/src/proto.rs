//! Wire-level pieces of Calibre's smart device protocol: opcodes, framing and
//! the password hash.  Everything here is pure (no sockets) so it can be unit
//! tested.  Reference: calibre `devices/smart_device_app/driver.py`.

use std::io::{self, Read};

use serde_json::Value;

use crate::Error;

// `SMART_DEVICE_APP.opcodes`.
pub const OK: u64 = 0;
pub const SET_CALIBRE_DEVICE_INFO: u64 = 1;
pub const SET_CALIBRE_DEVICE_NAME: u64 = 2;
pub const GET_DEVICE_INFORMATION: u64 = 3;
pub const TOTAL_SPACE: u64 = 4;
pub const FREE_SPACE: u64 = 5;
pub const GET_BOOK_COUNT: u64 = 6;
pub const SEND_BOOKLISTS: u64 = 7;
pub const SEND_BOOK: u64 = 8;
pub const GET_INITIALIZATION_INFO: u64 = 9;
pub const NOOP: u64 = 12;
pub const DELETE_BOOK: u64 = 13;
pub const GET_BOOK_FILE_SEGMENT: u64 = 14;
pub const SEND_BOOK_METADATA: u64 = 16;
pub const DISPLAY_MESSAGE: u64 = 17;
pub const CALIBRE_BUSY: u64 = 18;
pub const SET_LIBRARY_INFO: u64 = 19;
pub const ERROR: u64 = 20;
pub const GET_COLLECTIONS: u64 = 21;
pub const UPDATE_COLLECTIONS: u64 = 22;

// `DISPLAY_MESSAGE` kinds (MESSAGE_PASSWORD_ERROR, MESSAGE_UPDATE_NEEDED; the toast kind is 3).
pub const MESSAGE_PASSWORD_ERROR: u64 = 1;
pub const MESSAGE_UPDATE_NEEDED: u64 = 2;

/// The prefix Calibre puts on its UDP discovery reply (`ZEROCONF_CLIENT_STRING`).
pub const ZEROCONF_CLIENT_STRING: &str = "calibre wireless device client";

/// Upper bound for one JSON packet; Calibre's biggest ones are book metadata.
const MAX_FRAME: usize = 64 << 20;

/// Encode `[opcode, args]` the way `_call_client` does: ASCII decimal length of
/// the JSON text, immediately followed by the JSON text.  serde_json emits
/// compact UTF-8, so the length is in bytes (calibre's own text is pure ASCII
/// because `json.dumps` escapes everything, which makes bytes == chars there).
pub fn encode_frame(op: u64, args: &Value) -> Vec<u8> {
    let json = serde_json::to_vec(&Value::Array(vec![op.into(), args.clone()])).expect("json");
    let mut out = format!("{}", json.len()).into_bytes();
    out.extend_from_slice(&json);
    out
}

/// Read one frame (`_read_string_from_net`): digits up to the first `[`, then
/// exactly that many bytes of JSON starting at the `[`.  Returns `None` on a
/// clean EOF before the first byte of a frame.
pub fn read_frame<R: Read>(r: &mut R) -> Result<Option<(u64, Value)>, Error> {
    let mut len: usize = 0;
    let mut digits = 0;
    loop {
        let mut b = [0u8; 1];
        match r.read(&mut b) {
            Ok(0) if digits == 0 => return Ok(None),
            Ok(0) => return Err(Error::Protocol("connection closed inside a frame header".into())),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
        match b[0] {
            b'[' => break,
            c @ b'0'..=b'9' => {
                digits += 1;
                len = len
                    .checked_mul(10)
                    .and_then(|l| l.checked_add((c - b'0') as usize))
                    .filter(|l| *l <= MAX_FRAME)
                    .ok_or_else(|| Error::Protocol("frame too long".into()))?;
            }
            c => return Err(Error::Protocol(format!("bad byte {c:#x} in frame header"))),
        }
    }
    if len == 0 {
        return Err(Error::Protocol("empty frame".into()));
    }
    let mut buf = vec![0u8; len];
    buf[0] = b'[';
    r.read_exact(&mut buf[1..])?;
    let v: Value = serde_json::from_slice(&buf).map_err(|e| Error::Protocol(format!("bad json: {e}")))?;
    match v {
        Value::Array(mut a) if a.len() == 2 && a[0].is_u64() => {
            let args = a.pop().unwrap();
            Ok(Some((a[0].as_u64().unwrap(), args)))
        }
        _ => Err(Error::Protocol("frame is not [opcode, args]".into())),
    }
}

/// The password proof from `open()`: hex SHA-1 of password then challenge
/// (both UTF-8).  Empty when either is empty, as in the driver.
pub fn password_hash(password: Option<&str>, challenge: &str) -> String {
    match password {
        Some(p) if !p.is_empty() && !challenge.is_empty() => {
            let mut data = p.as_bytes().to_vec();
            data.extend_from_slice(challenge.as_bytes());
            sha1(&data).iter().map(|b| format!("{b:02x}")).collect()
        }
        _ => String::new(),
    }
}

/// Minimal SHA-1 (RFC 3174); only used for the protocol's challenge hash.
pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x6745_2301, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476, 0xC3D2_E1F0];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 80];
        for (i, c) in chunk.chunks(4).enumerate() {
            w[i] = u32::from_be_bytes([c[0], c[1], c[2], c[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 20];
    for (i, x) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&x.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Cursor;

    fn hex(b: [u8; 20]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn sha1_vectors() {
        assert_eq!(hex(sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(hex(sha1(b"abc")), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            hex(sha1(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
    }

    #[test]
    fn password_hash_matches_driver() {
        // hashlib.sha1(b"secret" + b"2026-01-01T00:00:00+00:00").hexdigest()
        let h = password_hash(Some("secret"), "2026-01-01T00:00:00+00:00");
        assert_eq!(h, hex(sha1(b"secret2026-01-01T00:00:00+00:00")));
        assert_eq!(h.len(), 40);
        assert_eq!(password_hash(None, "x"), "");
        assert_eq!(password_hash(Some("p"), ""), "");
    }

    #[test]
    fn frame_roundtrip_and_trailing_bytes() {
        let mut bytes = encode_frame(OK, &json!({"a": "é"}));
        bytes.extend_from_slice(b"BINARY");
        let mut c = Cursor::new(bytes);
        let (op, args) = read_frame(&mut c).unwrap().unwrap();
        assert_eq!((op, args), (OK, json!({"a": "é"})));
        // The binary payload that follows must be untouched.
        let mut rest = Vec::new();
        c.read_to_end(&mut rest).unwrap();
        assert_eq!(rest, b"BINARY");
        assert!(read_frame(&mut Cursor::new(Vec::new())).unwrap().is_none());
    }

    #[test]
    fn frame_wire_format() {
        assert_eq!(encode_frame(12, &json!({})), b"7[12,{}]".to_vec());
    }

    #[test]
    fn frame_errors() {
        assert!(read_frame(&mut Cursor::new(b"12x".to_vec())).is_err());
        assert!(read_frame(&mut Cursor::new(b"50[1,{}]".to_vec())).is_err());
        assert!(read_frame(&mut Cursor::new(b"6[1,{}]".to_vec())).is_ok());
        assert!(read_frame(&mut Cursor::new(b"3[1]".to_vec())).is_err()); // not [opcode, args]
    }
}
