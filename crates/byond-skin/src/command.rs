//! Command strings: telling client commands from server verbs, taking a
//! `.winset` apart, and filling in `[[...]]`.

use crate::dmf::{parse_bool, parse_pair};

/// Byte position of the first `q` in `s` without a backslash before it.
pub(crate) fn closing_quote(s: &str, q: char) -> Option<usize> {
    let mut esc = false;
    for (i, c) in s.char_indices() {
        match c {
            _ if esc => esc = false,
            '\\' => esc = true,
            _ if c == q => return Some(i),
            _ => {}
        }
    }
    None
}

/// Resolve `\" \' \\ \n \t`. Other backslashes are kept as they are.
pub fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(c @ ('"' | '\'' | '\\')) => out.push(c),
            Some(c) => out.extend(['\\', c]),
            None => out.push('\\'),
        }
    }
    out
}

/// Opposite of [`unescape`], for text inside double quotes.
pub fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\t', "\\t")
}

/// `%41` and `+`, as made by `list2params()`.
pub fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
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

pub fn url_encode(s: &str) -> String {
    s.bytes().fold(String::new(), |mut o, b| {
        match b {
            b' ' => o.push('+'),
            b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' | b'-' | b'_' | b'.' | b',' | b'#' => o.push(b as char),
            _ => o.push_str(&format!("%{b:02x}")),
        }
        o
    })
}

/// Commands the client runs itself, ref: `{skin}/commands`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientCommand {
    /// Everything after `.winset`; see [`parse_winset`].
    Winset(String),
    /// `.output control:function text`. Empty text without a function clears
    /// the control. For browsers the text is `output()` data for the script.
    Output { control: String, function: Option<String>, text: String },
    Quit,
    Reconnect,
    Screenshot { auto: bool },
    /// `.command`: ask the user for a command.
    Prompt,
    /// Listed in the reference but not used by skin.dmf: name without the dot,
    /// and the rest of the line.
    Other(String, String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Client(ClientCommand),
    /// Anything else, for `GameSession::run_command`. Many Goonstation verbs
    /// begin with a dot too (`.keydown`, `.init_say`), so the dot decides nothing.
    ServerVerb(String),
}

const OTHER: [&str; 8] = ["options", "reboot", "host", "profile", "gamepad-mapping", "sound", "add-particles", "configure"];

/// Commands of a command string, one per line (skin.dmf:49). Blank lines go.
pub fn split(command: &str) -> impl Iterator<Item = &str> {
    command.split('\n').map(|l| l.trim_start().trim_end_matches('\r')).filter(|l| !l.is_empty())
}

/// Classify one line. The name ends at a space or a quote: skin.dmf:738 has
/// `.winset"mainwindow...`.
pub fn classify(line: &str) -> Command {
    let line = line.trim_start();
    let (name, rest) = line.split_at(line.find(|c: char| c.is_whitespace() || c == '"').unwrap_or(line.len()));
    let rest = rest.trim_start();
    let lower = name.to_ascii_lowercase();
    Command::Client(match lower.as_str() {
        ".winset" => ClientCommand::Winset(rest.to_string()),
        ".output" => {
            let (target, text) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            let (control, function) = target.split_once(':').map_or((target, None), |(c, f)| (c, Some(f.to_string())));
            ClientCommand::Output { control: control.to_string(), function, text: unescape(text.trim_start()) }
        }
        ".quit" => ClientCommand::Quit,
        ".reconnect" => ClientCommand::Reconnect,
        ".screenshot" => ClientCommand::Screenshot { auto: rest.trim().eq_ignore_ascii_case("auto") },
        ".command" => ClientCommand::Prompt,
        other => match other.strip_prefix('.').filter(|n| OTHER.contains(n)) {
            Some(n) => ClientCommand::Other(n.to_string(), rest.to_string()),
            None => return Command::ServerVerb(line.to_string()),
        },
    })
}

/// `key=value`. The key is `control.param`, or a global such as `command`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Param {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Set(Param),
    /// `test ? yes : no`; `negated` for `!=`.
    If { test: Param, negated: bool, yes: Vec<Param>, no: Vec<Param> },
}

struct Lexer<'a> {
    s: &'a str,
    /// Server params: `&` separates too, bare values are URL-coded, no conditions.
    server: bool,
}

impl<'a> Lexer<'a> {
    fn eat(&mut self, c: char) -> bool {
        self.s = self.s.trim_start();
        self.s.strip_prefix(c).map(|r| self.s = r).is_some()
    }

    fn take(&mut self, end: usize) -> &'a str {
        let (a, b) = self.s.split_at(end);
        self.s = b;
        a
    }

    fn separator(&self, c: char) -> bool {
        c == ';' || (self.server && c == '&')
    }

    /// Next `key=value` or `key!=value`; `None` at a separator, `:` or the end.
    fn param(&mut self, branch: bool) -> Option<(Param, bool)> {
        loop {
            self.s = self.s.trim_start();
            let first = self.s.chars().next()?;
            if self.separator(first) {
                return None;
            }
            let end = self.s.find(|c: char| c == '=' || c == '"' || c.is_whitespace() || self.separator(c)).unwrap_or(self.s.len());
            let key = self.take(end);
            // `=` may stand apart from the name; otherwise the word means nothing.
            if !self.eat('=') {
                if self.s.starts_with('"') {
                    self.take(1);
                }
                continue;
            }
            let (key, negated) = key.strip_suffix('!').map_or((key, false), |k| (k, true));
            // The semicolon key: Goonstation joins its keys with `;` as they are (keymap.dm:45), `a.name=;;b.name=O`.
            let names_key = self.server && key.rsplit('.').next().is_some_and(|k| k.eq_ignore_ascii_case("name"));
            if names_key && (self.s == ";" || self.s.starts_with(";;")) {
                return Some((Param { key: key.to_string(), value: self.take(1).to_string() }, negated));
            }
            return Some((Param { key: key.to_string(), value: self.value(branch) }, negated));
        }
    }

    fn value(&mut self, branch: bool) -> String {
        if let Some(q) = self.s.chars().next().filter(|c| matches!(c, '"' | '\'')) {
            self.take(1);
            let end = closing_quote(self.s, q).unwrap_or(self.s.len());
            let v = unescape(self.take(end));
            self.s = self.s.strip_prefix(q).unwrap_or(self.s);
            return v;
        }
        // `[[a.b as raw]]` is one piece although it has spaces. The search is
        // short so that a long text of `[[` cannot make this slow.
        let embed = |s: &str| s.starts_with("[[").then(|| s.as_bytes()[2..].windows(2).take(256).position(|w| w == b"]]")).flatten();
        let mut end = 0;
        while let Some(c) = self.s[end..].chars().next() {
            let rest = &self.s[end..];
            if let Some(n) = embed(rest) {
                end += n + 4;
            } else if c.is_whitespace() || self.separator(c) || (!self.server && c == if branch { ':' } else { '?' }) {
                break;
            } else {
                end += c.len_utf8();
            }
        }
        let v = self.take(end);
        if self.server { url_decode(v) } else { v.to_string() }
    }

    fn items(mut self) -> Vec<Item> {
        let mut out = vec![];
        while !self.s.is_empty() {
            let Some((test, negated)) = self.param(false) else {
                let n = self.s.chars().next().map_or(0, char::len_utf8);
                self.take(n);
                continue;
            };
            if self.server || !self.eat('?') {
                out.push(Item::Set(test));
                continue;
            }
            let (mut yes, mut no) = (vec![], vec![]);
            while !self.eat(':') {
                let Some((p, _)) = self.param(true) else { break };
                yes.push(p);
            }
            // A `;` ends the condition, so after one this finds nothing.
            while let Some((p, _)) = self.param(true) {
                no.push(p);
            }
            out.push(Item::If { test, negated, yes, no });
        }
        out
    }
}

/// Parse what follows `.winset`, ref: `{skin}/commands/%2ewinset`. Within a
/// condition spaces separate parameters and `;` ends it.
///
/// The argument should be one escaped string, but skin.dmf nests bare quotes
/// (line 13: `.winset "command=".start_typing say";command=..."`). So: if the
/// first plain quote is also the last character, the argument is unescaped as
/// a whole; otherwise only the outer quotes go and each value is unescaped by
/// itself. This rule fits every `.winset` of the game; that BYOND's own parser
/// works this way is not verified. Words without `=` are skipped.
pub fn parse_winset(arg: &str) -> Vec<Item> {
    let arg = arg.trim();
    let whole;
    let s = match arg.strip_prefix('"') {
        None => arg,
        Some(body) => match closing_quote(body, '"') {
            Some(n) if n + 1 < body.len() => body.strip_suffix('"').unwrap_or(body),
            n => {
                whole = unescape(&body[..n.unwrap_or(body.len())]);
                &whole
            }
        },
    };
    Lexer { s, server: false }.items()
}

/// Parse the params of a server `winset()`: `a=b;c=d`, or `list2params()` text.
pub fn parse_params(params: &str) -> Vec<Param> {
    let items = Lexer { s: params, server: true }.items();
    items.into_iter().filter_map(|i| if let Item::Set(p) = i { Some(p) } else { None }).collect()
}

/// What sort of value a `[[...]]` stands for; decides its formatting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Num,
    Bool,
    Pair,
}

/// Longest text [`expand`] makes; later expressions are left out.
pub const MAX_EXPANDED: usize = 1 << 16;

/// Fill in each `[[name]]` or `[[name as type]]`, ref: `{skin}/commands/embed`.
/// The default type is `escaped` between double quotes and `arg` elsewhere.
/// `look` answers with the value; for `None` the expression stays as written.
pub fn expand(s: &str, look: impl Fn(&str) -> Option<(String, Kind)>) -> String {
    expand_as(s, None, look)
}

/// [`expand`], with one type for all expressions whatever they ask for.
pub(crate) fn expand_as(s: &str, force: Option<&str>, look: impl Fn(&str) -> Option<(String, Kind)>) -> String {
    let (mut out, mut rest) = (String::new(), s);
    while let Some(start) = rest.find("[[") {
        let Some(len) = rest[start + 2..].find("]]") else { break };
        let (expr, after) = (&rest[start + 2..start + 2 + len], &rest[start + len + 4..]);
        out.push_str(&rest[..start]);
        let quoted = out.ends_with('"') && after.starts_with('"');
        let (name, ty) = expr.rsplit_once(" as ").unwrap_or((expr, if quoted { "escaped" } else { "arg" }));
        match look(name.trim()) {
            Some((v, kind)) if out.len() + v.len() <= MAX_EXPANDED => out.push_str(&format(&v, kind, force.unwrap_or(ty.trim()))),
            Some(_) => {}
            None => out.push_str(&rest[start..start + len + 4]),
        }
        rest = after;
    }
    out + rest
}

fn format(v: &str, kind: Kind, ty: &str) -> String {
    let quoted = |v: &str| format!("\"{}\"", escape(v));
    let json = || match (kind, parse_pair(v)) {
        (Kind::Num | Kind::Bool, _) if !v.is_empty() => v.to_string(),
        (Kind::Pair, Some((x, y))) => format!("{{\"x\":{x},\"y\":{y}}}"),
        _ => {
            let body: String = escape(v).chars().map(|c| if c < ' ' { format!("\\u{:04x}", c as u32) } else { c.into() }).collect();
            format!("\"{body}\"")
        }
    };
    let comma = || if kind == Kind::Pair { v.replacen('x', ",", 1) } else { v.to_string() };
    match ty {
        "escaped" => escape(&comma()),
        "string" => quoted(v),
        "params" => url_encode(v),
        "json" => json(),
        "json-dm" => escape(&json()),
        "raw" => v.to_string(),
        _ => match (kind, parse_bool(v), parse_pair(v)) {
            (Kind::Num, ..) if !v.is_empty() => v.to_string(),
            (Kind::Bool, Some(b), _) => (b as u8).to_string(),
            (Kind::Pair, _, Some((x, y))) => format!("{x} {y}"),
            _ => quoted(v),
        },
    }
}

#[cfg(test)]
mod semicolon {
    use super::*;

    #[test]
    fn a_macro_can_be_the_semicolon_key() {
        let got = |s: &str| parse_params(s).into_iter().map(|p| (p.key, p.value)).collect::<Vec<_>>();
        let pair = |k: &str, v: &str| (k.to_string(), v.to_string());
        assert_eq!(got("m.say.name=T;m.radiosay.name=;;m.ooc.name=O"), [pair("m.say.name", "T"), pair("m.radiosay.name", ";"), pair("m.ooc.name", "O")]);
        assert_eq!(got("m.radiosay.name=;"), [pair("m.radiosay.name", ";")]);
        // Other empty values stay empty.
        assert_eq!(got("w.text=;;w.size=1x1"), [pair("w.text", ""), pair("w.size", "1x1")]);
    }
}
