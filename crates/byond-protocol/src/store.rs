//! Resource files kept on disk, so that a server we have been on needs to send nothing again.
//!
//! The server names every file it has in 0x0e frames, `[u32 id][u8 kind]` each; a file's number
//! ([`crate::datum::DatumFrame::icon_file`]) is its place in all of them together, and the id is a
//! CRC-32 of its bytes. (The list and the use of the id: fugue, net/respump and net/rscstore.)
use std::path::PathBuf;

/// BYOND's CRC-32: polynomial 0xaf, high bit first, no final inversion.
pub fn id_of(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let t = TABLE.get_or_init(|| std::array::from_fn(|i| (0..8).fold((i as u32) << 24, |c, _| if c >> 31 == 1 { c << 1 ^ 0xaf } else { c << 1 })));
    data.iter().fold(u32::MAX, |c, &b| c << 8 ^ t[((c >> 24) as u8 ^ b) as usize])
}

pub struct Store(PathBuf);

impl Store {
    pub fn open(dir: impl Into<PathBuf>) -> std::io::Result<Store> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir)?;
        Ok(Store(dir))
    }

    /// Only what really is that file: a broken one is as good as none.
    pub fn get(&self, id: u32) -> Option<Vec<u8>> {
        std::fs::read(self.0.join(format!("{id:08x}"))).ok().filter(|d| id_of(d) == id)
    }

    pub fn put(&self, id: u32, data: &[u8]) {
        let to = self.0.join(format!("{id:08x}"));
        if id_of(data) != id || to.exists() {
            return;
        }
        // Two clients may write the same file. Failing is no harm: it is fetched again.
        let part = self.0.join(format!("{id:08x}.{}", std::process::id()));
        if std::fs::write(&part, data).is_ok() {
            let _ = std::fs::rename(part, to);
        }
    }

    /// Takes in every file of a whole .rsc. Returns how many it has.
    pub fn add_rsc(&self, all: &[u8]) -> usize {
        let (mut at, mut n) = (0, 0);
        while let Some(head) = all.get(at..at + 5) {
            let end = at + 5 + u32::from_le_bytes(head[..4].try_into().unwrap()) as usize;
            let Some(entry) = all.get(at..end) else { break };
            if let Some((_, data)) = crate::rsc::unwrap_entry(entry) {
                self.put(id_of(&data), &data);
                n += 1;
            }
            at = end;
        }
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_what_fits_its_id() {
        let dir = std::env::temp_dir().join(format!("store-{}", std::process::id()));
        let s = Store::open(&dir).unwrap();
        let id = id_of(b"icon");
        s.put(id, b"icon");
        s.put(id ^ 1, b"icon");
        assert_eq!(s.get(id).as_deref(), Some(&b"icon"[..]));
        assert_eq!(s.get(id ^ 1), None);
        std::fs::write(dir.join(format!("{id:08x}")), b"icom").unwrap();
        assert_eq!(s.get(id), None, "changed on disk");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
