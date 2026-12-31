//! The floor: which turf datum lies on each tile of the server's map window.
//! See PROTOCOL.md "Map tiles". Coordinates are display ones (BYOND's minus 1).
//!
//! * 0x3e `[u16 map w][u16 map h][u16 window w][u16 window h]...`
//! * 0x61 `[u16 x0][u16 y0][u16 z][tiles]`: the whole window, row by row from the bottom.
//! * 0x14 same header, after the window moved: only tiles that were outside the old window.
//! * 0x20 after each 0x61 or 0x14, for the same tiles: `[tiles, as area indexes][u16 n]`
//!   n × `[u32 area index][u32 datum]`, the areas not seen before.
//! * 0xf1 `[u16 n]` n × `[u32 y*map_w+x]`, then their turfs, then their area indexes, both
//!   packed like `tiles`: changed tiles. Then, if any area is new or looks different, `[u16 n]` n × `[u32 area index][u32 datum]`.
//!
//! `tiles` is a list of u32 turf datum refs; `ffffffff n` repeats the last ref n + 1 more times.
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TileGrid {
    pub map: (u16, u16),
    /// Window size asked for by the server; the map can be smaller.
    pub window: (u16, u16),
    pub origin: (u16, u16),
    pub z: u16,
    /// Turf datum ref by (x, y), only inside the window.
    pub turfs: BTreeMap<(u16, u16), u32>,
    /// Area index by tile, and datum ref by area index.
    pub areas: BTreeMap<(u16, u16), u32>,
    pub area_datums: BTreeMap<u32, u32>,
    /// The tiles of the last 0x61 or 0x14; the 0x20 after it is about these.
    last: Vec<(u16, u16)>,
}

fn u16s(p: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(p.get(i..i + 2)?.try_into().ok()?))
}
fn u32s(p: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(p.get(i..i + 4)?.try_into().ok()?))
}

/// Expand a list of `want` tiles; also returns what follows it.
fn expand(mut p: &[u8], want: usize) -> Option<(Vec<u32>, &[u8])> {
    let mut out: Vec<u32> = Vec::with_capacity(want);
    // A run that ends the list comes after the last tile it repeats.
    while out.len() < want {
        let v = u32s(p, 0)?;
        p = &p[4..];
        if v == u32::MAX {
            let (&n, rest) = p.split_first()?;
            p = rest;
            let last = *out.last()?;
            out.extend(std::iter::repeat_n(last, n as usize + 1));
        } else {
            out.push(v);
        }
        if out.len() > want {
            return None;
        }
    }
    Some((out, p))
}

impl TileGrid {
    /// Window size after clipping to the map.
    fn size(&self) -> (u16, u16) {
        (self.window.0.min(self.map.0), self.window.1.min(self.map.1))
    }

    fn cells(&self, origin: (u16, u16)) -> impl Iterator<Item = (u16, u16)> {
        let (w, h) = self.size();
        (0..h).flat_map(move |y| (0..w).map(move |x| (origin.0.saturating_add(x), origin.1.saturating_add(y))))
    }

    /// Apply one frame. `None`: not a tile frame, or malformed (then nothing changes).
    pub fn apply(&mut self, type_: u16, p: &[u8]) -> Option<()> {
        match type_ {
            0x3e => {
                let v: Vec<u16> = (0..4).map(|i| u16s(p, i * 2)).collect::<Option<_>>()?;
                // Windows are a few dozen tiles wide; refuse sizes that would only burn memory.
                if v.iter().any(|&n| n == 0) || v[2] > 512 || v[3] > 512 {
                    return None;
                }
                self.map = (v[0], v[1]);
                self.window = (v[2], v[3]);
            }
            0x61 | 0x14 => {
                let origin = (u16s(p, 0)?, u16s(p, 2)?);
                let z = u16s(p, 4)?;
                let fresh = type_ == 0x61 || z != self.z;
                let new: Vec<_> = self.cells(origin).filter(|c| fresh || !self.turfs.contains_key(c)).collect();
                let (refs, rest) = expand(&p[6..], new.len())?;
                if !rest.is_empty() {
                    return None;
                }
                let (w, h) = self.size();
                let inside = |c: &(u16, u16)| c.0 >= origin.0 && c.1 >= origin.1 && c.0 - origin.0 < w && c.1 - origin.1 < h;
                self.turfs.retain(|c, _| !fresh && inside(c));
                self.areas.retain(|c, _| !fresh && inside(c));
                self.turfs.extend(new.iter().copied().zip(refs));
                self.last = new;
                self.origin = origin;
                self.z = z;
            }
            0x20 => {
                let whole = |rest: &[u8]| u16s(rest, 0).is_some_and(|n| rest.len() == 2 + 8 * n as usize);
                // On its own it has no tiles: known areas that look different now.
                let (areas, rest) = expand(p, self.last.len()).filter(|e| whole(e.1)).or_else(|| (p.len() > 2 && whole(p)).then_some((vec![], p)))?;
                self.areas.extend(self.last.iter().copied().zip(areas));
                for r in rest[2..].chunks_exact(8) {
                    self.area_datums.insert(u32s(r, 0)?, u32s(r, 4)?);
                }
            }
            0xf1 => {
                let n = u16s(p, 0)? as usize;
                let at = p.get(2..2 + 4 * n)?;
                let (turfs, rest) = expand(&p[2 + 4 * n..], n)?;
                let (areas, rest) = expand(rest, n)?;
                let looks = if rest.is_empty() { rest } else { rest.get(2..).filter(|l| u16s(rest, 0).is_some_and(|n| l.len() == 8 * n as usize))? };
                if self.map.0 == 0 {
                    return None;
                }
                for r in looks.chunks_exact(8) {
                    self.area_datums.insert(u32s(r, 0)?, u32s(r, 4)?);
                }
                for ((r, turf), area) in at.chunks_exact(4).zip(turfs).zip(areas) {
                    let i = u32s(r, 0)?;
                    let w = self.map.0 as u32;
                    let at = ((i % w) as u16, (i / w).min(u16::MAX as u32) as u16);
                    if let Some(t) = self.turfs.get_mut(&at) {
                        *t = turf;
                        self.areas.insert(at, area);
                    }
                }
            }
            _ => return None,
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }
    fn grid(size: &str, tiles: &str) -> TileGrid {
        let mut g = TileGrid::default();
        g.apply(0x3e, &hex(size)).unwrap();
        g.apply(0x61, &hex(tiles)).unwrap();
        g
    }
    // Frames captured from DreamDaemon 516.1694, 2026-12-30.
    const S7: &str = "07000700090009000b000b00070007000200020002000200";

    #[test]
    fn captured_windows() {
        let g = grid(S7, "00000000000000000000ffffffff2f");
        assert_eq!((g.turfs.len(), g.turfs.values().all(|&r| r == 0)), (49, true));
        // 5 wide, 9 high
        let g = grid("0500090007000b0009000d00050009000200020002000200", "00000000000000000000ffffffff2b");
        assert_eq!((g.turfs.len(), g.turfs.contains_key(&(4, 8)), g.turfs.contains_key(&(5, 0))), (45, true, false));
        // one odd turf at BYOND (3,2)
        let g = grid(S7, "00000000000000000000ffffffff070200000000000000ffffffff25");
        assert_eq!(g.turfs.iter().filter(|(_, &r)| r == 2).map(|(c, _)| *c).collect::<Vec<_>>(), vec![(2, 1)]);
        // 40x40 map: runs longer than one count byte, 23x23 window
        let g = grid("28002800170017000f000f000b000b000200020002000200", "00000000000000000000fffffffffe00000000fffffffffe00000000ffffffff0f");
        assert_eq!(g.turfs.len(), 23 * 23);
    }

    #[test]
    fn captured_areas() {
        let mut g = grid("3c003c00170017000f000f000b000b000200020002000200", "08000800000000000000fffffffffe00000000fffffffffe00000000ffffffff0f");
        let f = hex("00000000fffffffffe00000000fffffffffe00000000ffffffff0f01000000000001000000");
        assert!((0..f.len()).all(|n| g.clone().apply(0x20, &f[..n]).is_none()));
        g.apply(0x20, &f).unwrap();
        assert_eq!((g.areas.len(), g.areas[&(30, 30)], g.area_datums[&0]), (529, 0, 1));
    }

    #[test]
    fn changed_tile() {
        let mut g = grid(S7, "00000000000000000000ffffffff2f");
        g.apply(0xf1, &hex("0100090000000300000000000000")).unwrap();
        assert_eq!((g.turfs[&(2, 1)], g.turfs[&(1, 1)]), (3, 0));
        // six at once, from Goonstation: three turfs, a repeat, one area
        g.map = (300, 300);
        g.turfs.insert((200, 167), 0);
        g.apply(0xf1, &hex("06007cc400007dc400007ec40000a8c50000a9c50000aac50000020401005e0701005e070100a2bc0000c7bf0000ffffffff0000000000ffffffff04")).unwrap();
        assert_eq!((g.turfs[&(200, 167)], g.areas[&(200, 167)]), (0x10402, 0));
    }

    /// From a Goonstation round: not after a 0x61 or 0x14, only a new look for one area.
    #[test]
    fn captured_area_change() {
        let mut g = TileGrid::default();
        g.last = vec![(1, 1), (2, 1), (3, 1)];
        g.apply(0x20, &hex("01006000000012090000")).unwrap();
        assert_eq!((g.area_datums[&0x60], g.areas.len()), (0x912, 0));
    }

    /// DreamDaemon 516.1694, 2026-12-31: a tile goes to a new area, then `area.luminosity = 1`.
    #[test]
    fn captured_new_area() {
        let mut g = grid("3c003c00170017000f000f000b000b000200020002000200", "08000800000000000000fffffffffe00000000fffffffffe00000000ffffffff0f");
        let f = hex("01008804000000000000010000000100010000000c000000");
        assert!((0..f.len()).filter(|&n| n != 14).all(|n| g.clone().apply(0xf1, &f[..n]).is_none()));
        g.apply(0xf1, &f).unwrap();
        assert_eq!((g.areas[&(20, 19)], g.area_datums[&1]), (1, 12));
        g.apply(0xf1, &hex("00000100010000000d000000")).unwrap();
        assert_eq!(g.area_datums[&1], 13);
    }

    #[test]
    fn malformed_frames_change_nothing() {
        let g = grid(S7, "00000000000000000000ffffffff2f");
        let ok = hex("00000000000000000000ffffffff2f");
        for n in 0..ok.len() {
            let mut h = g.clone();
            assert_eq!(h.apply(0x61, &ok[..n]), None);
            assert_eq!(h, g);
        }
        for bad in ["000000000000ffffffff30", "00000000000000000000ffffffff30", "00000000000000000000ffffffff2e"] {
            let mut h = g.clone();
            assert_eq!((h.apply(0x61, &hex(bad)), h == g), (None, true), "{bad}");
        }
    }
}
