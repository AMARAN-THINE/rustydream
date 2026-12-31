//! RSC resource download pipeline (BYOND 516.1694) — fully decoded 2026-12-24
//! against a real 516 Windows client via decrypting MITM capture.
//!
//! # Handshake (cache-miss client)
//!
//! ```text
//! S 0x0e  [u32le rscKey][u8 03]              pre-code-world burst
//! C 0x3c  <cache query, see below>
//! S 0x9f  announcement (see RscAnnounce)
//! C 0x9f  ack (13 B: key, ffffffff, 00010000, 00)
//! S 0x9f  data: [key][ffffffff][01000000][02000000][00000000][payload]
//! C 0xb7  empty -> burst2
//! ```
//!
//! The 0x3c payload selects the delivery mode (DD 516.1694 behavior):
//! - empty payload → stub announcement (key ffffffff) with an EMPTY data
//!   frame on ack — useless;
//! - payload of 5+ bytes → **bundle mode**: one announcement named
//!   `resources` (size = .rsc size), data frame payload = the whole .rsc
//!   **gzip-compressed**;
//! - payload of 1..4 bytes (a single u32) → **per-file mode**: native 516
//!   clients (22-byte hello + 47-byte binary login) get one announcement per
//!   missing resource with obfuscated per-file payloads; our protocol
//!   generation gets a type-0 `0200` reject + close for this payload.
//!
//! `rscKey` is the .rsc *content key*: the LE u32 at file offset 6 of the
//! compiler-generated `.rsc` container (per-file mode announces that key).
//!
//! # Payload obfuscation
//!
//! Each resource's bytes are obfuscated with a cipher-feedback stream:
//! `c = p ^ (s & 0xff); s = mix(c + s)`. Deterministic per content,
//! data-dependent, length-preserving. Decoding runs the same state chain on
//! the wire bytes and emits `wire ^ (s & 0xff)` as plaintext.
//! Seed = LE u32 of the content key.
//! Reverse-engineered from libbyond.so 0x4e36a0 / 0x4e3720 (i386).

/// Mix step of the rsc obfuscation stream cipher (libbyond 0x4e36a0).
pub fn rsc_mix(v: u32) -> u32 {
    let t = v.wrapping_add(v.wrapping_shl(12)).wrapping_add(0x7ed5_5d16);
    let t = (t >> 19) ^ t ^ 0xc761_c23c;
    let mut e = t.wrapping_mul(33); // (t << 5) + t
    let w = e.wrapping_add(0x1656_67b1);
    e = e.wrapping_sub(0x1607_33e3);
    e ^= w.wrapping_shl(9);
    let u = e.wrapping_mul(9).wrapping_sub(0x028f_b93b);
    ((u >> 16) ^ u) ^ 0xb55a_4f09
}

/// Obfuscate plaintext with `seed` = LE u32 of the rsc content key.
pub fn rsc_obfuscate(data: &[u8], seed: u32) -> Vec<u8> {
    let mut s = seed;
    let mut out = Vec::with_capacity(data.len());
    for &b in data {
        let c = b ^ (s as u8);
        out.push(c);
        s = rsc_mix((c as u32).wrapping_add(s));
    }
    out
}

/// Deobfuscate wire bytes (inverse of [`rsc_obfuscate`]: the state advances
/// on the *wire* byte, and the plaintext is the wire byte XOR the state).
pub fn rsc_deobfuscate(data: &[u8], seed: u32) -> Vec<u8> {
    let mut s = seed;
    let mut out = Vec::with_capacity(data.len());
    for &b in data {
        out.push(b ^ (s as u8));
        s = rsc_mix((b as u32).wrapping_add(s));
    }
    out
}

/// Seed under which the server hides an entry's content key.
const KEY_SEED: u32 = 0x45dd_0ba6;

/// The file inside a one-entry .rsc container, as per-file mode sends most files:
/// `[u32 len][u8 01][u8 kind, +80 hidden][u32 key][u32][u32][u32 size][name z][data]`.
/// With 80 set, `key` is hidden under [`KEY_SEED`] and the data under the key.
pub fn unwrap_entry(b: &[u8]) -> Option<(String, Vec<u8>)> {
    let body = b.get(5..).filter(|v| v.len() > 17 && b[4] == 1)?;
    let len = u32::from_le_bytes(b[..4].try_into().ok()?) as usize;
    let size = u32::from_le_bytes(body.get(13..17)?.try_into().ok()?) as usize;
    let end = 17 + body[17..].iter().position(|&c| c == 0)?;
    let data = &body[end + 1..];
    if body.len() != len || data.len() != size {
        return None;
    }
    let name = String::from_utf8_lossy(&body[17..end]).into_owned();
    if body[0] & 0x80 == 0 {
        return Some((name, data.to_vec()));
    }
    let key = rsc_deobfuscate(&body[1..5], KEY_SEED);
    Some((name, rsc_deobfuscate(data, u32::from_le_bytes(key.try_into().ok()?))))
}

/// Parsed S 0x9f announcement frame (51 B in the reference capture):
/// `[u32le key][ffffffff][00000000][02000000][u8 01][u32le file_size]
///  [u8 83][filename NUL]["##action=load_rsc" NUL][00]`.
#[derive(Debug, Clone)]
pub struct RscAnnounce<'a> {
    pub key: u32,
    pub file_size: u32,
    pub filename: &'a str,
    pub action: &'a str,
}

impl<'a> RscAnnounce<'a> {
    pub fn parse(payload: &'a [u8]) -> Option<RscAnnounce<'a>> {
        if payload.len() < 20 {
            return None;
        }
        let key = u32::from_le_bytes(payload[0..4].try_into().unwrap());
        // payload[4..8] = ffffffff, payload[8..12] = 00000000, payload[12..16] = 02000000
        if payload[16] != 1 {
            return None;
        }
        let file_size = u32::from_le_bytes(payload[17..21].try_into().unwrap());
        let mut off = 22; // skip u8 0x83
        let filename = cstr(payload, &mut off)?;
        let action = cstr(payload, &mut off)?;
        Some(RscAnnounce {
            key,
            file_size,
            filename,
            action,
        })
    }
}

/// C 0x9f ack for an announcement: `[key][ffffffff][00010000][00]`.
pub fn rsc_ack(key: u32) -> Vec<u8> {
    let mut v = Vec::with_capacity(13);
    v.extend_from_slice(&key.to_le_bytes());
    v.extend_from_slice(&0xffff_ffffu32.to_le_bytes());
    v.extend_from_slice(&0x0000_0100u32.to_le_bytes());
    v.push(0);
    v
}

/// Parsed S 0x9f data frame header + obfuscated payload.
#[derive(Debug, Clone)]
pub struct RscData<'a> {
    pub key: u32,
    /// Obfuscated resource file bytes (run [`rsc_deobfuscate`] with the key's
    /// LE u32 to recover the plaintext .rsc).
    pub payload: &'a [u8],
}

impl<'a> RscData<'a> {
    pub fn parse(payload: &'a [u8]) -> Option<RscData<'a>> {
        if payload.len() < 20 {
            return None;
        }
        let key = u32::from_le_bytes(payload[0..4].try_into().unwrap());
        // payload[4..8] = ffffffff, [8..12] = piece number from 1, [12..16] = pieces + 1,
        // [16..20] = offset of this piece
        Some(RscData {
            key,
            payload: &payload[20..],
        })
    }

    /// Recover the plaintext .rsc container bytes from the payload.
    ///
    /// Two delivery encodings exist:
    /// - **bundle mode** (0x3c payload ≥ 5 bytes): the payload is
    ///   gzip (magic `1f 8b`) of a whole-rsc container with flags 0x83 —
    ///   entries obfuscated, key field replaced by an unidentified checksum.
    /// - **per-file mode** (native 516 client generation): the payload is one
    ///   resource obfuscated with [`rsc_deobfuscate`] under the announced key.
    pub fn resource_file(&self) -> Result<Vec<u8>, RscError> {
        if self.payload.starts_with(&[0x1f, 0x8b]) {
            let mut d = flate2::read::GzDecoder::new(self.payload);
            let mut out = Vec::new();
            use std::io::Read;
            d.read_to_end(&mut out)?;
            Ok(out)
        } else {
            Ok(rsc_deobfuscate(self.payload, self.key))
        }
    }
}

#[derive(Debug)]
pub struct RscError(pub String);

impl std::fmt::Display for RscError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for RscError {}

impl From<std::io::Error> for RscError {
    fn from(e: std::io::Error) -> Self {
        RscError(e.to_string())
    }
}

/// One resource entry inside a parsed .rsc container.
#[derive(Debug, Clone)]
pub struct RscEntry<'a> {
    pub name: &'a str,
    pub data: &'a [u8],
}

/// Parsed .rsc container (see PROTOCOL.md "RSC resource download pipeline"):
/// `[u32 filesize-5][u8 01][u8 version/flags][u32 contentKey][u32 A][u32 B]`
/// then repeated `[u32le dataLen][name NUL][data]`.
///
/// `version/flags` is `0x03` on disk (plaintext entries). The bundle-mode
/// delivery inside the gzip payload uses `0x83` and stores entries
/// obfuscated — but obfuscated with the *on-disk* content key as seed, not
/// the key field carried in the bundle container (which differs and is
/// likely the unidentified rsc checksum).
#[derive(Debug, Clone)]
pub struct RscFile<'a> {
    pub content_key: u32,
    /// Version/flags byte (0x03 on disk, 0x83 in bundle delivery; bit 0x80
    /// means entries are obfuscated).
    pub flags: u8,
    /// Two content-derived u32 fields prefixed with 0x6b2d in test worlds
    /// (checksum function unidentified).
    pub fields_ab: (u32, u32),
    pub entries: Vec<RscEntry<'a>>,
}

impl<'a> RscFile<'a> {
    pub fn parse(data: &'a [u8]) -> Option<RscFile<'a>> {
        if data.len() < 20 {
            return None;
        }
        if data[4] != 1 || (data[5] & !0x80) != 3 {
            return None;
        }
        let content_key = u32::from_le_bytes(data[6..10].try_into().unwrap());
        let a = u32::from_le_bytes(data[10..14].try_into().unwrap());
        let b = u32::from_le_bytes(data[14..18].try_into().unwrap());
        let mut off = 18usize;
        let mut entries = Vec::new();
        while off + 4 <= data.len() {
            let len = u32::from_le_bytes(data[off..off + 4].try_into().unwrap()) as usize;
            off += 4;
            let end = data[off..].iter().position(|&x| x == 0)? + off;
            let name = std::str::from_utf8(&data[off..end]).ok()?;
            off = end + 1;
            if off + len > data.len() {
                return None;
            }
            entries.push(RscEntry {
                name,
                data: &data[off..off + len],
            });
            off += len;
        }
        Some(RscFile {
            content_key,
            flags: data[5],
            fields_ab: (a, b),
            entries,
        })
    }
}

fn cstr<'a>(p: &'a [u8], off: &mut usize) -> Option<&'a str> {
    let end = p[*off..].iter().position(|&b| b == 0)? + *off;
    let s = std::str::from_utf8(&p[*off..end]).ok()?;
    *off = end + 1;
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Keys on disk and as sent, from four Goonstation files and an older capture of a test world.
    #[test]
    fn hidden_keys() {
        for (key, sent) in [(0x89140f52u32, 0x56a40bf4u32), (0x8e8281a2, 0xe20a0704), (0x19e250a2, 0xae1cd604), (0xd7711f88, 0x9083a82e), (0x68c80341, 0xe4a686e7)] {
            assert_eq!(rsc_deobfuscate(&sent.to_le_bytes(), KEY_SEED), key.to_le_bytes(), "{key:08x}");
        }
    }

    #[test]
    fn wrapped_file() {
        let data = b"\x89PNG\r\n\x1a\nrest";
        let mut b = vec![0, 0, 0, 0, 1, 0x83];
        b.extend(rsc_obfuscate(&0x89140f52u32.to_le_bytes(), KEY_SEED));
        b.extend([0; 8]);
        b.extend((data.len() as u32).to_le_bytes());
        b.extend(b"icons/x.dmi\0");
        b.extend(rsc_obfuscate(data, 0x89140f52));
        let n = b.len() as u32 - 5;
        b[..4].copy_from_slice(&n.to_le_bytes());
        assert_eq!(unwrap_entry(&b), Some(("icons/x.dmi".into(), data.to_vec())));
        assert!((0..b.len()).all(|n| unwrap_entry(&b[..n]).is_none()));
    }

    // Test vectors from live MITM capture /tmp/rsc_mitm1.pkl (dmr test world,
    // fresh.dmi, content key bytes 41 03 c8 68 -> seed 0x68c80341).
    const SEED: u32 = 0x68c8_0341;
    // First 16 plaintext bytes of fresh.dmi (PNG signature + IHDR start)
    // and the first 16 wire bytes of the 0x9f data payload.
    const PLAIN16: [u8; 16] = [
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52,
    ];
    const WIRE16: [u8; 16] = [
        0xc8, 0x92, 0x20, 0x99, 0x1f, 0x81, 0x45, 0x43, 0x32, 0xdd, 0x4d, 0xdd, 0x7d, 0xf1, 0x1d,
        0x67,
    ];

    #[test]
    fn transform_roundtrip_and_capture_vector() {
        assert_eq!(rsc_deobfuscate(&WIRE16, SEED), PLAIN16);
        assert_eq!(rsc_obfuscate(&PLAIN16, SEED), WIRE16);
    }

    #[test]
    fn parse_announcement() {
        let p = [
            0x41, 0x03, 0xc8, 0x68, 0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00,
            0x00, 0x00, 0x01, 0x29, 0x01, 0x00, 0x00, 0x83,
        ]
        .to_vec()
        .into_iter()
        .chain(b"fresh.dmi\0##action=load_rsc\0\0".to_vec())
        .collect::<Vec<u8>>();
        let a = RscAnnounce::parse(&p).unwrap();
        assert_eq!(a.key, 0x68c8_0341);
        assert_eq!(a.file_size, 0x129); // 297
        assert_eq!(a.filename, "fresh.dmi");
        assert_eq!(a.action, "##action=load_rsc");
    }

    #[test]
    fn build_ack() {
        assert_eq!(
            rsc_ack(0x68c8_0341),
            vec![
                0x41, 0x03, 0xc8, 0x68, 0xff, 0xff, 0xff, 0xff, 0x00, 0x01, 0x00, 0x00, 0x00
            ]
        );
    }

    #[test]
    fn parse_data_header() {
        let mut p = vec![
            0x41, 0x03, 0xc8, 0x68, 0xff, 0xff, 0xff, 0xff, 0x01, 0x00, 0x00, 0x00, 0x02, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        p.extend_from_slice(&WIRE16);
        let d = RscData::parse(&p).unwrap();
        assert_eq!(d.key, 0x68c8_0341);
        assert_eq!(d.resource_file().unwrap(), PLAIN16);
    }

    #[test]
    fn parse_rsc_container() {
        // minimal synthetic container: key + A/B + one entry
        let mut c = Vec::new();
        let body_len = 4 + 9 + 4; // len + "ab.dmi\0" + data
        c.extend_from_slice(&((body_len + 18 - 5) as u32).to_le_bytes());
        c.push(1);
        c.push(3);
        c.extend_from_slice(&0x68c8_0341u32.to_le_bytes());
        c.extend_from_slice(&0x6b2d_0001u32.to_le_bytes());
        c.extend_from_slice(&0x6b2d_0002u32.to_le_bytes());
        c.extend_from_slice(&4u32.to_le_bytes());
        c.extend_from_slice(b"ab.dmi\0");
        c.extend_from_slice(&[1, 2, 3, 4]);
        let f = RscFile::parse(&c).unwrap();
        assert_eq!(f.content_key, 0x68c8_0341);
        assert_eq!(f.entries.len(), 1);
        assert_eq!(f.entries[0].name, "ab.dmi");
        assert_eq!(f.entries[0].data, &[1, 2, 3, 4]);
    }

    #[test]
    fn bundle_gzip_vector() {
        // captured bundle payload from a live DD 516.1694 session (dmr world)
        let body: Vec<u8> = vec![
        0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0x01, 0x49, 0x01, 0xb6, 0xfe, 0x44,
        0x01, 0x00, 0x00, 0x01, 0x83, 0xe7, 0x86, 0xa6, 0xe4, 0x37, 0x22, 0x2d, 0x6b, 0x34, 0x22, 0x2d,
        0x6b, 0x29, 0x01, 0x00, 0x00, 0x66, 0x72, 0x65, 0x73, 0x68, 0x2e, 0x64, 0x6d, 0x69, 0x00, 0xc8,
        0x92, 0x20, 0x99, 0x1f, 0x81, 0x45, 0x43, 0x32, 0xdd, 0x4d, 0xdd, 0x7d, 0xf1, 0x1d, 0x67, 0xaa,
        0xf8, 0xc9, 0xd9, 0x6a, 0x69, 0x9c, 0xb6, 0x94, 0xaa, 0x46, 0x5a, 0x0e, 0x6c, 0xb2, 0x5f, 0x82,
        0xc8, 0x5d, 0x6b, 0x65, 0x47, 0xd1, 0xf4, 0xe8, 0x4b, 0x0b, 0xfe, 0xac, 0x69, 0x55, 0x00, 0x73,
        0x65, 0xbb, 0x7d, 0x15, 0x02, 0x81, 0x20, 0x15, 0x3a, 0x2e, 0xde, 0x58, 0xcc, 0xcc, 0x73, 0x6e,
        0xd4, 0xd0, 0x6e, 0x4d, 0x04, 0x96, 0x9e, 0x79, 0xb1, 0x42, 0x83, 0x2c, 0x6e, 0xb0, 0xb6, 0x86,
        0x59, 0x0f, 0x91, 0xbd, 0x63, 0x53, 0xcf, 0x12, 0x18, 0x80, 0x65, 0x08, 0x27, 0x47, 0x99, 0x29,
        0x74, 0x3d, 0x47, 0xd9, 0xb0, 0x31, 0x54, 0xf5, 0x1b, 0x05, 0x71, 0xf7, 0x10, 0x32, 0x88, 0x4c,
        0xfc, 0x37, 0x49, 0x21, 0x4c, 0x7c, 0x3c, 0xef, 0xca, 0xfb, 0x38, 0x1a, 0x60, 0xb9, 0x77, 0x59,
        0x33, 0x05, 0xbc, 0x8f, 0x8d, 0x80, 0x0b, 0xdf, 0xd8, 0x25, 0xf0, 0x07, 0x39, 0x6f, 0x10, 0x90,
        0x47, 0x10, 0xf0, 0x12, 0x5c, 0x5a, 0xfe, 0xfa, 0x5f, 0x9d, 0x0d, 0x00, 0xec, 0xc7, 0xd7, 0x3b,
        0x52, 0x18, 0xb8, 0x2a, 0x2e, 0x46, 0xed, 0x67, 0x60, 0xb7, 0x49, 0x1b, 0x24, 0xbd, 0x86, 0x4d,
        0x64, 0xfd, 0x47, 0xad, 0x87, 0xe3, 0xb7, 0xd0, 0xc0, 0x6a, 0x73, 0xbb, 0x84, 0x59, 0xfa, 0xf8,
        0x99, 0x4b, 0x48, 0xa5, 0x66, 0x91, 0xa0, 0x19, 0x20, 0x4e, 0x86, 0xb1, 0x1d, 0x25, 0xcb, 0xda,
        0xe9, 0x58, 0xaf, 0x80, 0xc8, 0xe5, 0xc3, 0x31, 0xd3, 0xc9, 0x42, 0x25, 0xf3, 0x48, 0xaa, 0x59,
        0xa3, 0x5a, 0xf8, 0x4e, 0x8b, 0x29, 0x6b, 0xc3, 0xab, 0x66, 0x34, 0xdb, 0x09, 0x46, 0xb5, 0xb2,
        0xc3, 0xde, 0xbd, 0xee, 0x96, 0x6f, 0x14, 0xb0, 0xb0, 0x08, 0x12, 0xe9, 0xe2, 0x50, 0xa9, 0xa2,
        0xf5, 0x7a, 0xaa, 0x7f, 0x08, 0x0f, 0x13, 0x6e, 0x0d, 0x30, 0xb0, 0x4e, 0xc7, 0x00, 0xf4, 0x0f,
        0x8c, 0xfb, 0x02, 0x1b, 0x47, 0xd3, 0xb1, 0xa9, 0x40, 0x58, 0x24, 0x50, 0xd1, 0x38, 0x5f, 0x91,
        0x54, 0x9c, 0xa7, 0x13, 0x55, 0x74, 0xfe, 0x57, 0xc4, 0x2f, 0x35, 0x6b, 0x49, 0x01, 0x00, 0x00,
        ];
        let mut hdr = 0xf219_7419u32.to_le_bytes().to_vec();
        hdr.extend_from_slice(&[0xff; 4]);
        hdr.extend_from_slice(&[1, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0]);
        let mut frame = hdr;
        frame.extend_from_slice(&body);
        let d = RscData::parse(&frame).unwrap();
        let rsc = d.resource_file().unwrap();
        let f = RscFile::parse(&rsc).unwrap();
        // Bundle-mode container: flags 0x83 (obfuscated entries) and a key
        // field that is NOT the obfuscation seed (likely the unidentified
        // rsc checksum). The entries still deobfuscate under the on-disk
        // .rsc content key.
        assert_eq!(f.flags, 0x83);
        assert_eq!(f.content_key, 0xe4a6_86e7);
        assert_eq!(f.entries.len(), 1);
        assert_eq!(f.entries[0].name, "fresh.dmi");
        assert_eq!(f.entries[0].data.len(), 297);
        let plain = rsc_deobfuscate(f.entries[0].data, 0x68c8_0341);
        assert_eq!(&plain[..8], b"\x89PNG\r\n\x1a\n");
    }
}
