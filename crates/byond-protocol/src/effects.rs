//! `client.images` and `animate()`. Found 2026-12-30 by changing one thing at a time, see
//! PROTOCOL.md "Images and animations".
//!
//! * 0x33 `[u32 image][u32 datum][u8 kind][u32 ref][u16 0]`: an image appears on an object (1),
//!   a mob (2) or a turf (7, ref = y * map width + x). 0x35: the same, for an image that changed.
//! * 0x34 n × `[u32 image]`: they go, all that went in the same tick.
//! * 0xd8 `[u16 n]`, n × holder, `[u16 k]`, k × `[u8 kind][u32 ref]`: vis_contents of holders that the
//!   view frames do not cover. Holder: `[u8 2 or 3][u32 ref]` or `[u8 1][u16 x][u16 y][u16 z][u32 ?]`.
//! * 0xf0 `[u8 kind][u32 ref][u16 atom id, else 0][f32 start][u8 1][u16 n]`, n steps: replaces
//!   everything that runs on a turf (1), object (2), mob (3), client (5) or image (0d); n = 0 stops
//!   it. `start` is in 1/10 s from now, negative if it runs already.
//! * step: `[u32 from][u32 to][f32 time][i32 loops, -1 = for ever][u16 easing and flags]`; flag 8000:
//!   `[u16 more flags]`; a step that starts a sequence of its own (flag 0400, or 4000 of the second
//!   word): `[f32 start][u16 number][u32 0]`; the very first step: `[u16 number][u32 0]`; one that
//!   continues the step before it: two bytes that mean nothing (left over from other data).
//!
//! * 0x6c, flick(): `[u8 0][state NUL][u8 kind][u32 ref][u32 the atom's own icon, ffff = none]`, or
//!   `[u8 1][u32 file][u8 kind][u32 ref]` for a whole file; then `[u16 atom id]` unless it is a turf.
//!   Kind: 0 mob, 1 turf, 2 object. Nobody says how long: the client plays the state once.
//!
//! `from` and `to` are appearances (0x26) that carry the atom's pixel offsets as well.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Target {
    /// y * map width + x
    Turf(u32),
    Obj(u32),
    Mob(u32),
    Client,
    Image(u32),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    Image { id: u32, datum: u32, place: Target },
    ImagesGone(Vec<u32>),
    /// What is shown on each holder now.
    Vis(Vec<(Holder, Vec<Target>)>),
    Animate(Animation),
    Flick(Flick),
}

/// Show another icon state, or the same of another file, once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flick {
    pub target: Target,
    pub id: u16,
    pub state: Option<String>,
    pub file: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holder {
    Atom(Target),
    Tile(u16, u16),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Animation {
    pub target: Target,
    /// Of an object or mob: whose slot it was.
    pub id: u16,
    /// They run at the same time.
    pub sequences: Vec<Sequence>,
}

/// Times are in 1/10 s, `start` from when the frame came.
#[derive(Debug, Clone, PartialEq)]
pub struct Sequence {
    pub start: f32,
    /// `None`: for ever.
    pub loops: Option<u32>,
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Step {
    pub from: u32,
    pub to: u32,
    pub time: f32,
    pub easing: u8,
}

impl Sequence {
    /// The step that runs `t` after the frame came and how far it is, 0 to 1 with the easing
    /// applied. The start before it begins, the end when it is over.
    pub fn at(&self, t: f32) -> Option<(Step, f32)> {
        let (first, last) = (*self.steps.first()?, *self.steps.last()?);
        let t = t - self.start;
        if t < 0.0 {
            return Some((first, 0.0));
        }
        let length = self.length();
        if self.over(t + self.start) || length <= 0.0 {
            return Some((last, 1.0));
        }
        let mut t = t % length;
        for s in &self.steps {
            if t < s.time {
                return Some((*s, ease(s.easing, t / s.time)));
            }
            t -= s.time;
        }
        Some((last, 1.0))
    }

    fn length(&self) -> f32 {
        self.steps.iter().map(|s| s.time).sum()
    }

    pub fn over(&self, t: f32) -> bool {
        self.loops.is_some_and(|n| t - self.start >= self.length() * n as f32)
    }
}

/// DM's easing: the curve in the low bits, 40 EASE_IN, 80 EASE_OUT.
fn ease(easing: u8, x: f32) -> f32 {
    use std::f32::consts::PI;
    // Each curve as an ease-in.
    let (curve, out_first): (fn(f32) -> f32, bool) = match easing & 0x3f {
        1 => (|x| 1.0 - (x * PI / 2.0).cos(), false),
        2 => (|x| 1.0 - (1.0 - x * x).max(0.0).sqrt(), false),
        3 => (|x| x * x * x, false),
        4 => (|x| 1.0 - bounce(1.0 - x), true),
        5 => (|x| if x <= 0.0 || x >= 1.0 { x } else { -(2f32.powf(10.0 * x - 10.0)) * ((x * 10.0 - 10.75) * 2.0 * PI / 3.0).sin() }, true),
        6 => (|x| 2.70158 * x * x * x - 1.70158 * x * x, true),
        7 => (|x| x * x, false),
        8 => return if x < 1.0 { 0.0 } else { 1.0 },
        _ => return x,
    };
    match (easing & 0x40 != 0, easing & 0x80 != 0) {
        (true, false) => curve(x),
        (false, true) => 1.0 - curve(1.0 - x),
        (false, false) if out_first => 1.0 - curve(1.0 - x),
        _ if x < 0.5 => curve(2.0 * x) / 2.0,
        _ => 1.0 - curve(2.0 - 2.0 * x) / 2.0,
    }
}

fn bounce(x: f32) -> f32 {
    let (n, d) = (7.5625, 2.75);
    let at = |x: f32, add: f32| n * x * x + add;
    if x < 1.0 / d {
        at(x, 0.0)
    } else if x < 2.0 / d {
        at(x - 1.5 / d, 0.75)
    } else if x < 2.5 / d {
        at(x - 2.25 / d, 0.9375)
    } else {
        at(x - 2.625 / d, 0.984375)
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
    fn u32(&mut self) -> Option<u32> {
        self.n().map(u32::from_le_bytes)
    }
    /// A time; never NaN or endless.
    fn time(&mut self) -> Option<f32> {
        self.n().map(f32::from_le_bytes).filter(|t| t.is_finite())
    }
}

/// `None`: another kind of frame, or not understood.
pub fn parse(type_: u16, payload: &[u8]) -> Option<Effect> {
    let r = &mut Rd(payload);
    let e = match type_ {
        0x33 | 0x35 => {
            let (id, datum, kind, n) = (r.u32()?, r.u32()?, r.u8()?, r.u32()?);
            r.u16()?;
            let place = match kind {
                1 => Target::Obj(n),
                2 => Target::Mob(n),
                7 => Target::Turf(n),
                _ => return None,
            };
            Effect::Image { id, datum, place }
        }
        0x34 => {
            let mut all = vec![r.u32()?];
            while !r.0.is_empty() {
                all.push(r.u32()?);
            }
            Effect::ImagesGone(all)
        }
        0xd8 => {
            let mut all = vec![];
            for _ in 0..r.u16()? {
                let holder = match r.u8()? {
                    1 => {
                        let (x, y) = (r.u16()?, r.u16()?);
                        r.n::<6>()?;
                        Holder::Tile(x, y)
                    }
                    2 => Holder::Atom(Target::Obj(r.u32()?)),
                    3 => Holder::Atom(Target::Mob(r.u32()?)),
                    _ => return None,
                };
                let list = (0..r.u16()?).map(|_| r.n::<5>()).collect::<Option<Vec<_>>>()?;
                all.push((holder, list.iter().filter_map(|b| crate::view::vis_target(b)).collect()));
            }
            Effect::Vis(all)
        }
        0xf0 => Effect::Animate(animation(r)?),
        0x6c => {
            let (state, file) = match r.u8()? {
                0 => {
                    let end = r.0.iter().position(|b| *b == 0)?;
                    let name = crate::text::plain(&r.0[..end]);
                    r.0 = &r.0[end + 1..];
                    (Some(name), None)
                }
                1 => (None, Some(r.u32()?)),
                _ => return None,
            };
            let (kind, n) = (r.u8()?, r.u32()?);
            if state.is_some() {
                r.u32()?;
            }
            let target = match kind {
                0 => Target::Mob(n),
                1 => Target::Turf(n),
                2 => Target::Obj(n),
                _ => return None,
            };
            let id = if kind == 1 { 0 } else { r.u16()? };
            Effect::Flick(Flick { target, id, state, file })
        }
        _ => return None,
    };
    r.0.is_empty().then_some(e)
}

fn animation(r: &mut Rd) -> Option<Animation> {
    let (kind, n, id, start) = (r.u8()?, r.u32()?, r.u16()?, r.time()?);
    let target = match kind {
        1 => Target::Turf(n),
        2 => Target::Obj(n),
        3 => Target::Mob(n),
        5 => Target::Client,
        0x0d => Target::Image(n),
        _ => return None,
    };
    r.u8()?;
    let mut sequences: Vec<Sequence> = vec![];
    for _ in 0..r.u16()? {
        let (from, to, time, loops, easing) = (r.u32()?, r.u32()?, r.time()?.max(0.0), r.u32()? as i32, r.u16()?);
        let step = Step { from, to, time, easing: easing as u8 };
        let more = if easing & 0x8000 != 0 { r.u16()? } else { 0 };
        if easing & 0x0400 != 0 || more & 0x4000 != 0 || sequences.is_empty() {
            let own = easing & 0x0400 != 0 || more & 0x4000 != 0;
            let start = if own { r.time()? } else { start };
            r.n::<6>()?;
            sequences.push(Sequence { start, loops: u32::try_from(loops).ok(), steps: vec![step] });
        } else {
            r.u16()?;
            sequences.last_mut()?.steps.push(step);
        }
    }
    Some(Animation { target, id, sequences })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }
    fn anim(s: &str) -> Animation {
        match parse(0xf0, &hex(s)) {
            Some(Effect::Animate(a)) => a,
            other => panic!("{other:?}"),
        }
    }

    // Captured from DreamDaemon 516.1694 on 2026-12-30.
    #[test]
    fn captured_images() {
        let on = |t, s| parse(t, &hex(s)).unwrap();
        assert_eq!(on(0x33, "000000000700000001000000000000"), Effect::Image { id: 0, datum: 7, place: Target::Obj(0) });
        assert_eq!(on(0x35, "030000000900000002010000000000"), Effect::Image { id: 3, datum: 9, place: Target::Mob(1) });
        assert_eq!(on(0x33, "0200000007000000074a0400000000"), Effect::Image { id: 2, datum: 7, place: Target::Turf(18 * 60 + 18) });
        assert_eq!(on(0x34, "01000000"), Effect::ImagesGone(vec![1]));
        // From a round, 2026-12-31: the icon and the bar of an action, at its end.
        assert_eq!(on(0x34, "e4300300d22f0400f48e0000"), Effect::ImagesGone(vec![0x330e4, 0x42fd2, 0x8ef4]));
    }

    #[test]
    fn captured_animations() {
        let a = anim("0201000000040000000000010100050000000a0000000000a040010000000000010000000000");
        assert_eq!((a.target, a.id), (Target::Obj(1), 4));
        assert_eq!(a.sequences, [Sequence { start: 0.0, loops: Some(1), steps: vec![Step { from: 5, to: 10, time: 5.0, easing: 0 }] }]);
        // delay = 13
        assert_eq!(anim("02010000000400000050410101000e0000000f00000000008040010000000000050000000000").sequences[0].start, 13.0);
        // stopped
        assert!(anim("0201000000040000000000010000").sequences.is_empty());
        // SINE_EASING | EASE_OUT; then loop = -1 with two steps; then one in parallel
        let a = anim("020100000004000000c0c00104000a0000000b0000000000a0400100000081000200000000000b000000050000000000a040ffffffff00800040000040c0030000000000050000000c0000000000e04001000000040000000c0000000e0000000000c04001000000000400000000040000000000");
        let s: Vec<_> = a.sequences.iter().map(|s| (s.start, s.loops, s.steps.len(), s.steps[0].easing)).collect();
        assert_eq!(s, [(-6.0, Some(1), 1, 0x81), (-3.0, None, 2, 0), (0.0, Some(1), 1, 0)]);
        // From a Goonstation round: a floor tile, and a step followed by left-over bytes
        assert_eq!(anim("017ec400000000343393c001010059c00000b3b8000000002041010000000000000500000000").target, Target::Turf(0xc47e));
        let a = anim("0363010000d42f0000000001040067310000622e00000000803f0100000080004c0b00000000622e0000465c00000000803f0100000080006865465c00007c3200000000803f01000000400000007c320000673100000000803f010000004000190b");
        assert_eq!(a.sequences.iter().map(|s| s.steps.len()).collect::<Vec<_>>(), [4]);
        // Goonstation's speech bubble fading in
        let a = anim("0d5e320200000000d04c3e01010042190000e6090100000080400100000000001f0b00000000");
        assert_eq!((a.target, a.sequences[0].steps[0].time), (Target::Image(0x2325e), 4.0));
    }

    // Captured 2026-12-31.
    #[test]
    fn captured_flicks() {
        let is = |s, target, id, state: Option<&str>, file| {
            assert_eq!(parse(0x6c, &hex(s)), Some(Effect::Flick(Flick { target, id, state: state.map(Into::into), file })), "{s}");
            assert_eq!(parse(0x6c, &hex(&s[2..])), None);
        };
        is("006f626a000203000000000000000500", Target::Obj(3), 5, Some("obj"), None);
        is("006f626a000205000000010000000700", Target::Obj(5), 7, Some("obj"), None);
        is("006f626a000206000000ffff00000800", Target::Obj(6), 8, Some("obj"), None);
        is("006f626a000000000000010000000100", Target::Mob(0), 1, Some("obj"), None);
        is("010100000002030000000500", Target::Obj(3), 5, None, Some(1));
        is("0101000000017c000000", Target::Turf(0x7c), 0, None, Some(1));
        is("006f626a00017c000000ffff0000", Target::Turf(0x7c), 0, Some("obj"), None);
    }

    #[test]
    fn captured_vis_contents() {
        let vis = |s| match parse(0xd8, &hex(s)) {
            Some(Effect::Vis(v)) => v,
            other => panic!("{other:?}"),
        };
        assert_eq!(vis("0100011200130000000000000001000200000000"), [(Holder::Tile(18, 19), vec![Target::Obj(0)])]);
        assert_eq!(vis("0200025d4f03000000021a5d03000000"), [(Holder::Atom(Target::Obj(0x34f5d)), vec![]), (Holder::Atom(Target::Obj(0x35d1a)), vec![])]);
        assert_eq!(vis("0100023d5b03000100023c5b0300"), [(Holder::Atom(Target::Obj(0x35b3d)), vec![Target::Obj(0x35b3c)])]);
    }

    #[test]
    fn cut_frames_are_refused() {
        let b = hex("0201000000040000000000010100050000000a0000000000a040010000000000010000000000");
        (0..b.len()).for_each(|n| assert_eq!(parse(0xf0, &b[..n]), None, "cut to {n}"));
        assert_eq!(parse(0xf0, &[&b[..], &[0]].concat()), None);
    }

    #[test]
    fn a_sequence_in_time() {
        let step = |from, to, time| Step { from, to, time, easing: 0 };
        let s = Sequence { start: 2.0, loops: Some(2), steps: vec![step(1, 2, 4.0), step(2, 3, 4.0)] };
        let at = |t| s.at(t).map(|(s, x)| (s.from, x)).unwrap();
        assert_eq!([at(0.0), at(4.0), at(8.0), at(12.0), at(18.0)], [(1, 0.0), (1, 0.5), (2, 0.5), (1, 0.5), (2, 1.0)]);
        assert!(!s.over(17.9) && s.over(18.0));
        let forever = Sequence { loops: None, ..s };
        assert!(!forever.over(1e6));
        assert_eq!(Sequence { steps: vec![], ..forever }.at(1.0), None);
    }

    #[test]
    fn easings_begin_and_end_in_place() {
        for e in 0..=8u8 {
            for dir in [0, 0x40, 0x80, 0xc0] {
                assert!(ease(e | dir, 0.0).abs() < 1e-3 && (ease(e | dir, 1.0) - 1.0).abs() < 1e-3, "{e} {dir}");
            }
        }
        assert!(ease(0x81, 0.5) > 0.7 && ease(0x41, 0.5) < 0.3);
    }
}
