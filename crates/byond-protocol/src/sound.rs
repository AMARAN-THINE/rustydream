//! `<< sound()` and `client.SoundQuery()`. Found 2026-12-30 by changing one var at a time, see
//! PROTOCOL.md "Sound".
//!
//! * 0x6d `[u32 file, ffff = none][u8 repeat][u8 wait][i8 channel][u16 volume, 255 = full, never more]`: play,
//!   change or stop a sound. If any other var is not at its default, `[u8 flags]` follows and then, in this order:
//!   01 `[u16 pan][f32 frequency][u8 priority][u8 status][i8 environment]`, 02 `[f32 x, y, z, falloff]`,
//!   04 `[f32; 18]` echo, 08 `[f32; 23]` environment, 10 `[u16 channel]` (when it is above 127),
//!   20 `[u8 n][u32 file; n]` more files to choose from, 40 `[f32 offset]`, 80 `[u32 flags]`: the same
//!   flags again with more of them: 0100 `[f32 pitch]`, 0200 `[params, NUL]`, 0400 `[u8 kind][u32 ref][u16 id]`
//!   the atom, 0800 `[f32; 9]` transform.
//! * 0xfd `[u32 query]`: `SoundQuery()`; DM code waits for the answer, 0xfd from us, see [`query_reply`].

const PLAY: u16 = 0x6d;
const QUERY: u16 = 0xfd;
const NO_FILE: u32 = 0xffff;

/// Bits of [`Sound::status`], as in DM (SOUND_MUTE and so on).
pub mod status {
    pub const MUTE: u8 = 1;
    pub const PAUSED: u8 = 2;
    pub const STREAM: u8 = 4;
    pub const UPDATE: u8 = 16;
}

#[derive(Debug, Clone, PartialEq)]
pub enum SoundEvent {
    Play(Box<Sound>),
    /// Answer with [`query_reply`].
    Query(u32),
}

/// The vars of a `/sound`, with the names DM gives them.
#[derive(Debug, Clone, PartialEq)]
pub struct Sound {
    /// Play the first one we can. Empty: `sound(null)`.
    pub files: Vec<u32>,
    /// 1: again and again, 2: forwards and backwards.
    pub repeat: u8,
    /// After what already plays on the channel.
    pub wait: bool,
    /// 0: any free one.
    pub channel: u16,
    /// 1 is full; more is played as 1.
    pub volume: f32,
    /// -1 (left) to 1; `None`: as it was, or in the middle.
    pub pan: Option<f32>,
    /// Up to 100: times the normal speed. Above: in Hz. Below 0: backwards. 0: as it was, or normal.
    pub frequency: f32,
    pub priority: u8,
    pub status: u8,
    pub environment: Environment,
    /// `None`: not a 3D sound.
    pub place: Option<Place>,
    pub echo: Option<[f32; 18]>,
    /// In seconds.
    pub offset: Option<f32>,
    /// 0: normal
    pub pitch: f32,
    pub params: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Environment {
    /// -1: as it was, below: none, 0 to 25: the EAX presets.
    Preset(i8),
    Custom(Box<[f32; 23]>),
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Place {
    /// Right, up, ahead; in tiles.
    pub pos: [f32; 3],
    pub falloff: f32,
    /// The sound moves with it: `(kind, ref, id)`, kind 1 turf, 2 object, 3 mob.
    pub atom: Option<(u8, u32, u16)>,
    /// For the atom's position.
    pub transform: Option<[f32; 9]>,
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
    fn f32(&mut self) -> Option<f32> {
        self.n().map(f32::from_le_bytes).filter(|f| f.is_finite())
    }
    fn f32s<const N: usize>(&mut self) -> Option<[f32; N]> {
        let mut a = [0.0; N];
        for f in &mut a {
            *f = self.f32()?;
        }
        Some(a)
    }
}

/// `None`: another kind of frame, or not understood to the last byte.
pub fn parse(type_: u16, payload: &[u8]) -> Option<SoundEvent> {
    let r = &mut Rd(payload);
    let e = match type_ {
        PLAY => SoundEvent::Play(Box::new(sound(r)?)),
        QUERY => SoundEvent::Query(r.u32()?),
        _ => return None,
    };
    r.0.is_empty().then_some(e)
}

fn sound(r: &mut Rd) -> Option<Sound> {
    let file = r.u32()?;
    let mut s = Sound {
        files: if file == NO_FILE { vec![] } else { vec![file] },
        repeat: r.u8()?,
        wait: r.u8()? != 0,
        channel: (r.u8()? as i8).max(0) as u16,
        volume: r.u16()? as f32 / 255.0,
        pan: None,
        frequency: 0.0,
        priority: 0,
        status: 0,
        environment: Environment::Preset(-1),
        place: None,
        echo: None,
        offset: None,
        pitch: 0.0,
        params: String::new(),
    };
    if r.0.is_empty() {
        return Some(s);
    }
    let flags = r.u8()? as u32;
    if flags & 0x01 != 0 {
        // As dreamseeker.exe has it (0x4226d3): `<< 'file.ogg'` without sound() sends ffff.
        s.pan = Some(r.u16()? as i16).filter(|p| *p >= 0).map(|p| ((p as f32 - 128.0) / 128.0).min(1.0));
        s.frequency = r.f32()?;
        s.priority = r.u8()?;
        s.status = r.u8()?;
        s.environment = Environment::Preset(r.u8()? as i8);
    }
    if flags & 0x02 != 0 {
        s.place = Some(Place { pos: r.f32s()?, falloff: r.f32()?, ..Default::default() });
    }
    if flags & 0x04 != 0 {
        s.echo = Some(r.f32s()?);
    }
    if flags & 0x08 != 0 {
        s.environment = Environment::Custom(Box::new(r.f32s()?));
    }
    if flags & 0x10 != 0 {
        // Below 0 is "any", like 0.
        s.channel = (r.u16()? as i16).max(0) as u16;
    }
    if flags & 0x20 != 0 {
        for _ in 0..r.u8()? {
            s.files.push(r.u32()?);
        }
    }
    if flags & 0x40 != 0 {
        s.offset = Some(r.f32()?);
    }
    let more = if flags & 0x80 != 0 { r.u32()? } else { 0 };
    if more & !0xfff != 0 {
        return None;
    }
    if more & 0x100 != 0 {
        s.pitch = r.f32()?;
    }
    if more & 0x200 != 0 {
        let n = r.0.iter().position(|&b| b == 0)?;
        s.params = String::from_utf8_lossy(&r.0[..n]).into_owned();
        r.0 = &r.0[n + 1..];
    }
    // With an atom, a sound is 3D even at 0,0,0.
    let centre = Place { falloff: 1.0, ..Default::default() };
    if more & 0x400 != 0 {
        s.place.get_or_insert(centre).atom = Some((r.u8()?, r.u32()?, r.u16()?));
    }
    if more & 0x800 != 0 {
        s.place.get_or_insert(centre).transform = Some(r.f32s()?);
    }
    Some(s)
}

/// A sound that plays now, for [`query_reply`]. Times in seconds at the speed it plays at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Playing {
    pub channel: u16,
    pub file: u32,
    pub repeat: u8,
    pub offset: f32,
    pub len: f32,
    /// Length of what waits on the channel.
    pub wait: f32,
    pub paused: bool,
}

/// `[u32 query][u16 n]`, n × `[u16 channel][u32 file][u8 repeat][f32 offset, len, wait][u8 status][u8 0]`.
pub fn query_reply(query: u32, playing: &[Playing]) -> (u16, Vec<u8>) {
    let mut b = query.to_le_bytes().to_vec();
    let playing = &playing[..playing.len().min(2000)];
    b.extend((playing.len() as u16).to_le_bytes());
    for p in playing {
        b.extend(p.channel.to_le_bytes());
        b.extend(p.file.to_le_bytes());
        b.push(p.repeat);
        for f in [p.offset, p.len, p.wait] {
            b.extend(f.to_le_bytes());
        }
        b.extend([if p.paused { status::PAUSED } else { 0 }, 0]);
    }
    (QUERY, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        let s = s.replace(' ', "");
        (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect()
    }
    fn play(s: &str) -> Sound {
        match parse(PLAY, &hex(s)) {
            Some(SoundEvent::Play(s)) => *s,
            e => panic!("{s}: {e:?}"),
        }
    }

    // All frames are from DreamDaemon 516.1694.
    const ALL: &str = "0100000001010bcc00ffff000000c03f0911ff0000803f000000400000404000008040000080bf0000000000000000000000000000000000000000000000000000803e0000c03f0000803f000000000000803f000000000000000000000000000000000000000000007041000000410000803f00007ac40000c8c20000000052b8be3fe17a543f0000803f00a022c54260e53b000048435839343c0000803e000000000000803e000000000000a0c000409c4500007a43000000000000c8420000c84200c04f44840302020000000300000000000040ff0f00000000a03f6f6e2d656e643d6100020000000002000000803f0000004000004040000080400000a0400000c0400000e0400000004100001041";

    #[test]
    fn one_var_at_a_time() {
        let changed = |base: &Sound, hex: &str, change: fn(&mut Sound)| {
            let mut want = base.clone();
            change(&mut want);
            assert_eq!(play(hex), want, "{hex}");
        };
        let base = play("01000000000000ff00");
        assert_eq!(base.files, [1]);
        assert_eq!((base.volume, base.channel, base.repeat, base.wait, base.place), (1.0, 0, 0, false, None));
        let is = |hex: &str, change| changed(&base, hex, change);
        is("01000000020000ff00", |s| s.repeat = 2);
        is("01000000000100ff00", |s| s.wait = true);
        is("01000000000005ff00", |s| s.channel = 5);
        is("01000000000008ff00100004", |s| s.channel = 1024);
        is("01000000000001ff00108000", |s| s.channel = 128);
        is("010000000000ffff00", |s| s.channel = 0); // -1
        is("010000000000000000", |s| s.volume = 0.0);
        // volume 50 and 25 as captured from sounddiff 2026-12-31: bytes 7f and 40.
        is("010000000000007f00", |s| s.volume = 127.0 / 255.0);
        is("010000000000004000", |s| s.volume = 64.0 / 255.0);
        is("ffff0000000000ff00", |s| s.files.clear());
        is("01000000000000ff00200103000000", |s| s.files = vec![1, 3]);
        // The real client reads two bytes. Not seen from 516.1694: it sends 100 for anything above.
        is("01000000000000fe01", |s| s.volume = 2.0);
        // With one of these come all of them; the pan is in the middle then.
        let middle = Sound { pan: Some(0.0), ..base.clone() };
        let is = |hex: &str, change| changed(&middle, hex, change);
        is("01000000000000ff00018000000000400000ff", |s| s.frequency = 2.0);
        is("01000000000000ff00018000000080bf0000ff", |s| s.frequency = -1.0);
        is("01000000000000ff0001ff00000000000000ff", |s| s.pan = Some(127.0 / 128.0));
        is("01000000000000ff00010100000000000000ff", |s| s.pan = Some(-127.0 / 128.0));
        is("01000000000000ff0001ffff000000000000ff", |s| s.pan = None); // << 's1.wav'
        is("01000000000000ff00018000000000000700ff", |s| s.priority = 7);
        is("01000000000000ff00018000000000000012ff", |s| s.status = status::UPDATE | status::PAUSED);
        is("01000000000000ff0001800000000000000003", |s| s.environment = Environment::Preset(3));
        let is = |hex: &str, change| changed(&base, hex, change);
        is("01000000000000ff00020000c03f00002040000060400000803f", |s| s.place = Some(Place { pos: [1.5, 2.5, 3.5], falloff: 1.0, atom: None, transform: None }));
        is("01000000000000ff00400000a03f", |s| s.offset = Some(1.25));
        is("01000000000000ff0080800100000000c03f", |s| s.pitch = 1.5);
        is("01000000000000ff0080800200006f6e2d656e643d2e7800", |s| s.params = "on-end=.x".into());
        is("01000000000000ff00808004000002000000000200", |s| s.place = Some(Place { pos: [0.0; 3], falloff: 1.0, atom: Some((2, 0, 2)), transform: None }));
    }

    #[test]
    fn all_vars_at_once() {
        let s = play(ALL);
        assert_eq!(s.files, [1, 2, 3]);
        assert_eq!((s.repeat, s.wait, s.channel, s.volume), (1, true, 900, 0.8));
        assert_eq!((s.pan, s.frequency, s.priority, s.status), (Some(127.0 / 128.0), 1.5, 9, status::MUTE | status::UPDATE));
        assert_eq!((s.offset, s.pitch, s.params.as_str()), (Some(2.0), 1.25, "on-end=a"));
        let p = s.place.unwrap();
        assert_eq!((p.pos, p.falloff, p.atom), ([1.0, 2.0, 3.0], 4.0, Some((2, 0, 2))));
        assert_eq!(p.transform, Some([1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0]));
        assert_eq!(s.echo.map(|e| (e[0], e[17])), Some((-1.0, 15.0)));
        assert!(matches!(s.environment, Environment::Custom(e) if e[0] == 8.0 && e[2] == -1000.0));
    }

    #[test]
    fn query_and_its_answer() {
        assert_eq!(parse(QUERY, &[7, 0, 0, 0]), Some(SoundEvent::Query(7)));
        let p = Playing { channel: 900, file: 1, repeat: 1, offset: 1.0, len: 2.0, wait: 3.0, paused: true };
        // The server read this very answer back as we meant it.
        assert_eq!(query_reply(7, &[p]), (QUERY, hex("07000000010084030100000001 0000803f 00000040 00004040 0200")));
    }

    #[test]
    fn cut_or_wrong_frames_are_refused() {
        let all = hex(ALL);
        // The only shorter frame that is whole is the one without the flags.
        assert!((0..all.len()).all(|n| n == 9 || parse(PLAY, &all[..n]).is_none()));
        for i in 0..all.len() {
            for b in [0, 0x7f, 0xff] {
                let mut p = all.clone();
                p[i] = b;
                let _ = parse(PLAY, &p);
            }
        }
        assert_eq!(parse(PLAY, &hex("01000000000000ff0040 0000c07f")), None, "NaN");
        assert_eq!(parse(QUERY, &[1, 2]), None);
    }
}
