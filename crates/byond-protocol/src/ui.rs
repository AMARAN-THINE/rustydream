//! Interface frames: the skin, winset and its relatives, output to controls,
//! browser windows, resources offered by name, and prompts with their replies.
//!
//! Layouts were found by changing one DM call at a time against DreamDaemon
//! 516.1694 (2026-12-30); see PROTOCOL.md "Interface frames". Reply layouts
//! come from libbyond's own senders and were accepted live. Strings end in NUL.
//!
//! Every builder returns `(type, payload)` for `GameSession::send_raw`.

use crate::command::{accepts, ArgSpec};

pub mod s2c {
    pub const CHOICE: u16 = 0x39;
    pub const CHOICES: u16 = 0x3f;
    pub const PROMPT: u16 = 0x62;
    pub const LINK: u16 = 0x79;
    pub const BROWSE: u16 = 0x84;
    pub const ALERT: u16 = 0x92;
    pub const OUTPUT_TO: u16 = 0xa7;
    pub const WINSET: u16 = 0xa8;
    pub const WINGET: u16 = 0xa9;
    pub const SKIN: u16 = 0xaf;
    pub const OUTPUT_REF: u16 = 0xb0;
    pub const WINCLONE: u16 = 0xb1;
    pub const WINSHOW: u16 = 0xb2;
    pub const OUTPUT_CLEAR: u16 = 0xb4;
    pub const RESOURCE: u16 = 0xfe;
}

pub mod c2s {
    pub const RSC_FETCH: u16 = 0x3c;
    pub const PROMPT_REPLY: u16 = 0x62;
    pub const CHOICE: u16 = 0x63;
    pub const CHOICES: u16 = 0x64;
    pub const TOPIC: u16 = 0x81;
    pub const ALERT_REPLY: u16 = 0x92;
    pub const WINGET_REPLY: u16 = 0xa9;
}

/// More [`ArgSpec::mask`] bits, seen in prompts.
pub const ACCEPTS_PASSWORD: u32 = 0x8000;

#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    /// The world's `.dmf` as text, empty without a skin; then the hub path. The
    /// last number was 1 on Goonstation and 0 on test worlds; meaning unknown.
    Skin { dmf: String, hub: String, unknown: u16 },
    /// `control` is empty for null and may be a list, `a;b`. `params` is
    /// `list2params()` text, or whatever string the DM code gave.
    Winset { control: String, params: String },
    /// Answer with [`winget_reply`].
    Winget { control: String, params: String, id: u32 },
    /// Answer with [`winget_reply`] too: the control's type, or "".
    Winexists { control: String, id: u32 },
    Winclone { template: String, clone: String },
    Winshow { window: String, show: bool },
    /// `output(text, control)`; `control` may be `name:function`, and `text` is
    /// then `list2params()` arguments. The line feed the server adds is removed.
    Output { control: String, text: String },
    /// `output(null, control)`.
    OutputClear { control: String },
    /// `output(atom, control)`, or `<< atom` with an empty control. `kind` is
    /// 1 turf, 2 obj, 3 mob, 4 area; `datum` looks like the 0x26 reference.
    OutputAtom { control: String, kind: u8, reference: u32, datum: u32 },
    Browse(Browse),
    /// `browse_rsc()`: from now on browser pages may ask for `name` (empty: the
    /// resource's own name). Get it with [`resource_request`].
    Resource { id: u32, name: String },
    Link(String),
    Prompt(Prompt),
    Alert(Alert),
    /// Answer to [`choices_request`]. Equal names are listed once.
    Choices(Vec<String>),
    /// Answer to [`choice_lookup`]; `Null` if there is no such choice. The
    /// number after it was 0 or 4; meaning unknown.
    Choice(Value, u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Browse {
    pub html: String,
    /// `window=w1;size=300x200;can_close=0`, as in the DM code.
    pub options: String,
    /// `browse(null, ..)`: close the window. Different from empty html.
    pub close: bool,
}

impl Browse {
    pub fn option(&self, name: &str) -> Option<&str> {
        option(&self.options, name)
    }
}

/// Value of `name` in `a=b;c=d` text; `,` and `&` part options too, ref:
/// `/proc/browse`. Case of the name does not matter.
pub fn option<'a>(options: &'a str, name: &str) -> Option<&'a str> {
    let mut all = options.split([';', ',', '&']).filter_map(|o| o.split_once('='));
    all.find(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim())
}

/// `input()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    pub title: String,
    pub default: String,
    pub message: String,
    pub accepts: ArgSpec,
    pub id: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    pub id: u32,
    pub message: String,
    pub title: String,
    /// Without the empty ones.
    pub buttons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Num(f32),
    Text(String),
    /// Reference type and number, as in a [`Frame::Choice`].
    Ref(u8, u32),
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn bytes<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (a, b) = self.0.split_first_chunk::<N>()?;
        self.0 = b;
        Some(*a)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.bytes::<1>()?[0])
    }
    fn u16(&mut self) -> Option<u16> {
        self.bytes().map(u16::from_le_bytes)
    }
    fn u32(&mut self) -> Option<u32> {
        self.bytes().map(u32::from_le_bytes)
    }
    fn text(&mut self) -> Option<String> {
        let n = self.0.iter().position(|&b| b == 0)?;
        let s = crate::text::plain(&self.0[..n]);
        self.0 = &self.0[n + 1..];
        Some(s)
    }
}

impl Frame {
    /// `None` if the type is not an interface frame, or the payload does not
    /// fit its layout to the last byte.
    pub fn parse(type_: u16, payload: &[u8]) -> Option<Frame> {
        let mut r = Reader(payload);
        let frame = match type_ {
            s2c::SKIN => Frame::Skin { dmf: r.text()?, hub: r.text()?, unknown: r.u16()? },
            s2c::WINSET => Frame::Winset { control: r.text()?, params: r.text()? },
            s2c::WINGET => {
                let (control, params, id) = (r.text()?, r.text()?, r.u32()?);
                // winexists() is the same frame with a byte 1 added.
                match r.u8() {
                    None => Frame::Winget { control, params, id },
                    Some(1) => Frame::Winexists { control, id },
                    Some(_) => return None,
                }
            }
            s2c::WINCLONE => Frame::Winclone { template: r.text()?, clone: r.text()? },
            s2c::WINSHOW => Frame::Winshow { window: r.text()?, show: r.u8()? != 0 },
            s2c::OUTPUT_TO => {
                let mut text = r.text()?;
                if text.ends_with('\n') {
                    text.pop();
                }
                Frame::Output { control: r.text()?, text }
            }
            s2c::OUTPUT_CLEAR => Frame::OutputClear { control: r.text()? },
            s2c::OUTPUT_REF => {
                let (kind, reference) = (r.u8()?, r.u32()?);
                match kind {
                    1 | 4 => {}
                    // One more number for things that move: 2 obj, 1 mob.
                    2 | 3 => drop(r.u16()?),
                    _ => return None,
                }
                let datum = r.u32()?;
                Frame::OutputAtom { kind, reference, datum, control: r.text()? }
            }
            s2c::BROWSE => Frame::Browse(Browse { html: r.text()?, options: r.text()?, close: r.u8()? != 0 }),
            s2c::RESOURCE => Frame::Resource { id: r.u32()?, name: r.text()? },
            s2c::LINK => Frame::Link(r.text()?),
            s2c::PROMPT => Frame::Prompt(Prompt {
                title: r.text()?,
                default: r.text()?,
                message: r.text()?,
                accepts: ArgSpec { mask: r.u32()?, scope: r.bytes()? },
                id: r.u32()?,
            }),
            s2c::ALERT => {
                let (id, message, title, n) = (r.u32()?, r.text()?, r.text()?, r.u16()?);
                let mut buttons = (0..n).map(|_| r.text()).collect::<Option<Vec<_>>>()?;
                buttons.retain(|b| !b.is_empty());
                Frame::Alert(Alert { id, message, title, buttons })
            }
            s2c::CHOICES => {
                let n = r.u16()?;
                Frame::Choices((0..n).map(|_| r.text()).collect::<Option<_>>()?)
            }
            s2c::CHOICE => {
                let (kind, n) = (r.u8()?, r.u32()?);
                let value = match kind {
                    0 => Value::Null,
                    10 => Value::Num(f32::from_bits(n)),
                    _ => Value::Ref(kind, n),
                };
                Frame::Choice(value, r.u32()?)
            }
            _ => return None,
        };
        r.0.is_empty().then_some(frame)
    }
}

impl Prompt {
    pub fn accepts(&self, bit: u32) -> bool {
        self.accepts.mask & bit != 0
    }

    /// Whether to show a list: the names come with [`choices_request`].
    pub fn is_list(&self) -> bool {
        self.accepts.scope == [0x00, 0x40] || self.accepts(accepts::MOB | accepts::OBJ | accepts::ANYTHING)
    }

    /// Reply to a typed answer; `None` cancels. The server checks nothing: text
    /// for a number prompt reaches the DM code as text. So an answer that does
    /// not fit is refused here, and so is a typed one for a list (use
    /// [`choice_lookup`], then [`prompt_reply`]) or a file, which is not known.
    /// Cancelling always gives null, even where null is not allowed; whether
    /// the real client lets the player do that is not known.
    pub fn answer(&self, typed: Option<&str>) -> Option<(u16, Vec<u8>)> {
        let text = accepts::TEXT | accepts::MESSAGE | accepts::COLOR | ACCEPTS_PASSWORD;
        let value = match typed {
            None => Value::Null,
            Some(_) if self.is_list() => return None,
            Some(t) if self.accepts(text) => Value::Text(t.to_string()),
            Some(t) if self.accepts(accepts::NUM) => Value::Num(t.trim().parse().ok().filter(|n: &f32| n.is_finite())?),
            Some(_) => return None,
        };
        Some(prompt_reply(self.id, &value))
    }
}

fn put_text(out: &mut Vec<u8>, s: &str) {
    out.extend(s.bytes().filter(|&b| b != 0));
    out.push(0);
}

/// Answer to winget (`list2params()` text for several values) and winexists.
pub fn winget_reply(id: u32, value: &str) -> (u16, Vec<u8>) {
    let mut p = Vec::new();
    put_text(&mut p, value);
    p.extend(id.to_le_bytes());
    (c2s::WINGET_REPLY, p)
}

/// Answer to an alert: the text of the button.
pub fn alert_reply(id: u32, button: &str) -> (u16, Vec<u8>) {
    let mut p = id.to_le_bytes().to_vec();
    put_text(&mut p, button);
    (c2s::ALERT_REPLY, p)
}

/// Answer to a prompt, with any value. See [`Prompt::answer`] for typed text.
pub fn prompt_reply(id: u32, value: &Value) -> (u16, Vec<u8>) {
    let mut p = Vec::new();
    let mut reference = |kind: u8, n: u32| {
        p.extend([0, kind]);
        p.extend(n.to_le_bytes());
    };
    match value {
        Value::Null => reference(0, 0xffff),
        Value::Ref(kind, n) => reference(*kind, *n),
        Value::Num(n) => {
            p.push(1);
            p.extend(n.to_le_bytes());
        }
        Value::Text(s) => {
            p.push(4);
            put_text(&mut p, s);
        }
    }
    p.extend(id.to_le_bytes());
    (c2s::PROMPT_REPLY, p)
}

fn choice_request(type_: u16, id: u32, text: &str, mask: u32) -> (u16, Vec<u8>) {
    let mut p = Vec::new();
    put_text(&mut p, text);
    p.extend(id.to_le_bytes());
    p.extend(mask.to_le_bytes());
    (type_, p)
}

/// Ask for the choices of a list prompt that begin with `prefix`. `mask` keeps
/// only some types ([`accepts`]); 0 keeps all.
pub fn choices_request(id: u32, prefix: &str, mask: u32) -> (u16, Vec<u8>) {
    choice_request(c2s::CHOICES, id, prefix, mask)
}

/// Ask what a chosen name stands for, to reply with it. The name is written as on BYOND's command
/// line, with `-` for a space and a space after it (as BYOND's client does, says Fugue's
/// `model/prompt.cpp`).
pub fn choice_lookup(id: u32, name: &str) -> (u16, Vec<u8>) {
    let mut text = String::new();
    for c in name.chars() {
        match c {
            '\r' => {}
            '\n' => text.push_str("\\n"),
            '\t' => text.push_str("\\t"),
            ' ' => text.push('-'),
            '\\' | '"' | '\'' => text.extend(['\\', c]),
            c => text.push(c),
        }
    }
    text.push(' ');
    choice_request(c2s::CHOICE, id, &text, 0)
}

/// The part of a `byond://?src=[0x..];a=1` link that goes to the server, or
/// `None` if the link is something else (`byond://winset?..`, `http://..`).
pub fn topic_query(url: &str) -> Option<&str> {
    let (scheme, rest) = url.trim().split_once(':')?;
    let rest = rest.trim_start_matches('/');
    rest.strip_prefix('?').filter(|_| scheme.eq_ignore_ascii_case("byond"))
}

/// Follow a `byond://?query` link: the server runs `client/Topic(query, ..)`,
/// which calls `Topic()` of the `src` it names. The query goes as written in
/// the link, URL codes and all; the server decodes it for `href_list`.
pub fn topic(query: &str) -> (u16, Vec<u8>) {
    let mut p = Vec::new();
    put_text(&mut p, query);
    (c2s::TOPIC, p)
}

/// Fetch a [`Frame::Resource`]: the server announces it in a 0x9f frame, and
/// sends it after the usual [`crate::rsc::rsc_ack`].
pub fn resource_request(id: u32) -> (u16, Vec<u8>) {
    (c2s::RSC_FETCH, id.to_le_bytes().to_vec())
}

/// What to do with the file of a 0x9f announcement, from its action string
/// (`##action=browse_file;options=window%3dw1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileAction {
    /// Keep it as a resource.
    Load,
    /// `browse(file, options)`.
    Browse { options: String },
    /// `output(file, control)`.
    Output { control: String },
    Run,
    /// `ftp()`: offer to save it.
    Save,
}

impl FileAction {
    pub fn parse(action: &str) -> Option<FileAction> {
        let get = |name| option(action, name).map(url_decode).unwrap_or_default();
        Some(match option(action, "##action")? {
            "load_rsc" => FileAction::Load,
            "browse_file" => FileAction::Browse { options: get("options") },
            "output_file" => FileAction::Output { control: get("window") },
            "run" => FileAction::Run,
            "ftp" => FileAction::Save,
            _ => return None,
        })
    }
}

/// Whether the file of a 0x9f announcement comes as it is (byte 21 is 0) or
/// obfuscated (0x83, see [`crate::rsc::rsc_deobfuscate`]). Seen: 0 for .html
/// and .txt, 0x83 for .dmi. `RscData::resource_file` does not look at this and
/// would garble a plain file.
pub fn file_is_plain(announcement: &[u8]) -> Option<bool> {
    announcement.get(21).map(|b| b & 0x80 == 0)
}

fn url_decode(s: &str) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        let hex = |n: usize| b.get(n).and_then(|&c| (c as char).to_digit(16));
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 2;
            }
            (b'+', ..) => out.push(b' '),
            (c, ..) => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect()
    }
    fn s(t: &str) -> String {
        t.to_string()
    }

    /// Frames captured from DreamDaemon 516.1694 on 2026-12-30, with the DM
    /// call that made each.
    fn captured() -> Vec<(u16, &'static str, Frame)> {
        let browse = |html: &str, options: &str, close| Frame::Browse(Browse { html: s(html), options: s(options), close });
        let atom = |kind, reference, datum| Frame::OutputAtom { control: s("o"), kind, reference, datum };
        let prompt = |default: &str, mask, scope, id| Frame::Prompt(Prompt { title: s("title"), default: s(default), message: s("msg"), accepts: ArgSpec { mask, scope }, id });
        let alert = |id, title: &str, b: &[&str]| Frame::Alert(Alert { id, message: s("msg"), title: s(title), buttons: b.iter().map(|b| s(b)).collect() });
        vec![
            // A world without a skin.
            (0xaf, "00000000", Frame::Skin { dmf: s(""), hub: s(""), unknown: 0 }),
            // winset(M, "mw", "pos=5,6"); winset(M, null, "mw.size=1x1"); winset(M, "mw", list("title"="a b&c\"d", "x"="1"))
            (0xa8, "6d7700706f733d352c3600", Frame::Winset { control: s("mw"), params: s("pos=5,6") }),
            (0xa8, "006d772e73697a653d31783100", Frame::Winset { control: s(""), params: s("mw.size=1x1") }),
            (0xa8, "6d77007469746c653d612b62253236632532326426783d3100", Frame::Winset { control: s("mw"), params: s("title=a+b%26c%22d&x=1") }),
            // winget(M, "mw", "pos;size"); winexists(M, "mw")
            (0xa9, "6d7700706f733b73697a650002000000", Frame::Winget { control: s("mw"), params: s("pos;size"), id: 2 }),
            (0xa9, "6d7700000000000001", Frame::Winexists { control: s("mw"), id: 0 }),
            (0xb1, "6d7700636c6f6e6500", Frame::Winclone { template: s("mw"), clone: s("clone") }),
            (0xb2, "636c6f6e650001", Frame::Winshow { window: s("clone"), show: true }),
            (0xb2, "636c6f6e650000", Frame::Winshow { window: s("clone"), show: false }),
            // output("hello", "out1"); output(list2params(list("a b","c")), "b1:fn"); output("", "o"); output(null, "out1")
            (0xa7, "68656c6c6f0a006f75743100", Frame::Output { control: s("out1"), text: s("hello") }),
            (0xa7, "612b6226630a0062313a666e00", Frame::Output { control: s("b1:fn"), text: s("a+b&c") }),
            (0xa7, "0a006f00", Frame::Output { control: s("o"), text: s("") }),
            (0xb4, "6f75743100", Frame::OutputClear { control: s("out1") }),
            // output() of an obj, a mob, a turf and an area.
            (0xb0, "02000000000200050000006f00", atom(2, 0, 5)),
            (0xb0, "03000000000100040000006f00", atom(3, 0, 4)),
            (0xb0, "017b000000000000006f00", atom(1, 0x7b, 0)),
            (0xb0, "0400000000010000006f00", atom(4, 0, 1)),
            // browse("<b>hi</b>"), with options, browse(null, "window=w1"), browse("", "window=z")
            (0x84, "3c623e68693c2f623e000000", browse("<b>hi</b>", "", false)),
            (0x84, "3c623e68693c2f623e0077696e646f773d77313b73697a653d333030783230303b63616e5f636c6f73653d300000", browse("<b>hi</b>", "window=w1;size=300x200;can_close=0", false)),
            (0x84, "0077696e646f773d77310001", browse("", "window=w1", true)),
            (0x84, "0077696e646f773d7a0000", browse("", "window=z", false)),
            // browse_rsc('s.html', "named.html"); browse_rsc('s.html')
            (0xfe, "020000006e616d65642e68746d6c00", Frame::Resource { id: 2, name: s("named.html") }),
            (0xfe, "0200000000", Frame::Resource { id: 2, name: s("") }),
            (0x79, "687474703a2f2f6578616d706c652e636f6d2f3f613d3100", Frame::Link(s("http://example.com/?a=1"))),
            // input(..) as text|null, as num, as color, in list(..), as null|mob in world
            (0x62, "7469746c6500646566006d73670084000000000003000000", prompt("def", accepts::TEXT | accepts::NULL, [0, 0], 3)),
            (0x62, "7469746c650035006d73670008000000000004000000", prompt("5", accepts::NUM, [0, 0], 4)),
            (0x62, "7469746c650023666630303030006d73670000000200000007000000", prompt("#ff0000", accepts::COLOR, [0, 0], 7)),
            (0x62, "7469746c650074776f006d73670000000000004008000000", prompt("two", 0, [0, 0x40], 8)),
            (0x62, "7469746c6500006d736700810000007f100c000000", prompt("", accepts::MOB | accepts::NULL, [0x7f, 0x10], 12)),
            // alert(M, "msg"); alert(M, "msg", "title", "A", "B", "C") and without "C"
            (0x92, "100000006d7367000003004f4b000000", alert(16, "", &["OK"])),
            (0x92, "110000006d7367007469746c65000300410042004300", alert(17, "title", &["A", "B", "C"])),
            (0x92, "120000006d7367007469746c650003004100420000", alert(18, "title", &["A", "B"])),
            // Choices of list("one","two","three"); then lookups of a text, a mob, a number, a turf and nothing.
            (0x3f, "03006f6e650074776f00746872656500", Frame::Choices(vec![s("one"), s("two"), s("three")])),
            (0x3f, "0000", Frame::Choices(vec![])),
            (0x39, "06c401000000000000", Frame::Choice(Value::Ref(6, 0x1c4), 0)),
            (0x39, "020000000000000000", Frame::Choice(Value::Ref(2, 0), 0)),
            (0x39, "0a0000204000000000", Frame::Choice(Value::Num(2.5), 0)),
            (0x39, "077a00000000000000", Frame::Choice(Value::Ref(7, 0x7a), 0)),
            (0x39, "00ffff000004000000", Frame::Choice(Value::Null, 4)),
        ]
    }

    #[test]
    fn captured_frames() {
        for (t, h, want) in captured() {
            assert_eq!(Frame::parse(t, &hex(h)), Some(want), "{t:02x} {h}");
        }
        assert_eq!(Frame::parse(0x27, b"hi\n\0"), None);
    }

    #[test]
    fn cut_or_padded_frames_are_refused() {
        for (t, h, frame) in captured() {
            let b = hex(h);
            for n in 0..b.len() {
                let cut = Frame::parse(t, &b[..n]);
                // winexists() without its last byte is a whole winget() frame.
                if let (Frame::Winexists { control, id }, true) = (&frame, n + 1 == b.len()) {
                    assert_eq!(cut, Some(Frame::Winget { control: control.clone(), params: s(""), id: *id }));
                } else {
                    assert_eq!(cut, None, "{t:02x} {h} cut to {n}");
                }
            }
            assert_eq!(Frame::parse(t, &[&b[..], &[7]].concat()), None, "{t:02x} {h} padded");
        }
        // Counts that promise more than there is.
        assert_eq!(Frame::parse(0x3f, &[0xff, 0xff, 0]), None);
        assert_eq!(Frame::parse(0x92, &[0, 0, 0, 0, 0, 0, 0xff, 0xff]), None);
    }

    #[test]
    fn replies_the_server_accepted() {
        assert_eq!(winget_reply(0, "pos=1%2c2"), (0xa9, hex("706f733d31253263320000000000")));
        assert_eq!(alert_reply(0, "B"), (0x92, hex("000000004200")));
        assert_eq!(prompt_reply(3, &Value::Text(s("two"))), (0x62, hex("0474776f0003000000")));
        assert_eq!(prompt_reply(3, &Value::Num(2.5)), (0x62, hex("010000204003000000")));
        assert_eq!(prompt_reply(3, &Value::Null), (0x62, hex("0000ffff000003000000")));
        assert_eq!(prompt_reply(3, &Value::Ref(2, 0)), (0x62, hex("00020000000003000000")));
        assert_eq!(choices_request(1, "", 0), (0x64, hex("000100000000000000")));
        assert_eq!(choice_lookup(0, "two"), (0x63, hex("74776f20000000000000000000")));
        // As Fugue recorded it from BYOND's client.
        assert_eq!(choice_lookup(0, "Captain's Office"), (0x63, hex("4361707461696e5c27732d4f666669636520000000000000000000")));
        assert_eq!(resource_request(2), (0x3c, hex("02000000")));
    }

    #[test]
    fn topic_links() {
        assert_eq!(topic("src=[0x2000000];a=1"), (0x81, hex("7372633d5b3078323030303030305d3b613d3100")));
        assert_eq!(topic_query("byond://?src=[0x2000000];a=1"), Some("src=[0x2000000];a=1"));
        assert_eq!(topic_query("BYOND:?a=b?c"), Some("a=b?c"));
        for other in ["byond://winset?command=x", "http://a/?b", "?a=1", "", "byond://127.0.0.1:1"] {
            assert_eq!(topic_query(other), None, "{other}");
        }
    }

    #[test]
    fn typed_answers_must_fit() {
        let p = |mask, scope| Prompt { title: s(""), default: s(""), message: s(""), accepts: ArgSpec { mask, scope }, id: 1 };
        let num = p(accepts::NUM, [0, 0]);
        assert_eq!(num.answer(Some(" 2.5 ")), Some(prompt_reply(1, &Value::Num(2.5))));
        assert!(num.answer(Some("x")).is_none() && num.answer(Some("inf")).is_none());
        assert_eq!(p(accepts::MESSAGE, [0, 0]).answer(Some("5")), Some(prompt_reply(1, &Value::Text(s("5")))));
        assert_eq!(num.answer(None), Some(prompt_reply(1, &Value::Null)));
        let list = p(0, [0, 0x40]);
        assert!(list.is_list() && !num.is_list() && list.answer(Some("one")).is_none());
        assert!(p(accepts::FILE, [0, 0]).answer(Some("c:\\x")).is_none());
    }

    #[test]
    fn options_and_file_actions() {
        let b = Browse { html: s(""), options: s("window=w1;Size=300x200;can_close=0"), close: false };
        assert_eq!((b.option("window"), b.option("size"), b.option("title")), (Some("w1"), Some("300x200"), None));
        // Action strings of 0x9f announcements, captured.
        assert_eq!(FileAction::parse("##action=browse_file;options=window%3dw1"), Some(FileAction::Browse { options: s("window=w1") }));
        assert_eq!(FileAction::parse("##action=output_file;window=o"), Some(FileAction::Output { control: s("o") }));
        assert_eq!(FileAction::parse("##action=load_rsc"), Some(FileAction::Load));
        assert_eq!(FileAction::parse("##action=run"), Some(FileAction::Run));
        assert_eq!(FileAction::parse("##action=ftp"), Some(FileAction::Save));
        assert_eq!(FileAction::parse("load_rsc"), None);
        let html = hex("58762909ffffffff0000000002000000010c00000000732e68746d6c002323616374696f6e3d6c6f61645f7273630000");
        let dmi = hex("a643a8ddffffffff0000000002000000015401000083742e646d69002323616374696f6e3d6c6f61645f7273630000");
        assert_eq!((file_is_plain(&html), file_is_plain(&dmi), file_is_plain(&dmi[..21])), (Some(true), Some(false), None));
    }
}
