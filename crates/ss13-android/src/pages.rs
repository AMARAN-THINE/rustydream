//! The skin and its pages, for a program that shows them with something else than GTK. What to do comes out as [`Out`].
use byond_protocol::ui::{self, Browse, Frame};
use byond_skin::command::{url_decode, url_encode, ClientCommand};
use byond_skin::dmf::{parse_pair, Dmf, Elem};
use byond_skin::skin::{Ctx, Effect, Skin};
use ss13_core::web::*;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Where pages and their files seem to come from.
pub const PAGE: &str = "https://127.0.0.1/";
const MAX_QUEUE: usize = 1000;
/// Goonstation sends its lobby page before it names the picture in it.
const ANNOUNCED_WITHIN: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub enum Out {
    Send(u16, Vec<u8>),
    Verb(String),
    Fetch(u32),
    Client(ClientCommand),
    /// The skin changed.
    Skin(Effect),
    Url(String),
    Refused(String),
    /// For the screen: what, and its arguments.
    Show(&'static str, Vec<String>),
}

type Data = Option<Arc<Vec<u8>>>;
/// To whoever waits for a file: its bytes and type.
pub type Reply = Sender<Option<(Arc<Vec<u8>>, &'static str)>>;

#[derive(Default)]
struct Pane {
    ready: bool,
    queue: Vec<String>,
}

pub struct Pages {
    pub skin: Skin,
    panes: HashMap<String, Pane>,
    files: HashMap<String, (u32, Data)>,
    asked: HashSet<u32>,
    waiting: Vec<(String, String, Instant, Reply)>,
    pub out: Vec<Out>,
    /// Whether the window being made wants a title bar of ours (`browse()` says it, not the skin).
    bar: bool,
}

fn show<const N: usize>(what: &'static str, args: [&str; N]) -> Out {
    Out::Show(what, args.map(str::to_string).to_vec())
}

impl Pages {
    pub fn new() -> Pages {
        Pages { skin: Skin::new(Dmf { sets: vec![] }), panes: HashMap::new(), files: HashMap::new(), asked: HashSet::new(), waiting: vec![], out: vec![], bar: true }
    }

    /// Follow a frame. `false` if it is not one for pages or the skin.
    pub fn frame(&mut self, f: &Frame) -> bool {
        match f {
            Frame::Skin { dmf, .. } => match Dmf::parse(dmf) {
                Ok(d) => {
                    self.skin = Skin::new(d);
                    self.skin.globals.push(("hwmode".into(), "true".into()));
                    self.out.push(Out::Skin(Effect::Reset));
                }
                Err(e) => self.out.push(Out::Refused(format!("skin: {e:?}"))),
            },
            Frame::Winset { control, params } => self.change(|s| s.winset(control, params)),
            Frame::Winshow { window, show } => self.change(|s| s.set(window, "is-visible", if *show { "true" } else { "false" })),
            Frame::Winclone { template, clone } => {
                if self.skin.winclone(template, clone) {
                    self.out.push(Out::Skin(Effect::Created(clone.clone())));
                }
            }
            Frame::Winget { control, params, id } => {
                let v = self.skin.winget(control, params);
                self.send(ui::winget_reply(*id, &v));
            }
            Frame::Winexists { control, id } => {
                let v = self.skin.winexists(control).to_string();
                self.send(ui::winget_reply(*id, &v));
            }
            Frame::Resource { id, name } => {
                let Some(name) = base_name(name) else { return true };
                if self.files.get(&name).is_none_or(|f| f.0 != *id) {
                    self.files.insert(name.clone(), (*id, None));
                }
                if self.waiting.iter().any(|w| w.0 == name) && self.asked.insert(*id) {
                    self.out.push(Out::Fetch(*id));
                }
            }
            Frame::Output { control, text } => {
                let (name, function) = control.split_once(':').filter(|c| !c.0.is_empty()).map_or((control.as_str(), None), |c| (c.0, Some(c.1)));
                return self.output(name, function, text);
            }
            Frame::Browse(b) => self.browse(b),
            Frame::Link(url) => self.link(None, url),
            _ => return false,
        }
        true
    }

    pub fn file(&mut self, id: u32, data: Option<&[u8]>) {
        if !self.asked.remove(&id) {
            return;
        }
        let data = data.map(|d| Arc::new(d.to_vec()));
        self.files.values_mut().filter(|f| f.0 == id).for_each(|f| f.1 = data.clone());
        for w in std::mem::take(&mut self.waiting) {
            if self.files.get(&w.0).is_some_and(|f| f.0 == id) {
                self.answer(&w.0, &w.1, w.3);
            } else {
                self.waiting.push(w);
            }
        }
    }

    /// A page wants what is at `url`.
    pub fn serve(&mut self, from: Option<&str>, url: &str, reply: Reply) {
        if own_link(url).is_some() {
            self.link(from, url);
            let _ = reply.send(Some((Arc::default(), "text/plain")));
            return;
        }
        let (path, query) = url.strip_prefix(PAGE).unwrap_or("").split_once('?').unwrap_or((url.strip_prefix(PAGE).unwrap_or(""), ""));
        let Some(name) = base_name(&url_decode(&path.replace('+', "%2b"))).filter(|_| self.waiting.len() < MAX_QUEUE) else {
            return drop(reply.send(None));
        };
        if let Some(id) = icon_ref(&name) {
            self.files.entry(name.clone()).or_insert((id, None));
        }
        match self.files.get(&name) {
            Some((_, Some(_))) => return self.answer(&name, query, reply),
            Some((id, None)) if self.asked.insert(*id) => self.out.push(Out::Fetch(*id)),
            _ => {}
        }
        self.waiting.push((name, query.into(), Instant::now(), reply));
    }

    fn answer(&self, name: &str, query: &str, reply: Reply) {
        let data = self.files.get(name).and_then(|f| f.1.clone());
        let _ = reply.send(if icon_ref(name).is_some() {
            let icon = data.and_then(|d| byond_icon(&d));
            icon.and_then(|i| icon_picture(&i, query)).map(|p| (Arc::new(p), "image/png"))
        } else {
            data.map(|d| (d, mime(name)))
        });
    }

    /// Now and then: files that nobody announced are not waited for any longer.
    pub fn tidy(&mut self) {
        let files = &self.files;
        self.waiting.retain(|(name, _, since, reply)| {
            let wait = files.contains_key(name) || since.elapsed() < ANNOUNCED_WITHIN;
            if !wait {
                let _ = reply.send(None);
            }
            wait
        });
    }

    pub fn run(&mut self, command: &str, source: Option<&str>) {
        self.change(|s| s.run(command, &Ctx { source, values: &[] }));
    }

    fn send(&mut self, (type_, payload): (u16, Vec<u8>)) {
        self.out.push(Out::Send(type_, payload));
    }

    /// The control that fills window `set`, if that is a pop-up.
    fn popup_id(&self, set: &str) -> Option<String> {
        let is = |id: &&String| id.split_once('.').is_some_and(|(s, _)| s.eq_ignore_ascii_case(set));
        self.panes.keys().find(is).filter(|id| self.is_popup(id)).cloned()
    }

    fn is_popup(&self, id: &str) -> bool {
        floating(&self.skin, id).is_some()
    }

    fn change(&mut self, f: impl FnOnce(&mut Skin) -> Vec<Effect>) {
        for e in f(&mut self.skin) {
            match e {
                Effect::ServerVerb(v) => self.out.push(Out::Verb(v)),
                Effect::Client(ClientCommand::Output { control, function, text }) => drop(self.output(&control, function.as_deref(), &text)),
                Effect::Client(c) => self.out.push(Out::Client(c)),
                Effect::Ignored(k) => self.out.push(Out::Refused(format!("winset {k}"))),
                e => {
                    self.follow(&e);
                    self.out.push(Out::Skin(e));
                }
            }
        }
    }

    fn follow(&mut self, e: &Effect) {
        match e {
            Effect::Set { id, attr, value } => {
                let set = id.split_once('.').filter(|(set, elem)| set == elem).map(|s| s.0);
                let Some(pane) = set.and_then(|s| self.popup_id(s)) else { return };
                match attr.as_str() {
                    "is-visible" => self.out.push(show("visible", [&pane, value])),
                    "size" => {
                        if let Some((w, h)) = parse_pair(value) {
                            self.out.push(show("size", [&pane, &w.to_string(), &h.to_string()]));
                        }
                    }
                    "title" => self.out.push(show("title", [&pane, value])),
                    _ => {}
                }
            }
            Effect::Removed(id) => {
                let gone: Vec<String> = self.panes.keys().filter(|k| *k == id || k.split_once('.').is_some_and(|(s, _)| s.eq_ignore_ascii_case(id))).cloned().collect();
                for g in gone {
                    self.panes.remove(&g);
                    self.out.push(show("gone", [&g]));
                }
            }
            _ => {}
        }
    }

    /// A line of our own in the game's chat. False if there is no chat.
    pub fn say(&mut self, text: &str) -> bool {
        let html = text.replace('&', "&amp;").replace('<', "&lt;");
        self.output("browseroutput", Some("output"), &url_encode(&html))
    }

    fn output(&mut self, control: &str, function: Option<&str>, text: &str) -> bool {
        let Some(id) = browser_id(&self.skin, control).filter(|_| !control.is_empty()) else { return false };
        match function {
            None => self.load(&id, text),
            Some(f) => match js_call(f, &js_args(text)) {
                Some(js) => self.script(&id, js),
                None => self.out.push(Out::Refused(format!("output to {control}:{f}"))),
            },
        }
        true
    }

    fn script(&mut self, id: &str, js: String) {
        self.pane(id);
        let p = self.panes.get_mut(id).expect("just made");
        if p.ready {
            self.out.push(show("js", [id, &js]));
        } else if p.queue.len() < MAX_QUEUE {
            p.queue.push(js);
        }
    }

    /// Make the pane if there is none; one of its own window with that window's size and title.
    fn pane(&mut self, id: &str) {
        if self.panes.contains_key(id) {
            return;
        }
        self.panes.insert(id.into(), Pane::default());
        if let Some(set) = floating(&self.skin, id) {
            let e = self.skin.elem(&set);
            let title = e.and_then(|e| e.get("title")).unwrap_or("").to_string();
            let size = e.and_then(Elem::size).unwrap_or((400, 400));
            let yes = |b: bool| if b { "true" } else { "false" };
            let (seen, bar) = (yes(e.is_none_or(Elem::is_visible)), yes(self.bar && e.and_then(|e| e.bool("titlebar")) != Some(false)));
            self.out.push(show("popup", [id, &title, &size.0.to_string(), &size.1.to_string(), seen, bar]));
        } else {
            self.out.push(show("pane", [id]));
        }
    }

    fn load(&mut self, id: &str, html: &str) {
        self.pane(id);
        *self.panes.get_mut(id).expect("just made") = Pane::default();
        self.out.push(show("page", [id, html]));
    }

    fn browse(&mut self, b: &Browse) {
        if b.option("display") == Some("0") {
            if let Some(name) = b.option("file").and_then(base_name) {
                self.files.insert(name, (u32::MAX, Some(Arc::new(b.html.clone().into_bytes()))));
            }
            return;
        }
        let name = b.option("window").unwrap_or("");
        let known = browser_id(&self.skin, name);
        if b.close {
            match known {
                Some(id) if self.panes.contains_key(&id) && self.is_popup(&id) => self.change(|s| s.winset(name, "parent=none")),
                Some(id) => self.load(&id, ""),
                None => {}
            }
            return;
        }
        let id = match known {
            Some(id) => id,
            None if name.is_empty() || name.contains(['.', ';', ':']) => return self.out.push(Out::Refused(format!("browse to {name:?}"))),
            None => {
                let (w, h) = b.option("size").and_then(parse_pair).unwrap_or((400, 400));
                let s = &mut self.skin;
                s.winclone("window", name);
                let _ = s.winset(&format!("{name}.browser"), &format!("parent={name};type=BROWSER"));
                let _ = s.set(&format!("{name}.browser"), "size", &format!("{w}x{h}"));
                let _ = s.set(name, "size", &format!("{w}x{h}"));
                let _ = s.set(name, "is-visible", "true");
                self.out.push(Out::Skin(Effect::Created(name.into())));
                format!("{name}.browser")
            }
        };
        self.bar = b.option("titlebar") != Some("0");
        self.load(&id, &b.html);
        self.bar = true;
        let shown = floating(&self.skin, &id).is_none_or(|set| self.skin.elem(&set).is_some_and(Elem::is_visible));
        if shown {
            self.out.push(show("visible", [&id, "true"]));
        }
    }

    /// The player closed a pop-up.
    pub fn closed(&mut self, pane: &str) {
        let Some(name) = pane.split_once('.').map(|p| p.0.to_string()) else { return };
        if let Some(c) = self.skin.get(&name, "on-close").map(str::to_string) {
            self.run(&c, Some(&name));
        }
        self.change(|s| s.winset(&name, "parent=none"));
    }

    /// The page is there: make the calls that waited for it.
    pub fn ready(&mut self, id: &str) {
        let Some(p) = self.panes.get_mut(id) else { return };
        p.ready = true;
        for js in std::mem::take(&mut p.queue) {
            self.script(id, js);
        }
    }

    /// The size a page has on the screen, in its own pixels.
    pub fn measured(&mut self, id: &str, w: &str, h: &str) {
        let v = format!("{w}x{h}");
        let _ = self.skin.set(id, "size", &v);
        if let Some(set) = floating(&self.skin, id) {
            for a in ["size", "inner-size", "outer-size"] {
                let _ = self.skin.set(&set, a, &v);
            }
        }
    }

    /// A link followed in the page of control `from`, or by `link()`.
    pub fn link(&mut self, from: Option<&str>, url: &str) {
        let own = own_link(url);
        let url = own.as_deref().unwrap_or(url);
        if let Some(q) = ui::topic_query(url) {
            return self.send(ui::topic(q));
        }
        let lower = url.to_ascii_lowercase();
        let call = lower.strip_prefix("byond:").and_then(|r| r.find('?')).map(|n| (lower[6..6 + n].trim_matches('/').to_string(), &url[7 + n..]));
        match call {
            Some((w, q)) if w == "winset" => {
                let (id, params) = take_param(q, "id");
                self.change(|s| s.winset(&id.replace(',', ";"), &params));
            }
            Some((w, q)) if w == "winget" => {
                let get = |n| take_param(q, n).0;
                let object = js_winget(&self.skin, &get("id"), &get("property"));
                let control = browser_id(&self.skin, &get("control")).filter(|_| !get("control").is_empty()).or(from.map(str::to_string));
                match (control, js_call(&get("callback"), &[object])) {
                    (Some(c), Some(js)) => self.script(&c, js),
                    _ => self.out.push(Out::Refused(url.into())),
                }
            }
            _ if ["http://", "https://"].iter().any(|p| lower.starts_with(p)) => self.out.push(Out::Url(url.into())),
            _ => self.out.push(Out::Refused(url.into())),
        }
    }
}

fn byond_icon(data: &[u8]) -> Option<byond_icons::Icon> {
    byond_icons::Icon::read(std::io::Cursor::new(data)).ok()
}
