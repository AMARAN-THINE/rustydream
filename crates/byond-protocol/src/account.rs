//! A BYOND account: what its password becomes, the key BYOND's hub gives for it, and the login made from that.
//! Nothing here talks to anybody; see [`crate::hub`] for that.
//!
//! Ported from fugue (github.com/toomykins/fugue, commit 5a1db95, Unlicense): `account/desc.cpp`, `account/keyblock.cpp`,
//! `account/records.cpp`. The hashes are checked against other programs' crypt and MD5; the key's form only against our own
//! way back of fugue's reading of it, and not yet against a real account.
//!
//! A [`Key`] is as good as the password: whoever has it can play as you. It is never printed; its file is only for its owner.
use crate::identity::Identity;
use std::{fmt, io, path::Path};

const IP: [u8; 64] = [58, 50, 42, 34, 26, 18, 10, 2, 60, 52, 44, 36, 28, 20, 12, 4, 62, 54, 46, 38, 30, 22, 14, 6, 64, 56, 48, 40, 32, 24, 16, 8, 57, 49, 41, 33, 25, 17, 9, 1, 59, 51, 43, 35, 27, 19, 11, 3, 61, 53, 45, 37, 29, 21, 13, 5, 63, 55, 47, 39, 31, 23, 15, 7];
const FP: [u8; 64] = [40, 8, 48, 16, 56, 24, 64, 32, 39, 7, 47, 15, 55, 23, 63, 31, 38, 6, 46, 14, 54, 22, 62, 30, 37, 5, 45, 13, 53, 21, 61, 29, 36, 4, 44, 12, 52, 20, 60, 28, 35, 3, 43, 11, 51, 19, 59, 27, 34, 2, 42, 10, 50, 18, 58, 26, 33, 1, 41, 9, 49, 17, 57, 25];
const E: [u8; 48] = [32, 1, 2, 3, 4, 5, 4, 5, 6, 7, 8, 9, 8, 9, 10, 11, 12, 13, 12, 13, 14, 15, 16, 17, 16, 17, 18, 19, 20, 21, 20, 21, 22, 23, 24, 25, 24, 25, 26, 27, 28, 29, 28, 29, 30, 31, 32, 1];
const P: [u8; 32] = [16, 7, 20, 21, 29, 12, 28, 17, 1, 15, 23, 26, 5, 18, 31, 10, 2, 8, 24, 14, 32, 27, 3, 9, 19, 13, 30, 6, 22, 11, 4, 25];
const PC1: [u8; 56] = [57, 49, 41, 33, 25, 17, 9, 1, 58, 50, 42, 34, 26, 18, 10, 2, 59, 51, 43, 35, 27, 19, 11, 3, 60, 52, 44, 36, 63, 55, 47, 39, 31, 23, 15, 7, 62, 54, 46, 38, 30, 22, 14, 6, 61, 53, 45, 37, 29, 21, 13, 5, 28, 20, 12, 4];
const PC2: [u8; 48] = [14, 17, 11, 24, 1, 5, 3, 28, 15, 6, 21, 10, 23, 19, 12, 4, 26, 8, 16, 7, 27, 20, 13, 2, 41, 52, 31, 37, 47, 55, 30, 40, 51, 45, 33, 48, 44, 49, 39, 56, 34, 53, 46, 42, 50, 36, 29, 32];
const S: [u8; 512] = [14, 4, 13, 1, 2, 15, 11, 8, 3, 10, 6, 12, 5, 9, 0, 7, 0, 15, 7, 4, 14, 2, 13, 1, 10, 6, 12, 11, 9, 5, 3, 8, 4, 1, 14, 8, 13, 6, 2, 11, 15, 12, 9, 7, 3, 10, 5, 0, 15, 12, 8, 2, 4, 9, 1, 7, 5, 11, 3, 14, 10, 0, 6, 13, 15, 1, 8, 14, 6, 11, 3, 4, 9, 7, 2, 13, 12, 0, 5, 10, 3, 13, 4, 7, 15, 2, 8, 14, 12, 0, 1, 10, 6, 9, 11, 5, 0, 14, 7, 11, 10, 4, 13, 1, 5, 8, 12, 6, 9, 3, 2, 15, 13, 8, 10, 1, 3, 15, 4, 2, 11, 6, 7, 12, 0, 5, 14, 9, 10, 0, 9, 14, 6, 3, 15, 5, 1, 13, 12, 7, 11, 4, 2, 8, 13, 7, 0, 9, 3, 4, 6, 10, 2, 8, 5, 14, 12, 11, 15, 1, 13, 6, 4, 9, 8, 15, 3, 0, 11, 1, 2, 12, 5, 10, 14, 7, 1, 10, 13, 0, 6, 9, 8, 7, 4, 15, 14, 3, 11, 5, 2, 12, 7, 13, 14, 3, 0, 6, 9, 10, 1, 2, 8, 5, 11, 12, 4, 15, 13, 8, 11, 5, 6, 15, 0, 3, 4, 7, 2, 12, 1, 10, 14, 9, 10, 6, 9, 0, 12, 11, 7, 13, 15, 1, 3, 14, 5, 2, 8, 4, 3, 15, 0, 6, 10, 1, 13, 8, 9, 4, 5, 11, 12, 7, 2, 14, 2, 12, 4, 1, 7, 10, 11, 6, 8, 5, 3, 15, 13, 0, 14, 9, 14, 11, 2, 12, 4, 7, 13, 1, 5, 0, 15, 10, 3, 9, 8, 6, 4, 2, 1, 11, 10, 13, 7, 8, 15, 9, 12, 5, 6, 3, 0, 14, 11, 8, 12, 7, 1, 14, 2, 13, 6, 15, 0, 9, 10, 4, 5, 3, 12, 1, 10, 15, 9, 2, 6, 8, 0, 13, 3, 4, 14, 7, 5, 11, 10, 15, 4, 2, 7, 12, 9, 5, 6, 1, 13, 14, 0, 11, 3, 8, 9, 14, 15, 5, 2, 8, 12, 3, 7, 0, 4, 10, 1, 13, 11, 6, 4, 3, 2, 12, 9, 5, 15, 10, 11, 14, 1, 7, 6, 0, 8, 13, 4, 11, 2, 14, 15, 0, 8, 13, 3, 12, 9, 7, 5, 10, 6, 1, 13, 0, 11, 7, 4, 9, 1, 10, 14, 3, 5, 12, 2, 15, 8, 6, 1, 4, 11, 13, 12, 3, 7, 14, 10, 15, 6, 8, 0, 5, 9, 2, 6, 11, 13, 8, 1, 4, 10, 7, 9, 5, 0, 15, 14, 2, 3, 12, 13, 2, 8, 4, 6, 15, 11, 1, 10, 9, 3, 14, 5, 0, 12, 7, 1, 15, 13, 8, 10, 3, 7, 4, 12, 5, 6, 11, 0, 14, 9, 2, 7, 11, 4, 1, 9, 12, 14, 2, 0, 6, 10, 13, 15, 3, 5, 8, 2, 1, 14, 7, 4, 10, 8, 13, 15, 12, 9, 0, 3, 5, 6, 11];
const SHIFTS: [u8; 16] = [1, 1, 2, 2, 2, 2, 2, 2, 1, 2, 2, 2, 2, 2, 2, 1];
const LETTERS: &[u8; 64] = b"./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// Bit 1 of the tables is the highest of `bits`.
fn permute(v: u64, bits: u32, table: &[u8]) -> u64 {
    table.iter().fold(0, |out, &t| out << 1 | v >> (bits - t as u32) & 1)
}

/// The old Unix `crypt`: eight letters of the password count.
fn crypt(password: &[u8], salt: [u8; 2]) -> String {
    let nth = |c: u8| LETTERS.iter().position(|l| *l == c).expect("a salt of ./0-9A-Za-z");
    let swap = nth(salt[0]) | nth(salt[1]) << 6;
    let mut e = E;
    (0..12).filter(|i| swap >> i & 1 == 1).for_each(|i| e.swap(i, i + 24));
    let key = (0..8).fold(0, |k, i| k << 8 | (password.get(i).copied().unwrap_or(0) as u64 & 0x7f) << 1);
    let cd = permute(key, 64, &PC1);
    let (mut c, mut d) = ((cd >> 28) as u32, cd as u32 & 0xfff_ffff);
    let turn = |v: u32, n: u8| (v << n | v >> (28 - n)) & 0xfff_ffff;
    let keys = SHIFTS.map(|n| {
        (c, d) = (turn(c, n), turn(d, n));
        permute((c as u64) << 28 | d as u64, 56, &PC2)
    });
    let mut block = 0;
    for _ in 0..25 {
        let ip = permute(block, 64, &IP);
        let (mut l, mut r) = ((ip >> 32) as u32, ip as u32);
        for k in keys {
            let x = permute(r as u64, 32, &e) ^ k;
            let s = (0..8).fold(0, |out, i| {
                let six = (x >> (42 - 6 * i)) as usize & 63;
                out << 4 | S[64 * i + 16 * (six >> 4 & 2 | six & 1) + (six >> 1 & 15)] as u64
            });
            (l, r) = (r, l ^ permute(s, 32, &P) as u32);
        }
        block = permute((r as u64) << 32 | l as u64, 64, &FP);
    }
    let wide = (block as u128) << 2;
    let mut out = String::from_utf8(salt.to_vec()).unwrap();
    out.extend((0..11).map(|i| LETTERS[(wide >> (60 - 6 * i)) as usize & 63] as char));
    out
}

pub fn md5(data: &[u8]) -> [u8; 16] {
    const TURNS: [[u32; 4]; 4] = [[7, 12, 17, 22], [5, 9, 14, 20], [4, 11, 16, 23], [6, 10, 15, 21]];
    let mut all = data.to_vec();
    all.push(0x80);
    all.resize((data.len() + 8) / 64 * 64 + 56, 0);
    all.extend((data.len() as u64 * 8).to_le_bytes());
    let mut h = [0x6745_2301u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    for block in all.chunks_exact(64) {
        let w = |i: usize| u32::from_le_bytes(block[4 * i..4 * i + 4].try_into().unwrap());
        let [mut a, mut b, mut c, mut d] = h;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => (b & c | !b & d, i),
                1 => (d & b | !d & c, (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), 7 * i % 16),
            };
            let k = ((i as f64 + 1.0).sin().abs() * 4_294_967_296.0) as u32;
            let new = b.wrapping_add(a.wrapping_add(f).wrapping_add(k).wrapping_add(w(g)).rotate_left(TURNS[i / 16][i % 4]));
            (a, d, c, b) = (d, c, b, new);
        }
        for (h, v) in h.iter_mut().zip([a, b, c, d]) {
            *h = h.wrapping_add(v);
        }
    }
    let mut out = [0; 16];
    out.chunks_exact_mut(4).zip(h).for_each(|(o, v)| o.copy_from_slice(&v.to_le_bytes()));
    out
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// What goes to the hub instead of the password: the weak old hash, and one of the password with that.
pub struct Hashes {
    pub old: String,
    pub new: String,
}

impl Hashes {
    pub fn new(password: &str) -> Hashes {
        let old = crypt(password.as_bytes(), *b"DM");
        let new = hex(&md5(&[password.as_bytes(), old.as_bytes()].concat()));
        Hashes { old, new }
    }
}

/// As DM's `ckey()`.
pub fn ckey(name: &str) -> String {
    name.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect()
}

/// What proves to a server who we are.
#[derive(Clone, PartialEq, Eq)]
pub struct Key {
    /// As the hub writes it.
    pub name: String,
    pub(crate) proof: Vec<u8>,
    pub(crate) install: u32,
    pub(crate) inner: u32,
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Key({}, secret)", self.name)
    }
}

impl Key {
    /// From the text the hub sends, `BEGIN KEY name` and a line of letters.
    pub fn from_block(block: &str, hashes: &Hashes) -> Result<Key, &'static str> {
        let mut lines = block.split('\n').map(|l| l.trim_matches(['\r', ' ', '[', ']']));
        let name = lines.by_ref().find_map(|l| l.strip_prefix("BEGIN KEY ")).ok_or("no key in it")?.trim().to_string();
        let line = lines.next().ok_or("an empty key")?;
        let mut b = unpack(line.as_bytes());
        // Backwards; each byte also hangs on all after it.
        let mut run = 0u8;
        for (i, v) in b.iter_mut().rev().enumerate() {
            let k = hashes.new.as_bytes()[i % 32].wrapping_add((i % 32) as u8);
            *v = v.wrapping_sub(run).wrapping_sub(k);
            run = run.wrapping_add(*v);
        }
        if b.len() < 3 || b[0] != 0 {
            return Err("the key does not fit the password");
        }
        // Parts that need not be there, then the proof, then a few numbers; how many the first letter says.
        let mut rest = &b[1..];
        let skip = |rest: &mut &[u8], n: usize| rest.get(n..).map(|r| *rest = r).ok_or("a key that is cut off");
        if rest.starts_with(b"server: ") {
            let n = rest.iter().position(|c| *c == b'\n').map_or(rest.len(), |n| n + 1);
            skip(&mut rest, n)?;
        }
        if rest.starts_with(b"friends: ") {
            let n = rest.iter().position(|c| *c == 0).map_or(rest.len(), |n| n + 1);
            skip(&mut rest, n)?;
        }
        if rest.starts_with(b"ds: ") {
            skip(&mut rest, 4)?;
            while let Some(id) = rest.get(..2) {
                let id = u16::from_le_bytes([id[0], id[1]]) ^ 0x59b3;
                skip(&mut rest, 2)?;
                if id == 0 {
                    break;
                }
                let n = rest.get(..4).ok_or("a key that is cut off")?;
                let n = u32::from_le_bytes(n.try_into().unwrap()) ^ 0x34ab_c645;
                skip(&mut rest, 4)?;
                skip(&mut rest, n as usize)?;
            }
        }
        if rest.starts_with(b"save: ") || rest.starts_with(b"nave: ") {
            let n = rest.get(6..8).ok_or("a key that is cut off")?;
            let n = u16::from_be_bytes([n[0], n[1]]) as usize;
            skip(&mut rest, 8 + n)?;
        }
        let numbers = match line.as_bytes().first() {
            Some(b'A') => 4,
            Some(b'B') => 8,
            Some(b'C') => 12,
            _ => 13,
        };
        let (proof, numbers) = rest.split_at(rest.len().checked_sub(numbers).ok_or("a key that is cut off")?);
        let n = |at: usize| numbers.get(at..at + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()));
        let (install, inner) = (n(2), n(6));
        if proof.is_empty() || install == 0 || inner == 0 {
            return Err("a key without the numbers that servers ask for");
        }
        Ok(Key { name, proof: proof.to_vec(), install, inner })
    }

    /// The login (0x1a). `cert` is the number this server knows us by, see [`crate::hub::Certificate`].
    pub fn login(&self, who: &Identity, cert: u32) -> Vec<u8> {
        let mut b = vec![0, 0];
        b.extend(&self.proof);
        b.push(0);
        b.extend(cert.to_le_bytes());
        // Which computer, as for a guest, without its sum.
        b.extend(&who.block()[..17]);
        b.push(0x16);
        b.extend([0; 5]);
        b
    }

    pub fn load(file: &Path) -> io::Result<Key> {
        let s = std::fs::read_to_string(file)?;
        let get = |k: &str| s.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('='));
        let read = || {
            let p = get("proof")?;
            let proof = (0..p.len() / 2).map(|i| u8::from_str_radix(p.get(2 * i..2 * i + 2)?, 16).ok()).collect::<Option<Vec<_>>>()?;
            let n = |k| u32::from_str_radix(get(k)?, 16).ok();
            Some(Key { name: get("name")?.into(), proof, install: n("install")?, inner: n("inner")? }).filter(|k| !k.proof.is_empty())
        };
        read().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "not a saved sign-in"))
    }

    /// Nobody else may read it.
    pub fn save(&self, file: &Path) -> io::Result<()> {
        private(file, &format!("name={}\nproof={}\ninstall={:x}\ninner={:x}\n", self.name, hex(&self.proof), self.install, self.inner))
    }
}

/// Write a file that only its owner may read, all of it or nothing.
pub fn private(file: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let new = file.with_extension("new");
    let _ = std::fs::remove_file(&new);
    let mut how = std::fs::OpenOptions::new();
    how.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut how, 0o600);
    io::Write::write_all(&mut how.open(&new)?, text.as_bytes())?;
    std::fs::rename(new, file)
}

/// Lines as of uuencode, but with the lowest six bits first and the bytes of each three in turn.
fn unpack(line: &[u8]) -> Vec<u8> {
    let (mut out, mut at) = (vec![], 2);
    while let Some(&c) = line.get(at) {
        at += 1;
        let mut n = 0x60u8.wrapping_sub(c) as usize;
        if n == 0 || n > 0x3f {
            break;
        }
        while let (Some(g), true) = (line.get(at..at + 4), n > 0) {
            at += 4;
            let g: Vec<u8> = g.iter().map(|c| c.wrapping_sub(0x20)).collect();
            let three = [g[3] << 2 | g[2] >> 4, g[2] << 4 | g[1] >> 2, g[1] << 6 | g[0]];
            out.extend(&three[..n.min(3)]);
            n = n.saturating_sub(3);
        }
    }
    out
}

/// Hide `b` from a passing glance, as the hub wants it; gives the sum that goes behind it. The number to undo it travels in the open:
/// this keeps nothing secret.
pub fn scramble(b: &mut [u8], key: u32) -> u8 {
    b.iter_mut().fold(0u8, |sum, v| {
        let old = *v;
        *v = old.wrapping_add(((key >> (sum & 31)) as u8).wrapping_add(sum));
        sum.wrapping_add(old)
    })
}

/// Scrambled, with its sum behind it.
pub fn seal(b: &mut Vec<u8>, key: u32) {
    let sum = scramble(b, key);
    b.push(sum);
}

pub fn unscramble(b: &mut [u8], key: u32) -> u8 {
    b.iter_mut().fold(0u8, |sum, v| {
        *v = v.wrapping_sub(((key >> (sum & 31)) as u8).wrapping_add(sum));
        sum.wrapping_add(*v)
    })
}

/// The cipher's key after the server has taken our certificate.
pub fn rekey(cert: &str, old: u32) -> u32 {
    let c = cert.as_bytes();
    let digit = |i: usize| c.get(i).and_then(|c| (*c as char).to_digit(16)).unwrap_or(0);
    let digits = 8 * u32::from_str_radix(cert.get(..2).unwrap_or(""), 16).unwrap_or(0);
    let new = if digits == 0 || digits as usize + 2 > c.len() {
        old
    } else {
        (0..8).fold(0, |new, i| new | digit(2 + (((old >> (4 * i)) & 0xff) * digits / 256) as usize) << (4 * i))
    };
    match old.wrapping_add(new) {
        0 => 0x72eb_a290,
        k => k,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A block as the hub makes it: the way back of [`Key::from_block`].
    pub(crate) fn block(name: &str, proof: &[u8], (install, inner): (u32, u32), hashes: &Hashes) -> String {
        let mut b = [&[0], proof, &[0, 0], &install.to_le_bytes(), &inner.to_le_bytes(), &[1, 2, 3]].concat();
        let mut run = 0u8;
        for (i, v) in b.iter_mut().rev().enumerate() {
            let old = *v;
            *v = old.wrapping_add(run).wrapping_add(hashes.new.as_bytes()[i % 32].wrapping_add((i % 32) as u8));
            run = run.wrapping_add(old);
        }
        let mut line = b"xq".to_vec();
        for part in b.chunks(45) {
            line.push(0x60 - part.len() as u8);
            for t in part.chunks(3) {
                let t = [t[0], *t.get(1).unwrap_or(&0), *t.get(2).unwrap_or(&0)];
                line.extend([t[2] & 63, (t[1] & 15) << 2 | t[2] >> 6, (t[0] & 3) << 4 | t[1] >> 4, t[0] >> 2].map(|g| g + 0x20));
            }
        }
        format!("BEGIN KEY {name}\n{}`\n`\nEND KEY\n", String::from_utf8(line).unwrap())
    }

    #[test]
    fn well_known_hashes() {
        assert_eq!(crypt(b"rasmuslerdorf", *b"rl"), "rl.3StKT.4T8M"); // from PHP's manual
        for (text, sum) in [("", "d41d8cd98f00b204e9800998ecf8427e"), ("abc", "900150983cd24fb0d6963f7d28e17f72"), ("message digest", "f96b697d7cb7938d525a2f31aaf161d0"), ("12345678901234567890123456789012345678901234567890123456789012345678901234567890", "57edf4a22be3c955ac49da2e2107b67a")] {
            assert_eq!(hex(&md5(text.as_bytes())), sum);
        }
    }

    /// crypt from glibc, by way of perl.
    #[test]
    fn password_hashes() {
        for (password, old) in [("secret", "DMWh.dJyy54xg"), ("long password here", "DMGIo7fBf9MUM"), ("x", "DMMcdd7OaPcgw"), ("Tr0ub4dor&3", "DMAiwEZj8Y812")] {
            let h = Hashes::new(password);
            assert_eq!((h.old.as_str(), h.new.len()), (old, 32));
            assert_eq!(h.new, hex(&md5(format!("{password}{old}").as_bytes())));
        }
    }

    #[test]
    fn keys_come_out_as_they_went_in() {
        for n in 1..=30 {
            let (h, proof) = (Hashes::new(&format!("made-up-{n}")), (0..n + 13).map(|i| (i * 37 + 11) as u8 * (i % 7 != 3) as u8).collect::<Vec<_>>());
            let k = Key::from_block(&block("Some One", &proof, (7, 9), &h), &h).unwrap();
            assert_eq!((k.name.as_str(), &k.proof, k.install, k.inner), ("Some One", &proof, 7, 9));
            assert!(!format!("{k:?}").contains(&hex(&proof)));
        }
        let h = Hashes::new("right");
        let b = block("A", &[5; 20], (7, 9), &h);
        let wrong = (0..200).filter(|i| Key::from_block(&b, &Hashes::new(&format!("wrong{i}"))).is_err()).count();
        assert!(wrong > 190, "{wrong}");
        assert!(Key::from_block(&block("A", &[5; 20], (0, 9), &h), &h).is_err());
        assert!(Key::from_block("BEGIN KEY A\nxx]!!!!\n", &h).is_err() && Key::from_block("", &h).is_err());
    }

    #[test]
    fn only_for_its_owner() {
        let file = std::env::temp_dir().join(format!("ss13-key-{}/a", std::process::id()));
        let k = Key { name: "Some One".into(), proof: vec![0, 1, 255], install: 7, inner: 0xffff_0000 };
        k.save(&file).unwrap();
        k.save(&file).unwrap();
        assert_eq!(Key::load(&file).unwrap(), k);
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&file).unwrap().permissions()) & 0o777, 0o600);
        std::fs::write(&file, "name=x").unwrap();
        assert!(Key::load(&file).is_err());
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }
}
