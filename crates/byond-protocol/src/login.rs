//! BYOND 516.1694 Login message (frame type 0x1a / 26).
//!
//! Fully reverse-engineered against DreamDaemon 516.1694 (libbyond.so server
//! parser at 0x35fc10; obfuscation codec at 0x46b500; checksums at 0x46b890 /
//! 0x46ba20) and LIVE-VERIFIED: a payload built by `build_login` is accepted
//! and the server proceeds to send the type-0x3b topic tree.
//!
//! Plaintext payload layout:
//!
//! ```text
//! [ckey NUL-term][0x00][region: L obfuscated bytes][tail: 6 bytes]
//! ```
//!
//! The server computes `L = total_size - pos - hdrlen` where `pos` is the
//! offset of the region and `hdrlen` derives from a "varheader" byte read at
//! `data[size-6]` (the first tail byte): `vh==0 -> 6`, `vh>5 -> vh+6`, else 12.
//! We keep `vh = 0`, `hdrlen = 6`, tail = `[0x00][u32le 0][0x00]`.
//!
//! The region decodes (two passes of codec 0x46b500: static key, then an
//! optional dynamic key — a no-op when its length byte is 0, which holds for
//! unkeyed worlds) to `D` satisfying:
//!
//! - `D[0] == L - 7`
//! - `D[1..]` = NUL-terminated ckey (server re-validates it)
//! - `D[L-6..L-3]` = zero words
//! - `D[L-2] == xorfold(D[0..L-2))`   (0x46b890: XOR of all bytes)
//! - `D[L-1] == bytesum(D[0..L-1))`   (0x46ba20: sum mod 256)
//!
//! plus the constraint that the region's first *encoded* byte is 0 (keeps the
//! varheader consistent); free bytes inside D are brute-forced for that.
use crate::identity::Identity;

/// Static obfuscation key (libbyond.so file offset 0x686012).
pub const STATIC_KEY: &[u8] = &[0x3c, 0x7c, 0x33, 0x5e, 0x0a, 0x71, 0x0d, 0x5b];

/// Decode obfuscation codec 0x46b500, instruction-exact.
///
/// The 32-bit `run` accumulator keeps the high bits of `(buf[i] - run)`, so
/// when `buf[i] < run` the 0xffffff00 high bits leak in. A naive 8-bit model
/// diverges — this one was verified against a live gdb single-step trace.
pub fn obf_decode(buf: &mut [u8], key: &[u8]) {
    let klen = key.len();
    if klen == 0 {
        return; // server no-ops when keylen == 0
    }
    let mut run: u32 = 0;
    let mut idx = 0usize;
    for i in (0..buf.len()).rev() {
        let eax = (buf[i] as u32).wrapping_sub(run);
        let d = (eax as u8).wrapping_sub(key[idx]);
        buf[i] = d;
        let eax = (eax & !0xffu32) | d as u32;
        run = run.wrapping_add(eax);
        idx = (idx + 1) % klen;
    }
}

/// Encode: exact inverse of `obf_decode` (finds `c` with `obf_decode(c) == p`).
pub fn obf_encode(p: &[u8], key: &[u8]) -> Vec<u8> {
    let klen = key.len();
    if klen == 0 {
        return p.to_vec();
    }
    let mut out = vec![0u8; p.len()];
    let mut run: u32 = 0;
    let mut idx = 0usize;
    for i in (0..p.len()).rev() {
        let al = p[i].wrapping_add(key[idx]);
        let c = al.wrapping_add(run as u8);
        out[i] = c;
        let eax = (c as u32).wrapping_sub(run) & !0xffu32 | p[i] as u32;
        run = run.wrapping_add(eax);
        idx = (idx + 1) % klen;
    }
    out
}

/// XOR-fold checksum (0x46b890): XOR of every byte.
pub fn xorfold(d: &[u8]) -> u8 {
    d.iter().fold(0u8, |a, &b| a ^ b)
}

/// Byte-sum checksum (0x46ba20): sum mod 256.
pub fn bytesum(d: &[u8]) -> u8 {
    d.iter().fold(0u8, |a, &b| a.wrapping_add(b))
}

/// Build the obfuscated region of length `L` whose decoding `D` satisfies all
/// server checks, with `C[0] == 0`. Free bytes (after the ckey string) are
/// brute-forced; `L` too large for a solution returns None.
pub fn build_region(ckey: &[u8], l: usize) -> Option<Vec<u8>> {
    assert!(l >= ckey.len() + 1 + 7, "region too small");
    let frees: Vec<usize> = (ckey.len() + 2..l - 6).collect();
    // Try increasing numbers of tunable bytes (usually 2-3 suffice).
    for nfree in 2..=frees.len() {
        let tunables = &frees[..nfree];
        let total = 256u32.pow(nfree as u32);
        for v in 0..total {
            let mut d = vec![0u8; l];
            d[0] = (l as u8).wrapping_sub(7);
            d[1..1 + ckey.len()].copy_from_slice(ckey);
            for (k, &fi) in tunables.iter().enumerate() {
                d[fi] = ((v / 256u32.pow(k as u32)) % 256) as u8;
            }
            d[l - 2] = xorfold(&d[..l - 2]);
            d[l - 1] = bytesum(&d[..l - 1]);
            let mut c = obf_encode(&d, STATIC_KEY);
            if c[0] == 0 {
                // sanity: codec round-trips
                obf_decode(&mut c, STATIC_KEY);
                debug_assert_eq!(c, d);
                return Some(obf_encode(&d, STATIC_KEY));
            }
        }
    }
    None
}

/// Build the full type-0x1a login payload for `ckey`.
pub fn build_login(ckey: &[u8]) -> Option<Vec<u8>> {
    let l = ckey.len() + 11; // D[0] + string + NUL + free + words + checksums
    let region = build_region(ckey, l)?;
    let mut p = Vec::with_capacity(8 + l + 6);
    p.extend_from_slice(ckey);
    p.push(0); // ckey NUL
    p.push(0); // must-be-zero byte
    p.extend_from_slice(&region);
    p.push(0); // tail: byte (also the vh source at data[size-6] -> hdrlen 6)
    p.extend_from_slice(&0u32.to_le_bytes()); // tail: u32 -> client[0x30]
    p.push(0); // tail: byte -> client[0x20]
    Some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codec_matches_live_trace() {
        // Input + observed 32-bit run sequence from a gdb single-step trace of
        // DreamDaemon 516.1694 decoding a live login region.
        let c = [0x00u8, 0x44, 0x82, 0x39, 0x64, 0x10, 0x77, 0x13, 0x61, 0x40];
        let mut buf = c;
        obf_decode(&mut buf, STATIC_KEY);
        assert_eq!(
            buf,
            [0x7c, 0xe1, 0xfb, 0x39, 0xed, 0xed, 0x39, 0xfb, 0xe1, 0x04]
        );
    }

    #[test]
    fn codec_roundtrip() {
        for len in [1usize, 7, 8, 9, 16, 17, 40, 100] {
            let p: Vec<u8> = (0..len).map(|i| (i * 7 + 3) as u8).collect();
            let mut c = obf_encode(&p, STATIC_KEY);
            obf_decode(&mut c, STATIC_KEY);
            assert_eq!(c, p, "len {len}");
        }
    }

    #[test]
    fn region_satisfies_server_checks() {
        let ckey = b"tester";
        let region = build_region(ckey, ckey.len() + 11).expect("solution");
        assert_eq!(region[0], 0);
        let mut d = region.clone();
        obf_decode(&mut d, STATIC_KEY);
        let l = d.len();
        assert_eq!(d[0], (l as u8) - 7);
        assert_eq!(&d[1..1 + ckey.len()], ckey);
        assert_eq!(d[1 + ckey.len()], 0);
        assert_eq!(d[l - 2], xorfold(&d[..l - 2]));
        assert_eq!(d[l - 1], bytesum(&d[..l - 1]));
    }

    #[test]
    fn login_payload_shape() {
        let p = build_login(b"tester").expect("solution");
        assert_eq!(&p[..7], b"tester\0");
        assert_eq!(p[7], 0);
        // tail is last 6 bytes, all zero here
        assert_eq!(&p[p.len() - 6..], &[0, 0, 0, 0, 0, 0]);
        // server-side L
        let l = p.len() - 8 - 6;
        let mut d = p[8..8 + l].to_vec();
        obf_decode(&mut d, STATIC_KEY);
        assert_eq!(d[0] as usize, l - 7);
    }
}

/// Native 516-client binary login (live-decoded 2026-12-24, PROTOCOL.md
/// "Native 22-byte hello" section). Grammar:
///
/// ```text
/// [ckey NUL][00][7e][13B blobA][4B nonce][22B blobB][00 00 00 00 00]
/// ```
///
/// - `7e` is a magic byte (any other value -> type-0 error code 6 + close).
/// - blobA belongs to the public guest key; blobB says which computer it is,
///   see [`crate::identity`].
/// - The 4-byte nonce is ignored by DreamDaemon (zeroed replays log in).
/// - Guest logins use an empty ckey (payload starts `00 00 7e ...`).
///
/// Sending this login unlocks the per-file 0x3c rsc mode (the real client's
/// delivery mode); the legacy [`build_login`] payload only gets bundle mode.
pub const NATIVE_BLOB_A: [u8; 13] = [
    0xcc, 0x5a, 0x2e, 0x89, 0x35, 0x73, 0xd7, 0x6d, 0x97, 0x6c, 0xb5, 0xf6, 0x00,
];

/// Build the native 47-byte type-0x1a login payload. `ckey` may be empty for
/// a guest login (the shape the real client used on this machine).
pub fn build_native_login(ckey: &[u8], who: &Identity) -> Vec<u8> {
    let mut p = Vec::with_capacity(47);
    p.extend_from_slice(ckey);
    p.push(0); // ckey NUL
    p.push(0); // must-be-zero byte
    p.push(0x7e); // magic
    p.extend_from_slice(&NATIVE_BLOB_A);
    p.extend_from_slice(&[0, 0, 0, 0]); // nonce (ignored by DD)
    p.extend_from_slice(&who.block());
    p.extend_from_slice(&[0, 0, 0, 0, 0]);
    debug_assert_eq!(p.len(), ckey.len() + 1 + 1 + 1 + 13 + 4 + 22 + 5);
    p
}

#[cfg(test)]
mod native_tests {
    use super::*;

    #[test]
    fn native_login_matches_capture() {
        let who = Identity::from_seed(1);
        let built = build_native_login(b"", &who);
        assert_eq!(built.len(), 47);
        assert_eq!(built[..16], [0, 0, 0x7e, 0xcc, 0x5a, 0x2e, 0x89, 0x35, 0x73, 0xd7, 0x6d, 0x97, 0x6c, 0xb5, 0xf6, 0]);
        assert_eq!((&built[20..42], &built[42..]), (&who.block()[..], &[0; 5][..]));
    }

    #[test]
    fn native_login_ckey_shape() {
        let p = build_native_login(b"tester", &Identity::from_seed(1));
        assert_eq!(&p[..7], b"tester\0");
        assert_eq!(p[7], 0);
        assert_eq!(p[8], 0x7e);
        assert_eq!(p.len(), 7 + 1 + 1 + 13 + 4 + 22 + 5); // ckey+NUL + 00 + 7e + ...
    }
}
