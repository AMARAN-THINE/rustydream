//! BYOND per-connection wire cipher (libbyond.so 0x482bb0 / 0x482b40).
//!
//! Each side keeps a 32-bit "key" per connection (conn+0x10 in libbyond).
//! For 516.1694 the key comes from the handshake key agreement (see
//! `handshake` module): `key0 = T + (sub << 16) + ver` from the client's
//! type-1 hello, then both sides add a server-random X read from the
//! encrypted handshake response. When the key is nonzero, outgoing message
//! *payloads* are encrypted and one checksum byte is appended:
//!
//! ```text
//! c = 0
//! for each input byte b:
//!     out = ((key >> c) + ((c + b) & 0xff)) & 0xff
//!     c   = (c + b) & 0xff
//! append c   // checksum: sum of all plaintext bytes mod 256
//! ```
//!
//! Decryption (0x482b40) pops the last byte as the checksum, then
//! `plain[i] = (cipher[i] - c - (key >> c)) & 0xff; c += plain[i]`, and the
//! message is valid iff the final `c` equals the popped byte.
//!
//! The final key is secret (server-random X); verified live against
//! DreamDaemon 516.1694 (see ~/ss13re/PROTOCOL.md).

/// Rolling per-connection key. For 516 it is `key0 + X` (see `handshake`);
/// older probe builds just folded type-1 fields in.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub struct CipherKey(pub u32);

impl CipherKey {
    /// Legacy probe accumulator: fold a type-1 packet's first two u32-LE
    /// fields into the key (pre-key-agreement experiments).
    pub fn add_type1(&mut self, first: u32, second: u32) {
        self.0 = self.0.wrapping_add((second << 16) | (first & 0xffff));
    }

    /// Add the server's random key contribution X (handshake response).
    pub fn add_x(&mut self, x: u32) {
        self.0 = self.0.wrapping_add(x);
    }
}

/// Encrypt a payload, appending the checksum byte (libbyond 0x482bb0).
pub fn encrypt(key: CipherKey, payload: &[u8]) -> Vec<u8> {
    let mut c: u8 = 0;
    let mut out = Vec::with_capacity(payload.len() + 1);
    for &b in payload {
        let shifted = (key.0 >> (c & 31)) as u8; // shift by old c
        c = c.wrapping_add(b);
        out.push(shifted.wrapping_add(c)); // add new c
    }
    out.push(c);
    out
}

/// Decrypt a ciphered payload and verify its trailing checksum byte
/// (libbyond 0x482b40). Returns None if the checksum mismatches.
pub fn decrypt(key: CipherKey, wire: &[u8]) -> Option<Vec<u8>> {
    if wire.is_empty() {
        return None;
    }
    let ck = *wire.last().unwrap();
    let body = &wire[..wire.len() - 1];
    let mut c: u8 = 0;
    let mut out = Vec::with_capacity(body.len());
    for &b in body {
        let p = b.wrapping_sub(c).wrapping_sub((key.0 >> (c & 31)) as u8);
        out.push(p);
        c = c.wrapping_add(p);
    }
    if c == ck {
        Some(out)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypt_matches_captured_wire() {
        // Ground truth: probe #1=1000 #2=517 -> key (517<<16)|1000,
        // ack payload 04 00 05 02 00 00 -> wire ec 42 47 8c ab ab 0b
        let mut key = CipherKey::default();
        key.add_type1(1000, 517);
        assert_eq!(key.0, 0x0205_03e8);
        assert_eq!(
            encrypt(key, &[0x04, 0x00, 0x05, 0x02, 0x00, 0x00]),
            vec![0xec, 0x42, 0x47, 0x8c, 0xab, 0xab, 0x0b]
        );
    }

    #[test]
    fn roundtrip() {
        let mut key = CipherKey::default();
        key.add_type1(1000, 518);
        let payload: Vec<u8> = (0..=255).collect();
        let wire = encrypt(key, &payload);
        assert_eq!(wire.len(), 257);
        assert_eq!(decrypt(key, &wire), Some(payload.clone()));
        // corrupted checksum fails verification
        let mut bad = wire.clone();
        let last = wire.len() - 1;
        bad[last] ^= 0x01;
        assert!(decrypt(key, &bad).is_none());
        // NOTE: mid-body bit flips often PASS this checksum: the accumulator
        // delta dynamics d' = (K>>c) - (K>>(c+d)) frequently re-converge to 0.
        // The checksum is integrity-obfuscation, not a real MAC.
        let mut bad2 = wire.clone();
        bad2[3] ^= 0x01;
        let dec2 = decrypt(key, &bad2).unwrap();
        assert_ne!(&dec2[..4], &payload[..4]);
    }

    #[test]
    fn checksum_is_byte_sum() {
        let key = CipherKey(0);
        let payload = [1u8, 2, 3, 4];
        let wire = encrypt(key, &payload);
        assert_eq!(*wire.last().unwrap(), 10); // 1+2+3+4
    }
}
