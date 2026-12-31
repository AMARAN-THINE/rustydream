//! The status panel: BYOND's INFO control, filled by `Stat()`.
//!
//! The layout and the rules for tokens and tabs are ported from fugue (Unlicense), commit 5a1db95,
//! proto/dec_s2c_006a_stat_panel.cpp, model/statpanel.* and model/world.cpp. Checked here against
//! recorded Goonstation games and a live DreamDaemon (ss13-client/tests/live_statpanel.rs).
//!
//! * 0x6a, server to client: `[u8 flags][u8 token]`, then 01 value (`client.statobj`), 02 `[u16 n][name NUL; n]`
//!   the tabs, 04 `[u16 tab]` the one shown, 08 value (a turf, meaning unknown);
//!   `[u16 n]`, n × `[name NUL][value][u16 row]` new or changed rows, `[u16 n][u16 row; n]` rows that went away.
//! * A value is `[u8 kind]` and: 01 turf `[u32 number][u32 appearance]`, 04 area `[u32 ref][u32 appearance]`; 02 object, 03 mob
//!   `[u32 ref][u16 id][u32 appearance]`; 06 `[text NUL]`; 0c `[u32]`; 0f `[u16 n][value; n]`; 2a `[f32]`; others nothing.
//! * 0x6b, client to server: `[u16 tab][u8 token][name NUL]`, show another tab.

use crate::command::{self, Arg, Ref, VerbDef};

const PANEL: u16 = 0x6a;
pub const SELECT: u16 = 0x6b;
/// More rows than any game shows; a server may not fill our memory.
const MAX_ROWS: usize = 4096;
/// Lists in lists.
const MAX_DEPTH: u8 = 8;
/// What the client calls every tab of verbs when it asks for one.
const VERBS: &str = "verbs";

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Empty,
    Text(String),
    Num(f32),
    /// Something to click on, shown by its appearance. Areas have no source.
    Atom { src: Option<Ref>, appearance: u32 },
    /// Kinds 0c and 0f, never seen from a game.
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub name: String,
    pub value: Value,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Frame {
    pub token: u8,
    pub tabs: Option<Vec<String>>,
    pub selected: Option<u16>,
    pub rows: Vec<(u16, Row)>,
    pub removed: Vec<u16>,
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
    fn text(&mut self) -> Option<String> {
        let n = self.0.iter().position(|&b| b == 0)?;
        let s = crate::text::plain(&self.0[..n]);
        self.0 = &self.0[n + 1..];
        Some(s)
    }
    fn value(&mut self, depth: u8) -> Option<Value> {
        Some(match self.u8()? {
            kind @ (1 | 4) => {
                let r = self.u32()?;
                Value::Atom { src: (kind == 1).then_some(Ref::TurfId(r)), appearance: self.u32()? }
            }
            kind @ (2 | 3) => {
                let r = self.u32()?;
                self.u16()?;
                Value::Atom { src: Some(if kind == 2 { Ref::Obj(r) } else { Ref::Mob(r) }), appearance: self.u32()? }
            }
            6 => Value::Text(self.text()?),
            0x0c => self.u32().map(|_| Value::Other)?,
            0x0f if depth == 0 => return None,
            0x0f => {
                for _ in 0..self.u16()? {
                    self.value(depth - 1)?;
                }
                Value::Other
            }
            0x2a => Value::Num(f32::from_bits(self.u32()?)),
            _ => Value::Empty,
        })
    }
}

/// `None`: another kind of frame, or not understood to the last byte.
pub fn parse(type_: u16, payload: &[u8]) -> Option<Frame> {
    if type_ != PANEL {
        return None;
    }
    let r = &mut Rd(payload);
    let flags = r.u8()?;
    let mut f = Frame { token: r.u8()?, ..Default::default() };
    if flags & 0xf0 != 0 {
        return None;
    }
    if flags & 1 != 0 {
        r.value(MAX_DEPTH)?;
    }
    if flags & 2 != 0 {
        f.tabs = Some((0..r.u16()?).map(|_| r.text()).collect::<Option<_>>()?);
    }
    if flags & 4 != 0 {
        f.selected = Some(r.u16()?);
    }
    if flags & 8 != 0 {
        r.value(MAX_DEPTH)?;
    }
    for _ in 0..r.u16()? {
        let row = Row { name: r.text()?, value: r.value(MAX_DEPTH)? };
        f.rows.push((r.u16()?, row));
    }
    f.removed = (0..r.u16()?).map(|_| r.u16()).collect::<Option<_>>()?;
    r.0.is_empty().then_some(f)
}

/// What the panel shows now.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Panel {
    /// The tabs of `Stat()`. After them come the client's own: [`verb_tabs`].
    pub tabs: Vec<String>,
    /// Counts through both.
    pub selected: usize,
    pub rows: Vec<Row>,
    /// Of our last request. Frames with another one answer an older request.
    ours: Option<u8>,
    seen: u8,
}

impl Panel {
    /// `false`: nothing to draw anew.
    pub fn apply(&mut self, f: &Frame) -> bool {
        if f.token == 0 {
            self.ours = None;
        } else if self.ours.is_some_and(|t| t != f.token) {
            return false;
        }
        self.seen = f.token;
        // The server knows nothing of the tabs with verbs: it must not take us away from one.
        let on_verbs = self.ours.is_some() && f.tabs.is_none() && self.on_verbs();
        let mut changed = f.tabs.is_some() || !f.rows.is_empty() || !f.removed.is_empty();
        if let Some(t) = &f.tabs {
            self.tabs.clone_from(t);
        }
        if let Some(s) = f.selected.map(usize::from).filter(|_| !on_verbs) {
            if f.tabs.is_some() || s != self.selected {
                self.rows.clear();
                changed = true;
            }
            self.selected = s;
        }
        for (i, row) in &f.rows {
            let i = usize::from(*i).min(self.rows.len());
            if self.rows.get(i).is_some_and(|old| old.name == row.name) {
                self.rows[i].clone_from(row);
            } else if self.rows.len() < MAX_ROWS {
                self.rows.insert(i, row.clone());
            }
        }
        for i in &f.removed {
            if usize::from(*i) < self.rows.len() {
                self.rows.remove(usize::from(*i));
            }
        }
        changed
    }

    pub fn on_verbs(&self) -> bool {
        self.selected >= self.tabs.len()
    }

    /// Go to a tab. Send the result to the server as a [`SELECT`] frame.
    pub fn select(&mut self, tab: usize) -> Vec<u8> {
        self.selected = tab;
        self.rows.clear();
        // Never 0, that is what the server says unasked.
        let token = self.ours.unwrap_or(self.seen).wrapping_add(1).max(1);
        self.ours = Some(token);
        let mut b = (tab as u16).to_le_bytes().to_vec();
        b.push(token);
        b.extend(self.tabs.get(tab).map_or(VERBS, String::as_str).bytes());
        b.push(0);
        b
    }

    /// The command frame for a click on a row, `None` if nothing is there to click on.
    /// `Click(location, control, params)` gets the name of the tab as its location.
    pub fn click(&self, row: usize, kind: u16, control: &str, params: &str) -> Option<Vec<u8>> {
        let Value::Atom { src: Some(src), .. } = self.rows.get(row)?.value else { return None };
        let tab = self.tabs.get(self.selected)?;
        Some(command::frame(kind, 0, src, &[tab, control, params].map(|s| Arg::Text(s.as_bytes().to_vec()))))
    }
}

/// The tabs with verbs, by name, and what is in them. As in the real client, hidden verbs and
/// those with `category = null` are left out.
pub fn verb_tabs(verbs: &[(Ref, &VerbDef)]) -> std::collections::BTreeMap<String, Vec<VerbDef>> {
    let mut tabs = std::collections::BTreeMap::<String, Vec<VerbDef>>::new();
    for (_, v) in verbs.iter().filter(|(_, v)| !v.hidden() && v.flags & 0x20 == 0) {
        let tab = if v.category.is_empty() { "Commands" } else { &v.category };
        let tab = tabs.entry(tab.to_string()).or_default();
        if !tab.iter().any(|o| o.name == v.name) {
            tab.push((*v).clone());
        }
    }
    tabs.values_mut().for_each(|t| t.sort_by_key(|v| v.name.to_lowercase()));
    tabs
}

/// A number as DM prints it: 6 digits, no zeros at the end.
pub fn number(n: f32) -> String {
    if !n.is_finite() || n == 0.0 {
        return if n == 0.0 { "0".into() } else { n.to_string().to_lowercase() };
    }
    let e = format!("{n:.5e}");
    let (digits, exp) = e.split_once('e').unwrap_or((&e, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let trim = |s: &str| if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s.to_string() };
    if (-4..6).contains(&exp) {
        trim(&format!("{n:.*}", (5 - exp) as usize))
    } else {
        format!("{}e{}{:02}", trim(digits), if exp < 0 { '-' } else { '+' }, exp.abs())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        let s: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
        s.chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap()).collect()
    }
    fn row(name: &str, v: &str) -> Row {
        Row { name: name.into(), value: Value::Text(v.into()) }
    }
    fn names(p: &Panel) -> Vec<&str> {
        p.rows.iter().map(|r| r.name.as_str()).collect()
    }

    /// Real frames of a Goonstation round, in order.
    const GAME: &str = include_str!("../tests/data/statpanel.txt");

    #[test]
    fn a_recorded_round() {
        let mut p = Panel::default();
        let mut n = 0;
        for l in GAME.lines().filter(|l| !l.starts_with('#')) {
            let b = hex(l);
            p.apply(&parse(PANEL, &b).unwrap_or_else(|| panic!("{l}")));
            n += 1;
            // Cut short it is refused, at any place.
            assert!((0..b.len()).all(|i| parse(PANEL, &b[..i]).is_none()), "{l}");
        }
        assert!(n > 5);
        assert_eq!(p.tabs[0], "Status");
        assert!(p.rows.iter().any(|r| r.name == "Time To Start:" || r.name == "Map:"), "{:?}", p.rows);
        // The server names a row by its place: they must all be there once.
        let mut all = names(&p);
        all.retain(|n| !n.trim().is_empty());
        let len = all.len();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), len, "{:?}", p.rows);
    }

    #[test]
    fn rows_change_come_and_go() {
        let mut p = Panel::default();
        let f = |rows: &[(u16, &str, &str)], removed: &[u16]| Frame {
            token: 1,
            rows: rows.iter().map(|(i, n, v)| (*i, row(n, v))).collect(),
            removed: removed.to_vec(),
            ..Default::default()
        };
        p.apply(&f(&[(0, "a", "1"), (1, "b", "2"), (2, "c", "3")], &[]));
        p.apply(&f(&[(1, "b", "9"), (2, "x", "")], &[0]));
        assert_eq!(names(&p), ["b", "x", "c"]);
        assert_eq!(p.rows[0], row("b", "9"));
        assert!(!p.apply(&f(&[], &[])));
        p.apply(&f(&[(65535, "end", "")], &[65535]));
        assert_eq!(names(&p), ["b", "x", "c", "end"]);
    }

    #[test]
    fn tabs_and_tokens() {
        let mut p = Panel::default();
        p.apply(&Frame { tabs: Some(vec!["Status".into(), "Lobby".into()]), selected: Some(0), rows: vec![(0, row("a", ""))], ..Default::default() });
        p.apply(&Frame { token: 1, ..Default::default() });
        assert_eq!(p.select(1), hex("0100 02 4c6f62627900"));
        assert!(p.rows.is_empty());
        // This one was under way when we asked.
        assert!(!p.apply(&Frame { token: 1, rows: vec![(0, row("a", ""))], ..Default::default() }));
        assert!(p.apply(&Frame { token: 2, selected: Some(1), rows: vec![(0, row("b", ""))], ..Default::default() }));
        assert_eq!(names(&p), ["b"]);
        // On a tab with verbs the server cannot lead us away, but new tabs do.
        assert_eq!(p.select(3), hex("0300 03 766572627300"));
        p.apply(&Frame { token: 3, selected: Some(0), ..Default::default() });
        assert!(p.on_verbs());
        p.apply(&Frame { token: 3, tabs: Some(vec!["Status".into()]), selected: Some(0), ..Default::default() });
        assert_eq!(p.selected, 0);
        // 255 is followed by 1.
        (0..252).for_each(|_| drop(p.select(0)));
        assert_eq!(p.select(0)[2], 1);
    }

    #[test]
    fn clicks_and_values() {
        // One object, one area, a list and a null.
        let b = hex("06 00 0100 5400 0000 0400 6100 02 07000000 0500 09000000 0000 6200 04 01000000 02000000 0100 6300 0f 0200 00 2a 0000c03f 0200 6400 00 0300 0000");
        let mut p = Panel::default();
        p.apply(&parse(PANEL, &b).unwrap());
        assert_eq!(p.rows[0].value, Value::Atom { src: Some(Ref::Obj(7)), appearance: 9 });
        assert_eq!(p.rows[2].value, Value::Other);
        let click = p.click(0, command::kind::CLICK, "infowindow.info", "left=1").unwrap();
        assert_eq!(click, [&hex("0300 0000 01 07000000 03 04 5400 04")[..], b"infowindow.info\0\x04left=1\0"].concat());
        assert!([1, 2, 3, 4].iter().all(|&i| p.click(i, 3, "", "").is_none()));
        // Lists in lists without end.
        let deep = [hex("01 00"), [0x0f, 1, 0].repeat(20_000)].concat();
        assert_eq!(parse(PANEL, &deep), None);
        assert_eq!(parse(0x6b, &b), None);
    }

    #[test]
    fn numbers() {
        let n = [0.0, 1.0, -2.5, 1.0 / 3.0, 100000.0, 1234567.0, 0.0001, 0.00001, 99999.95, 1e30, 1e6];
        let s = ["0", "1", "-2.5", "0.333333", "100000", "1.23457e+06", "0.0001", "1e-05", "100000", "1e+30", "1e+06"];
        assert_eq!(n.map(number), s);
    }
}
