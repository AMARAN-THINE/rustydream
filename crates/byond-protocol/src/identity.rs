//! Which computer a guest plays from. The server shows it as `client.computer_id`, and a guest's name is `Guest-` and
//! that number. It is made from 16 bytes; the real client takes them from the machine, we draw them once and keep them.
//!
//! Servers may know us by it: our numbers end in [`MARK`], as those of fugue end in 523. A server can then tell an
//! unofficial client from the real one. The layout and the sum are from fugue, net/guest.cpp (Unlicense), and give
//! back the number of a captured login.
use crate::store::id_of;
use std::{io, path::Path};

/// `computer_id % 1000` of everyone who plays with this client.
pub const MARK: u32 = 613;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity([u8; 16]);

impl Identity {
    /// `None` for one that no server takes: the last byte must not be 0.
    pub fn new(b: [u8; 16]) -> Option<Identity> {
        (b[15] != 0).then_some(Identity(b))
    }

    /// Marked, and the same for the same seed.
    pub fn from_seed(seed: u128) -> Identity {
        (0..).map(|n| Identity(seed.wrapping_add(n).to_be_bytes())).find(|i| i.0[15] != 0 && i.computer_id() % 1000 == MARK).unwrap()
    }

    /// The one kept in `file` as 32 hex digits; drawn and written there the first time.
    pub fn load(file: &Path) -> io::Result<Identity> {
        match std::fs::read_to_string(file) {
            Ok(s) => Identity::parse(s.trim()).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "not an identity")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let mut b = [0; 16];
                io::Read::read_exact(&mut std::fs::File::open("/dev/urandom")?, &mut b)?;
                let new = Identity::from_seed(u128::from_be_bytes(b));
                if let Some(dir) = file.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                std::fs::write(file, new.hex() + "\n")?;
                Ok(new)
            }
            Err(e) => Err(e),
        }
    }

    fn parse(s: &str) -> Option<Identity> {
        if s.len() != 32 || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let b: Vec<u8> = (0..16).filter_map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()).collect();
        Identity::new(b.try_into().ok()?)
    }

    fn hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn computer_id(&self) -> u32 {
        id_of(self.hex().as_bytes())
    }

    /// The part of the login that says it.
    pub fn block(&self) -> [u8; 22] {
        let mut b = [0; 22];
        b[0] = 0x7f;
        b[1..17].copy_from_slice(&self.0);
        b[17..21].copy_from_slice(&(self.computer_id() ^ 0x3c20_1960).to_le_bytes());
        b[21] = 0x1a;
        b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kept_and_marked() {
        let dir = std::env::temp_dir().join(format!("ss13-id-{}", std::process::id()));
        let file = dir.join("a/id");
        let one = Identity::load(&file).unwrap();
        assert_eq!((Identity::load(&file).unwrap(), one.computer_id() % 1000), (one, MARK));
        assert_ne!(Identity::load(&dir.join("b/id")).unwrap(), one);
        std::fs::write(&file, "nonsense").unwrap();
        assert!(Identity::load(&file).is_err());
        std::fs::remove_dir_all(dir).unwrap();
        assert!(Identity::new([0; 16]).is_none());
        let b = Identity::from_seed(7).block();
        assert_eq!((b[0], b[21], u32::from_le_bytes(b[17..21].try_into().unwrap()) ^ 0x3c20_1960), (0x7f, 0x1a, Identity::from_seed(7).computer_id()));
    }
}
