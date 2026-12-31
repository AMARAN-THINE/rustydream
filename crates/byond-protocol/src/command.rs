//! c2s 0x02 command frames: everything a player does apart from holding the
//! connection open. Read from the server's parser (libbyond 0x34bfd0) and
//! dispatcher (0x34b6b0); see PROTOCOL.md "c2s 0x02 command frame".
//!
//! `[u16 kind][u16 id][u8 ref type][u32 ref][u8 argc][args...]`, little endian.
//! Each argument is `[u8 tag][data]`.

/// What a frame asks the server to do (field `kind`).
pub mod kind {
    /// `id` is a direction; no source or arguments.
    pub const MOVE: u16 = 0;
    /// `id` is a proc number; the source is the verb's `src`.
    pub const VERB: u16 = 2;
    pub const CLICK: u16 = 3;
    pub const DBL_CLICK: u16 = 4;
    pub const MOUSE_UP: u16 = 5;
    pub const MOUSE_DOWN: u16 = 6;
    /// A call on the client itself: `id` is one of [`super::event`], no source, and the atom
    /// it happened to is the first argument.
    pub const CLIENT_EVENT: u16 = 7;
    /// What the mouse is on, without a button.
    pub const HOVER: u16 = 8;
}

/// `id` of a [`kind::CLIENT_EVENT`] frame. All seen in a world that logs its mouse procs, 2026-12-31.
pub mod event {
    pub const CLICK: u16 = 0x09;
    pub const DBL_CLICK: u16 = 0x0a;
    pub const MOUSE_UP: u16 = 0x90;
    pub const MOUSE_DOWN: u16 = 0x91;
    pub const MOUSE_DROP: u16 = 0x92;
    pub const MOUSE_DRAG: u16 = 0x93;
    pub const MOUSE_MOVE: u16 = 0xf3;
    pub const MOUSE_WHEEL: u16 = 0x10a;
}

/// A reference as the client writes it (server 0x3422f0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ref {
    Null,
    Obj(u32),
    Mob(u32),
    /// A turf by packed position, see [`turf_ref`].
    Turf(u32),
    /// A turf by its number, counted along x, then y, then z; as the status panel names it.
    TurfId(u32),
    /// The sending client; the server ignores the number.
    Client,
    /// A value as the server named it: its kind and number.
    Named(u8, u32),
}

impl Ref {
    fn wire(self) -> (u8, u32) {
        match self {
            Ref::Null => (0, 0xffff),
            Ref::Obj(r) => (1, r),
            Ref::Mob(r) => (2, r),
            Ref::Turf(r) => (3, r),
            Ref::TurfId(r) => (7, r),
            Ref::Client => (8, 0),
            Ref::Named(t, r) => (t, r),
        }
    }
}

/// A type-3 turf reference: `((y-1) << 16) | (x-1)` for map coordinates,
/// proved against DD 516.1694 on 2026-12-30 (three asymmetric clicks:
/// packed `(5<<16)|2` hit the turf at map (3,6), `(2<<16)|5` hit (6,3),
/// `(5<<16)|5` hit (6,6)). Display coordinates (BYOND's minus 1) pack
/// directly: `turf_ref(x, y) = (y << 16) | x`.
///
/// NOT PROVEN: the z level. Bits 24-31 set to 1 (z=2 in a single-z world)
/// are silently dropped, which is *consistent* with a z byte there but a
/// one-z world cannot tell the two readings apart. Goonstation is
/// multi-z: capture a real click there before relying on this.
pub fn turf_ref(x: i32, y: i32) -> u32 {
    ((y as u32) << 16) | (x as u32)
}

/// The display tile a packed type-3 ref points at, or `None` if the high
/// bits are not a plain `(y << 16) | x` position.
pub fn turf_ref_tile(r: u32) -> Option<(u16, u16)> {
    (r >> 24 == 0).then_some(((r & 0xffff) as u16, (r >> 16) as u16))
}

#[derive(Debug, Clone, PartialEq)]
pub enum Arg {
    Ref(Ref),
    Num(f32),
    Text(Vec<u8>),
    /// No value: tag 6 and nothing after it.
    Null,
}

/// As a server with long verb numbers wants a command frame made here: four bytes for the number (bits 16 to 23 of it wait in the
/// high byte of the kind, see [`verb`]). A step (kind 0) stays as it is, as in fugue; servers of that size take keys as verbs.
pub fn widen(p: &[u8]) -> Vec<u8> {
    match p {
        [kind, high, a, b, rest @ ..] if *kind >= kind::VERB as u8 => [&[*kind, 0, *a, *b, *high, 0], rest].concat(),
        _ => p.to_vec(),
    }
}

/// Build a command frame's plaintext.
pub fn frame(kind: u16, id: u16, src: Ref, args: &[Arg]) -> Vec<u8> {
    assert!(args.len() <= 255, "a command frame holds at most 255 arguments");
    let (t, r) = src.wire();
    let mut p = Vec::with_capacity(10);
    p.extend_from_slice(&kind.to_le_bytes());
    p.extend_from_slice(&id.to_le_bytes());
    p.push(t);
    p.extend_from_slice(&r.to_le_bytes());
    p.push(args.len() as u8);
    for a in args {
        match a {
            Arg::Ref(r) => {
                let (t, r) = r.wire();
                p.push(0);
                p.push(t);
                p.extend_from_slice(&r.to_le_bytes());
            }
            Arg::Num(n) => {
                p.push(1);
                p.extend_from_slice(&n.to_le_bytes());
            }
            Arg::Null => p.push(6),
            Arg::Text(s) => {
                p.push(4);
                p.extend(s.iter().copied().filter(|&b| b != 0));
                p.push(0);
            }
        }
    }
    p
}

/// Run verb number `proc_id` on `src`. What of the number does not fit goes where [`widen`] finds it.
pub fn verb(proc_id: u32, src: Ref, args: &[Arg]) -> Vec<u8> {
    frame(kind::VERB | (proc_id >> 16 << 8) as u16, proc_id as u16, src, args)
}

/// A Click (kind 3) or DblClick (kind 4) frame: `src` is the atom clicked,
/// the arguments are `location`, `control` and `params` in that order —
/// proved live 2026-12-30: `[Ref, "north", "p"]` logged `loc=<ref>
/// ctrl=north params=p`, `["north"]` alone filled `loc`, and a bare frame
/// fired the target's Click() with all three empty.
pub fn click(kind: u16, src: Ref, location: Ref, control: &str, params: &str) -> Vec<u8> {
    frame(
        kind,
        0,
        src,
        &[
            Arg::Ref(location),
            Arg::Text(control.as_bytes().to_vec()),
            Arg::Text(params.as_bytes().to_vec()),
        ],
    )
}

/// `client.MouseDrop`: `src` was dragged from `src_location` and let go over `over`. The atom's
/// own MouseDrop is the server's business (the client proc's `..()`).
pub fn mouse_drop(src: Ref, over: Ref, src_location: Ref, over_location: Ref, control: &str, params: &str) -> Vec<u8> {
    let control = || Arg::Text(control.as_bytes().to_vec());
    frame(
        kind::CLIENT_EVENT,
        event::MOUSE_DROP,
        Ref::Null,
        &[Arg::Ref(src), Arg::Ref(over), Arg::Ref(src_location), Arg::Ref(over_location), control(), control(), Arg::Text(params.as_bytes().to_vec())],
    )
}

/// The mouse, with no button down, is on `on`: `(atom, its turf, control, params)`; `None` when it left the map. The server
/// runs MouseExited on what the last one named and MouseEntered on this, or MouseMove if it is the same.
/// (Layout and meaning from fugue, proto/enc_c2s_0002_input.h.)
pub fn hover(on: Option<(Ref, Ref, &str, &str)>) -> Vec<u8> {
    let text = |t: &str| Arg::Text(t.as_bytes().to_vec());
    match on {
        Some((src, location, control, params)) => frame(kind::HOVER, 0xffff, src, &[Arg::Ref(location), text(control), text(params)]),
        None => frame(kind::HOVER, 0xffff, Ref::Null, &[Arg::Ref(Ref::Null), Arg::Ref(Ref::Null), text("")]),
    }
}

/// A mouse frame naming nothing: the source and the location are null atoms, the control and
/// the params are strings. This is stock DreamSeeker's "UP naming nothing" over unrendered
/// map pixels — a lone MouseUp (kind 5), with no MouseDown before it and no Click after
/// (fugue tests/data/hover-world, stock 516.1689: "on empty space only an UP naming
/// nothing"), and its params carry no icon-x/icon-y (the pair is erased over a
/// letterbox or an unknown tile). `params` is therefore the caller's to build.
///
/// The id is stock's `0xffff` sentinel for the mouse subtypes (fugue
/// enc_c2s_0002_input `mouseBody`; a wide session zero-extends it). Our atom
/// click frames send id 0 and DD 516.1694 runs those too (see
/// `click_frames_the_server_accepted`); the sentinel is what the real client
/// sends, so a frame built here differs from ours in no field the server can
/// act on.
pub fn mouse_none(kind: u16, control: &str, params: &str) -> Vec<u8> {
    frame(
        kind,
        0xffff,
        Ref::Null,
        &[Arg::Ref(Ref::Null), Arg::Text(control.as_bytes().to_vec()), Arg::Text(params.as_bytes().to_vec())],
    )
}

/// A drop let go over nothing on the map — a void or letterbox pixel: `over` is
/// a null atom, `over_location` the EMPTY STRING (not a null atom), the two
/// controls are the map's, and `params` carries the press's icon-x/icon-y with
/// the release cell's screen-loc. Stock 516.1689 (fugue hover-world `dvoid`:
/// "MouseDrop with `over=` empty and `over_control` that map"; the encoder's
/// `overLocBlank`): the server runs MouseExited on the atom last entered right
/// after the drop.
pub fn mouse_drop_void(src: Ref, src_location: Ref, control: &str, params: &str) -> Vec<u8> {
    let control = || Arg::Text(control.as_bytes().to_vec());
    frame(
        kind::CLIENT_EVENT,
        event::MOUSE_DROP,
        Ref::Null,
        &[
            Arg::Ref(src),
            Arg::Ref(Ref::Null),
            Arg::Ref(src_location),
            Arg::Text(vec![]),
            control(),
            control(),
            Arg::Text(params.as_bytes().to_vec()),
        ],
    )
}

/// What one verb argument accepts, from a 0x11 frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArgSpec {
    /// Bits from [`accepts`].
    pub mask: u32,
    /// Where choices come from: `7d 01` by default, `7f 10` for `in world`,
    /// `00 40` for a list. Only these three have been captured.
    pub scope: [u8; 2],
}

impl ArgSpec {
    /// One of a list that only the server knows, and not sent as text: the server has to say what a word means
    /// (rule and frames from fugue, net/input.h).
    pub fn from_list(&self) -> bool {
        self.scope[1] & 0x40 != 0 && self.mask & (accepts::TEXT | accepts::MESSAGE | accepts::NUM) == 0
    }
}

/// How far a typed line could be read.
#[derive(Debug, Clone, PartialEq)]
pub enum Parsed {
    All(Vec<Arg>),
    /// After these the server has to say what `word` means, and then `rest` is still to be read.
    Ask { args: Vec<Arg>, word: String, rest: String },
}

/// Ask what `word` means as the argument after `args`; the answer is [`crate::ui::Frame::Choice`].
pub fn list_lookup(spec: &ArgSpec, src: Ref, args: &[Arg], word: &str) -> Vec<u8> {
    let mask = spec.mask & !(accepts::NULL | accepts::ANYTHING);
    // Only the number of the list; with the 0x40 behind it the server ends the connection.
    let mut p = [&[spec.scope[0], 0][..], &mask.to_le_bytes(), &frame(0, 0, src, args)[4..]].concat();
    p.extend(word.bytes().filter(|&b| b != 0));
    p.push(0);
    p
}

/// Type bits of [`ArgSpec::mask`], each captured from a one-argument verb.
pub mod accepts {
    pub const MOB: u32 = 0x1;
    pub const OBJ: u32 = 0x2;
    pub const TEXT: u32 = 0x4;
    pub const NUM: u32 = 0x8;
    pub const FILE: u32 = 0x10;
    pub const KEY: u32 = 0x40;
    pub const NULL: u32 = 0x80;
    pub const ICON: u32 = 0x200;
    pub const SOUND: u32 = 0x400;
    pub const MESSAGE: u32 = 0x800;
    pub const ANYTHING: u32 = 0x1000;
    pub const COLOR: u32 = 0x20000;
}

/// One verb, as defined by an s2c 0x11 frame:
///
/// `[u16 id][name NUL][desc NUL][category NUL][u8 range][u8 src mode]`
/// `[flags][u8 argc][argc × (u32 mask, 2 bytes scope)]`
///
/// `flags` is one byte, or `80`, that byte with 0x80 set, and 4 more bytes
/// (seen on `set instant` verbs, with the 4 bytes = 2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerbDef {
    pub id: u32,
    pub name: String,
    pub desc: String,
    pub category: String,
    /// 0xff = no `set src` range.
    pub range: u8,
    pub src_mode: u8,
    /// Low byte: 0x01 hidden, 0x20 `category = null`, 0x40 `popup_menu = 0`.
    pub flags: u8,
    /// The 4 extended flag bytes (0 when absent).
    pub flags_ext: u32,
    pub args: Vec<ArgSpec>,
}

/// An atom in the right-click menu, as the player's mob sees it.
#[derive(Debug, Clone, Copy)]
pub struct Spot {
    pub src: Ref,
    /// Tiles east and north of our mob; `None` for what is on the screen or in a bag.
    pub away: Option<(i32, i32)>,
    pub myself: bool,
    /// How many tiles west, east, south and north the screen shows: `view()` without a number.
    pub seen: (i32, i32, i32, i32),
}

impl Spot {
    fn within(&self, range: u8) -> bool {
        let r = range as i32;
        let (w, e, s, n) = if range == 0x7d { self.seen } else { (r, r, r, r) };
        self.away.is_some_and(|(x, y)| (-w..=e).contains(&x) && (-s..=n).contains(&y))
    }
}

/// Which verbs the menu has for an atom. The rules are fugue's (model/verbmenu.cpp), checked there
/// against DreamSeeker's own menus.
impl VerbDef {
    fn in_menus(&self) -> bool {
        let flags = if self.flags & 0x80 != 0 { self.flags_ext } else { self.flags as u32 };
        flags & 0x41 == 0
    }

    /// A verb of the atom itself: does its `set src` reach our mob?
    pub fn offered_by(&self, t: &Spot) -> bool {
        self.in_menus()
            && match self.src_mode {
                0 => matches!(t.src, Ref::Turf(_)) && t.within(0),
                m if m & !0x3f != 0 => false,
                m if m & 0x10 != 0 => true,
                // usr.loc
                m if m & 7 == 3 => t.within(0),
                m if m & 3 != 0 => !(m & 2 != 0 && t.myself) && t.within(self.range),
                _ => false,
            }
    }

    /// A verb of our own that can take the atom as its first argument (examine, pick up).
    pub fn takes(&self, t: &Spot) -> bool {
        let Some(a) = self.args.first().filter(|_| self.in_menus()) else { return false };
        let kind = match t.src {
            Ref::Mob(_) => accepts::MOB,
            Ref::Obj(_) => accepts::OBJ,
            Ref::Turf(_) => 0x20,
            _ => 0,
        };
        a.mask & kind != 0
            && match a.scope[1] {
                1 | 5 => t.within(a.scope[0]),
                2 | 6 => !t.myself && t.within(a.scope[0]),
                // A list only the server knows; it refuses what is not in it.
                0x10 | 0x40 => true,
                _ => false,
            }
    }
}

impl VerbDef {
    pub fn parse(p: &[u8]) -> Option<VerbDef> {
        VerbDef::parse_as(p, false)
    }

    /// `wide`: the server uses four bytes for a verb's number ([`crate::handshake::ByondSession::wide`]).
    pub fn parse_as(p: &[u8], wide: bool) -> Option<VerbDef> {
        fn take<'a>(p: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
            let (a, b) = p.split_at_checked(n)?;
            *p = b;
            Some(a)
        }
        fn text(p: &mut &[u8]) -> Option<String> {
            let n = p.iter().position(|&b| b == 0)?;
            let s = crate::text::plain(&p[..n]);
            *p = &p[n + 1..];
            Some(s)
        }
        let mut p = p;
        let id = take(&mut p, if wide { 4 } else { 2 })?.iter().rev().fold(0, |n, b| n << 8 | *b as u32);
        let (name, desc, category) = (text(&mut p)?, text(&mut p)?, text(&mut p)?);
        let head = take(&mut p, 3)?;
        let (range, src_mode, mut flags, mut flags_ext) = (head[0], head[1], head[2], 0);
        if flags & 0x80 != 0 {
            flags = take(&mut p, 1)?[0] & 0x7f;
            flags_ext = u32::from_le_bytes(take(&mut p, 4)?.try_into().ok()?);
        }
        let argc = take(&mut p, 1)?[0];
        let mut args = Vec::new();
        for _ in 0..argc {
            let a = take(&mut p, 6)?;
            args.push(ArgSpec { mask: u32::from_le_bytes(a[..4].try_into().ok()?), scope: [a[4], a[5]] });
        }
        p.is_empty().then_some(VerbDef { id, name, desc, category, range, src_mode, flags, flags_ext, args })
    }

    pub fn hidden(&self) -> bool {
        self.flags & 0x01 != 0
    }

    /// Whether a typed name means this verb: case does not matter, and the
    /// word separators `_`, `-` and space are interchangeable. The server
    /// announces DM verbs with `_` turned into a space (`GO_N` arrives as
    /// `"GO N"`, PROTOCOL.md), and a player types the DM name with its
    /// underscore. Verbs are sent by id, so this only picks which verb a
    /// typed line runs.
    pub fn matches(&self, typed: &str) -> bool {
        let sep = |c: u8| c == b' ' || c == b'_' || c == b'-';
        self.name.len() == typed.len()
            && self.name.bytes().zip(typed.bytes()).all(|(a, b)| a.eq_ignore_ascii_case(&b) || (sep(a) && sep(b)))
    }

    /// Read typed arguments. Quoted words are text (the last quote may be
    /// left open, as in `say "hello`), others become numbers where allowed.
    /// Arguments that name an object or a file are refused, not guessed.
    pub fn parse_args(&self, line: &str) -> Result<Vec<Arg>, CommandError> {
        match self.parse_from(vec![], line)? {
            Parsed::All(args) => Ok(args),
            Parsed::Ask { args, .. } => Err(CommandError::BadArg(args.len())),
        }
    }

    /// The same, when `out` is known already.
    pub fn parse_from(&self, mut out: Vec<Arg>, line: &str) -> Result<Parsed, CommandError> {
        let known = out.len();
        let mut rest = line.trim_start();
        for (i, spec) in self.args.iter().enumerate().skip(known) {
            // `arg as text|null` may be left out: nothing is asked then (`.xscreenshot`, client.dm:1095).
            if rest.is_empty() && spec.mask & accepts::NULL != 0 {
                out.push(Arg::Null);
                continue;
            }
            if rest.is_empty() {
                return Err(CommandError::MissingArg(i));
            }
            let (word, quoted, tail) = next_word(rest);
            rest = tail.trim_start();
            if spec.from_list() {
                return Ok(Parsed::Ask { args: out, word, rest: rest.to_string() });
            }
            let num = if quoted { None } else { word.parse::<f32>().ok().filter(|n| n.is_finite()) };
            out.push(match num {
                Some(n) if spec.mask & accepts::NUM != 0 => Arg::Num(n),
                _ if spec.mask & (accepts::TEXT | accepts::MESSAGE | accepts::KEY | accepts::COLOR) != 0 => Arg::Text(word.into_bytes()),
                _ => return Err(CommandError::BadArg(i)),
            });
        }
        if rest.is_empty() { Ok(Parsed::All(out)) } else { Err(CommandError::ExtraInput(rest.to_string())) }
    }
}

/// Split a command line into the verb name and the rest. The quote of a text may follow
/// the name at once: `say"hello`.
pub fn split_line(line: &str) -> (&str, &str) {
    let line = line.trim_start();
    match line.find(|c: char| c.is_whitespace() || c == '"') {
        Some(0) | None => (line.trim_end(), ""),
        Some(i) if line[i..].starts_with('"') => line.split_at(i),
        Some(_) => line.split_once(char::is_whitespace).unwrap_or((line, "")),
    }
}

fn next_word(s: &str) -> (String, bool, &str) {
    let Some(body) = s.strip_prefix('"') else {
        let n = s.find(char::is_whitespace).unwrap_or(s.len());
        return (s[..n].to_string(), false, &s[n..]);
    };
    let (mut word, mut esc) = (String::new(), false);
    for (i, c) in body.char_indices() {
        match c {
            _ if esc => {
                word.push(match c {
                    'n' => '\n',
                    't' => '\t',
                    c => c,
                });
                esc = false;
            }
            '\\' => esc = true,
            '"' => return (word, true, &body[i + 1..]),
            _ => word.push(c),
        }
    }
    (word, true, "")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandError {
    NoSuchVerb(String),
    MissingArg(usize),
    /// The typed value does not fit, or its type is not supported yet.
    BadArg(usize),
    ExtraInput(String),
    Send(String),
}

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CommandError::NoSuchVerb(v) => write!(f, "unknown command: {v}"),
            CommandError::MissingArg(i) => write!(f, "argument {} is missing", i + 1),
            CommandError::BadArg(i) => write!(f, "argument {} does not fit", i + 1),
            CommandError::ExtraInput(s) => write!(f, "unexpected text: {s}"),
            CommandError::Send(e) => write!(f, "could not send: {e}"),
        }
    }
}
impl std::error::Error for CommandError {}

#[cfg(test)]
mod tests {
    use super::*;

    /// Goonstation's switches: the setting and its value are both from lists of the server.
    #[test]
    fn words_from_a_list() {
        let pick = ArgSpec { mask: accepts::ANYTHING, scope: [0x11, 0x40] };
        let v = VerbDef { id: 5, name: "client-setting".into(), desc: String::new(), category: String::new(), range: 255, src_mode: 0, flags: 5, flags_ext: 0, args: vec![pick.clone(), pick.clone()] };
        let asked = v.parse_from(vec![], "tg_controls 1").unwrap();
        assert_eq!(asked, Parsed::Ask { args: vec![], word: "tg_controls".into(), rest: "1".into() });
        let first = Arg::Ref(Ref::Named(6, 0x1234));
        assert_eq!(v.parse_from(vec![first.clone()], "1").unwrap(), Parsed::Ask { args: vec![first.clone()], word: "1".into(), rest: String::new() });
        assert_eq!(v.parse_from(vec![first.clone(), first.clone()], "").unwrap(), Parsed::All(vec![first.clone(), first.clone()]));
        assert_eq!(list_lookup(&pick, Ref::Client, &[first], "1"), [0x11, 0, 0, 0, 0, 0, 8, 0, 0, 0, 0, 1, 0, 6, 0x34, 0x12, 0, 0, b'1', 0]);
    }

    /// Two frames of a public Goonstation server, 2026-12-31, and what we then have to send.
    #[test]
    fn long_verb_numbers() {
        let raw = |s: &str| (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect::<Vec<_>>();
        let b = raw("f95f00002e7265616479000000ff000500");
        let v = VerbDef::parse_as(&b, true).unwrap();
        assert_eq!((v.id, v.name.as_str(), v.range), (0x5ff9, ".ready", 0xff));
        let v = VerbDef::parse_as(&raw("fc5f0000506c6179205475746f7269616c004c61756e63682074686520696e2d67616d65207475746f7269616c2100436f6d6d616e647300ff000500"), true).unwrap();
        assert_eq!((v.name.as_str(), v.category.as_str()), ("Play Tutorial", "Commands"));
        assert_eq!(widen(&verb(0x5ff9, Ref::Null, &[]))[..6], [2, 0, 0xf9, 0x5f, 0, 0]);
        assert_eq!(widen(&verb(0x12_3456, Ref::Null, &[]))[..6], [2, 0, 0x56, 0x34, 0x12, 0]);
        // Stock fills up with noughts, also for "nothing".
        assert_eq!(widen(&hover(None))[..6], [8, 0, 0xff, 0xff, 0, 0]);
        let step = crate::postlogin::move_input(4);
        assert_eq!(widen(&step), step);
    }

    #[test]
    fn escapes_in_quotes() {
        assert_eq!(next_word(r#""a\nb\tc\\n\"d" x"#), ("a\nb\tc\\n\"d".to_string(), true, " x"));
    }

    fn hex(s: &str) -> Vec<u8> {
        s.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
    }
    // Frames captured from DreamDaemon 516.1694, 2026-12-30.
    const SAY: &str = "05 00 73 61 79 00 00 00 ff 00 04 01 04 00 00 00 7d 01";
    const KEYDOWN: &str = "08 00 2e 6b 65 79 64 6f 77 6e 00 00 00 ff 00 80 84 02 00 00 00 01 04 00 00 00 7d 01";
    const V_CAT: &str = "0c 00 76 20 63 61 74 00 44 6f 65 73 20 61 20 74 68 69 6e 67 00 41 64 6d 69 6e 00 ff 00 04 00";
    const V_HIDDEN: &str = "0b 00 76 20 68 69 64 64 65 6e 00 00 00 ff 00 05 00";
    const SETNUM: &str = "0a 00 73 65 74 6e 75 6d 00 00 00 ff 00 04 02 08 00 00 00 7d 01 04 00 00 00 7d 01";
    const O_OVIEW: &str = "03 00 6f 20 6f 76 69 65 77 00 00 00 05 02 04 00";
    const V_MOB: &str = "11 00 76 20 6d 6f 62 00 00 00 ff 00 04 01 01 00 00 00 7f 10";
    // re/statusworld, DM `verb GO_N()`, captured from DD 516.1694 :52331 with
    // examples/framedump (2026-12-31): the server announces the name with the
    // underscore turned into a space, so the DM spelling must match too.
    const V_GO_N: &str = "02 00 47 4f 20 4e 00 00 00 ff 00 24 00";

    fn def(s: &str) -> VerbDef {
        VerbDef::parse(&hex(s)).unwrap()
    }

    #[test]
    fn captured_definitions() {
        let v = def(SAY);
        assert_eq!((v.id, v.name.as_str(), v.hidden(), v.args.len()), (5, "say", false, 1));
        assert_eq!(v.args[0], ArgSpec { mask: accepts::TEXT, scope: [0x7d, 1] });
        let v = def(KEYDOWN);
        assert_eq!((v.id, v.name.as_str(), v.flags, v.flags_ext, v.args.len()), (8, ".keydown", 0x04, 2, 1));
        let v = def(V_CAT);
        assert_eq!((v.desc.as_str(), v.category.as_str()), ("Does a thing", "Admin"));
        assert!(def(V_HIDDEN).hidden());
        let v = def(O_OVIEW);
        assert_eq!((v.range, v.src_mode), (5, 2));
        assert_eq!(def(V_MOB).args[0], ArgSpec { mask: accepts::MOB, scope: [0x7f, 0x10] });
    }

    #[test]
    fn cut_or_padded_definitions_are_refused() {
        for s in [SAY, KEYDOWN, V_CAT, SETNUM] {
            let b = hex(s);
            for n in 0..b.len() {
                assert!(VerbDef::parse(&b[..n]).is_none(), "{s} cut to {n}");
            }
            assert!(VerbDef::parse(&[&b[..], &[0]].concat()).is_none());
        }
    }

    #[test]
    fn typed_lines() {
        assert_eq!(split_line("say \"hi there"), ("say", "\"hi there"));
        assert_eq!(split_line("say\"hi there"), ("say", "\"hi there"));
        assert_eq!(split_line("who "), ("who", ""));
        let t = |s: &str| Arg::Text(s.as_bytes().to_vec());
        assert_eq!(def(SAY).parse_args("\"hi there").unwrap(), vec![t("hi there")]);
        assert_eq!(def(SAY).parse_args("\"a \\\"b\\\" c\"").unwrap(), vec![t("a \"b\" c")]);
        assert_eq!(def(SAY).parse_args("5").unwrap(), vec![t("5")]);
        assert_eq!(def(SETNUM).parse_args("2.5 \"x\"").unwrap(), vec![Arg::Num(2.5), t("x")]);
        assert_eq!(def(SETNUM).parse_args("abc \"x\""), Err(CommandError::BadArg(0)));
        assert_eq!(def(SETNUM).parse_args("2.5"), Err(CommandError::MissingArg(1)));
        // `.xscreenshot` as Goonstation announces it.
        let shot = VerbDef::parse_as(b"\x1cL\x08\0.xscreenshot\0\0\0\xff\0\x05\x01\x84\0\0\0}\x01", true).unwrap();
        assert_eq!(shot.parse_args(""), Ok(vec![Arg::Null]));
        assert_eq!(shot.parse_args("auto"), Ok(vec![Arg::Text(b"auto".to_vec())]));
        assert_eq!(def(SAY).parse_args("a b"), Err(CommandError::ExtraInput("b".into())));
        assert_eq!(def(V_MOB).parse_args("bob"), Err(CommandError::BadArg(0)));
        assert!(def(V_CAT).matches("V-Cat") && def(V_CAT).matches("v cat") && !def(V_CAT).matches("vcat"));
        // The word separators are interchangeable: a verb `v cat` answers to
        // `v-cat`, `v_cat` and `v cat` alike (and the server announces DM `GO_N`
        // as "GO N", so the DM spelling with the underscore must match too).
        assert!(def(V_CAT).matches("V_Cat") && def(V_CAT).matches("v_Cat") && def(V_CAT).matches("V CAT"));
        assert!(!def(V_CAT).matches("v_cats"));
        // The captured `GO N` announcement answers to the DM spelling `GO_N`,
        // to `go-n` and to `GO N`, but not to a different verb's name.
        let v = def(V_GO_N);
        assert_eq!((v.id, v.name.as_str(), v.hidden(), v.args.len()), (2, "GO N", false, 0));
        assert!(v.matches("GO_N") && v.matches("go-n") && v.matches("GO N") && v.matches("go_N"));
        assert!(!v.matches("GON") && !v.matches("GO"));
    }

    #[test]
    fn frames_the_server_accepted() {
        // Each of these made DreamDaemon run the verb, 2026-12-30.
        assert_eq!(verb(5, Ref::Client, &[Arg::Text(b"A".to_vec())]), hex("02 00 05 00 08 00 00 00 00 01 04 41 00"));
        assert_eq!(verb(7, Ref::Client, &[Arg::Num(2.5), Arg::Text(b"x".to_vec())]), hex("02 00 07 00 08 00 00 00 00 02 01 00 00 20 40 04 78 00"));
        assert_eq!(frame(kind::DBL_CLICK, 0, Ref::Obj(0), &[]), hex("04 00 00 00 01 00 00 00 00 00"));
        // The same builder makes the movement frame captured from the real client.
        assert_eq!(frame(kind::MOVE, 1, Ref::Null, &[]), hex("00 00 01 00 00 ff ff 00 00 00"));
    }

    #[test]
    fn mouse_drop_frame_the_server_accepted() {
        // Logged as `MouseDrop o=OBJ over=MOB sl=MOB ol=OBJ sc=SC oc=OC` on 2026-12-31, with SC and
        // OC in the two control fields; ours are always the same control.
        let f = mouse_drop(Ref::Obj(0), Ref::Mob(0), Ref::Mob(0), Ref::Obj(0), "SC", "P2");
        assert_eq!(f, hex("07 00 92 00 00 ff ff 00 00 07 00 01 00 00 00 00 00 02 00 00 00 00 00 02 00 00 00 00 00 01 00 00 00 00 04 53 43 00 04 53 43 00 04 50 32 00"));
    }

    #[test]
    fn mouse_frames_naming_nothing() {
        // The layouts of the frames above, extended the way stock DreamSeeker
        // writes them (fugue proto/enc_c2s_0002_input: mouseBody, encodeMouseNone,
        // encodeDragCmd; hover-world 516.1689 recorded the procs they run):
        // the id is the 0xffff sentinel for the mouse subtypes, over and the
        // location are null atoms (`00 ff ff 00 00`, the same bytes the captured
        // movement frame carries for its null source), and a drop over nothing
        // sends over_location as the EMPTY STRING (tag 4, no bytes) while both
        // controls stay the map's.
        // mouse_none(MOUSE_UP, "mapwindow.map", "left=1;button=left;screen-loc=7:3,8:4"):
        //   kind 05 00 | id ff ff | src null | 3 args: null loc, control, params — no icon pair.
        assert_eq!(
            mouse_none(kind::MOUSE_UP, "mapwindow.map", "left=1;button=left;screen-loc=7:3,8:4"),
            hex("05 00 ff ff 00 ff ff 00 00 03 00 00 ff ff 00 00 04 6d 61 70 77 69 6e 64 6f 77 2e 6d 61 70 00 04 6c 65 66 74 3d 31 3b 62 75 74 74 6f 6e 3d 6c 65 66 74 3b 73 63 72 65 65 6e 2d 6c 6f 63 3d 37 3a 33 2c 38 3a 34 00")
        );
        // mouse_drop_void(Obj(0), Mob(1), "SC", "P2") — the accepted mouse_drop
        // frame with over null, over_location the empty string, src_location kept:
        assert_eq!(
            mouse_drop_void(Ref::Obj(0), Ref::Mob(1), "SC", "P2"),
            hex("07 00 92 00 00 ff ff 00 00 07 00 01 00 00 00 00 00 00 ff ff 00 00 00 02 01 00 00 00 04 00 04 53 43 00 04 53 43 00 04 50 32 00")
        );
    }

    #[test]
    fn click_frames_the_server_accepted() {
        // Sent to DreamDaemon 516.1694 (re/chatworld, port 51840) on
        // 2026-12-30; the world.log line after each frame is what the
        // server's Click() dispatch actually delivered.
        // `03 00 00 00 01 00 00 00 00 00` -> OBJCLICK TESTOBJ (bare click)
        assert_eq!(frame(kind::CLICK, 0, Ref::Obj(0), &[]), hex("03 00 00 00 01 00 00 00 00 00"));
        // args [Ref(Null), "north", "p"] -> loc= ctrl=north params=p
        // (location is argument 0, control 1, params 2; a single text arg
        // fills location: `["north"]` logged loc=north.) The builder writes
        // Ref::Null as 0xffff; 0xffffffff was sent live too with the same
        // result, so both readings of "null" are accepted by DD.
        let f = click(kind::CLICK, Ref::Obj(0), Ref::Null, "north", "p");
        assert_eq!(f, hex("03 00 00 00 01 00 00 00 00 03 00 00 ff ff 00 00 04 6e 6f 72 74 68 00 04 70 00"));
        assert_eq!(
            frame(kind::CLICK, 0, Ref::Obj(0), &[Arg::Ref(Ref::Mob(1)), Arg::Text(b"north".to_vec()), Arg::Text(b"p".to_vec())]),
            hex("03 00 00 00 01 00 00 00 00 03 00 02 01 00 00 00 04 6e 6f 72 74 68 00 04 70 00"),
        );
        // mob ref 0 (own mob, confirmed by 0x71/0x09): CLICKLOG fired, and
        // `src << "..."` reached the client as a 0x27 output.
        // `03 00 00 00 02 00 00 00 00 00` -> "You clicked something."
        assert_eq!(frame(kind::CLICK, 0, Ref::Mob(0), &[]), hex("03 00 00 00 02 00 00 00 00 00"));
        // location as a mob ref: `loc=Guest-1234567890` in the log
        assert_eq!(
            frame(kind::CLICK, 0, Ref::Obj(0), &[Arg::Ref(Ref::Mob(0)), Arg::Text(b"north".to_vec()), Arg::Text(b"p".to_vec())]),
            hex("03 00 00 00 01 00 00 00 00 03 00 02 00 00 00 00 04 6e 6f 72 74 68 00 04 70 00"),
        );
        // A null src does nothing (no CLICKLOG, no reply) — both encodings.
        assert_eq!(frame(kind::CLICK, 0, Ref::Null, &[]), hex("03 00 00 00 00 ff ff 00 00 00"));
    }

    #[test]
    fn turf_ref_packing_proved_against_dd() {
        // Three asymmetric clicks, 2026-12-30, re/chatworld on 51840. The
        // TURFCLICK line is the turf the server resolved the packed ref to:
        //   packed (5<<16)|5  -> "the turf (6,6,1)"
        //   packed (5<<16)|2  -> "the turf (3,6,1)"
        //   packed (2<<16)|5  -> "the turf (6,3,1)"
        // so ref = ((y-1) << 16) | (x-1) in map coords; display coords
        // (BYOND's minus 1) pack directly.
        assert_eq!(turf_ref(5, 5), (5u32 << 16) | 5);
        assert_eq!(turf_ref(2, 5), (5u32 << 16) | 2);
        assert_eq!(turf_ref(5, 2), (2u32 << 16) | 5);
        // The exact frames sent, and what came back:
        assert_eq!(frame(kind::CLICK, 0, Ref::Turf((5 << 16) | 2), &[]), hex("03 00 00 00 03 02 00 05 00 00")); // -> TURFCLICK (3,6,1)
        assert_eq!(frame(kind::CLICK, 0, Ref::Turf((2 << 16) | 5), &[]), hex("03 00 00 00 03 05 00 02 00 00")); // -> TURFCLICK (6,3,1)
        assert_eq!(frame(kind::CLICK, 0, Ref::Turf((5 << 16) | 5), &[]), hex("03 00 00 00 03 05 00 05 00 00")); // -> TURFCLICK (6,6,1)
        // A z byte in bits 24-31 (z=2 on a one-z world) is silently dropped:
        // `03 00 00 00 03 02 00 05 01 00` -> nothing. Consistent with a z
        // byte there, but unproven — see turf_ref docs.
        assert_eq!(turf_ref_tile((1 << 24) | (5 << 16) | 2), None);
        assert_eq!(turf_ref_tile((5 << 16) | 2), Some((2, 5)));
    }

    #[test]
    fn datum_with_verbs_is_not_dropped() {
        // The player's mob with verbs 7, 6 and 5; before 2026-12-30 this returned None.
        let d = crate::datum::parse(&hex(
            "04 00 00 00 47 75 65 73 74 2d 31 32 33 34 35 36 37 38 39 30 00 00 00 00 00 00 00 6d 00 00 20 00 20 00 00 00 00 00 02 06 00 00 00 00 00 01 ff ff 00 00 03 00 07 00 06 00 05 00 00 00 00 00 00 00 80 40 00 00",
        ))
        .unwrap();
        assert_eq!((d.name.as_str(), d.verbs.as_slice(), d.layer), ("Guest-1234567890", &[7u32, 6, 5][..], 4.0));
    }

    #[test]
    fn menu_verbs() {
        let verb = |range, src_mode, flags, args: Vec<ArgSpec>| VerbDef { id: 1, name: "v".into(), desc: String::new(), category: String::new(), range, src_mode, flags, flags_ext: 0, args };
        let at = |x, y| Spot { src: Ref::Obj(4), away: Some((x, y)), myself: false, seen: (12, 12, 9, 9) };
        // Goonstation: "Move Inside" is `set src in oview(1)`, "Help" `set src in view()`.
        let (inside, help) = (verb(1, 2, 4, vec![]), verb(0x7d, 1, 4, vec![]));
        assert!(inside.offered_by(&at(1, -1)) && !inside.offered_by(&at(2, 0)));
        assert!(help.offered_by(&at(-12, 9)) && !help.offered_by(&at(13, 0)));
        assert!(!verb(0x7d, 1, 0x45, vec![]).offered_by(&at(0, 0)), "hidden");
        assert!(!verb(0xff, 0, 4, vec![]).offered_by(&at(0, 0)), "only from the bag");
        let pick_up = verb(0xff, 0, 4, vec![ArgSpec { mask: accepts::OBJ, scope: [1, 1] }]);
        assert!(pick_up.takes(&at(1, 1)) && !pick_up.takes(&at(2, 1)));
        assert!(!pick_up.takes(&Spot { src: Ref::Mob(4), ..at(0, 0) }), "not a person");
    }
}
