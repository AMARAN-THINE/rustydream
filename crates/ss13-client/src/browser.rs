//! Browser pages: `browse()` in skin controls and pop-up windows, on WebKitGTK.
//!
//! [`Browsers`] follows the interface frames: give it every [`Frame`], and every
//! [`Event::File`]; what it wants done comes back as [`Action`]s.
//!
//! The pages come from a server nobody vouches for:
//! - A page and its files have an address of our own scheme, `byondrsc:`. Only
//!   files named by `browse_rsc()` are there; `file:` is never opened.
//! - Of the network only `https:`, for the parts of a page: public servers keep
//!   their scripts and pictures on a web server of their own. Anything else the
//!   content security policy refuses, and what that misses (preconnect) meets a
//!   proxy that is not there. Web links become [`Action::OpenUrl`]: ask first.
//! - No downloads, new windows, or camera and the like; WebKit's sandbox is on.
//! - Files are stored under their number, in a directory only the user can read
//!   which goes away with the session. A server's file name is never a path.
//!
//! What a page may do is what the real client lets it do: run commands of the
//! skin and of the server, and read and change the skin.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::net::SocketAddr;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use byond_protocol::driver::{Event, GameSession};
use byond_protocol::ui::{self, Browse, Frame};
use byond_skin::command::{url_decode, ClientCommand, Kind};
use byond_skin::dmf::{parse_pair, Color, Dmf, Elem};
use byond_skin::skin::{kind_of, Ctx, Effect, Skin};
use gtk4::prelude::*;
use gtk4::{gio, glib};
use webkit6::prelude::*;
use webkit6::{LoadEvent, NavigationPolicyDecision, NetworkProxyMode, NetworkProxySettings, NetworkSession, URISchemeRequest};
use webkit6::{UserContentInjectedFrames, UserContentManager, UserScript, UserStyleLevel, UserStyleSheet, UserScriptInjectionTime, WebContext, WebView};

const SCHEME: &str = "byondrsc";
/// Address of every page. Goonstation's tgui (setup/helpers.min.js) talks to the
/// client only if the host is 127.0.0.1, where the real client serves pages.
const PAGE: &str = "byondrsc://127.0.0.1/";
/// Calls kept for a page that is still loading.
const MAX_QUEUE: usize = 1000;
/// Goonstation sends its lobby page before it names the picture in it, so a
/// file nobody named yet is waited for this long.
const ANNOUNCED_WITHIN: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// For [`GameSession::send_raw`].
    Send(u16, Vec<u8>),
    /// For [`GameSession::run_command`].
    Verb(String),
    /// For [`GameSession::request_files`]: a page wants this file.
    Fetch(u32),
    /// `.quit` and the like.
    Client(ClientCommand),
    /// The skin changed; the model has it already.
    Skin(Effect),
    /// A link to the web or another server. The page chose it: ask the player.
    OpenUrl(String),
    /// Refused or not understood; for the log.
    Refused(String),
}

struct Pane {
    view: WebView,
    /// The window of a pop-up; `None` for a control of the skin.
    popup: Option<gtk4::Window>,
    committed: Cell<bool>,
    ready: Cell<bool>,
    /// The page has been seen.
    painted: Cell<bool>,
    queue: RefCell<Vec<String>>,
    /// When its page was last given.
    loaded: Cell<Instant>,
    /// The mouse button that is held on a pop-up.
    held: RefCell<Option<Held>>,
}

/// Where and when a mouse button went down, as the desktop wants it for a drag.
struct Held {
    device: gtk4::gdk::Device,
    button: i32,
    at: (f64, f64),
    time: u32,
}

struct Stored {
    id: u32,
    path: Option<PathBuf>,
}

/// Files for pages by lower case base name: Goonstation announces
/// `browserassets/src/images/x.png`, and its pages ask for `x.png`.
#[derive(Default)]
struct Files {
    dir: Option<PathBuf>,
    by_name: HashMap<String, Stored>,
    waiting: Vec<(String, URISchemeRequest)>,
    asked: HashSet<u32>,
    /// Icon files that pages show pictures from.
    icons: RefCell<HashMap<String, Option<Rc<byond_icons::Icon>>>>,
    texts: u32,
}

/// `[0xc001a2b]`: a page wants a picture out of the icon file with that number.
fn icon_ref(name: &str) -> Option<u32> {
    let n = u32::from_str_radix(name.strip_prefix("[0x")?.strip_suffix(']')?, 16).ok()?;
    (n >> 24 == 0x0c).then_some(n & 0xff_ffff)
}

/// The picture `?state=..&dir=..&movement=..&frame=..` of an icon file, as PNG.
fn icon_picture(icon: &byond_icons::Icon, query: &str) -> Option<Vec<u8>> {
    let get = |name| take_param(query, name).0;
    let (name, moving) = (get("state"), get("movement") == "true");
    let state = icon.states.iter().find(|s| s.name == name && s.movement == moving).or_else(|| icon.state(&name)).or_else(|| icon.state(""))?;
    let dir = crate::dmi_dir(get("dir").parse().unwrap_or(2), state.dirs);
    let f = icon.frame(state, dir, get("frame").parse::<u32>().unwrap_or(1).saturating_sub(1));
    let mut out = vec![];
    let mut png = png::Encoder::new(&mut out, f.width, f.height);
    png.set_color(png::ColorType::Rgba);
    png.set_depth(png::BitDepth::Eight);
    png.write_header().ok()?.write_image_data(&icon.crop(&f)).ok()?;
    Some(out)
}

/// The base name of an announced or wanted file; `None` if it is not one.
fn base_name(name: &str) -> Option<String> {
    let base = name.rsplit(['/', '\\']).next()?;
    let bad = base.is_empty() || base.starts_with('.') || base.len() > 255 || base.chars().any(char::is_control);
    (!bad).then(|| base.to_lowercase())
}

fn mime(name: &str) -> &'static str {
    match name.rsplit_once('.').map_or("", |n| n.1) {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "gif" => "image/gif",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ogg" => "audio/ogg",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

impl Files {
    /// Write a file under a name of our own making.
    fn store(&mut self, own_name: &str, data: &[u8]) -> std::io::Result<PathBuf> {
        if self.dir.is_none() {
            let nanos = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_nanos());
            // The runtime directory is ours alone and is emptied at logout,
            // which covers a client that was killed.
            let base = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
            let dir = base.join(format!("ss13-client-{}-{nanos:x}", std::process::id()));
            // Fails if somebody made it before us.
            std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
            self.dir = Some(dir);
        }
        let path = self.dir.as_deref().unwrap_or(Path::new("/nonexistent")).join(own_name);
        let _ = std::fs::remove_file(&path);
        std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?.write_all(data)?;
        Ok(path)
    }

    /// Answer the waiting requests that `which` picks.
    fn settle(&mut self, which: impl Fn(&Files, &str) -> bool) {
        let (done, wait): (Vec<_>, Vec<_>) = std::mem::take(&mut self.waiting).into_iter().partition(|w| which(self, &w.0));
        self.waiting = wait;
        done.iter().for_each(|(name, r)| self.answer(name, r));
    }

    fn answer(&self, name: &str, request: &URISchemeRequest) {
        let read = || self.by_name.get(name).and_then(|f| f.path.as_ref()).and_then(|p| std::fs::read(p).ok());
        let (data, name) = if icon_ref(name).is_some() {
            let icon = self.icons.borrow_mut().entry(name.into()).or_insert_with(|| byond_icons::Icon::read(std::io::Cursor::new(read()?)).ok().map(Rc::new)).clone();
            let query = request.uri().and_then(|u| u.split_once('?').map(|q| q.1.to_string())).unwrap_or_default();
            (icon.and_then(|i| icon_picture(&i, &query)), "icon.png")
        } else {
            (read(), name)
        };
        match data {
            Some(data) => {
                let len = data.len() as i64;
                request.finish(&gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(data)), len, Some(mime(name)));
            }
            None => request.finish_error(&mut glib::Error::new(gio::IOErrorEnum::NotFound, "no such file")),
        }
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        if let Some(d) = &self.dir {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

/// Pages name the fonts of Windows. Without them Goonstation's emoji font is next
/// in line, whose digits, `#`, `*` and space are blank. So: their free lookalikes.
fn font_css() -> String {
    const LIKE: [(&str, &str); 8] = [
        ("Arial", "Liberation Sans"),
        ("Helvetica", "Liberation Sans"),
        ("Verdana", "DejaVu Sans"),
        ("Tahoma", "DejaVu Sans"),
        ("Georgia", "Liberation Serif"),
        ("Times New Roman", "Liberation Serif"),
        ("Courier New", "Liberation Mono"),
        ("Lucida Console", "Liberation Mono"),
    ];
    let mut css = String::new();
    for (name, like) in LIKE {
        for (face, weight, style) in [("", "normal", "normal"), (" Bold", "bold", "normal"), (" Italic", "normal", "italic"), (" Bold Italic", "bold", "italic")] {
            let last = if like.ends_with("Mono") { "FreeMono" } else if like.ends_with("Serif") { "FreeSerif" } else { "FreeSans" };
            css += &format!("@font-face{{font-family:'{name}';font-weight:{weight};font-style:{style};src:local('{name}{face}'),local('{like}{face}'),local('Liberation Sans{face}'),local('{last}')}}\n");
        }
    }
    css
}

/// A string as JavaScript source.
fn js_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '\\' => o.extend(['\\', c]),
            c if (c as u32) < 32 || matches!(c, '\u{7f}' | '\u{2028}' | '\u{2029}') => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o + "\""
}

/// `output(list2params(args), "ctl:function")` as a call. Only a plain path,
/// `Byond.__callbacks__[3]`, is taken for a function.
fn js_call(function: &str, args: &[String]) -> Option<String> {
    let ok = |c: char| c.is_ascii_alphanumeric() || "_$.[]".contains(c);
    (!function.is_empty() && function.chars().all(ok)).then(|| format!("{function}({});", args.join(",")))
}

/// The arguments in `output()` text. A name before `=` goes: the reference says
/// only that arguments are parted by `&` or `;` and URL-coded.
fn js_args(text: &str) -> Vec<String> {
    if text.is_empty() {
        return vec![];
    }
    text.split(['&', ';']).map(|a| js_str(&url_decode(a.split_once('=').map_or(a, |v| v.1)))).collect()
}

/// An attribute as `byond://winget` gives it to a page, ref:
/// `{skin}/control/browser/winset`.
fn js_value(e: &Elem, attr: &str, value: &str) -> String {
    let attr = attr.to_ascii_lowercase();
    if attr.ends_with("color") {
        let v = js_str(value);
        return match e.color(&attr) {
            Some(Color::Rgb(r, g, b)) => format!("{{\"value\":{v},\"isDefault\":false,\"red\":{r},\"green\":{g},\"blue\":{b},\"alpha\":255,\"css\":\"#{r:02x}{g:02x}{b:02x}\"}}"),
            _ => format!("{{\"value\":{v},\"isDefault\":true}}"),
        };
    }
    match (kind_of(&attr), parse_pair(value), value.parse::<f64>()) {
        (Kind::Bool, ..) => (value == "true").to_string(),
        (Kind::Pair, Some((x, y)), _) => format!("{{\"x\":{x},\"y\":{y}}}"),
        (Kind::Num, _, Ok(n)) if n.is_finite() => n.to_string(),
        _ => js_str(value),
    }
}

/// The skin does not say. A place or size there always is, and tgui reads its
/// `.x` unasked; what we do not know is zero.
fn js_unset(attr: &str) -> String {
    if kind_of(attr) == Kind::Pair { "{\"x\":0,\"y\":0}" } else { "null" }.to_string()
}

/// The object for the callback of a `byond://winget`.
fn js_winget(skin: &Skin, ids: &str, props: &str) -> String {
    let ids: Vec<&str> = ids.split([',', ';']).collect();
    let mut out = vec![];
    for id in &ids {
        let dot = if ids.len() > 1 { format!("{id}.") } else { String::new() };
        let Some(e) = skin.elem(id) else {
            let global = props.split([',', ';']).filter(|_| id.is_empty()).map(|p| (p, skin.winget("", p)));
            out.extend(global.map(|(p, v)| format!("{}:{}", js_str(p), js_str(&v))));
            continue;
        };
        let every = || e.attrs.iter().map(|a| a.0.as_str()).collect();
        let list: Vec<&str> = if props == "*" { every() } else { props.split([',', ';']).collect() };
        for p in list {
            let v = if p.eq_ignore_ascii_case("id") { Some(e.id.as_str()) } else { skin.get(id, p) };
            out.push(format!("{}:{}", js_str(&format!("{dot}{p}")), v.map_or_else(|| js_unset(p), |v| js_value(e, p, v))));
        }
    }
    format!("{{{}}}", out.join(","))
}

/// `?a=b`, `winset?..` and `winget?..` without `byond://` mean the same: so
/// browserOutput.js:1372 and, for long messages, tgui call the client.
fn own_link(url: &str) -> Option<String> {
    let rest = url.strip_prefix(PAGE)?;
    ["?", "winset?", "winget?"].iter().any(|p| rest.starts_with(p)).then(|| format!("byond://{rest}"))
}

/// `name` split from `a=b&c=d` text of a `byond://` link, still coded.
fn take_param(query: &str, name: &str) -> (String, String) {
    let is = |p: &&str| p.split_once('=').is_some_and(|(k, _)| k.eq_ignore_ascii_case(name));
    let value = query.split('&').find(is).map_or(String::new(), |p| url_decode(&p[name.len() + 1..]));
    (value, query.split('&').filter(|p| !is(p)).collect::<Vec<_>>().join("&"))
}

/// The browser control a name means: a control of the skin, a pop-up, or for
/// no name the default browser.
fn browser_id(skin: &Skin, name: &str) -> Option<String> {
    let is = |id: &str| skin.elem(id).is_some_and(|e| e.kind().is_some_and(|k| k.eq_ignore_ascii_case("browser")));
    if name.is_empty() {
        let own = |s: &byond_skin::dmf::Set| s.elems.iter().find(|e| e.is_default() && e.kind().is_some_and(|k| k.eq_ignore_ascii_case("browser"))).map(|e| format!("{}.{}", s.id, e.id));
        return skin.sets.iter().find_map(own);
    }
    [name.to_string(), format!("{name}.browser")].iter().find(|id| is(id)).and_then(|id| skin.find(id))
}

/// The window of its own that control `id` is in, if it is not part of the main
/// window: `pda2_1` for `pda2_1.texto`.
fn floating(skin: &Skin, id: &str) -> Option<String> {
    let set = skin.set_named(id.split_once('.')?.0)?;
    let main = set.elems.iter().find(|e| e.kind().is_some_and(|k| k.eq_ignore_ascii_case("main")))?;
    let inside = |e: &Elem| ["left", "right"].iter().any(|a| e.get(a).is_some_and(|v| v.eq_ignore_ascii_case(&set.id)));
    let part = main.is_default() || main.bool("is-pane") == Some(true) || skin.sets.iter().any(|s| s.elems.iter().any(inside));
    (!part).then(|| set.id.clone())
}

/// Open a pop-up; it is seen once its page has a picture (hidden for real, WebKit would not draw it).
fn present(p: &Pane) {
    let Some(w) = &p.popup else { return };
    if !w.is_visible() && !p.painted.get() {
        w.set_opacity(0.0);
        let w = w.downgrade();
        glib::timeout_add_local_once(Duration::from_secs(4), move || {
            if let Some(w) = w.upgrade() {
                reveal(&w);
            }
        });
    }
    w.present();
    if w.opacity() == 0.0 {
        if let Some(s) = w.surface() {
            s.set_input_region(&gtk4::cairo::Region::create());
        }
    }
}

/// Show a pop-up that has something to show.
fn reveal(w: &gtk4::Window) {
    if w.opacity() == 0.0 {
        w.set_opacity(1.0);
        if let Some(s) = w.surface() {
            s.set_input_region(&gtk4::cairo::Region::create_rectangle(&gtk4::cairo::RectangleInt::new(0, 0, i32::MAX / 2, i32::MAX / 2)));
        }
    }
}

/// Remember the button that is held on a pop-up, for [`drag`].
fn watch_buttons(p: &Rc<Pane>) {
    let Some(w) = &p.popup else { return };
    let events = gtk4::EventControllerLegacy::new();
    events.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let p = Rc::downgrade(p);
    events.connect_event(move |_, e| {
        let Some(p) = p.upgrade() else { return glib::Propagation::Proceed };
        match e.event_type() {
            gtk4::gdk::EventType::ButtonPress => {
                let button = e.downcast_ref::<gtk4::gdk::ButtonEvent>().map_or(1, |b| b.button()) as i32;
                *p.held.borrow_mut() = e.device().zip(e.position()).map(|(device, at)| Held { device, button, at, time: e.time() });
            }
            gtk4::gdk::EventType::ButtonRelease => drop(p.held.borrow_mut().take()),
            _ => {}
        }
        glib::Propagation::Proceed
    });
    w.add_controller(events);
}

/// The page moves its window because the player drags the title bar that the page has drawn. On Wayland no
/// program can place its windows; the desktop goes on with the drag instead. True if it does.
fn drag(p: &Pane) -> bool {
    let Some(top) = p.popup.as_ref().and_then(|w| w.surface()).and_then(|s| s.downcast::<gtk4::gdk::Toplevel>().ok()) else { return false };
    let Some(h) = p.held.borrow_mut().take() else { return false };
    top.begin_move(&h.device, h.button, h.at.0, h.at.1, h.time);
    true
}

const SHIM: &str = include_str!("browser.js");

struct Inner {
    skin: RefCell<Skin>,
    files: RefCell<Files>,
    panes: RefCell<HashMap<String, Rc<Pane>>>,
    context: WebContext,
    network: NetworkSession,
    parent: gtk4::Window,
    sink: Box<dyn Fn(Action)>,
}

#[derive(Clone)]
pub struct Browsers(Rc<Inner>);

impl Browsers {
    /// `sink` is called from the GTK thread, also while [`Browsers::frame`]
    /// runs: hold no `RefCell` borrow it needs. Pop-ups stay above `parent`.
    pub fn new(parent: &gtk4::Window, sink: impl Fn(Action) + 'static) -> Browsers {
        let context = WebContext::new();
        let network = NetworkSession::new_ephemeral();
        // The discard port: nothing answers there.
        let mut proxies = NetworkProxySettings::new(None, &[]);
        ["http", "ws", "ftp"].iter().for_each(|s| proxies.add_proxy_for_scheme(s, "http://127.0.0.1:9"));
        network.set_proxy_settings(NetworkProxyMode::Custom, Some(&mut proxies));
        network.connect_download_started(|_, d| d.cancel());
        if let Some(s) = context.security_manager() {
            s.register_uri_scheme_as_secure(SCHEME);
            s.register_uri_scheme_as_cors_enabled(SCHEME);
        }
        Browsers(Rc::new_cyclic(|me: &Weak<Inner>| {
            let me = me.clone();
            context.register_uri_scheme(SCHEME, move |r| {
                if let Some(me) = me.upgrade() {
                    Browsers(me).serve(r);
                }
            });
            let skin = RefCell::new(Skin::new(Dmf { sets: vec![] }));
            Inner { skin, files: RefCell::default(), panes: RefCell::default(), context, network, parent: parent.clone(), sink: Box::new(sink) }
        }))
    }

    pub fn skin(&self) -> std::cell::Ref<'_, Skin> {
        self.0.skin.borrow()
    }

    /// The page of a skin control, to put in its place. Made if need be.
    pub fn view(&self, control: &str) -> Option<WebView> {
        let id = browser_id(&self.skin(), control)?;
        Some(self.pane(&id).view.clone())
    }

    /// Follow a frame. `false` if it is not one for browsers or the skin.
    pub fn frame(&self, f: &Frame) -> bool {
        if std::env::var_os("SS13_BROWSER_LOG").is_some() {
            eprintln!("frame: {:.9000}", format!("{f:?}"));
        }
        match f {
            Frame::Skin { dmf, .. } => match Dmf::parse(dmf) {
                Ok(d) => {
                    let mut skin = Skin::new(d);
                    // client.dm:367 warns the player unless this is "true".
                    skin.globals.push(("hwmode".into(), "true".into()));
                    *self.0.skin.borrow_mut() = skin;
                    self.act(Action::Skin(Effect::Reset));
                }
                Err(e) => self.act(Action::Refused(format!("skin: {e:?}"))),
            },
            Frame::Winset { control, params } => self.change(|s| s.winset(control, params)),
            Frame::Winshow { window, show } => self.change(|s| s.set(window, "is-visible", if *show { "true" } else { "false" })),
            Frame::Winclone { template, clone } => {
                if self.0.skin.borrow_mut().winclone(template, clone) {
                    self.act(Action::Skin(Effect::Created(clone.clone())));
                }
            }
            Frame::Winget { control, params, id } => {
                self.measure();
                let v = self.skin().winget(control, params);
                self.send(ui::winget_reply(*id, &v));
            }
            Frame::Winexists { control, id } => {
                let v = self.skin().winexists(control).to_string();
                self.send(ui::winget_reply(*id, &v));
            }
            Frame::Resource { id, name } => {
                // Without a name it goes by the file's own, which only its 0x9f
                // announcement tells, and `Event::File` does not pass that on.
                let Some(name) = base_name(name) else {
                    self.act(Action::Refused(format!("resource {id} without a usable name")));
                    return true;
                };
                let fetch = {
                    let mut files = self.0.files.borrow_mut();
                    if files.by_name.get(&name).is_none_or(|f| f.id != *id) {
                        files.by_name.insert(name.clone(), Stored { id: *id, path: None });
                    }
                    files.waiting.iter().any(|w| w.0 == name) && files.asked.insert(*id)
                };
                if fetch {
                    self.act(Action::Fetch(*id));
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

    /// A file came; one we did not ask for is no matter.
    pub fn file(&self, id: u32, data: Option<&[u8]>) {
        let mut files = self.0.files.borrow_mut();
        if !files.asked.remove(&id) {
            return;
        }
        if std::env::var_os("SS13_TIMES").is_some() {
            eprintln!("page file {id} came: {:?}", files.by_name.iter().find(|f| f.1.id == id).map(|f| f.0));
        }
        let path = data.and_then(|d| files.store(&id.to_string(), d).ok());
        files.by_name.values_mut().filter(|f| f.id == id).for_each(|f| f.path = path.clone());
        files.settle(|files, n| files.by_name.get(n).is_some_and(|f| f.id == id));
    }

    /// Run a command of the skin: a button, a macro.
    pub fn run(&self, command: &str, source: Option<&str>) {
        self.change(|s| s.run(command, &Ctx { source, values: &[] }));
    }

    /// Change something of a control, as a window does when one types in it.
    pub fn set(&self, id: &str, attr: &str, value: &str) {
        self.change(|s| s.set(id, attr, value));
    }

    /// Delete the files of this session. Closures of GTK keep us alive past the
    /// main loop, so the drop of [`Files`] alone does not do it.
    pub fn close(&self) {
        *self.0.files.borrow_mut() = Files::default();
    }

    fn act(&self, a: Action) {
        if std::env::var_os("SS13_BROWSER_LOG").is_some() {
            eprintln!("browser: {a:?}");
        }
        (self.0.sink)(a)
    }

    fn send(&self, (type_, payload): (u16, Vec<u8>)) {
        self.act(Action::Send(type_, payload));
    }

    fn pane_of(&self, id: &str) -> Option<Rc<Pane>> {
        self.0.panes.borrow().get(id).cloned()
    }

    /// The control that fills window `set`, if that is a pop-up of ours.
    fn popup_id(&self, set: &str) -> Option<String> {
        let is = |id: &str| id.split_once('.').is_some_and(|(s, _)| s.eq_ignore_ascii_case(set));
        self.0.panes.borrow().iter().find(|(id, p)| p.popup.is_some() && is(id)).map(|(id, _)| id.clone())
    }

    fn popup_of(&self, set: &str) -> Option<Rc<Pane>> {
        self.popup_id(set).and_then(|id| self.pane_of(&id))
    }

    fn change(&self, f: impl FnOnce(&mut Skin) -> Vec<Effect>) {
        let effects = f(&mut self.0.skin.borrow_mut());
        for e in effects {
            match e {
                Effect::ServerVerb(v) => self.act(Action::Verb(v)),
                Effect::Client(ClientCommand::Output { control, function, text }) => drop(self.output(&control, function.as_deref(), &text)),
                Effect::Client(c) => self.act(Action::Client(c)),
                Effect::Ignored(k) => self.act(Action::Refused(format!("winset {k}"))),
                e => {
                    self.follow(&e);
                    self.act(Action::Skin(e));
                }
            }
        }
    }

    /// What a change means for pages we show.
    fn follow(&self, e: &Effect) {
        match e {
            Effect::Set { id, attr, value } => {
                let window = id.split_once('.').filter(|(set, elem)| set == elem).and_then(|(set, _)| self.popup_of(set));
                let on = value == "true";
                if let (Some(p), "is-visible", true) = (&window, attr.as_str(), on) {
                    return present(p);
                }
                match (window.and_then(|p| p.popup.clone()), attr.as_str(), parse_pair(value)) {
                    (Some(w), "is-visible", _) => w.set_visible(on),
                    (Some(w), "size", Some((x, y))) => w.set_default_size(x.clamp(1, 4096), y.clamp(1, 4096)),
                    (Some(w), "title", _) => w.set_title(Some(value)),
                    (Some(w), "titlebar", _) => w.set_decorated(on),
                    (Some(w), "can-resize", _) => w.set_resizable(on),
                    (Some(w), "can-close", _) => w.set_deletable(on),
                    (None, "is-visible", _) => drop(self.pane_of(id).map(|p| p.view.set_visible(on))),
                    _ => {}
                }
            }
            Effect::Removed(id) => {
                let key = if id.contains('.') { Some(id.clone()) } else { self.popup_id(id) };
                let gone = key.and_then(|k| self.0.panes.borrow_mut().remove(&k));
                if let Some(w) = gone.and_then(|p| p.popup.clone()) {
                    w.destroy();
                }
            }
            _ => {}
        }
    }

    /// Bring the sizes of what we show into the model, for a winget.
    fn measure(&self) {
        let mut s = self.0.skin.borrow_mut();
        for (id, p) in self.0.panes.borrow().iter() {
            let size = |w: i32, h: i32| (w > 0 && h > 0).then(|| format!("{w}x{h}"));
            if let Some(v) = size(p.view.width(), p.view.height()) {
                let _ = s.set(id, "size", &v);
            }
            if let (Some(w), Some((set, _))) = (&p.popup, id.split_once('.')) {
                // The frame around a window belongs to the desktop: not known.
                if let Some(v) = size(w.width(), w.height()) {
                    for a in ["size", "inner-size", "outer-size"] {
                        let _ = s.set(set, a, &v);
                    }
                }
            }
        }
    }

    fn output(&self, control: &str, function: Option<&str>, text: &str) -> bool {
        let Some(id) = browser_id(&self.skin(), control).filter(|_| !control.is_empty()) else { return false };
        match function {
            None => self.load(&id, text),
            Some(f) => match js_call(f, &js_args(text)) {
                Some(js) => self.script(&id, js),
                None => self.act(Action::Refused(format!("output to {control}:{f}"))),
            },
        }
        true
    }

    fn script(&self, id: &str, js: String) {
        let p = self.pane(id);
        if p.ready.get() {
            p.view.evaluate_javascript(&js, None, None, gio::Cancellable::NONE, |_| {});
        } else if p.queue.borrow().len() < MAX_QUEUE {
            p.queue.borrow_mut().push(js);
        }
    }

    fn load(&self, id: &str, html: &str) {
        let p = self.pane(id);
        p.committed.set(false);
        p.ready.set(false);
        p.painted.set(false);
        p.queue.borrow_mut().clear();
        p.loaded.set(Instant::now());
        p.view.load_html(html, Some(PAGE));
    }

    fn browse(&self, b: &Browse) {
        if b.option("display") == Some("0") {
            let Some(name) = b.option("file").and_then(base_name) else { return };
            let mut files = self.0.files.borrow_mut();
            files.texts += 1;
            let own = format!("text{}", files.texts);
            let path = files.store(&own, b.html.as_bytes()).ok();
            files.by_name.insert(name, Stored { id: u32::MAX, path });
            return;
        }
        let name = b.option("window").unwrap_or("");
        let known = browser_id(&self.skin(), name);
        if b.close {
            match known {
                // The skin's own window (the PDA), closed by its name.
                _ if !name.contains('.') && self.popup_of(name).is_some() => self.change(|s| s.winset(name, "parent=none")),
                Some(id) if self.pane_of(&id).is_some_and(|p| p.popup.is_some()) => self.change(|s| s.winset(name, "parent=none")),
                Some(id) => self.load(&id, ""),
                None => {}
            }
            return;
        }
        let own = known.as_ref().and_then(|id| floating(&self.skin(), id));
        let id = match known {
            Some(id) => id,
            None if name.is_empty() || name.contains(['.', ';', ':']) => return self.act(Action::Refused(format!("browse to {name:?}"))),
            None => {
                self.popup(name, b);
                format!("{name}.browser")
            }
        };
        self.load(&id, &b.html);
        // A window of the skin waits for winshow().
        let shown = own.is_none_or(|set| self.skin().elem(&set).is_some_and(Elem::is_visible));
        if let Some(p) = self.pane_of(&id).filter(|_| shown) {
            present(&p);
        }
    }

    /// A window with one control, `name.browser`, ref: `{skin}/control/browser`.
    fn popup(&self, name: &str, b: &Browse) {
        let on = |o: &str| b.option(o) != Some("0");
        let (w, h) = b.option("size").and_then(parse_pair).unwrap_or((400, 400));
        {
            let mut s = self.0.skin.borrow_mut();
            // The name is in the skin already if DM made a window of its own.
            s.winclone("window", name);
            let _ = s.winset(&format!("{name}.browser"), &format!("parent={name};type=BROWSER"));
            let _ = s.set(&format!("{name}.browser"), "size", &format!("{w}x{h}"));
            let _ = s.set(name, "size", &format!("{w}x{h}"));
            let _ = s.set(name, "is-visible", "true");
        }
        let window = self.window(name, name, (w, h), [on("can_resize"), on("can_close"), on("titlebar")]);
        let pane = self.make_pane(&format!("{name}.browser"), Some(window.clone()));
        window.set_child(Some(&pane.view));
        let w = window.downgrade();
        pane.view.connect_title_notify(move |v| {
            if let (Some(w), Some(t)) = (w.upgrade(), v.title().filter(|t| !t.is_empty())) {
                w.set_title(Some(&t));
            }
        });
        self.act(Action::Skin(Effect::Created(name.to_string())));
    }

    /// A window above ours, for window `name` of the skin; `can`: resize, close, title bar.
    fn window(&self, name: &str, title: &str, (w, h): (i32, i32), can: [bool; 3]) -> gtk4::Window {
        let window = gtk4::Window::builder().title(title).default_width(w.clamp(1, 4096)).default_height(h.clamp(1, 4096));
        let window = window.resizable(can[0]).deletable(can[1]).decorated(can[2]).transient_for(&self.0.parent).build();
        crate::name_window(&window);
        let (me, key) = (Rc::downgrade(&self.0), name.to_string());
        window.connect_close_request(move |_| {
            if let Some(me) = me.upgrade().map(Browsers) {
                me.closed(&key);
            }
            glib::Propagation::Stop
        });
        window
    }

    /// The player closed a pop-up: `on-close` tells the server.
    fn closed(&self, name: &str) {
        let command = self.skin().get(name, "on-close").map(str::to_string);
        if let Some(c) = command {
            self.run(&c, Some(name));
        }
        self.change(|s| s.winset(name, "parent=none"));
    }

    fn pane(&self, id: &str) -> Rc<Pane> {
        self.pane_of(id).unwrap_or_else(|| {
            let window = floating(&self.skin(), id).and_then(|set| {
                let skin = self.skin();
                let e = skin.elem(&set)?;
                let on = |a: &str| e.bool(a) != Some(false);
                Some((set, e.get("title").unwrap_or("").to_string(), e.size().unwrap_or((400, 400)), [on("can-resize"), on("can-close"), on("titlebar")]))
            });
            let window = window.map(|(set, title, size, can)| self.window(&set, &title, size, can));
            let pane = self.make_pane(id, window.clone());
            window.iter().for_each(|w| w.set_child(Some(&pane.view)));
            pane
        })
    }

    fn make_pane(&self, id: &str, popup: Option<gtk4::Window>) -> Rc<Pane> {
        let content = UserContentManager::new();
        for (js, when) in [(SHIM, UserScriptInjectionTime::Start), ("webkit.messageHandlers.byond.postMessage('ready:'); requestAnimationFrame(() => requestAnimationFrame(() => webkit.messageHandlers.byond.postMessage('painted:')))", UserScriptInjectionTime::End)] {
            let frames = if when == UserScriptInjectionTime::Start { UserContentInjectedFrames::AllFrames } else { UserContentInjectedFrames::TopFrame };
            content.add_script(&UserScript::new(js, frames, when, &[], &[]));
        }
        content.add_style_sheet(&UserStyleSheet::new(&font_css(), UserContentInjectedFrames::AllFrames, UserStyleLevel::User, &[], &[]));
        content.register_script_message_handler("byond", None);
        let settings = webkit6::Settings::new();
        settings.set_enable_webrtc(false);
        // Pages of text; the graphics card's memory is short.
        settings.set_hardware_acceleration_policy(webkit6::HardwareAccelerationPolicy::Never);
        settings.set_enable_media_stream(false);
        settings.set_enable_dns_prefetching(false);
        settings.set_enable_back_forward_navigation_gestures(false);
        settings.set_media_playback_requires_user_gesture(false);
        settings.set_enable_write_console_messages_to_stdout(std::env::var_os("SS13_BROWSER_LOG").is_some());
        let csp = format!("default-src {SCHEME}: https: byond: data: blob: 'unsafe-inline' 'unsafe-eval'");
        let view = WebView::builder().web_context(&self.0.context).network_session(&self.0.network).user_content_manager(&content);
        let view = view.settings(&settings).default_content_security_policy(csp).build();
        view.set_background_color(&gtk4::gdk::RGBA::new(0.13, 0.13, 0.13, 1.0));
        if popup.is_none() {
            view.set_visible(self.skin().elem(id).is_none_or(Elem::is_visible));
        }
        let pane = Rc::new(Pane { view: view.clone(), popup, committed: Cell::new(false), ready: Cell::new(false), painted: Cell::new(false), queue: RefCell::default(), loaded: Cell::new(Instant::now()), held: RefCell::default() });
        watch_buttons(&pane);
        self.0.panes.borrow_mut().insert(id.to_string(), pane.clone());

        let (me, name) = (Rc::downgrade(&self.0), id.to_string());
        content.connect_script_message_received(Some("byond"), move |_, v| {
            let Some(me) = me.upgrade().map(Browsers).filter(|_| v.is_string()) else { return };
            match v.to_string().as_str() {
                "ready:" => me.ready(&name),
                "painted:" => {
                    if let Some(p) = me.pane_of(&name) {
                        if std::env::var_os("SS13_TIMES").is_some() {
                            eprintln!("page {name}: painted after {} ms", p.loaded.get().elapsed().as_millis());
                        }
                        p.painted.set(true);
                        p.popup.iter().for_each(reveal);
                    }
                }
                m if m.starts_with("error:") => me.act(Action::Refused(format!("{name}: {m:.300}"))),
                url => me.link(Some(&name), url),
            }
        });
        let p = Rc::downgrade(&pane);
        view.connect_load_changed(move |_, e| {
            if let (LoadEvent::Committed, Some(p)) = (e, p.upgrade()) {
                p.committed.set(true);
            }
        });
        view.connect_permission_request(|_, r| {
            r.deny();
            true
        });
        let (me, name) = (Rc::downgrade(&self.0), id.to_string());
        view.connect_decide_policy(move |_, decision, _| {
            let nav = decision.downcast_ref::<NavigationPolicyDecision>().and_then(|d| d.navigation_action());
            let Some(uri) = nav.and_then(|mut a| a.request()).and_then(|r| r.uri()) else { return false };
            // about: is an empty frame; data: and blob: only as a frame of a page.
            if (uri.starts_with("byondrsc:") && own_link(&uri).is_none()) || uri.starts_with("about:") || uri.starts_with("data:") || uri.starts_with("blob:") {
                return false;
            }
            decision.ignore();
            if let Some(me) = me.upgrade() {
                Browsers(me).link(Some(&name), &uri);
            }
            true
        });
        pane
    }

    /// The page is there: make the calls that waited for it.
    fn ready(&self, id: &str) {
        let Some(p) = self.pane_of(id).filter(|p| p.committed.get()) else { return };
        p.ready.set(true);
        let queue = std::mem::take(&mut *p.queue.borrow_mut());
        queue.into_iter().for_each(|js| self.script(id, js));
    }

    /// A link followed in the page of control `from`, or by `link()`.
    fn link(&self, from: Option<&str>, url: &str) {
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
                let moved = !take_param(&params, "pos").0.is_empty();
                self.change(|s| s.winset(&id.replace(',', ";"), &params));
                if let Some(from) = from.filter(|f| moved && self.pane_of(f).is_some_and(|p| drag(&p))) {
                    // The desktop has the mouse now; the page would wait for the button for ever.
                    self.script(from, "document.dispatchEvent(new MouseEvent('mouseup', {bubbles: true}))".into());
                }
            }
            Some((w, q)) if w == "winget" => {
                self.measure();
                let get = |n| take_param(q, n).0;
                let object = js_winget(&self.skin(), &get("id"), &get("property"));
                let control = browser_id(&self.skin(), &get("control")).filter(|_| !get("control").is_empty()).or(from.map(str::to_string));
                match (control, js_call(&get("callback"), &[object])) {
                    (Some(c), Some(js)) => self.script(&c, js),
                    _ => self.act(Action::Refused(url.into())),
                }
            }
            _ if ["http://", "https://", "byond://"].iter().any(|p| lower.starts_with(p)) => self.act(Action::OpenUrl(url.into())),
            _ => self.act(Action::Refused(url.into())),
        }
    }

    /// A page asks for a file of ours.
    fn serve(&self, r: &URISchemeRequest) {
        if let Some(url) = r.uri().filter(|u| own_link(u).is_some()) {
            let from = self.0.panes.borrow().iter().find(|p| Some(&p.1.view) == r.web_view().as_ref()).map(|p| p.0.clone());
            self.link(from.as_deref(), &url);
            return r.finish(&gio::MemoryInputStream::new(), 0, Some("text/plain"));
        }
        let name = r.path().and_then(|p| base_name(&url_decode(&p.replace('+', "%2b"))));
        let mut files = self.0.files.borrow_mut();
        let Some(name) = name.filter(|_| files.waiting.len() < MAX_QUEUE) else { return files.answer("", r) };
        if let Some(id) = icon_ref(&name) {
            files.by_name.entry(name.clone()).or_insert(Stored { id, path: None });
        }
        let id = match files.by_name.get(&name) {
            Some(f) if f.path.is_some() => return files.answer(&name, r),
            f => f.map(|f| f.id),
        };
        files.waiting.push((name.clone(), r.clone()));
        let fetch = id.filter(|i| files.asked.insert(*i));
        drop(files);
        if let Some(id) = fetch {
            self.act(Action::Fetch(id));
        } else if id.is_none() {
            let me = Rc::downgrade(&self.0);
            glib::timeout_add_local_once(ANNOUNCED_WITHIN, move || {
                if let Some(me) = me.upgrade() {
                    let mut files = me.files.borrow_mut();
                    if !files.by_name.contains_key(&name) {
                        files.settle(|_, n| n == name);
                    }
                }
            });
        }
    }
}

/// `ss13-client --join PORT`: the lobby alone. The skin's `pregameBrowser`, the
/// buttons of its `joinmenu` window, pop-ups, and the chat text. A stand-in to
/// join a round with, until the window code lays out the whole skin.
pub fn main(args: &[String]) -> bool {
    if let [a, file, width @ ..] = args {
        if a == "--chat" {
            let (file, width) = (file.clone(), width.first().and_then(|w| w.parse().ok()).unwrap_or(400));
            super::run_window(move |l| chat_of(l, &file, width));
            return true;
        }
    }
    let port = match args {
        [a, port, ..] if a == "--join" => port.parse::<u16>().ok(),
        _ => return false,
    };
    let Some(port) = port else {
        eprintln!("usage: ss13-client --join PORT");
        return true;
    };
    match GameSession::connect(SocketAddr::from(([127, 0, 0, 1], port)), b"").and_then(|mut gs| gs.ready().map(|_| gs)) {
        Ok(gs) => super::run_window(move |l| lobby(l, gs)),
        Err(e) => eprintln!("join: {e:?}"),
    }
    true
}

/// Show the chat of a recording (SS13_RECORD) as the game's window has it: `--chat FILE [width]`.
pub fn chat_of(main_loop: &glib::MainLoop, file: &str, width: i32) {
    let window = gtk4::Window::builder().title("SS13 chat").default_width(width).default_height(700).build();
    super::quit_on_close(&window, main_loop);
    let place = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    window.set_child(Some(&place));
    window.present();
    let todo: Rc<RefCell<Vec<Action>>> = Rc::default();
    let queue = todo.clone();
    let b = Browsers::new(&window, move |a| queue.borrow_mut().push(a));
    let text = std::fs::read_to_string(file).expect("recording");
    let mut frames = text.lines().filter_map(|l| {
        let (t, h) = l.split_once(' ')?;
        let p: Vec<u8> = (0..h.len() / 2).filter_map(|i| u8::from_str_radix(h.get(2 * i..2 * i + 2)?, 16).ok()).collect();
        byond_protocol::ui::Frame::parse(u16::from_str_radix(t, 16).ok()?, &p)
    }).collect::<Vec<_>>().into_iter();
    glib::timeout_add_local(std::time::Duration::from_millis(20), move || {
        for f in frames.by_ref().take(12) {
            b.frame(&f);
        }
        for a in std::mem::take(&mut *todo.borrow_mut()) {
            if a == Action::Skin(Effect::Reset) {
                if let Some(v) = b.view("browseroutput").filter(|v| v.parent().is_none()) {
                    v.set_vexpand(true);
                    v.set_hexpand(true);
                    place.append(&v);
                }
            }
        }
        glib::ControlFlow::Continue
    });
}

fn lobby(main_loop: &glib::MainLoop, mut gs: GameSession) {
    let window = gtk4::Window::builder().title("SS13 lobby").default_width(960).default_height(720).build();
    super::quit_on_close(&window, main_loop);
    let (page, menu, log) = (gtk4::Box::new(gtk4::Orientation::Vertical, 0), gtk4::Fixed::new(), gtk4::TextView::new());
    let (top, all) = (gtk4::Box::new(gtk4::Orientation::Horizontal, 0), gtk4::Box::new(gtk4::Orientation::Vertical, 0));
    log.set_editable(false);
    log.set_wrap_mode(gtk4::WrapMode::WordChar);
    let scroll = gtk4::ScrolledWindow::builder().child(&log).height_request(140).width_request(320).build();
    let chat = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    chat.append(&scroll);
    page.set_hexpand(true);
    top.set_vexpand(true);
    top.append(&page);
    top.append(&menu);
    all.append(&top);
    all.append(&chat);
    window.set_child(Some(&all));
    window.present();

    let todo: Rc<RefCell<Vec<Action>>> = Rc::default();
    let queue = todo.clone();
    let b = Browsers::new(&window, move |a| queue.borrow_mut().push(a));
    let at_end = b.clone();
    window.connect_close_request(move |_| {
        at_end.close();
        glib::Propagation::Proceed
    });
    let mut events = gs.post_ready_handshake(300);
    glib::timeout_add_local(std::time::Duration::from_millis(30), move || {
        for ev in std::mem::take(&mut events) {
            match ev {
                Event::Output(s) => super::log_line(&log, &s),
                Event::File { id, data } => b.file(id, data.as_deref()),
                Event::Ui(f) if !b.frame(&f) => super::log_line(&log, &format!("[client] not handled: {f:?}")),
                _ => {}
            }
        }
        let (mut menu_changed, actions) = (false, std::mem::take(&mut *todo.borrow_mut()));
        for a in actions {
            let sent = match &a {
                Action::Send(t, p) => gs.send_raw(*t, p).map_err(|e| e.to_string()),
                Action::Verb(v) => gs.run_command(v).map_err(|e| e.to_string()),
                Action::Fetch(id) => {
                    gs.request_files([*id]);
                    Ok(())
                }
                Action::Skin(e) => {
                    menu_changed |= matches!(e, Effect::Reset) || matches!(e, Effect::Set { id, .. } if id.starts_with("joinmenu."));
                    let panes = [("pregameBrowser", &page), ("browseroutput", &chat)];
                    for (name, place) in panes.iter().filter(|_| *e == Effect::Reset) {
                        if let Some(v) = b.view(name) {
                            v.set_vexpand(true);
                            v.set_hexpand(true);
                            place.append(&v);
                        }
                    }
                    Ok(())
                }
                other => Err(format!("{other:?}")),
            };
            if let Err(e) = sent {
                super::log_line(&log, &format!("[client] {a:?}: {e}"));
            }
        }
        if menu_changed {
            buttons(&menu, &b);
        }
        events = gs.drain(10);
        glib::ControlFlow::Continue
    });
}

/// The pictures have no name on the wire; their file names say enough.
pub fn button_label(e: &Elem) -> String {
    let picture = e.get("image").and_then(base_name).unwrap_or_default();
    if !e.text().is_empty() {
        return e.text().to_string();
    }
    let words = picture.split('.').next().unwrap_or("").replace('-', " ");
    let words = words.trim_end_matches(" button");
    words[..1.min(words.len())].to_uppercase() + words.get(1..).unwrap_or("")
}

/// The buttons of `joinmenu` as the skin has them now.
fn buttons(menu: &gtk4::Fixed, b: &Browsers) {
    while let Some(c) = menu.first_child() {
        menu.remove(&c);
    }
    let skin = b.skin();
    let Some(set) = skin.set_named("joinmenu").filter(|_| skin.elem("joinmenu").is_some_and(Elem::is_visible)) else { return };
    for e in set.elems.iter().filter(|e| e.kind() == Some("BUTTON") && e.is_visible()) {
        let button = gtk4::Button::with_label(&button_label(e));
        let ((x, y), (w, h)) = (e.pos().unwrap_or_default(), e.size().unwrap_or((200, 40)));
        button.set_size_request(w, h);
        button.set_sensitive(!e.is_disabled());
        let (b, command, id) = (b.clone(), e.command().to_string(), format!("joinmenu.{}", e.id));
        button.connect_clicked(move |_| b.run(&command, Some(&id)));
        menu.put(&button, x.into(), y.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_of_icons() {
        assert_eq!(icon_ref("[0xc001a2b]"), Some(0x1a2b));
        for bad in ["[0x3000001]", "[0xc]", "0xc001a2b", "x.png", "[0xczz]"] {
            assert_eq!(icon_ref(bad), None, "{bad}");
        }
        // The orders of BYOND: south, north, east, west, then the diagonals.
        assert_eq!([2, 1, 4, 8, 6, 10, 5, 9].map(|d| crate::dmi_dir(d, 8)), [0, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!([2, 1, 4, 8, 6, 10, 5, 9, 0].map(|d| crate::dmi_dir(d, 4)), [0, 1, 2, 3, 2, 3, 2, 3, 0]);
        assert_eq!([2, 1, 4, 8].map(|d| crate::dmi_dir(d, 1)), [0; 4]);
    }

    #[test]
    fn names_of_files() {
        assert_eq!(base_name("browserassets/src/images/Ghostdrone.png").as_deref(), Some("ghostdrone.png"));
        assert_eq!(base_name("icons\\\\ui\\\\cancel.png").as_deref(), Some("cancel.png"));
        for bad in ["", "..", "a/..", "a/", ".bashrc", "x\0y", "a\nb", &"x".repeat(300)] {
            assert_eq!(base_name(bad), None, "{bad:?}");
        }
        assert_eq!(base_name("../../etc/passwd").as_deref(), Some("passwd")); // a key, never a path
    }

    #[test]
    fn files_are_private_and_go() {
        use std::os::unix::fs::PermissionsExt;
        let mut f = Files::default();
        let path = f.store("7", b"abc").unwrap();
        let dir = path.parent().unwrap().to_path_buf();
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        f.store("7", b"d").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"d");
        drop(f);
        assert!(!dir.exists());
    }

    #[test]
    fn calls_into_a_page() {
        // The set_area call of a real Goonstation, shortened.
        assert_eq!(js_call("set_area", &js_args("timer&%3cb+c%3d%27x%27%3e")).unwrap(), r#"set_area("timer","<b c='x'>");"#);
        assert_eq!(js_call("f", &js_args("")).unwrap(), "f();");
        assert_eq!(js_call("Byond.__callbacks__[3]", &[]).unwrap(), "Byond.__callbacks__[3]();");
        for bad in ["", "a;b", "a(b", "a b", "a=b", "f\"g"] {
            assert_eq!(js_call(bad, &[]), None, "{bad:?}");
        }
        assert_eq!(js_str("a\"\\\n\u{2028}é"), "\"a\\\"\\\\\\u000a\\u2028é\"");
    }

    #[test]
    fn winget_for_a_page() {
        let dmf = "window \"w\"\n\telem \"w\"\n\t\ttype = MAIN\n\t\tsize = 60x20\n\t\tbackground-color = #0f0\n\t\ttitle = \"a\\\"b\"\n";
        let s = Skin::new(Dmf::parse(dmf).unwrap());
        assert_eq!(js_winget(&s, "w", "size,is-visible"), r#"{"size":{"x":60,"y":20},"is-visible":true}"#);
        assert_eq!(js_winget(&s, "w", "title,nope"), r#"{"title":"a\"b","nope":null}"#);
        assert_eq!(js_winget(&s, "w,x", "background-color"), r##"{"w.background-color":{"value":"#0f0","isDefault":false,"red":0,"green":255,"blue":0,"alpha":255,"css":"#00ff00"}}"##);
        assert_eq!(own_link("byondrsc://127.0.0.1/?a=b").as_deref(), Some("byond://?a=b"));
        assert_eq!(own_link("byondrsc://127.0.0.1/x.js?a=b"), None);
        assert_eq!(take_param("a=1&ID=x%2cy&b=2", "id"), ("x,y".into(), "a=1&b=2".into()));
    }
}
