//! What the player can see: every object and mob in view, kept up to date from
//! the 0x08 (objects) and 0x07 (mobs) frames. See PROTOCOL.md "Atom lists".
//!
//! Both frames are `[u8 flags][header][10 sections][u8 more]`; a section is `[u8 count]`
//! records and every record starts `[u32 slot][u16 atom id]`. `more` is 1 when the server split
//! an update of over 250 atoms and the next frame continues it.
//!
//! | # | rest of the record |
//! |---|---|
//! | 0 | (nothing): left the view |
//! | 1 | `[u16 x][u16 y][u16 z]` |
//! | 2 | `[u16 slot of the atom above it on the tile, ffff = top][u16 0]` |
//! | 3 | `[u8 dir]` |
//! | 4 | `[u32 datum ref]` appearance, see [`crate::datum`] |
//! | 5 | `[i16 pixel_x][i16 pixel_y][i16 pixel_w][i16 pixel_z]` |
//! | 8 | `[u16 n]` n × `[u8 type][u32 ref]`: vis_contents; type 2 object, 3 mob |
//!
//! The header of 0x07, by flag (all but the sight flags checked live, 2026-12-31; the layout of 40 and 80 is from
//! fugue, proto/dec_s2c_0007_worldstate.cpp, commit 5a1db95, Unlicense):
//! * 02, 04: `[u16][u16]` for x, for y. If either: the eye, `[u8 kind]`, for kind 0 (client.eye is not our mob)
//!   `[u8 type][u32 ref]`, then 17 bytes that end in the f32 step size (32.0) and `[u16 eye x][u16 eye y]`
//! * 08, 10: left, bottom edge of the screen
//! * 20: `[u8 sight]`, if it fits. 40: a value
//! * 80: `[u8 which]` 01 `[u8 see_in_dark]`, 02 `[u8 see_invisible]`, 04 `[u32 sight]`, 08 8 bytes,
//!   10 4 bytes, 20 client.pixel_x, _y, _w, _z, 40 8 bytes
//!
//! Sections 6, 7 and 9 have only been seen empty. A slot is reused after its atom leaves.
use crate::effects::{Holder, Target};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Atom {
    pub id: u16,
    pub x: u16,
    pub y: u16,
    pub z: u16,
    pub above: Option<u16>,
    pub dir: u8,
    pub datum: u32,
    /// pixel_x, pixel_y, pixel_w, pixel_z
    pub pixel: [i16; 4],
    /// Atoms shown where this one is.
    pub vis: Vec<Target>,
}

impl Atom {
    /// Screen objects and atoms inside others have no map position.
    pub fn on_map(&self) -> bool {
        self.x != u16::MAX
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct View {
    /// By slot. Objects and mobs have separate slot numbers.
    pub objs: BTreeMap<u32, Atom>,
    pub mobs: BTreeMap<u32, Atom>,
    /// The eye's tile (0x07 header).
    pub eye: Option<(u16, u16)>,
    /// Left and bottom tile of the screen (0x07 header).
    pub origin: Option<(u16, u16)>,
    /// Which axes of [`origin`] a 0x07 frame actually carried (the 0x08/0x10
    /// flag bits). An axis never carried keeps the parser's default, which is
    /// not a real screen edge — callers should not anchor to it.
    pub origin_axes: (bool, bool),
    /// What our mob can see, once told.
    pub sight: Option<u32>,
    pub see_in_dark: u8,
    pub see_invisible: u8,
    /// Slot of our own mob (0x71).
    pub me: Option<u32>,
    /// Atoms shown on a tile without being there (0xd8).
    pub tile_vis: BTreeMap<(u16, u16), Vec<Target>>,
    /// client.screen (0x76): slots of the objects on it, in the order they came. `None` until told.
    pub screen: Option<Vec<u32>>,
    /// The next frame continues this update: do not draw yet.
    pub more: bool,
}

/// Bits of `mob.sight`.
pub mod sight {
    pub const BLIND: u32 = 1;
    pub const SEE_MOBS: u32 = 4;
    pub const SEE_OBJS: u32 = 8;
    pub const SEE_TURFS: u32 = 16;
    pub const SEE_SELF: u32 = 32;
    pub const SEE_THRU: u32 = 512;
    pub const SEE_BLACKNESS: u32 = 1024;
}

/// Why a frame was not applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewError {
    /// Cut short, or bytes left over. Nothing was changed.
    Malformed,
    /// This section has a layout nobody has decoded. Nothing was changed.
    UnknownSection(u8),
}

struct Rd<'a>(&'a [u8]);
impl<'a> Rd<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], ViewError> {
        let (a, b) = self.0.split_at_checked(n).ok_or(ViewError::Malformed)?;
        self.0 = b;
        Ok(a)
    }
    fn u8(&mut self) -> Result<u8, ViewError> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, ViewError> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, ViewError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    /// Pass over a value of DM. The sizes are from fugue, proto/g3_inview.cpp; only 4 has been seen.
    fn value(&mut self, depth: u8) -> Result<(), ViewError> {
        match self.u8()? {
            1 | 4 => self.take(8).map(drop),
            2 | 3 => self.take(10).map(drop),
            6 => {
                while self.u8()? != 0 {}
                Ok(())
            }
            0x0c | 0x2a => self.take(4).map(drop),
            0x0f if depth > 8 => Err(ViewError::Malformed),
            0x0f => (0..self.u16()?).try_for_each(|_| self.value(depth + 1)),
            _ => Ok(()),
        }
    }
}

impl View {
    /// A 0xd8 frame, read by [`crate::effects::parse`].
    pub fn apply_vis(&mut self, changes: &[(Holder, Vec<Target>)]) {
        for (holder, list) in changes {
            let atom = match *holder {
                Holder::Atom(Target::Obj(n)) => self.objs.get_mut(&n),
                Holder::Atom(Target::Mob(n)) => self.mobs.get_mut(&n),
                Holder::Tile(x, y) => {
                    self.tile_vis.insert((x, y), list.clone());
                    self.tile_vis.retain(|_, l| !l.is_empty());
                    None
                }
                Holder::Atom(_) => None,
            };
            if let Some(a) = atom {
                a.vis = list.clone();
            }
        }
    }

    /// Apply a 0x07 or 0x08 frame, or 0x71, which names our mob.
    pub fn apply(&mut self, type_: u16, payload: &[u8]) -> Result<(), ViewError> {
        let mut r = Rd(payload);
        if type_ == 0x71 {
            self.me = Some(r.u32()?);
            return Ok(());
        }
        if type_ == 0x76 {
            return self.apply_screen(r);
        }
        let flags = r.u8()?;
        // Everything but the atoms, which are only copied once the frame is known to be good.
        let mut new = View { eye: self.eye, origin: self.origin, origin_axes: self.origin_axes, sight: self.sight, see_in_dark: self.see_in_dark, see_invisible: self.see_invisible, me: self.me, ..View::default() };
        if type_ == 0x08 {
            if flags & !0x07 != 0 {
                return Err(ViewError::Malformed);
            }
            // Left and bottom edge of the object window, when they changed.
            r.take(2 * (flags >> 1 & 3).count_ones() as usize)?;
        } else {
            new.header(flags, &mut r)?;
        }
        let old = if type_ == 0x08 { &self.objs } else { &self.mobs };
        // Particles fit almost anything, so they are the second choice.
        let (atoms, more) = sections(&mut Rd(r.0), old.clone(), false).or_else(|e| sections(&mut Rd(r.0), old.clone(), true).map_err(|_| e))?;
        *(if type_ == 0x08 { &mut self.objs } else { &mut self.mobs }) = atoms;
        *self = View { more, objs: std::mem::take(&mut self.objs), mobs: std::mem::take(&mut self.mobs), tile_vis: std::mem::take(&mut self.tile_vis), screen: self.screen.take(), ..new };
        Ok(())
    }

    /// 0x76: records `[u8 what][u16 where it ends, from the start of the frame]`, then for
    /// * 1, taken off: `[u32 place in the list][u16]`
    /// * 2, 3, put there or changed: `[u8 type: 2 object][u32 slot][u16 atom id][u32 datum ref]`
    ///
    /// 0x08 often says the same, but later. (Layout and the meaning of the place from fugue,
    /// proto/dec_s2c_0076_hud.cpp and model/world.cpp; checked against two recorded rounds, 2026-12-31.)
    fn apply_screen(&mut self, mut r: Rd) -> Result<(), ViewError> {
        enum Change {
            Off(usize),
            On(u32, u16, u32),
            Other,
        }
        let (all, mut changes) = (r.0.len(), vec![]);
        while !r.0.is_empty() {
            let (what, end) = (r.u8()?, r.u16()? as usize);
            changes.push(match what {
                1 => {
                    let place = r.u32()? as usize;
                    r.u16()?;
                    Change::Off(place)
                }
                2 | 3 => match (r.u8()?, r.u32()?, r.u16()?, r.u32()?) {
                    (2, slot, id, datum) => Change::On(slot, id, datum),
                    _ => Change::Other,
                },
                _ => return Err(ViewError::Malformed),
            });
            if all - r.0.len() != end {
                return Err(ViewError::Malformed);
            }
        }
        let screen = self.screen.get_or_insert_default();
        for c in changes {
            match c {
                Change::Off(place) if place < screen.len() => drop(screen.remove(place)),
                Change::On(slot, id, datum) => {
                    let a = self.objs.entry(slot).or_default();
                    if a.id != id {
                        *a = Atom { id, dir: 2, x: u16::MAX, y: u16::MAX, z: u16::MAX, ..Atom::default() };
                    }
                    a.datum = datum;
                    if !screen.contains(&slot) {
                        screen.push(slot);
                    }
                }
                Change::Off(_) | Change::Other => {}
            }
        }
        Ok(())
    }

    /// Is this object, which has no place on the map, on the screen?
    pub fn on_screen(&self, slot: u32) -> bool {
        self.screen.as_ref().is_none_or(|s| s.contains(&slot))
    }

    /// What comes before the atoms in 0x07.
    fn header(&mut self, flags: u8, r: &mut Rd) -> Result<(), ViewError> {
        if flags & 0x06 != 0 {
            r.take(4 * (flags >> 1 & 3).count_ones() as usize)?;
            if r.u8()? == 0 {
                r.take(5)?;
            }
            // How it looks (u8), two sets of flags (u32), glide_size and step_size (f32) of what the eye is on.
            r.take(13)?;
            let step = f32::from_bits(r.u32()?);
            if !(0.0..=4096.0).contains(&step) {
                return Err(ViewError::Malformed);
            }
            self.eye = Some((r.u16()?, r.u16()?));
        }
        let mut o = self.origin.unwrap_or_default();
        if flags & 0x08 != 0 {
            o.0 = r.u16()?;
            self.origin_axes.0 = true;
        }
        if flags & 0x10 != 0 {
            o.1 = r.u16()?;
            self.origin_axes.1 = true;
        }
        if flags & 0x18 != 0 {
            self.origin = Some(o);
        }
        if flags & 0x20 != 0 {
            self.sight = Some(r.u8()?.into());
        }
        if flags & 0x40 != 0 {
            r.value(0)?;
        }
        if flags & 0x80 != 0 {
            let which = r.u8()?;
            if which & 1 != 0 {
                self.see_in_dark = r.u8()?;
            }
            if which & 2 != 0 {
                self.see_invisible = r.u8()?;
            }
            if which & 4 != 0 {
                self.sight = Some(r.u32()?);
            }
            for (bit, n) in [(8, 8), (0x10, 4), (0x20, 8), (0x40, 8)] {
                r.take(if which & bit != 0 { n } else { 0 })?;
            }
        }
        Ok(())
    }
}

type Atoms = BTreeMap<u32, Atom>;

/// `[u8 type][u32 ref]` in a vis_contents list.
pub(crate) fn vis_target(b: &[u8]) -> Option<Target> {
    let n = u32::from_le_bytes(b.get(1..5)?.try_into().ok()?);
    match b[0] {
        2 => Some(Target::Obj(n)),
        3 => Some(Target::Mob(n)),
        _ => None,
    }
}

/// The ten sections and the `more` byte, applied to `atoms`.
fn sections(r: &mut Rd, mut atoms: Atoms, particles: bool) -> Result<(Atoms, bool), ViewError> {
    for section in 0..10u8 {
        let n = r.u8()?;
        if section == 9 && n > 0 {
            if !particles {
                return Err(ViewError::UnknownSection(9));
            }
            // Particles, not decoded. They come last, so only the final `more` byte matters.
            r.take(r.0.len().saturating_sub(1))?;
            break;
        }
        for _ in 0..n {
            if section == 7 {
                return Err(ViewError::UnknownSection(section));
            }
            let (slot, id) = (r.u32()?, r.u16()?);
            if section == 0 {
                if atoms.get(&slot).is_some_and(|a| a.id == id) {
                    atoms.remove(&slot);
                }
                continue;
            }
            let a = atoms.entry(slot).or_default();
            if a.id != id {
                *a = Atom { id, dir: 2, ..Atom::default() };
            }
            match section {
                1 => (a.x, a.y, a.z) = (r.u16()?, r.u16()?, r.u16()?),
                2 => {
                    a.above = Some(r.u16()?).filter(|&s| s != u16::MAX);
                    r.u16()?;
                }
                3 => a.dir = r.u8()?,
                4 => a.datum = r.u32()?,
                5 => {
                    for p in &mut a.pixel {
                        *p = r.u16()? as i16;
                    }
                }
                6 => drop(r.take(8)?), // 4 x i16, only seen as 0, 0, 4, 4 on a moving object
                _ => {
                    let n = r.u16()? as usize;
                    a.vis = r.take(5 * n)?.chunks_exact(5).filter_map(vis_target).collect();
                }
            }
        }
    }
    let more = r.u8()?;
    if more > 1 || !r.0.is_empty() {
        return Err(ViewError::Malformed);
    }
    Ok((atoms, more == 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }
    // Captured from DreamDaemon 516.1694, 2026-12-30: one npc's life, then two objects on one tile.
    const NPC: &[&str] = &[
        "01000101000000020015001300000001010000000200ffff0000010100000002000201010000000200050000000101000000020000000000000000000000000000",
        "01000101000000020016001300000001010000000200ffff00000000000000000000",
        "0100000001010000000200080101000000020006000000000000000000",
        "010000000000010100000002000500f9ff030000000000000000",
    ];
    const OBJS: &[&str] = &[
        "01000100000000030014001400000001000000000300ffff00000100000000030002010000000003000a0000000100000000030000000000000000000000000000",
        "0100010100000004001400140000000200000000030001000000010000000400ffff00000101000000040002010100000004000b0000000101000000040000000000000000000000000000",
    ];
    const WALK: &str = "0b14001400010306020000000000000000000000000042140013000d00000106000000150014001300000001060000001500ffff00000106000000150004010600000015001a000000000000000000";

    /// Two hands swapped, and a button taken away. From a round on Goonstation, 2026-12-31.
    #[test]
    fn screen() {
        let mut v = View::default();
        v.apply(0x76, &hex("030e00024cc1030092e4d2060000031c000248c1030093e4de010000")).unwrap();
        assert_eq!(v.screen, Some(vec![0x3c14c, 0x3c148]));
        let left = &v.objs[&0x3c14c];
        assert_eq!((left.id, left.datum, left.on_map()), (0xe492, 0x6d2, false));
        v.apply(0x76, &hex("030e00024cc1030092e437200000")).unwrap();
        assert_eq!((v.objs[&0x3c14c].datum, v.screen.as_ref().unwrap().len()), (0x2037, 2));
        v.apply(0x76, &hex("010900000000000100")).unwrap();
        assert!(!v.on_screen(0x3c14c) && v.on_screen(0x3c148));
        // Beyond the end: nothing. Cut short: an error, and nothing changed.
        v.apply(0x76, &hex("010900680000000100")).unwrap();
        assert!(v.apply(0x76, &hex("0109000000000001")).is_err() && v.on_screen(0x3c148));
    }

    /// 2026-12-31, walkworld on DreamDaemon 516.1694 while walking east: the
    /// first 0x07 with an origin, flags 0x0b — eye (8,2), origin x = 1, and
    /// no origin y (the frame carries only the axis that moved).
    #[test]
    fn walkworld_origin_frame_is_x_only() {
        let mut v = View::default();
        v.apply(7, &hex("0b08000800010306020000000000000000000000000042080002000100000100000000010008000200000001000000000100ffff00000000000000000000")).unwrap();
        assert_eq!((v.eye, v.origin, v.origin_axes), (Some((8, 2)), Some((1, 0)), (true, false)));
    }

    #[test]
    fn spawning_in_a_goonstation_round() {
        let mut v = View::default();
        v.apply(7, &hex("df82008200cb00cb000103464a20440000000000000000000000428200cb007600c20004940000004e090000042004000001630100006a180434000000e9fc8000cd000000350000009bfe8000cf0000003700000006027d00d400000092010000c2828200cb0000000434000000e9fcffff0000350000009bfeffff0000370000000602ffff000092010000c282ffff00000434000000e9fc02350000009bfe023700000006020292010000c282040434000000e9fc52360000350000009bfe55590000370000000602ee36000092010000c28276cf00000434000000e9fc0000000000000000350000009bfe0000000000000000370000000602000000000000000092010000c282000000000000000000000434000000e9fc0100025ffa0100350000009bfe010002fefb01003700000006020100026cff010092010000c28201000225f502000000")).unwrap();
        assert_eq!((v.eye, v.origin, v.mobs.len(), v.more), (Some((0x82, 0xcb)), Some((0x76, 0xc2)), 4, false));
        // section 9 (cut short here), then `more`
        v.apply(8, &hex("010000000000000000000282fa010017fd7f060a0001")).unwrap();
        assert!(v.more);
    }

    #[test]
    fn captured_npc() {
        let mut v = View::default();
        for f in NPC {
            v.apply(7, &hex(f)).unwrap();
        }
        assert_eq!(v.mobs[&1], Atom { id: 2, x: 0x16, y: 0x13, z: 0, above: None, dir: 8, datum: 6, pixel: [5, -7, 3, 0], vis: vec![] });
    }

    /// `npc.vis_contents += obj`, then `-=`.
    #[test]
    fn captured_vis_contents() {
        let mut v = View::default();
        v.apply(7, &hex("01000000000000000001010000000300010002000000000000")).unwrap();
        assert_eq!(v.mobs[&1].vis, [Target::Obj(0)]);
        v.apply(7, &hex("0100000000000000000101000000030000000000")).unwrap();
        assert!(v.mobs[&1].vis.is_empty());
    }

    #[test]
    fn captured_objects() {
        let mut v = View::default();
        for f in OBJS {
            v.apply(8, &hex(f)).unwrap();
        }
        assert_eq!((v.objs[&0].above, v.objs[&1].above, v.objs[&1].datum), (Some(1), None, 11));
        // removed from the view, then an unrelated id in the same slot is left alone
        v.apply(8, &hex("010100000000030000000000000000000000")).unwrap();
        assert!(!v.objs.contains_key(&0));
        v.apply(8, &hex("010101000000090000000000000000000000")).unwrap();
        assert!(v.objs.contains_key(&1));
    }

    #[test]
    fn captured_walk_moves_the_eye() {
        let mut v = View::default();
        v.apply(7, &hex(WALK)).unwrap();
        v.origin = Some((12, 12));
        v.apply(7, &hex(WALK)).unwrap();
        assert_eq!((v.eye, v.origin, v.mobs[&6].x, v.mobs[&6].dir), (Some((0x14, 0x13)), Some((13, 12)), 0x14, 4));
    }

    #[test]
    fn split_update_sets_more() {
        let mut v = View::default();
        v.apply(8, &hex("010100000000030000000000000000000001")).unwrap();
        assert!(v.more);
        v.apply(8, &hex("010000000000000000000000")).unwrap();
        assert!(!v.more);
    }

    /// DreamDaemon 516.1694, re/vehworld and re/eyeworld: client.eye on a vehicle, one's own mob inside it or not.
    #[test]
    fn captured_eye_on_a_vehicle() {
        for (what, frame, eye) in [
            ("boarding", "0705000600050006000002000000003006000000000000000000000000000042050005000100000000010000000000000000000000", (5, 5)),
            ("a pod", "0702000600020006000002000000003004020000000000000000000000000042050005000000000000000000000000", (5, 5)),
            ("another", "07020006000200060000020100000030040200000000000000000000000000420b000b000000000000000000000000", (11, 11)),
            ("oneself", "070200060002000600013006000000000000000000000000000042020002000000000000000000000000", (2, 2)),
        ] {
            let mut v = View::default();
            v.apply(7, &hex(frame)).unwrap();
            assert_eq!(v.eye, Some(eye), "{what}");
            // step_size 16 instead of 32: also a vehicle.
            let mut v = View::default();
            v.apply(7, &hex(&frame.replacen("00000042", "00008041", 1))).unwrap();
            assert_eq!(v.eye, Some(eye), "{what}, half steps");
        }
    }

    /// Our own mob when joining Goonstation.
    #[test]
    fn captured_goonstation_login() {
        let mut v = View::default();
        v.apply(7, &hex("cf200120010800080001030048204400000000000000000000004220010800170104a30000005909000077020030040000000000000000000000000000000000002b012b0100018401000017e0200108000100018401000017e0ffff0000018401000017e002018401000017e0fbb30000018401000017e000000000000000000000018401000017e00100026e7103000000")).unwrap();
        assert_eq!((v.eye, v.origin, v.mobs.len()), (Some((288, 8)), Some((279, 0)), 1));
        assert_eq!((v.sight, v.see_in_dark), (Some(sight::SEE_TURFS | sight::SEE_SELF | sight::SEE_BLACKNESS), 2));
    }

    /// DreamDaemon 516.1694, 2026-12-31: what `M.sight = ..`, see_in_dark, see_invisible and client.eye send.
    #[test]
    fn captured_sight() {
        let mut v = View::default();
        // Joining a world where nothing was changed.
        let login = "ff1300130013001300010306000000000000000000000000000042130013000c000c0000040000000001000000730200000000000000000000000000000000003b003b00000100000000010013001300000001000000000100ffff0000010000000001000201000000000100040000000100000000010000000000000000000000000000";
        v.apply(7, &hex(login)).unwrap();
        assert_eq!((v.sight, v.see_in_dark, v.see_invisible, v.eye), (Some(0), 2, 0, Some((19, 19))));
        for (frame, sight, dark, invisible) in [
            ("21100000000000000000000000", sight::SEE_TURFS, 2, 0),
            ("81041c0600000000000000000000000000", 4 | 8 | 16 | sight::SEE_THRU | sight::SEE_BLACKNESS, 2, 0),
            ("21200000000000000000000000", sight::SEE_SELF, 2, 0),
            ("21010000000000000000000000", sight::BLIND, 2, 0),
            ("21000000000000000000000000", 0, 2, 0),
            ("8101080000000000000000000000", 0, 8, 0),
            ("8102320000000000000000000000", 0, 8, 50),
        ] {
            v.apply(7, &hex(frame)).unwrap();
            assert_eq!((v.sight, v.see_in_dark, v.see_invisible), (Some(sight), dark, invisible), "{frame}");
        }
        // The eye on an object, then on a turf.
        v.apply(7, &hex("1f1300180013001500000201000000031c0000000000000000000000000000421800150011000e000000000000000000000000")).unwrap();
        assert_eq!((v.eye, v.origin), (Some((24, 21)), Some((17, 14))));
        v.apply(7, &hex("1f1300090013000900000125020000040400000000000000000000000000004209000900020002000100000000010000000000000000000000")).unwrap();
        assert_eq!((v.eye, v.origin, v.see_invisible), (Some((9, 9)), Some((2, 2)), 50));
        v.apply(0x71, &hex("01000000")).unwrap();
        assert_eq!(v.me, Some(1));
    }

    #[test]
    fn cut_frames_change_nothing() {
        for (t, f) in [(7, WALK), (7, NPC[0]), (8, OBJS[1])] {
            let b = hex(f);
            for n in 0..b.len() {
                let mut v = View::default();
                assert_eq!((v.apply(t, &b[..n]), &v), (Err(ViewError::Malformed), &View::default()), "{f} cut to {n}");
            }
            assert_eq!(View::default().apply(t, &[&b[..], &[0]].concat()), Err(ViewError::Malformed));
        }
    }
}
