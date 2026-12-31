//! The `.dmf` file: macro sets, menus and windows, each a list of elems with
//! `name = value` attributes. Grammar read off goonstation/interface/skin.dmf
//! and byond-win/byond/cfg/byond.dmf.

use crate::command::{closing_quote, unescape};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetKind {
    Macro,
    Menu,
    Window,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Elem {
    /// Empty when the file gives none.
    pub id: String,
    /// Line of `elem` in the file; 0 when made at runtime.
    pub line: usize,
    /// In file order. Quotes are removed and escapes resolved.
    pub attrs: Vec<(String, String)>,
}

/// `macro "id"`, `menu "id"` or `window "id"`. A window's own attributes are
/// on the elem that has the window's id (skin.dmf:467-468).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Set {
    pub kind: SetKind,
    pub id: String,
    pub elems: Vec<Elem>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dmf {
    pub sets: Vec<Set>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DmfError {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for DmfError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}
impl std::error::Error for DmfError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Color {
    None,
    Rgb(u8, u8, u8),
}

/// `true`/`false`, and `1`/`0` (code/datums/tooltips.dm:228, :400).
pub fn parse_bool(s: &str) -> Option<bool> {
    match s {
        "1" => Some(true),
        "0" => Some(false),
        _ if s.eq_ignore_ascii_case("true") => Some(true),
        _ if s.eq_ignore_ascii_case("false") => Some(false),
        _ => None,
    }
}

/// `1,2` or `1x2`. Either form is taken for any pair: viewport.dm:40 sets
/// `size` to `256,256`. Fractions are cut off (skin_input_box.dm:114).
pub fn parse_pair(s: &str) -> Option<(i32, i32)> {
    let (a, b) = s.split_once([',', 'x'])?;
    let n = |s: &str| s.trim().parse::<f32>().ok().filter(|n| n.is_finite()).map(|n| n as i32);
    Some((n(a)?, n(b)?))
}

impl Elem {
    pub fn get(&self, attr: &str) -> Option<&str> {
        self.attrs.iter().rev().find(|(n, _)| n.eq_ignore_ascii_case(attr)).map(|(_, v)| v.as_str())
    }

    pub fn set(&mut self, attr: &str, value: String) {
        match self.attrs.iter_mut().rev().find(|(n, _)| n.eq_ignore_ascii_case(attr)) {
            Some(a) => a.1 = value,
            None => self.attrs.push((attr.to_string(), value)),
        }
    }

    pub fn bool(&self, attr: &str) -> Option<bool> {
        parse_bool(self.get(attr)?)
    }
    pub fn num(&self, attr: &str) -> Option<f32> {
        self.get(attr)?.trim().parse().ok().filter(|n: &f32| n.is_finite())
    }
    pub fn pair(&self, attr: &str) -> Option<(i32, i32)> {
        parse_pair(self.get(attr)?)
    }
    /// `none`, `#rgb` or `#rrggbb`; other forms give `None`.
    pub fn color(&self, attr: &str) -> Option<Color> {
        let s = self.get(attr)?;
        if s.eq_ignore_ascii_case("none") {
            return Some(Color::None);
        }
        let h = s.strip_prefix('#').filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))?;
        let n = u32::from_str_radix(h, 16).ok()?;
        match h.len() {
            3 => Some(Color::Rgb((n >> 8) as u8 * 17, (n >> 4 & 15) as u8 * 17, (n & 15) as u8 * 17)),
            6 => Some(Color::Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)),
            _ => None,
        }
    }

    /// `MAIN`, `MAP`, `BUTTON`, ...; none on macros and menu items.
    pub fn kind(&self) -> Option<&str> {
        self.get("type")
    }
    pub fn pos(&self) -> Option<(i32, i32)> {
        self.pair("pos")
    }
    pub fn size(&self) -> Option<(i32, i32)> {
        self.pair("size")
    }
    /// Percent of the parent; `None` when absent or `none`.
    pub fn anchor1(&self) -> Option<(i32, i32)> {
        self.pair("anchor1")
    }
    pub fn anchor2(&self) -> Option<(i32, i32)> {
        self.pair("anchor2")
    }
    /// Default true, ref: `{skin}/param/is-visible`.
    pub fn is_visible(&self) -> bool {
        self.bool("is-visible").unwrap_or(true)
    }
    pub fn is_default(&self) -> bool {
        self.bool("is-default").unwrap_or(false)
    }
    pub fn is_disabled(&self) -> bool {
        self.bool("is-disabled").unwrap_or(false)
    }
    pub fn name(&self) -> &str {
        self.get("name").unwrap_or("")
    }
    pub fn command(&self) -> &str {
        self.get("command").unwrap_or("")
    }
    pub fn text(&self) -> &str {
        self.get("text").unwrap_or("")
    }
    /// Menu item text and the shortcut shown after its tab. The shortcut looks
    /// like a label only: byond.dmf also defines F1 and F2 as macros.
    pub fn menu_label(&self) -> (&str, Option<&str>) {
        self.name().split_once('\t').map_or((self.name(), None), |(a, b)| (a, Some(b)))
    }
}

impl Dmf {
    pub fn parse(text: &str) -> Result<Dmf, DmfError> {
        let mut out = Dmf::default();
        let mut lines = text.strip_prefix('\u{feff}').unwrap_or(text).lines().enumerate();
        while let Some((i, raw)) = lines.next() {
            let line = i + 1;
            let err = |message: String| DmfError { line, message };
            let s = raw.trim();
            if s.is_empty() {
                continue;
            }
            let (word, rest) = s.split_once(char::is_whitespace).unwrap_or((s, ""));
            let rest = rest.trim_start();
            let kind = match word {
                "macro" => Some(SetKind::Macro),
                "menu" => Some(SetKind::Menu),
                "window" => Some(SetKind::Window),
                _ => None,
            };
            // An attribute may be called `macro` or `menu` too (skin.dmf:735).
            if !rest.starts_with('=') && (kind.is_some() || word == "elem") {
                let id = match rest {
                    "" => String::new(),
                    _ => rest
                        .strip_prefix('"')
                        .and_then(|r| r.strip_suffix('"'))
                        .map(unescape)
                        .ok_or_else(|| err(format!("bad id: {rest}")))?,
                };
                match (kind, out.sets.last_mut()) {
                    (Some(_), _) if id.is_empty() => return Err(err(format!("{word} needs an id"))),
                    (Some(kind), _) => out.sets.push(Set { kind, id, elems: vec![] }),
                    (None, Some(set)) => set.elems.push(Elem { id, line, attrs: vec![] }),
                    (None, None) => return Err(err("elem outside macro, menu or window".into())),
                }
                continue;
            }
            let (name, value) = s.split_once('=').ok_or_else(|| err(format!("expected `name = value`: {s}")))?;
            let (name, value) = (name.trim(), value.trim_start());
            if name.is_empty() || name.contains(|c: char| c.is_whitespace() || c == '"') {
                return Err(err(format!("bad attribute name: {name:?}")));
            }
            let value = match value.chars().next() {
                Some(q @ ('"' | '\'')) => {
                    // A string left open goes on in the next lines.
                    let (mut body, mut part) = (String::new(), &value[1..]);
                    let tail = loop {
                        if let Some(n) = closing_quote(part, q) {
                            body.push_str(&part[..n]);
                            break part[n + 1..].trim();
                        }
                        body.push_str(part);
                        body.push('\n');
                        part = lines.next().ok_or_else(|| err("string is never closed".into()))?.1;
                    };
                    if !tail.is_empty() {
                        return Err(err(format!("text after the closing quote: {tail}")));
                    }
                    unescape(&body)
                }
                _ => value.to_string(),
            };
            let elem = out.sets.last_mut().and_then(|s| s.elems.last_mut());
            elem.ok_or_else(|| err("attribute outside an elem".into()))?.attrs.push((name.to_string(), value));
        }
        Ok(out)
    }
}
