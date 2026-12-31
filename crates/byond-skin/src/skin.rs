//! The live skin: what winset changes and winget reads, and the running of
//! command strings against it.

use crate::command::{classify, expand, expand_as, parse_params, parse_winset, split, url_encode, ClientCommand, Command, Item, Kind, Param};
use crate::dmf::{parse_bool, parse_pair, Dmf, Elem, Set, SetKind};

/// Where a command comes from.
#[derive(Debug, Clone, Copy, Default)]
pub struct Ctx<'a> {
    /// The control that runs it, as `window.control`: `[[size]]` and
    /// `[[parent.size]]` read from there.
    pub source: Option<&'a str>,
    /// Values only this event has, e.g. `("*", "a door", Kind::Text)`.
    pub values: &'a [(&'a str, &'a str, Kind)],
}

/// What the window code or the connection must do, in this order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// An attribute changed; `id` is `set.elem`.
    Set { id: String, attr: String, value: String },
    /// A control, or a whole window, menu or macro set, appeared or went.
    Created(String),
    Removed(String),
    /// A `winset(null, ..)` option such as `browser-options`.
    Global(String, String),
    /// `reset=true`: rebuild everything from the model.
    Reset,
    /// Never `Winset`, which has been applied already.
    Client(ClientCommand),
    ServerVerb(String),
    /// Not done: names no known control, or the limit on work was reached.
    Ignored(String),
}

/// Commands and parameters handled per call, and nesting of `command=`.
const MAX_WORK: usize = 2000;
const MAX_DEPTH: usize = 8;

struct Run<'a, 'b> {
    /// `None` for a server winset, where `[[..]]` is not filled in.
    ctx: Option<&'a Ctx<'b>>,
    work: usize,
    depth: usize,
    out: Vec<Effect>,
}

#[derive(Debug, Clone)]
pub struct Skin {
    file: Dmf,
    pub sets: Vec<Set>,
    /// Client-wide values for `winget(null, ..)`, such as `hwmode` or `dpi`.
    pub globals: Vec<(String, String)>,
}

/// Value type by parameter name, after the formats in ref: `{skin}/param`.
pub fn kind_of(attr: &str) -> Kind {
    let bools = ["focus", "titlebar", "statusbar", "right-click", "text-mode", "text-wrap", "multi-line", "no-command", "letterbox"];
    let nums = ["font-size", "icon-size", "splitter", "max-lines", "alpha", "zoom", "index", "angle", "dpi", "flash", "width", "height", "x", "y"];
    let a = attr.to_ascii_lowercase();
    match a.as_str() {
        "pos" | "size" | "anchor1" | "anchor2" | "cells" | "current-cell" | "view-size" => Kind::Pair,
        _ if nums.contains(&a.as_str()) => Kind::Num,
        _ if a.ends_with("-pos") || a.ends_with("-size") => Kind::Pair,
        _ if bools.contains(&a.as_str()) || ["is-", "can-", "show-"].iter().any(|p| a.starts_with(p)) => Kind::Bool,
        _ => Kind::Text,
    }
}

/// `==` for conditions: `1` equals `true`, case does not matter.
fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || matches!((parse_bool(a), parse_bool(b)), (Some(a), Some(b)) if a == b)
}

/// A macro without an id goes by its name, ref: `{skin}/macros`.
fn elem_id(e: &Elem) -> &str {
    if e.id.is_empty() { e.name() } else { &e.id }
}

impl Skin {
    pub fn new(file: Dmf) -> Skin {
        Skin { sets: file.sets.clone(), file, globals: vec![] }
    }

    fn set_index(&self, id: &str) -> Option<usize> {
        self.sets.iter().position(|s| s.id.eq_ignore_ascii_case(id))
    }

    /// `window`, `window.control`, `control` if unique, or `:type` for the
    /// default control of a type, ref: `/proc/winget`.
    fn locate(&self, id: &str) -> Option<(usize, usize)> {
        let find = |s: usize, id: &str| self.sets[s].elems.iter().position(|e| !id.is_empty() && elem_id(e).eq_ignore_ascii_case(id)).map(|e| (s, e));
        if let Some((set, elem)) = id.split_once('.') {
            return find(self.set_index(set)?, elem);
        }
        if let Some(hit) = self.set_index(id).filter(|&s| self.sets[s].kind == SetKind::Window).and_then(|s| find(s, id)) {
            return Some(hit);
        }
        if let Some(ty) = id.strip_prefix(':') {
            let is = |e: &Elem| e.is_default() && e.kind().is_some_and(|k| k.eq_ignore_ascii_case(ty));
            return self.sets.iter().enumerate().find_map(|(s, set)| Some((s, set.elems.iter().position(is)?)));
        }
        let mut hits = (0..self.sets.len()).filter_map(|s| find(s, id));
        hits.next().filter(|_| hits.next().is_none())
    }

    pub fn elem(&self, id: &str) -> Option<&Elem> {
        self.locate(id).map(|(s, e)| &self.sets[s].elems[e])
    }

    pub fn set_named(&self, id: &str) -> Option<&Set> {
        self.set_index(id).map(|i| &self.sets[i])
    }

    /// The macro set a window uses now.
    pub fn macro_set(&self, window: &str) -> Option<&Set> {
        self.set_named(self.elem(window)?.get("macro")?).filter(|s| s.kind == SetKind::Macro)
    }

    /// An attribute, or its documented default for the common booleans. The
    /// size with and without the frame is `size` until the window code sets it:
    /// skin_input_box.dm:108 fails if a window has none.
    pub fn get(&self, id: &str, attr: &str) -> Option<&str> {
        let e = self.elem(id)?;
        e.get(attr).or(match attr.to_ascii_lowercase().as_str() {
            "is-visible" => Some("true"),
            "focus" | "is-checked" | "is-disabled" | "is-default" => Some("false"),
            "outer-size" | "inner-size" => e.get("size"),
            _ => None,
        })
    }

    /// Lists in either argument give `a=b;c=d` text for `params2list()`, with
    /// `id.` before each name if `control` is a list or `window.*` (reference,
    /// and client_settings.dm:101). `*` and unset attributes: left out. That
    /// values are URL-coded there follows from `params2list()`, not observed.
    pub fn winget(&self, control: &str, params: &str) -> String {
        let many = control.contains(';') || control.ends_with(".*");
        if !many && !params.contains(';') {
            return self.lookup(control, params).unwrap_or_default();
        }
        let mut out = vec![];
        for id in control.split(';') {
            let ids: Vec<String> = match id.strip_suffix(".*") {
                None => vec![id.to_string()],
                Some(s) => self.set_named(s).map_or(vec![], |s| {
                    let own = |e: &Elem| if e.id == s.id { s.id.clone() } else { format!("{}.{}", s.id, elem_id(e)) };
                    s.elems.iter().filter(|e| !elem_id(e).is_empty()).map(own).collect()
                }),
            };
            for id in &ids {
                for p in params.split(';') {
                    if let Some(v) = self.lookup(id, p) {
                        let dot = if many { format!("{id}.") } else { String::new() };
                        out.push(format!("{dot}{p}={}", url_encode(&v)));
                    }
                }
            }
        }
        out.join(";")
    }

    fn lookup(&self, id: &str, attr: &str) -> Option<String> {
        if !id.is_empty() {
            if attr == "id" {
                return self.elem(id).map(|e| e.id.clone());
            }
            return self.get(id, attr).map(str::to_string);
        }
        let ids = |kind, pane| {
            let fits = |s: &&Set| s.kind == kind && s.elems.iter().any(|e| e.id == s.id && e.bool("is-pane").unwrap_or(false)) == pane;
            Some(self.sets.iter().filter(fits).map(|s| s.id.as_str()).collect::<Vec<_>>().join(";"))
        };
        match attr {
            "windows" => ids(SetKind::Window, false),
            "panes" => ids(SetKind::Window, true),
            "menus" => ids(SetKind::Menu, false),
            "macros" => ids(SetKind::Macro, false),
            "focus" => self.sets.iter().find_map(|s| s.elems.iter().find(|e| e.bool("focus") == Some(true)).map(|e| format!("{}.{}", s.id, e.id))),
            _ => self.globals.iter().find(|g| g.0 == attr).map(|g| g.1.clone()),
        }
    }

    /// Value of `[[name]]`; a control or attribute that is not there gives "".
    fn embedded(&self, name: &str, ctx: &Ctx) -> (String, Kind) {
        let known = |n: &str| ctx.values.iter().find(|v| v.0 == n).map(|v| (v.1.to_string(), v.2));
        if let Some(v) = known(name) {
            return v;
        }
        let axis = [".x", ".y"].iter().position(|a| name.ends_with(a));
        let base = if axis.is_some() { &name[..name.len() - 2] } else { name };
        let (id, attr) = base.rsplit_once('.').unwrap_or(("", base));
        let source = ctx.source.unwrap_or("");
        let parent = source.split_once('.').map_or(source, |s| s.0);
        let id = match id.strip_prefix("parent") {
            _ if id.is_empty() => source.to_string(),
            Some("") => parent.to_string(),
            Some(sibling) if sibling.starts_with('.') => format!("{parent}{sibling}"),
            _ => id.to_string(),
        };
        let (value, kind) = known(base).unwrap_or_else(|| (self.lookup(&id, attr).unwrap_or_default(), kind_of(attr)));
        match (axis, parse_pair(&value)) {
            (Some(0), Some((x, _))) => (x.to_string(), Kind::Num),
            (Some(_), Some((_, y))) => (y.to_string(), Kind::Num),
            _ => (value, kind),
        }
    }

    /// Run a command string of the skin: a button, macro, menu item or `on-*`.
    ///
    /// A `[[..]]` inside a `.winset` is filled in when its own parameter is
    /// reached, not before. The reference does not say; but only so does
    /// skin_input_box.dm:25, which sends `[[x.text as escaped]]` from a nested
    /// command and then clears `x.text`, work for text with a `"` in it.
    /// Commands put into an elem by a winset (`x.command=`, `x.on-size=`) keep
    /// their `[[..]]` for later.
    pub fn run(&mut self, command: &str, ctx: &Ctx) -> Vec<Effect> {
        let mut r = Run { ctx: Some(ctx), work: 0, depth: 0, out: vec![] };
        self.run_in(command, &mut r);
        r.out
    }

    /// The full `set.elem` name of a control, for any name [`Skin::elem`] takes.
    pub fn find(&self, id: &str) -> Option<String> {
        self.locate(id).map(|(s, e)| self.full_id(s, e))
    }

    /// A `winset()` from the server; `control` is empty for null. A list,
    /// `a;b`, reaches us as the DM code gave it; that each gets the parameters
    /// follows winget's lists (reference), it was not seen in the real client.
    pub fn winset(&mut self, control: &str, params: &str) -> Vec<Effect> {
        let mut r = Run { ctx: None, work: 0, depth: 0, out: vec![] };
        let mut params = parse_params(params);
        if !control.is_empty() {
            let ids = control.split(';').filter(|id| !id.is_empty()).take(MAX_WORK);
            let to = |id| params.iter().map(move |p| Param { key: format!("{id}.{}", p.key), value: p.value.clone() });
            params = ids.flat_map(to).take(MAX_WORK + 1).collect();
        }
        // `parent` makes the control the others are about.
        params.sort_by_key(|p| !p.key.to_ascii_lowercase().ends_with(".parent"));
        for p in &params {
            self.assign(p, &mut r);
        }
        r.out
    }

    /// Change one attribute, as the window code does for text, size or focus.
    pub fn set(&mut self, id: &str, attr: &str, value: &str) -> Vec<Effect> {
        let mut r = Run { ctx: None, work: 0, depth: 0, out: vec![] };
        self.assign(&Param { key: format!("{id}.{attr}"), value: value.to_string() }, &mut r);
        r.out
    }

    /// Copy a set as it is in the skin file, ref: `/proc/winclone`. `window`,
    /// `pane`, `menu` and `macro` make an empty one if the file has none of
    /// that name. False if there is no such template or the name is taken.
    pub fn winclone(&mut self, name: &str, clone: &str) -> bool {
        if clone.is_empty() || self.set_index(clone).is_some() {
            return false;
        }
        let template = self.file.sets.iter().find(|s| s.id.eq_ignore_ascii_case(name)).cloned();
        let main = |pane: bool| {
            let extra = if pane { ("is-pane", "true") } else { ("is-visible", "false") };
            let attrs = [("type", "MAIN"), extra].map(|(a, b)| (a.to_string(), b.to_string())).to_vec();
            Set { kind: SetKind::Window, id: name.into(), elems: vec![Elem { id: name.into(), line: 0, attrs }] }
        };
        let blank = |kind| Set { kind, id: name.into(), elems: vec![] };
        let Some(mut set) = template.or(match name {
            "window" | "pane" => Some(main(name == "pane")),
            "menu" => Some(blank(SetKind::Menu)),
            "macro" => Some(blank(SetKind::Macro)),
            _ => None,
        }) else {
            return false;
        };
        for e in set.elems.iter_mut().filter(|e| e.id == set.id) {
            e.id = clone.to_string();
        }
        set.id = clone.to_string();
        self.sets.push(set);
        true
    }

    /// Type of a control as `winexists()` tells it, "" if there is none. The
    /// words for menus and macros are not in the reference.
    pub fn winexists(&self, id: &str) -> &str {
        match (self.elem(id), self.set_named(id).map(|s| s.kind)) {
            (Some(e), _) if e.kind().is_some() => e.kind().unwrap_or(""),
            (_, Some(SetKind::Menu)) => "MENU",
            (_, Some(SetKind::Macro)) => "MACRO",
            _ => "",
        }
    }

    fn fill(&self, s: &str, ctx: Option<&Ctx>) -> String {
        ctx.map_or_else(|| s.to_string(), |c| expand(s, |n| Some(self.embedded(n, c))))
    }

    /// Fill in a parameter value: it is a token already, so the text goes in
    /// as it is, whatever format was asked for.
    fn fill_raw(&self, s: &str, ctx: Option<&Ctx>) -> String {
        ctx.map_or_else(|| s.to_string(), |c| expand_as(s, Some("raw"), |n| Some(self.embedded(n, c))))
    }

    fn run_in(&mut self, command: &str, r: &mut Run) {
        for line in split(command) {
            r.work += 1;
            if r.work > MAX_WORK || r.depth > MAX_DEPTH {
                return r.out.push(Effect::Ignored(line.to_string()));
            }
            if let Command::Client(ClientCommand::Winset(arg)) = classify(line) {
                self.apply(&parse_winset(&arg), r);
                continue;
            }
            r.out.push(match classify(&self.fill(line, r.ctx)) {
                Command::Client(c) => Effect::Client(c),
                Command::ServerVerb(v) => Effect::ServerVerb(v),
            });
        }
    }

    fn apply(&mut self, items: &[Item], r: &mut Run) {
        for item in items {
            match item {
                Item::Set(p) => self.assign(p, r),
                Item::If { test, negated, yes, no } => {
                    let (id, attr) = test.key.rsplit_once('.').unwrap_or(("", &test.key));
                    let is = same(&self.lookup(id, attr).unwrap_or_default(), &self.fill_raw(&test.value, r.ctx));
                    for p in if is != *negated { yes } else { no } {
                        self.assign(p, r);
                    }
                }
            }
        }
    }

    fn assign(&mut self, p: &Param, r: &mut Run) {
        r.work += 1;
        if r.work > MAX_WORK {
            // Say so once, not for each of what may be very many.
            if r.work == MAX_WORK + 1 {
                r.out.push(Effect::Ignored(p.key.clone()));
            }
            return;
        }
        let Some((id, attr)) = p.key.rsplit_once('.') else {
            match p.key.to_ascii_lowercase().as_str() {
                "command" => {
                    r.depth += 1;
                    self.run_in(&p.value, r);
                    r.depth -= 1;
                }
                "reset" => {
                    if parse_bool(&p.value) == Some(true) {
                        self.sets = self.file.sets.clone();
                        r.out.push(Effect::Reset);
                    }
                }
                key => {
                    let value = self.fill_raw(&p.value, r.ctx);
                    self.globals.retain(|g| g.0 != key);
                    self.globals.push((key.to_string(), value.clone()));
                    r.out.push(Effect::Global(key.to_string(), value));
                }
            }
            return;
        };
        let attr = attr.to_ascii_lowercase();
        if attr == "parent" {
            return self.reparent(id, &p.value, r);
        }
        let Some((s, e)) = self.locate(id) else {
            return r.out.push(Effect::Ignored(p.key.clone()));
        };
        let later = attr == "command" || attr.starts_with("on-");
        let mut value = if later { p.value.clone() } else { self.fill_raw(&p.value, r.ctx) };
        if let (Kind::Bool, Some(b)) = (kind_of(&attr), parse_bool(&value)) {
            value = b.to_string();
        }
        // One control has the focus; one of a group is checked, within its
        // window or submenu (ref: `{skin}/param/group`).
        if value == "true" && attr == "focus" {
            for s in 0..self.sets.len() {
                self.clear(s, "focus", |_| true, r);
            }
        } else if value == "true" && attr == "is-checked" {
            let me = &self.sets[s].elems[e];
            let key = |e: &Elem| (e.get("group").unwrap_or("").to_string(), e.get("category").map(str::to_string));
            let mine = key(me);
            if !mine.0.is_empty() {
                self.clear(s, "is-checked", |e| key(e) == mine, r);
            }
        }
        self.sets[s].elems[e].set(&attr, value.clone());
        r.out.push(Effect::Set { id: self.full_id(s, e), attr, value });
    }

    fn full_id(&self, s: usize, e: usize) -> String {
        format!("{}.{}", self.sets[s].id, elem_id(&self.sets[s].elems[e]))
    }

    fn clear(&mut self, s: usize, attr: &str, which: impl Fn(&Elem) -> bool, r: &mut Run) {
        for e in 0..self.sets[s].elems.len() {
            let elem = &mut self.sets[s].elems[e];
            if elem.bool(attr) == Some(true) && which(elem) {
                elem.set(attr, "false".into());
                r.out.push(Effect::Set { id: self.full_id(s, e), attr: attr.into(), value: "false".into() });
            }
        }
    }

    /// `parent=x` makes a control in set `x` (or beside menu item `x`);
    /// `none` or `null` (tooltips.dm:394) deletes a control or a whole set.
    fn reparent(&mut self, id: &str, parent: &str, r: &mut Run) {
        let gone = ["", "none", "null"].iter().any(|n| parent.eq_ignore_ascii_case(n));
        let effect = match (gone, self.set_index(id), self.locate(id)) {
            (true, Some(s), _) => {
                self.sets.remove(s);
                Effect::Removed(id.to_string())
            }
            (true, None, Some((s, e))) => {
                let full = self.full_id(s, e);
                self.sets[s].elems.remove(e);
                Effect::Removed(full)
            }
            (false, None, None) => match self.set_index(parent).or_else(|| self.locate(parent).map(|l| l.0)) {
                Some(s) => {
                    let name = id.rsplit('.').next().unwrap_or(id);
                    self.sets[s].elems.push(Elem { id: name.into(), line: 0, attrs: vec![("parent".into(), parent.into())] });
                    Effect::Created(format!("{}.{name}", self.sets[s].id))
                }
                None => Effect::Ignored(format!("{id}.parent={parent}")),
            },
            // Gone already, or there already.
            _ => return,
        };
        r.out.push(effect);
    }
}
