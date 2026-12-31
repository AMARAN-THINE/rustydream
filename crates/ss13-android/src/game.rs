//! One game, from joining to the end of the round, on a thread of its own. The app sends it messages and gets messages back:
//! lists of texts, the first of which says what it is.
use crate::pages::{Out, Pages, Reply};
use crate::screen;
use byond_protocol::command::{self, accepts, Ref, VerbDef};
use byond_protocol::driver::{DriverError, Event, GameSession};
use byond_protocol::handshake::ConnectError;
use byond_protocol::identity::Identity;
use byond_protocol::ui::{self, Frame, Prompt, Value, ACCEPTS_PASSWORD};
use byond_skin::command::ClientCommand;
use byond_skin::macros::Keys;
use byond_skin::skin::Effect;
use ss13_core::link::{self, Pinger};
use ss13_core::live::{self, render_live, LiveModel, Motion};
use ss13_core::{mouse, web};
use ss13_draw::Done;
use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(2);
/// A picture at most this often: 60 a second.
const PICTURE: Duration = Duration::from_millis(15);
const JOIN_WITHIN: Duration = Duration::from_secs(150);

pub enum In {
    Say(Vec<String>),
    File { pane: String, url: String, reply: Reply },
}

pub enum End {
    /// A new round, or the player wants to join again.
    Again,
    Lost,
    /// The server said why.
    Refused(String),
    NoServer(String),
    Quit,
}

pub struct Ui(pub Sender<Vec<String>>);

impl Ui {
    fn show<S: AsRef<str>>(&self, what: &str, args: &[S]) {
        let _ = self.0.send(std::iter::once(what).chain(args.iter().map(AsRef::as_ref)).map(str::to_string).collect());
    }
}

struct Game<'a> {
    gs: GameSession,
    model: LiveModel,
    pages: Pages,
    ui: &'a Ui,
    keys: Keys,
    prompts: HashMap<u32, Prompt>,
    unnamed: Vec<u32>,
    chosen: Vec<u32>,
    menu: Vec<(Ref, Vec<(Option<Ref>, VerbDef)>)>,
    menu_at: Option<live::Hit>,
    keys_set: bool,
    lobby: Vec<String>,
    talk: Option<String>,
    end: Option<End>,
    dirty: bool,
}

pub fn play(dir: &Path, target: &str, rx: &Receiver<In>, ui: &Ui) -> End {
    let addresses = match link::Target::parse(target).ok_or("not an address".to_string()).and_then(|t| t.resolve()) {
        Ok(a) => a,
        Err(e) => return End::NoServer(e),
    };
    let who = match Identity::load(&dir.join("id")) {
        Ok(w) => w,
        Err(e) => return End::NoServer(e.to_string()),
    };
    let until = Instant::now() + JOIN_WITHIN;
    let gs = 'joined: loop {
        let mut why = String::new();
        for a in &addresses {
            match GameSession::connect_as(*a, b"", &who).and_then(|mut gs| gs.ready().map(|_| gs)) {
                Ok(gs) => break 'joined gs,
                Err(DriverError::Connect(e @ ConnectError::Barred)) => return End::NoServer(e.to_string()),
                Err(e) => why = e.to_string(),
            }
        }
        if Instant::now() > until {
            return End::NoServer(why);
        }
        ui.show("status", &[format!("No answer from {target} yet: {why}")]);
        let wait = Instant::now() + Duration::from_secs(2);
        while let Ok(m) = rx.recv_timeout(wait.saturating_duration_since(Instant::now())) {
            if matches!(&m, In::Say(m) if m.first().is_some_and(|w| w == "quit")) {
                return End::Quit;
            }
        }
    };
    let model = LiveModel::new();
    eprintln!("drawn by {}", model.use_gpu());
    model.later.set(true);
    let mut g = Game { gs, model, pages: Pages::new(), ui, keys: Keys::default(), prompts: HashMap::new(), unnamed: vec![], chosen: vec![], menu: vec![], menu_at: None, keys_set: false, lobby: vec![], talk: None, end: None, dirty: true };
    g.gs.store = byond_protocol::store::Store::open(dir.join("files")).ok();
    g.run(rx)
}

impl Game<'_> {
    fn run(&mut self, rx: &Receiver<In>) -> End {
        // Unpacking a big sheet takes longer than a picture may.
        let (raw, incoming) = std::sync::mpsc::channel::<(u32, Option<Vec<u8>>)>();
        let (outgoing, loaded) = std::sync::mpsc::channel();
        std::thread::spawn(move || incoming.into_iter().try_for_each(|(id, data)| outgoing.send(live::Loaded::new(id, data.as_deref()))));
        let mut sounds = ss13_core::sound::Sounds::new();
        let mut ping = Pinger::new();
        let mut events = self.gs.post_ready_handshake(300);
        let (mut looked, mut drawn, mut told) = (Instant::now(), Instant::now(), String::new());
        let (mut shape, mut count, mut told_chip, mut spent, mut second) = ((0, 0), 0u32, 0u32, Duration::ZERO, Instant::now());
        loop {
            let mut came = false;
            for ev in std::mem::take(&mut events) {
                match &ev {
                    Event::Output(s) => self.note(s),
                    Event::Reboot => return End::Again,
                    Event::Unknown { type_: 0, payload } => {
                        if let Some(m) = link::session_end_message(payload) {
                            return End::Refused(m);
                        }
                    }
                    Event::Unknown { type_: 0x8f, payload } => drop(self.gs.send_raw(0x90, payload)),
                    Event::Unknown { type_: 0x90, payload } => drop(ping.echo(payload, Instant::now())),
                    Event::Closed => return End::Lost,
                    Event::File { id, data } => self.pages.file(*id, data.as_deref()),
                    Event::Ui(f) => {
                        if !self.question(f) && !self.pages.frame(f) {
                            eprintln!("not shown: {:.200}", format!("{f:?}"));
                        }
                    }
                    Event::Datum(_) | Event::Tiles(_) | Event::View(_) | Event::Effect(_) => (came, self.dirty) = (true, true),
                    _ => {}
                }
                sounds.absorb(&ev);
                match ev {
                    Event::File { id, data } => drop(raw.send((id, data))),
                    _ => self.model.absorb(&ev),
                }
            }
            for file in loaded.try_iter() {
                (came, self.dirty) = (true, true);
                self.model.add_file(file);
            }
            sounds.missing_files().into_iter().for_each(|id| self.gs.request_file_first(id));
            for (t, p) in sounds.replies() {
                let _ = self.gs.send_raw(t, &p);
            }
            if came || looked.elapsed() > Duration::from_millis(100) {
                looked = Instant::now();
                self.model.evict_icons();
                let missing = self.model.missing_files();
                self.gs.request_files(missing);
                self.pages.tidy();
                let text = format!("{}   {}   {}", link::pos_text(self.model.view.eye), link::tick_text(self.model.tick_secs()), link::ping_text(ping.last));
                if text != told {
                    self.ui.show("status", &[&text]);
                    told = text;
                }
            }
            if let Some(body) = ping.probe(Instant::now()) {
                let _ = self.gs.send_raw(0x8f, &body);
            }
            self.model.client = self.gs.client_datum;
            for (t, e, _) in self.gs.view_errors.drain(..) {
                eprintln!("frame {t:#x} not understood: {e:?}");
            }
            for m in rx.try_iter().take(200) {
                match m {
                    In::File { pane, url, reply } => self.pages.serve(Some(&pane).filter(|p| !p.is_empty()).map(String::as_str), &url, reply),
                    In::Say(m) => self.told(&m.iter().map(String::as_str).collect::<Vec<_>>()),
                }
            }
            for line in std::mem::take(&mut self.gs.refusals) {
                self.note(&line);
            }
            self.act();
            if let Some(end) = self.end.take() {
                return end;
            }
            // The chip draws the next picture while the last is fetched: waiting for each took twice as long.
            let mut put = |ui: &Ui, picture: &[u8], w: u32, h: u32| {
                if w == 0 || picture.len() != (w * h * 4) as usize {
                    return;
                }
                if shape != (w, h) {
                    shape = (w, h);
                    ui.show("map", &[w.to_string(), h.to_string()]);
                }
                screen::put(picture, w, h);
                count += 1;
            };
            if let Some((Done::Pixels(picture), w, h)) = self.model.painted() {
                put(self.ui, &picture, w, h);
            }
            if drawn.elapsed() >= PICTURE && screen::there() && !self.model.painting() {
                let motion = self.model.motion();
                if self.dirty || motion != Motion::Still {
                    drawn = Instant::now();
                    let (picture, w, h, _) = render_live(&self.model, 32);
                    put(self.ui, &picture, w, h);
                    self.dirty = false;
                    (told_chip, spent) = (told_chip + 1, spent + drawn.elapsed());
                }
            }
            if second.elapsed() > Duration::from_secs(10) {
                eprintln!("{count} pictures in 10 s, {:.1} ms to tell the chip, at {:?}", spent.as_secs_f64() * 1e3 / told_chip.max(1) as f64, self.model.center());
                (count, told_chip, spent, second) = (0, 0u32, Duration::ZERO, Instant::now());
            }
            events = self.gs.poll();
            if events.is_empty() {
                std::thread::sleep(POLL);
            }
        }
    }

    fn note(&mut self, line: &str) {
        eprintln!("note: {line:.200}");
        if !self.pages.say(line) {
            self.ui.show("note", &[line]);
        }
    }

    /// Do what the pages and the skin want.
    fn act(&mut self) {
        let mut layout = false;
        // What is done here can make more of it; the rest waits for the next turn.
        for o in std::mem::take(&mut self.pages.out) {
            match o {
                Out::Send(t, p) => drop(self.gs.send_raw(t, &p)),
                Out::Verb(v) => {
                    if let Err(e) = self.gs.run_command(&v) {
                        match e {
                            command::CommandError::MissingArg(_) => self.ui.show("type", &[format!("{} \"", v.trim())]),
                            e => eprintln!("{v}: {e}"),
                        }
                    }
                }
                Out::Fetch(id) => self.gs.request_file_first(id),
                Out::Show(what, args) => self.ui.show(what, &args),
                Out::Url(u) => self.ui.show("url", &[u]),
                Out::Refused(r) => eprintln!("refused: {r:.200}"),
                Out::Client(ClientCommand::Quit) => self.end = Some(End::Quit),
                Out::Client(ClientCommand::Reconnect) => self.end = Some(End::Again),
                Out::Client(ClientCommand::Prompt) => self.ui.show("type", &[""]),
                Out::Client(c) => eprintln!("not done: {c:?}"),
                Out::Skin(e) => {
                    layout = true;
                    self.skin(&e);
                }
            }
        }
        if layout {
            self.lobby();
        }
    }

    fn skin(&mut self, e: &Effect) {
        let Effect::Set { id, attr, value } = e else { return };
        // As on the desktop: tg's keys, once.
        if id.ends_with("tg_controls") && attr == "is-checked" && !self.keys_set {
            self.keys_set = true;
            if value != "true" {
                self.pages.out.push(Out::Verb("client-setting tg_controls 1".into()));
            }
        }
        let id = id.to_ascii_lowercase();
        let Some(window) = id.split_once('.').filter(|(a, b)| a == b && attr == "is-visible").map(|p| p.0) else { return };
        if value == "true" && self.pages.skin.elem(&format!("{window}.say-input")).is_some() {
            let own = self.pages.skin.elem(window).and_then(|e| e.get("title")).unwrap_or("");
            let title = match window {
                "saywindow" => "Say",
                "radiosaywindow" => "Radio",
                "radiochannelsaywindow" => "Channel",
                "whisperwindow" => "Whisper",
                "emotewindow" => "Emote",
                "mewindow" => "Me",
                _ => own,
            };
            self.ui.show("talk", &[title]);
            self.talk = Some(window.to_string());
        }
    }

    /// The buttons over the title picture.
    fn lobby(&mut self) {
        let skin = &self.pages.skin;
        let shown = |id: &str| skin.elem(id).is_some_and(|e| e.is_visible());
        let mut now = vec![if shown("pregameBrowser") { "1" } else { "0" }.to_string()];
        if let Some(set) = skin.set_named("joinmenu").filter(|_| shown("joinmenu")) {
            let mut all: Vec<_> = set.elems.iter().filter(|e| e.kind() == Some("BUTTON") && e.is_visible()).collect();
            all.sort_by_key(|e| e.pos().unwrap_or_default().1);
            for e in all {
                now.extend([e.id.clone(), web::button_label(e), if e.is_disabled() { "0" } else { "1" }.into()]);
            }
        }
        if now != self.lobby {
            self.ui.show("lobby", &now);
            self.lobby = now;
        }
    }

    /// Something happened on the screen.
    fn told(&mut self, m: &[&str]) {
        match m {
            ["link", pane, url] => self.pages.link(Some(pane), url),
            ["ready", pane] => self.pages.ready(pane),
            ["closed", pane] => self.pages.closed(pane),
            ["size", pane, w, h] => self.pages.measured(pane, w, h),
            ["error", pane, what] => eprintln!("page {pane}: {what:.300}"),
            ["key", key, down] => self.key(Some(key), *down == "1"),
            ["keys-up"] => self.key(None, false),
            ["touch", how, x, y, x2, y2] => {
                let at = |x: &str, y: &str| self.pixel(x.parse().ok()?, y.parse().ok()?);
                if let (Some(a), Some(b)) = (at(x, y), at(x2, y2)) {
                    self.touch(how, a, b);
                }
            }
            ["menu", n, k] => self.chose(n.parse().ok(), k.parse().ok()),
            ["button", id] => {
                let id = format!("joinmenu.{id}");
                if let Some(c) = self.pages.skin.elem(&id).map(|e| e.command().to_string()) {
                    self.pages.run(&c, Some(&id));
                }
            }
            ["command", line] => {
                if let Err(e) = self.gs.run_command(line) {
                    self.note(&format!("{line}: {e}"));
                }
            }
            ["talk", text] => {
                let Some(window) = self.talk.take() else { return };
                let text = text.trim();
                if !text.is_empty() {
                    let _ = self.pages.skin.set(&format!("{window}.say-input"), "text", text);
                }
                let id = format!("{window}.{}", if text.is_empty() { "cancel" } else { "accept" });
                let command = self.pages.skin.elem(&id).map(|e| e.command().to_string()).unwrap_or_default();
                self.pages.run(&command, Some(&id));
                let _ = self.pages.skin.set(&format!("{window}.{window}"), "is-visible", "false");
            }
            ["verbs"] => {
                let mut all: Vec<(String, String)> = self.gs.my_verbs().into_iter().filter(|(_, v)| !v.hidden() && !v.category.is_empty() && !v.name.starts_with('.')).map(|(_, v)| (v.category.clone(), v.name.clone())).collect();
                all.sort();
                all.dedup();
                self.ui.show("verbs", &all.into_iter().flat_map(|(c, n)| [c, n]).collect::<Vec<_>>());
            }
            ["alert", id, button] => {
                if let Ok(id) = id.parse() {
                    self.pages.out.push(send(ui::alert_reply(id, button)));
                }
            }
            ["answer", id, rest @ ..] => {
                let Some(p) = id.parse().ok().and_then(|id| self.prompts.remove(&id)) else { return };
                match rest {
                    [] => self.pages.out.push(send(ui::prompt_reply(p.id, &Value::Null))),
                    [text, ..] if p.is_list() => {
                        self.chosen.push(p.id);
                        self.pages.out.push(send(ui::choice_lookup(p.id, text)));
                    }
                    [text, ..] => match p.answer(Some(text)) {
                        Some(r) => self.pages.out.push(send(r)),
                        // A number that is none: once more.
                        None => self.ask(p),
                    },
                }
            }
            ["again"] => self.end = Some(End::Again),
            ["quit"] => self.end = Some(End::Quit),
            ["redraw"] => self.dirty = true,
            _ => eprintln!("what is {m:?}?"),
        }
    }

    fn key(&mut self, key: Option<&str>, down: bool) {
        let mods = Default::default();
        let commands = {
            let Some(set) = self.pages.skin.macro_set("mainwindow") else { return };
            match key {
                None => self.keys.focus_lost(set),
                Some(k) if down => self.keys.press(set, k, mods),
                Some(k) => self.keys.release(set, k, mods),
            }
        };
        commands.iter().for_each(|c| self.pages.run(c, None));
    }

    /// From parts of the map's width and height.
    fn pixel(&self, x: f32, y: f32) -> Option<(u32, u32)> {
        let (w, h) = self.model.size(32);
        ((0.0..1.0).contains(&x) && (0.0..1.0).contains(&y)).then(|| ((x * w as f32) as u32, (y * h as f32) as u32))
    }

    fn touch(&mut self, how: &str, a: (u32, u32), b: (u32, u32)) {
        let hit = |p: (u32, u32)| live::pick(&self.model, p.0, p.1, 32);
        let (from, over) = (hit(a), hit(b));
        if how == "long" && self.gs.popup_menus() {
            let Some(over) = over else { return };
            let mut lines = vec![];
            self.menu.clear();
            for l in live::on_tile(&self.model, &over) {
                let verbs = self.model.spot(l.src, self.gs.my_mob).map_or(vec![], |s| self.gs.menu_verbs(l.datum, &s));
                lines.extend(["thing".to_string(), l.name.clone()]);
                lines.extend(verbs.iter().flat_map(|(_, v)| ["verb".to_string(), v.name.clone()]));
                self.menu.push((l.src, verbs));
            }
            self.menu_at = Some(over);
            return self.ui.show("menu", &lines);
        }
        let button = if how == "long" { "right" } else { "left" };
        let void = live::pick_cell(&self.model, b.0, b.1, 32);
        for (_, frame) in mouse::mouse_frames(from.as_ref(), over.as_ref(), button, Default::default(), how == "double", void.as_deref()) {
            let _ = self.gs.send_command(&frame);
        }
    }

    /// Thing `n` of the last menu: click it, or run its verb `k`.
    fn chose(&mut self, n: Option<usize>, k: Option<usize>) {
        let (Some((thing, verbs)), Some(at)) = (n.and_then(|n| self.menu.get(n)), &self.menu_at) else { return };
        let Some((by, v)) = k.and_then(|k| verbs.get(k)) else {
            let it = live::Hit { src: *thing, ..at.clone() };
            for (_, frame) in mouse::mouse_frames(Some(&it), Some(&it), "left", Default::default(), false, None) {
                let _ = self.gs.send_command(&frame);
            }
            return;
        };
        if v.args.len() > by.is_some() as usize {
            return self.ui.show("type", &[format!("{} ", v.name.replace(' ', "-"))]);
        }
        let frame = match by {
            Some(me) => command::verb(v.id, *me, &[command::Arg::Ref(*thing)]),
            None => command::verb(v.id, *thing, &[]),
        };
        let _ = self.gs.send_command(&frame);
    }

    /// Follow a frame. `false` if it is no question.
    fn question(&mut self, f: &Frame) -> bool {
        match f {
            Frame::Prompt(p) if p.is_list() => {
                self.prompts.insert(p.id, p.clone());
                self.unnamed.push(p.id);
                self.pages.out.push(send(ui::choices_request(p.id, "", 0)));
            }
            Frame::Prompt(p) => self.ask(p.clone()),
            Frame::Alert(a) => {
                let mut all = vec![a.id.to_string(), a.title.clone(), a.message.clone()];
                all.extend(a.buttons.iter().cloned());
                if a.buttons.is_empty() {
                    all.push("Ok".into());
                }
                self.ui.show("alert", &all);
            }
            Frame::Choices(names) => {
                if self.unnamed.is_empty() {
                    return true;
                }
                let id = self.unnamed.remove(0);
                if let Some(p) = self.prompts.get(&id) {
                    let mut all = vec![id.to_string(), p.title.clone(), p.message.clone()];
                    all.extend(names.iter().cloned());
                    self.ui.show("list", &all);
                }
            }
            Frame::Choice(value, _) => {
                if !self.chosen.is_empty() {
                    let id = self.chosen.remove(0);
                    self.pages.out.push(send(ui::prompt_reply(id, value)));
                }
            }
            _ => return false,
        }
        true
    }

    fn ask(&mut self, p: Prompt) {
        let kind = [(accepts::MESSAGE, "message"), (ACCEPTS_PASSWORD, "password"), (accepts::NUM, "number"), (accepts::COLOR, "color")].iter().find(|k| p.accepts(k.0)).map_or("text", |k| k.1);
        self.ui.show("ask", &[&p.id.to_string(), kind, &p.title, &p.message, &p.default]);
        self.prompts.insert(p.id, p);
    }
}

fn send((t, p): (u16, Vec<u8>)) -> Out {
    Out::Send(t, p)
}
