//! 0x26: one appearance (icon, state, colour, layer, overlays, ...). Atoms, overlays and the
//! client refer to it by number. Layout found by changing one DM variable at a time, see
//! PROTOCOL.md "Appearances".
//!
//! ```text
//! [u32 ref][name z][desc z][u32 icon][icon_state z][text z][maptext z]
//! [i16 maptext_width][.._height][.._x][.._y][u8 dir][u32 bits]
//! 3 x pointer (mouse over, drag, drop): [u8 kind], and [u32 icon] if kind is 2
//! [u32 ?, ffff = none]
//! [u16 n][n x u16 verb][u16 n][n x u32 overlay][u16 n][n x u32 underlay]
//! [f32 layer][screen_loc z][flags][one field per flag, lowest first]
//! ```
//! `flags` is one byte, and three more if its bit 80 is set. Filters have flags of the same kind.

#[derive(Debug, Clone, PartialEq)]
pub struct Filter {
    /// BYOND filter number: 1 blur, 2 outline, 3 drop_shadow, 4 motion_blur, 5 wave, 6 ripple,
    /// 7 alpha, 8 displace, 9 color, 10 radial_blur, 11 angular_blur, 12 rays, 13 layer, 14 bloom.
    pub kind: u8,
    pub size: Option<f32>,
    pub color: Option<[u8; 4]>,
    pub x: f32,
    pub y: f32,
    /// Offset; the radius of a ripple.
    pub offset: Option<f32>,
    pub flags: u16,
    /// Repeat of a ripple, density of rays.
    pub density: Option<f32>,
    pub icon: Option<u32>,
    pub render_source: String,
    pub matrix: Option<[f32; 20]>,
    /// Falloff of a ripple, threshold of rays.
    pub threshold: Option<f32>,
    pub factor: Option<f32>,
    pub blend_mode: u8,
    pub transform: Option<[f32; 6]>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DatumFrame {
    pub reference: u32,
    pub name: String,
    pub desc: String,
    /// Index into the resource files; `None` when there is no icon.
    pub icon_file: Option<u32>,
    pub icon_state: String,
    /// The `text` variable. NOT the type: "o" and "m" are only its usual values.
    pub text: String,
    pub maptext: String,
    /// width, height, x, y
    pub maptext_box: [i16; 4],
    pub dir: u8,
    /// Opacity 1, density 2, 4 nearly always, mouse_opacity 3000, animate_movement c000,
    /// appearance_flags from bit 21 up; see the getters.
    pub bits: u32,
    /// Verb numbers it offers, defined by earlier 0x11 frames.
    pub verbs: Vec<u32>,
    /// Appearances drawn on top and underneath, first added first.
    pub overlays: Vec<u32>,
    pub underlays: Vec<u32>,
    /// Negative (FLOAT_LAYER) in overlays: that of the owner.
    pub layer: f32,
    pub screen_loc: String,
    pub luminosity: u8,
    pub invisibility: u8,
    /// pixel_x, _y, _w, _z. Only overlays have them here; atoms in 0x07 and 0x08.
    pub pixel: [i16; 4],
    pub glide_size: f32,
    /// a, b, c, d, e, f as in DM's matrix()
    pub transform: Option<[f32; 6]>,
    /// Alpha included.
    pub color: [u8; 4],
    pub blend_mode: u8,
    /// `None`: FLOAT_PLANE, that of the owner.
    pub plane: Option<i16>,
    pub matrix: Option<[f32; 20]>,
    pub filters: Vec<Filter>,
    pub render_source: String,
    pub render_target: String,
    pub vis_flags: u16,
}

impl DatumFrame {
    pub fn density(&self) -> bool {
        self.bits & 2 != 0
    }
    pub fn opacity(&self) -> bool {
        self.bits & 1 != 0
    }
    /// 0 ignores the mouse, 1 where the icon is not clear, 2 all of the icon.
    pub fn mouse_opacity(&self) -> u8 {
        [1, 2, 0, 0][(self.bits >> 12 & 3) as usize]
    }
    /// RESET_COLOR 2, RESET_TRANSFORM 8, KEEP_TOGETHER 32, PLANE_MASTER 128, ...
    /// Made with a direction of its own. Any other overlay faces as what it is on.
    /// (From fugue, shell/sceneappearance.h.)
    pub fn fixed_dir(&self) -> bool {
        self.bits & 0x20000 != 0
    }

    pub fn appearance_flags(&self) -> u16 {
        (self.bits >> 21) as u16
    }
}

struct Rd<'a>(&'a [u8]);
impl Rd<'_> {
    fn n<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (a, b) = self.0.split_first_chunk::<N>()?;
        self.0 = b;
        Some(*a)
    }
    fn u8(&mut self) -> Option<u8> {
        self.n::<1>().map(|b| b[0])
    }
    fn u16(&mut self) -> Option<u16> {
        self.n().map(u16::from_le_bytes)
    }
    fn i16(&mut self) -> Option<i16> {
        self.n().map(i16::from_le_bytes)
    }
    fn u32(&mut self) -> Option<u32> {
        self.n().map(u32::from_le_bytes)
    }
    fn f32(&mut self) -> Option<f32> {
        self.n().map(f32::from_le_bytes)
    }
    fn floats<const N: usize>(&mut self) -> Option<[f32; N]> {
        let mut out = [0.0; N];
        for f in &mut out {
            *f = self.f32()?;
        }
        Some(out)
    }
    fn z(&mut self) -> Option<String> {
        let end = self.0.iter().position(|&b| b == 0)?;
        let s = crate::text::plain(&self.0[..end]);
        self.0 = &self.0[end + 1..];
        Some(s)
    }
    fn list<T>(&mut self, mut item: impl FnMut(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        (0..self.u16()?).map(|_| item(self)).collect()
    }
    fn icon(&mut self) -> Option<Option<u32>> {
        self.u32().map(|i| Some(i).filter(|&i| i != 0xffff))
    }
    /// Little-endian, without bit 80. `known` are the bits we can read.
    fn flags(&mut self, known: u32) -> Option<u32> {
        let mut f = self.u8()? as u32;
        if f & 0x80 != 0 {
            let [a, b, c] = self.n()?;
            f = u32::from_le_bytes([f as u8 & 0x7f, a, b, c]);
        }
        (f & !known == 0).then_some(f)
    }
    fn filter(&mut self) -> Option<Filter> {
        let kind = self.u8()?;
        self.u8()?; // 1 in every filter seen
        self.u32()?; // number of its name
        let f = self.flags(0x7f7f)?;
        let on = |bit: u32| f & bit != 0;
        Some(Filter {
            kind,
            size: if on(1) { Some(self.f32()?) } else { None },
            color: if on(2) { Some(self.n()?) } else { None },
            x: if on(4) { self.f32()? } else { 0.0 },
            y: if on(8) { self.f32()? } else { 0.0 },
            offset: if on(0x10) { Some(self.f32()?) } else { None },
            flags: if on(0x20) { self.u16()? } else { 0 },
            density: if on(0x40) { Some(self.f32()?) } else { None },
            icon: if on(0x100) { self.icon()? } else { None },
            render_source: if on(0x200) { self.z()? } else { String::new() },
            matrix: if on(0x400) { Some(self.floats()?) } else { None },
            threshold: if on(0x800) { Some(self.f32()?) } else { None },
            factor: if on(0x1000) { Some(self.f32()?) } else { None },
            blend_mode: if on(0x2000) { self.u8()? } else { 0 },
            transform: if on(0x4000) && self.u8()? != 0 { Some(self.floats()?) } else { None },
        })
    }
}

/// Read a 0x26 payload; `None` if it is cut short, has bytes left over or a flag nobody has decoded.
pub fn parse(payload: &[u8]) -> Option<DatumFrame> {
    parse_as(payload, false)
}

/// `wide`: the server uses four bytes for a verb's number.
pub fn parse_as(payload: &[u8], wide: bool) -> Option<DatumFrame> {
    let r = &mut Rd(payload);
    let mut d = DatumFrame {
        reference: r.u32()?,
        name: r.z()?,
        desc: r.z()?,
        icon_file: r.icon()?,
        icon_state: r.z()?,
        text: r.z()?,
        maptext: r.z()?,
        maptext_box: [r.i16()?, r.i16()?, r.i16()?, r.i16()?],
        dir: r.u8()?,
        bits: r.u32()?,
        verbs: vec![],
        overlays: vec![],
        underlays: vec![],
        layer: 0.0,
        screen_loc: String::new(),
        luminosity: 0,
        invisibility: 0,
        pixel: [0; 4],
        glide_size: 0.0,
        transform: None,
        color: [255; 4],
        blend_mode: 0,
        plane: Some(0),
        matrix: None,
        filters: vec![],
        render_source: String::new(),
        render_target: String::new(),
        vis_flags: 0,
    };
    for _ in 0..3 {
        if r.u8()? == 2 {
            r.u32()?;
        }
    }
    r.u32()?;
    d.verbs = if wide { r.list(Rd::u32)? } else { r.list(Rd::u16)?.into_iter().map(u32::from).collect() };
    d.overlays = r.list(Rd::u32)?;
    d.underlays = r.list(Rd::u32)?;
    d.layer = r.f32()?;
    d.screen_loc = r.z()?;
    let f = r.flags(0x3f7f)?;
    let on = |bit: u32| f & bit != 0;
    if on(1) {
        r.u8()?; // 4 on every Goonstation human; meaning unknown
    }
    if on(2) {
        d.luminosity = r.u8()?;
    }
    if on(4) {
        d.invisibility = r.u8()?;
    }
    if on(8) {
        d.pixel = [r.i16()?, r.i16()?, r.i16()?, r.i16()?];
    }
    if on(0x10) {
        d.glide_size = r.f32()?;
    }
    if on(0x20) {
        d.transform = Some(r.floats()?);
    }
    if on(0x40) {
        d.color = r.n()?;
    }
    if on(0x100) {
        d.blend_mode = r.u8()?;
    }
    if on(0x200) {
        d.plane = Some(r.i16()?).filter(|&p| p != -32767);
    }
    if on(0x400) {
        d.matrix = Some(r.floats()?);
    }
    if on(0x800) {
        d.filters = (0..r.u8()?).map(|_| r.filter()).collect::<Option<_>>()?;
    }
    if on(0x1000) {
        (d.render_source, d.render_target) = (r.z()?, r.z()?);
    }
    if on(0x2000) {
        d.vis_flags = r.u16()?;
    }
    r.0.is_empty().then_some(d)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }
    fn get(s: &str) -> DatumFrame {
        parse(&hex(s)).expect(s)
    }
    // Captured from DreamDaemon 516.1694 on 2026-12-30; the last three from Goonstation itself.
    const POINTER: &str = "090000007069636f6e0000000000006f626a006f00002000200000000000020400000002080000000001ffff0000000000000000000040400000";
    const RIPPLE: &str = "17000000726970706c650000000000006f626a006f000020002000000000000204000000000001ffff000000000000000000004040008008000001060100000000fd080000000040400000803f000000400000a0400100000080400000c040";
    const RAYS: &str = "19000000726179730000000000006f626a006f000020002000000000000204000000000001ffff0000000000000000000040400080080000010c0100000000fd1c0000000040400000803f000000400000804003000000a0408988883d000000000000000000000000000000008988083e00000000000000000000000000000000cdcc4c3e000000000000000000000000000000000000803f000000000000000000000000000000000000803e0000003f";
    const LAYER_FILTER: &str = "1b0000006c646973700000000000006f626a006f000020002000000000000204000000000001ffff0000000000000000000040400080080000010d0100000000ac6700000000803f00000040010001000000008988883d000000000000000000000000000000008988083e00000000000000000000000000000000cdcc4c3e000000000000000000000000000000000000803f000000000000000000000000000000000201000000400000000000004040000000000000004000008040";
    const TWO_FILTERS: &str = "1c00000074776f0000000000006f626a006f000020002000000000000204000000000001ffff0000000000000000000040400080080000020d0100000000ac67000000000000000000000000ffff00002a71000000803f000000000000000000000000000000000000803f000000000000000000000000000000000000803f000000000000000000000000000000000000803f000000000000000000000000000000000000010100000000010000803f";
    const OVERLAY: &str = "260000000000000000006d6f6200000020002000000000000204000000000001ffff0000000000000000000080bf008802000001000200030004000180";
    const OWNER: &str = "220000006d616e796f760000000000006f626a006f000020002000000000000204000000000001ffff0000000003001f00000006000000200000000000000040400000";
    const MATRIX: &str = "b773000000006d0a000000000020002000000000000204f4c060000001ffff00000100b1490000000000000000008007000002a6ff000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000803f";
    const PARALLAX: &str = "bc6a0000666f726567726f756e645f706172616c6c61785f706c616e650000ffff000000000020002000000000000204720072000001ffff00000100b1490000000000007042312c3100801a0000a3ff01070100000000ac03000000000000000000000100ffff00002a5b3078323033373137335d0000666f726567726f756e645f706172616c6c61785f706c616e6500";
    const TIMER: &str = "09b400006f7665726c61790000ffff0000006f003c7370616e20636c6173733d2763206f6c20766761207674273e526f756e6420626567696e7320696e3c62723e3c7370616e207374796c653d27636f6c6f723a20233333646433333b20666f6e742d73697a653a2033656d3b273e3132363c2f7370616e3e3c2f7370616e3e004001600070ff00000204402040000001ffff00000100b149000000000000d24300800200001e00";
    const ALL: &[&str] = &[POINTER, RIPPLE, RAYS, LAYER_FILTER, TWO_FILTERS, OVERLAY, OWNER, MATRIX, PARALLAX, TIMER];

    #[test]
    fn atoms_and_overlays() {
        let d = get(OWNER);
        assert_eq!((d.name.as_str(), d.text.as_str(), d.overlays.len(), d.layer, d.plane), ("manyov", "o", 3, 3.0, Some(0)));
        assert_eq!((d.color, d.density(), d.maptext_box), ([255; 4], false, [32, 32, 0, 0]));
        let d = get(OVERLAY);
        assert_eq!((d.pixel, d.layer, d.plane), ([1, 2, 3, 4], -1.0, None));
        assert_eq!(get(POINTER).name, "picon");
    }

    #[test]
    fn filters() {
        let f = &get(RIPPLE).filters[0];
        assert_eq!((f.kind, f.size, f.x, f.y, f.offset, f.flags, f.density, f.threshold), (6, Some(3.0), 1.0, 2.0, Some(5.0), 1, Some(4.0), Some(6.0)));
        let f = &get(RAYS).filters[0];
        assert_eq!((f.kind, f.offset, f.density, f.threshold, f.factor, f.matrix.is_some()), (12, Some(4.0), Some(5.0), Some(0.25), Some(0.5), true));
        let f = &get(LAYER_FILTER).filters[0];
        assert_eq!((f.kind, f.icon.is_some(), f.blend_mode, f.transform), (13, true, 2, Some([2.0, 0.0, 3.0, 0.0, 2.0, 4.0])));
        let two = get(TWO_FILTERS).filters;
        assert_eq!((two[0].render_source.as_str(), two[1].kind, two[1].size), ("*q", 1, Some(1.0)));
    }

    #[test]
    fn goonstation() {
        let d = get(MATRIX);
        assert_eq!((d.blend_mode, d.plane, d.matrix.map(|m| m[19])), (2, Some(-90), Some(1.0)));
        let d = get(PARALLAX);
        assert_eq!((d.screen_loc.as_str(), d.filters.len(), d.render_target.as_str()), ("1,1", 1, "foreground_parallax_plane"));
        assert!(d.appearance_flags() & 128 != 0, "plane master");
        let d = get(TIMER);
        assert!(d.maptext.contains("Round begins") && d.maptext_box[0] == 320);
    }

    #[test]
    fn cut_or_long_frames_are_refused() {
        for s in ALL {
            let b = hex(s);
            assert!((0..b.len()).all(|n| parse(&b[..n]).is_none()), "{s}");
            assert!(parse(&[&b[..], &[0]].concat()).is_none());
        }
    }
}
