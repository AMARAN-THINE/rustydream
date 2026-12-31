//! High-level game-session driver — the connection flow the SS13 client uses.
//!
//! Speaks the NATIVE 516 client flow (compact 22B hello + 47B binary login,
//! see [`crate::login::build_native_login`]), which unlocks the per-file rsc
//! delivery mode. Typical sequence:
//!
//! ```text
//! GameSession::connect(addr, ckey)   // hello + login + burst1 (rsc key captured)
//! gs.fetch_rsc_bundle()              // 0x3c(5B) -> announce -> ack -> data -> plaintext
//! gs.ready()                         // 0xb7 -> world init burst
//! gs.drain(quiet_ms)                // parsed Events (world info, datums, atoms)
//! ```
//!
//! Everything the GTK layer needs arrives as [`Event`]s from [`drain`](GameSession::drain);
//! raw frames are available via [`GameSession::sess`] for types the driver
//! doesn't model yet.

use crate::identity::Identity;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use crate::handshake::{self, ByondSession, ConnectError};
use crate::login;
use crate::command::{self, CommandError, Ref, VerbDef};
use crate::datum::{self, DatumFrame};
use crate::postlogin::{self, c2s, s2c, WorldInfo};
use crate::rsc::{self, RscAnnounce, RscData};

/// A parsed post-login server message, for UI consumption.
#[derive(Debug, Clone)]
pub enum Event {
    /// 0x27 chat/output message (trailing `\n` included).
    Output(String),
    /// 0x72 world info (also stored on the session as `world`).
    WorldInfo(WorldInfo),
    /// 0x26 datum frame, fully decoded (see [`crate::datum`]).
    Datum(DatumFrame),
    /// What is in view changed (0x07, 0x08): all of it, once per complete update.
    View(crate::view::View),
    /// A resource file asked for with [`GameSession::request_files`]; no data if there is no such file.
    File { id: u32, data: Option<Vec<u8>> },
    /// 0x37 fps announcement.
    Fps(u32),
    /// Skin, winset, browse, prompts and the like. Reply with [`crate::ui`]'s
    /// builders through [`GameSession::send_raw`].
    Ui(crate::ui::Frame),
    /// An image (`client.images`) came, changed or went, or `animate()` began or stopped.
    Effect(crate::effects::Effect),
    /// Play, change or stop a sound, or tell the server what plays.
    Sound(crate::sound::SoundEvent),
    /// The status panel changed, see [`crate::statpanel::Panel::apply`].
    Stat(crate::statpanel::Frame),
    /// The floor changed (0x3e, 0x61, 0x14 or 0xf1): the whole current window.
    Tiles(crate::grid::TileGrid),
    /// 0x11 definition of one verb (also stored in [`GameSession::verbs`]).
    Verb(VerbDef),
    /// 0x1e: a new world has started in place of the old one, and expects us to log in again.
    Reboot,
    /// The connection has ended. Comes once.
    Closed,
    /// Anything the driver doesn't model yet (kept for forward progress).
    Unknown { type_: u16, payload: Vec<u8> },
}

/// Errors from driver-level operations (beyond raw io/handshake).
#[derive(Debug)]
pub enum DriverError {
    Connect(ConnectError),
    /// Stream died before the expected frame arrived.
    Expected(String),
    Io(std::io::Error),
    Rsc(crate::rsc::RscError),
}

impl From<ConnectError> for DriverError {
    fn from(e: ConnectError) -> Self { DriverError::Connect(e) }
}
impl From<std::io::Error> for DriverError {
    fn from(e: std::io::Error) -> Self { DriverError::Io(e) }
}
impl From<crate::rsc::RscError> for DriverError {
    fn from(e: crate::rsc::RscError) -> Self { DriverError::Rsc(e) }
}
impl std::fmt::Display for DriverError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DriverError::Connect(e) => write!(f, "connect: {e}"),
            DriverError::Expected(s) => write!(f, "expected {s}"),
            DriverError::Io(e) => write!(f, "io: {e}"),
            DriverError::Rsc(e) => write!(f, "rsc: {e}"),
        }
    }
}
impl std::error::Error for DriverError {}

fn mouse_flags(m: &handshake::Received) -> Option<u32> {
    let b = m.payload.get(12..16).filter(|_| m.type_ == 0x3b)?;
    Some(u32::from_le_bytes(b.try_into().unwrap()))
}

/// The file ids in a 0x0e frame.
fn named(payload: &[u8]) -> impl Iterator<Item = u32> + '_ {
    payload.chunks_exact(5).map(|e| u32::from_le_bytes(e[..4].try_into().unwrap()))
}

/// c2s: which value a word stands for as a verb's argument, see [`command::list_lookup`].
const LIST_LOOKUP: u16 = 0x39;

pub struct GameSession {
    pub sess: ByondSession,
    /// World info from 0x72, once seen.
    pub world: Option<WorldInfo>,
    /// .rsc content key from the burst1 0x0e frame, if seen.
    pub rsc_key: Option<u32>,
    /// The floor around the player.
    pub grid: crate::grid::TileGrid,
    /// Every object and mob in view, and the frames that did not fit.
    pub view: crate::view::View,
    pub view_errors: Vec<(u16, crate::view::ViewError, Vec<u8>)>,
    /// Commands that came to nothing after the server was asked what a word means: lines for the player.
    pub refusals: Vec<String>,
    /// Verb definitions by number (0x11).
    pub verbs: std::collections::HashMap<u32, VerbDef>,
    /// Verb numbers on our client (its 0x26 datum) and on each mob datum.
    /// Verbs by the datum that offers them; the client's own datum is named by 0x38.
    pub client_datum: Option<u32>,
    datum_verbs: std::collections::HashMap<u32, Vec<u32>>,
    /// Our mob's own ref (0x71) and its datum ref (0x09).
    pub my_mob: Option<u32>,
    my_datum: Option<u32>,
    /// The file being fetched, and those to fetch after it.
    file: Option<u32>,
    file_plain: bool,
    file_parts: Vec<u8>,
    /// Write every frame here, for the replay examples.
    pub record: Option<std::fs::File>,
    /// The second last written to it.
    noted: u64,
    files: std::collections::VecDeque<u32>,
    /// What 0x0e named: the id of every file, by number.
    ids: Vec<u32>,
    /// Files from earlier, and those of them somebody asked for since the last poll.
    pub store: Option<crate::store::Store>,
    kept: Vec<Event>,
    ended: bool,
    /// The flags of the last 0x3b frame: what the game wants to hear of the mouse.
    mouse_flags: u32,
    /// Files that came from the store, and from the server.
    pub fetched: (usize, usize),
    /// Commands that wait for the server to say what a word means, in the order asked: the verb, on what, the arguments
    /// so far and the rest of the line.
    asked: std::collections::VecDeque<(VerbDef, command::Ref, Vec<command::Arg>, String)>,
}

/// Whether an s2c 0x00 payload answers the resource file in flight, or is a
/// session-level frame that must reach the window instead.
///
/// 0x00 is overloaded (PROTOCOL.md "Session end: s2c 0x00"). The only file
/// answer we have is the "no such file" reject `0200` — a request for a file
/// the server does not have (the native per-file query in rsc.rs gets the
/// same shape). Everything else is session-level: the captured kick `0100`
/// (re/kickworld, re/kickmidworld), the keepalive ack `0000` (official-client
/// parity check), a version wall, a closing server. Consuming one of those as
/// a file answer would hide a kick from the window — the bug captured on
/// 2027-01-01 (re/kickmidworld: `file 0x0: NO DATA` answered the kick `0100`
/// while a request was pending, and no session-end event ever surfaced).
pub fn zero_frame_is_file_answer(payload: &[u8]) -> bool {
    payload == [0x02, 0x00]
}

impl GameSession {
    /// Connect with the native flow and log in. `ckey` may be empty (guest).
    /// Consumes burst1, capturing the rsc content key from 0x0e if present.
    /// Everyone who comes this way is the same guest; see [`GameSession::connect_as`].
    pub fn connect(addr: SocketAddr, ckey: &[u8]) -> Result<GameSession, DriverError> {
        GameSession::connect_as(addr, ckey, &Identity::from_seed(0))
    }

    pub fn connect_as(addr: SocketAddr, ckey: &[u8], who: &Identity) -> Result<GameSession, DriverError> {
        let mut sess = ByondSession::connect_native(addr, handshake::nonce(), 0)?;
        sess.send(c2s::LOGIN, &login::build_native_login(ckey, who))?;
        GameSession::begin(sess)
    }

    /// As the player who signed in.
    pub fn connect_account(addr: SocketAddr, account: &crate::hub::Voucher, who: &Identity) -> Result<GameSession, DriverError> {
        let mut sess = ByondSession::connect_native(addr, handshake::nonce(), 0)?;
        sess.login_account(account.clone(), who)?;
        GameSession::begin(sess)
    }

    fn begin(mut sess: ByondSession) -> Result<GameSession, DriverError> {
        let frames = GameSession::drain_frames(&mut sess, 800, 64);
        let mut rsc_key = None;
        let mut ids = vec![];
        for m in &frames {
            if m.type_ == s2c::PRE_CODE_WORLD {
                ids.extend(named(&m.payload));
                if let Some(b) = m.payload.get(..4) {
                    rsc_key = Some(u32::from_le_bytes(b.try_into().unwrap()));
                }
            }
        }
        Ok(GameSession {
            sess,
            world: None,
            rsc_key,
            grid: Default::default(),
            view: Default::default(),
            view_errors: Vec::new(),
            refusals: Vec::new(),
            verbs: Default::default(),
            client_datum: None,
            datum_verbs: Default::default(),
            my_mob: None,
            my_datum: None,
            file: None,
            file_plain: false,
            file_parts: Vec::new(),
            record: None,
            noted: 0,
            files: Default::default(),
            ids,
            store: None,
            kept: vec![],
            ended: false,
            fetched: (0, 0),
            asked: Default::default(),
            mouse_flags: frames.iter().rev().find_map(mouse_flags).unwrap_or(0),
        })
    }

    /// Bundle-mode rsc fetch: returns the whole .rsc container (plaintext
    /// bytes; entries inside are obfuscated under the on-disk content key —
    /// see [`crate::rsc`]). Requires a burst1 0x0e key or any announced key.
    pub fn fetch_rsc_bundle(&mut self, quiet_ms: u64) -> Result<Vec<u8>, DriverError> {
        self.sess.send(c2s::RSC_FETCH, &[0, 0, 0, 0, 0])?;
        let frames = GameSession::drain_frames(&mut self.sess, quiet_ms, 64);
        let ann_payload = frames.iter()
            .find(|m| m.type_ == s2c::RSC_ANNOUNCE)
            .map(|m| m.payload.clone())
            .ok_or_else(|| DriverError::Expected("0x9f announcement".into()))?;
        let ann = RscAnnounce::parse(&ann_payload).ok_or_else(|| DriverError::Expected("announce parse".into()))?;
        self.sess.send(c2s::RSC_ACK, &rsc::rsc_ack(ann.key))?;
        let frames = GameSession::drain_frames(&mut self.sess, quiet_ms, 64);
        let data_payload = frames.iter()
            .rev()
            .find(|m| m.type_ == s2c::RSC_ANNOUNCE)
            .map(|m| m.payload.clone())
            .ok_or_else(|| DriverError::Expected("0x9f data".into()))?;
        let data = RscData::parse(&data_payload).ok_or_else(|| DriverError::Expected("data parse".into()))?;
        Ok(data.resource_file()?)
    }

    /// Ask for resource files by number, the one in [`DatumFrame::icon_file`]. They arrive as
    /// [`Event::File`], one by one: the server refuses a second request before the first is done.
    pub fn request_files(&mut self, ids: impl IntoIterator<Item = u32>) {
        for id in ids {
            if !self.keep(id) {
                self.files.push_back(id);
            }
        }
        self.next_file();
    }

    /// The same, before all others: somebody waits for it. Never several at once: the server
    /// mixes them up (516.1694: 7 of 30 came).
    pub fn request_file_first(&mut self, id: u32) {
        self.files.retain(|&f| f != id);
        if self.keep(id) {
            return;
        }
        self.files.push_front(id);
        self.next_file();
    }

    /// What has come, without waiting.
    pub fn poll(&mut self) -> Vec<Event> {
        let ended = !self.ended && (self.sess.pump().is_err() || self.sess.closed);
        let mut out = std::mem::take(&mut self.kept);
        while let Ok(Some(m)) = self.sess.recv_frame() {
            out.push(self.classify(m));
        }
        if ended {
            self.ended = true;
            out.push(Event::Closed);
        }
        out
    }

    /// Whether we have that file from earlier; it then comes with the next poll.
    fn keep(&mut self, n: u32) -> bool {
        let Some(data) = self.ids.get(n as usize).and_then(|id| self.store.as_ref()?.get(*id)) else { return false };
        self.fetched.0 += 1;
        self.kept.push(Event::File { id: n, data: Some(data) });
        true
    }

    fn next_file(&mut self) {
        if self.file.is_none() {
            self.file = self.files.pop_front();
            if let Some(id) = self.file {
                // A dead connection shows up in the next read or command.
                let _ = self.sess.send(c2s::RSC_FETCH, &id.to_le_bytes());
            }
        }
    }

    /// 0x9f: a file is announced (we accept it), or here it is. 0x00: there is no such file —
    /// but only `0200` is (see [`zero_frame_is_file_answer`]): a session frame that arrives
    /// while a request is pending must reach the window, not be eaten as a file answer.
    fn file_frame(&mut self, m: &handshake::Received) -> Option<Event> {
        let id = self.file?;
        let data = if m.type_ == 0 {
            // 0x00 is overloaded (PROTOCOL.md "Session end: s2c 0x00"). Only the
            // "no such file" reject `0200` answers the file in flight; anything
            // else — the captured kick `0100`, a keepalive ack `0000`, a version
            // wall, a closing server — is session-level. Captured 2027-01-01
            // (re/kickmidworld, tool `--example kickmidfile`, DD 516.1694 :52361):
            // with a request pending, DD sent `0000 0100` and the driver consumed
            // it as "no such file" (`file 0x0: NO DATA`, no session-end event) —
            // the window never saw the kick and would auto-rejoin the server
            // that had just kicked it. Return None so classify surfaces it as
            // Event::Unknown: play.rs's session-end handling (kick banner, no
            // auto-rejoin for reason 1) is then the same path a kick with no
            // file in flight takes — the one proved by re/kickworld. The pending
            // ask is left alone: the session is closing; were it not, the file's
            // own answer would still complete it.
            if !zero_frame_is_file_answer(&m.payload) {
                return None;
            }
            None
        } else if m.payload.get(8) == Some(&0) {
            self.file_parts.clear();
            self.file_plain = crate::ui::file_is_plain(&m.payload) == Some(true);
            let _ = self.sess.send(c2s::RSC_ACK, &rsc::rsc_ack(RscAnnounce::parse(&m.payload)?.key));
            return None;
        } else {
            // Big files come in pieces of just under 512 KB: [16..20] is the offset.
            let d = RscData::parse(&m.payload)?;
            let at = |i: usize| u32::from_le_bytes(m.payload[i..i + 4].try_into().unwrap());
            if at(16) as usize != self.file_parts.len() {
                return None;
            }
            self.file_parts.extend_from_slice(d.payload);
            if at(8).saturating_add(1) < at(12) {
                return None;
            }
            let all = std::mem::take(&mut self.file_parts);
            let d = RscData { key: d.key, payload: &all };
            // "Plain" may still mean gzip, which resource_file() unpacks.
            let f = if self.file_plain && !d.payload.starts_with(&[0x1f, 0x8b]) { d.payload.to_vec() } else { d.resource_file().ok()? };
            Some(rsc::unwrap_entry(&f).map_or(f, |(_, data)| data))
        };
        self.file = None;
        self.fetched.1 += 1;
        if let (Some(s), Some(d), Some(&key)) = (&self.store, &data, self.ids.get(id as usize)) {
            s.put(key, d);
        }
        self.next_file();
        Some(Event::File { id, data })
    }

    /// Replicate the official 516 client's post-ready handshake, captured
    /// from dreamseeker under wine (see PROTOCOL.md "Official-client parity
    /// check"): 0x0b `[00000000]`, 0x0d `[7f 00]`, 0x19 `[]`,
    /// 0x0b `[01000000 02000000]`. DD answers 0x09 / 0x18 / 0x09 frames.
    ///
    /// **This handshake (minus any RSC fetch) is REQUIRED before movement
    /// input works**: with a 0x3c RSC fetch outstanding, or with any 0x0b
    /// payload other than the captured ones, DD silently ignores 0x02
    /// movement frames (verified 2026-12-25: `exact` variant moves the mob,
    /// `exactrsc`/`exact12` do not). Returns the events of the first `quiet_ms`.
    pub fn post_ready_handshake(&mut self, quiet_ms: u64) -> Vec<Event> {
        let _ = self.sess.send(c2s::INFO_REQ, &postlogin::info_request(0));
        let _ = self.sess.send(c2s::PING, &postlogin::ping());
        let _ = self.sess.send(c2s::FINAL, &postlogin::ready());
        let _ = self.sess.send(
            c2s::INFO_REQ,
            &postlogin::info_request_list(&[1, 2]),
        );
        let frames = GameSession::drain_frames(&mut self.sess, quiet_ms, 64);
        let events: Vec<Event> = frames
            .into_iter()
            .map(|m| self.classify(m))
            .collect();
        events
    }

    /// Send 0xb7 (ready) to start the world-init burst.
    pub fn ready(&mut self) -> Result<(), DriverError> {
        self.sess.send(c2s::READY, &postlogin::ready())?;
        Ok(())
    }

    /// Send a movement intent: c2s 0x02 with `dir` in field B (see
    /// [`postlogin::move_input`]). The server routes it to `mob/Move`.
    /// Requires the post-ready handshake to have completed (DD silently
    /// drops movement otherwise).
    pub fn send_move(&mut self, d: u16) -> Result<(), DriverError> {
        self.sess.send(c2s::INPUT, &postlogin::move_input(d)).map_err(DriverError::from)
    }

    fn note_verbs(&mut self, d: &DatumFrame) {
        if !d.verbs.is_empty() {
            self.datum_verbs.insert(d.reference, d.verbs.clone());
        }
    }

    /// Verbs we can run now, each with the source to send: the client's
    /// first, then our own mob's.
    pub fn my_verbs(&self) -> Vec<(Ref, &VerbDef)> {
        let of = |d: Option<u32>| d.and_then(|d| self.datum_verbs.get(&d));
        let (client, mob) = (of(self.client_datum), of(self.my_datum));
        let on = |ids: &[u32], src: Ref| ids.iter().filter_map(|i| self.verbs.get(i)).map(|v| (src, v)).collect::<Vec<_>>();
        let mut out = client.map_or(vec![], |ids| on(ids, Ref::Client));
        if let (Some(ids), Some(m)) = (mob, self.my_mob) {
            out.extend(on(ids, Ref::Mob(m)));
        }
        out
    }

    /// How many files are still to come from the server.
    pub fn files_waiting(&self) -> usize {
        self.files.len() + self.file.is_some() as usize
    }

    /// `client.show_popup_menus`: whether a right click is ours, for a menu, or the game's.
    /// (The bit: fugue, net/input.h; seen to follow the variable, 2026-12-31.)
    pub fn popup_menus(&self) -> bool {
        self.mouse_flags & 0x1000_0000 == 0
    }

    /// The verbs the right-click menu has for an atom with this datum, in BYOND's order. The flag
    /// tells our own verbs, which take it as their argument, from its own.
    pub fn menu_verbs(&self, datum: u32, spot: &command::Spot) -> Vec<(Option<Ref>, VerbDef)> {
        let own = self.datum_verbs.get(&datum).into_iter().flatten().filter_map(|i| self.verbs.get(i)).filter(|v| v.offered_by(spot)).map(|v| (None, v));
        let ours = self.my_verbs().into_iter().filter(|(_, v)| v.takes(spot)).map(|(r, v)| (Some(r), v));
        let mut out: Vec<(Option<Ref>, VerbDef)> = own.chain(ours).map(|(r, v)| (r, v.clone())).collect();
        let group = |v: &VerbDef| if v.category.is_empty() && v.flags & 0xa0 != 0x20 { "Commands".to_string() } else { v.category.clone() };
        out.sort_by_cached_key(|(_, v)| (group(v), v.name.clone()));
        out.dedup_by_key(|(_, v)| v.id);
        out
    }

    /// Run a command line as BYOND's input bar does, e.g. `say "hello`.
    pub fn run_command(&mut self, line: &str) -> Result<(), CommandError> {
        let (name, rest) = command::split_line(line);
        let hit = self.my_verbs().into_iter().find(|(_, v)| v.matches(name)).map(|(r, v)| (r, v.clone()));
        let (src, v) = hit.ok_or_else(|| CommandError::NoSuchVerb(name.to_string()))?;
        self.go_on(v, src, vec![], rest)
    }

    /// Send the command, or first ask what its next word means.
    fn go_on(&mut self, v: VerbDef, src: command::Ref, args: Vec<command::Arg>, rest: &str) -> Result<(), CommandError> {
        let sent = match v.parse_from(args, rest)? {
            command::Parsed::All(args) => self.send_command(&command::verb(v.id, src, &args)),
            command::Parsed::Ask { args, word, rest } => {
                let ask = command::list_lookup(&v.args[args.len()], src, &args, &word);
                self.asked.push_back((v, src, args, rest));
                self.send_raw(LIST_LOOKUP, &ask).map_err(DriverError::from)
            }
        };
        sent.map_err(|e| CommandError::Send(e.to_string()))
    }

    /// The server's answer to that: `[kind u8][number u32]`, nothing (kind 0) if the word is not in the list.
    fn answered(&mut self, p: &[u8]) {
        let (Some((v, src, mut args, rest)), Some(&[kind, a, b, c, d])) = (self.asked.pop_front(), p.first_chunk()) else { return };
        if kind == 0 {
            self.refusals.push(format!("{}: nothing has that name", v.name));
            return;
        }
        args.push(command::Arg::Ref(command::Ref::Named(kind, u32::from_le_bytes([a, b, c, d]))));
        let name = v.name.clone();
        if let Err(e) = self.go_on(v, src, args, &rest) {
            self.refusals.push(format!("{name}: {e}"));
        }
    }

    /// Send a c2s 0x02 command frame built by [`crate::command`].
    pub fn send_command(&mut self, plain: &[u8]) -> Result<(), DriverError> {
        self.note("# sent 02", plain);
        self.sess.send(c2s::INPUT, plain).map_err(DriverError::from)
    }

    /// Click (kind 3) on `src` — an obj/mob slot from the view, or a
    /// [`command::Ref::Turf`] packed position. `control` and `params` are
    /// passed through to DM's `Click(location, control, params)` unchanged;
    /// `location` is the turf under the mouse. Layout proved live 2026-12-30, see
    /// [`command::click`].
    pub fn send_click(&mut self, src: command::Ref, location: command::Ref, control: &str, params: &str) -> Result<(), DriverError> {
        self.send_command(&command::click(command::kind::CLICK, src, location, control, params))
    }

    /// Pump for `quiet_ms` of silence and map all frames to [`Event`]s.
    pub fn drain(&mut self, quiet_ms: u64) -> Vec<Event> {
        let mut out = std::mem::take(&mut self.kept);
        let frames = GameSession::drain_frames(&mut self.sess, quiet_ms, 4096);
        out.extend(frames.into_iter().map(|m| self.classify(m)));
        out
    }

    /// A line of the recording: a frame, or a remark that begins with `#`.
    pub fn note(&mut self, what: &str, payload: &[u8]) {
        let Some(f) = &mut self.record else { return };
        let mut line = String::with_capacity(payload.len() * 2 + 40);
        let second = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs());
        if second != self.noted {
            self.noted = second;
            line = format!("# time {second}\n");
        }
        line += what;
        line.push(' ');
        for b in payload {
            line.extend([b >> 4, b & 15].map(|n| char::from_digit(n.into(), 16).unwrap_or('0')));
        }
        line.push('\n');
        let _ = std::io::Write::write_all(f, line.as_bytes());
    }

    fn classify(&mut self, m: handshake::Received) -> Event {
        // Same form as examples/framedump.rs; files are left out for size.
        if m.type_ != s2c::RSC_ANNOUNCE {
            self.note(&format!("{:02x}", m.type_), &m.payload);
        }
        let id_at = |i: usize| m.payload.get(i..i + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
        if let Some(f) = mouse_flags(&m) {
            self.mouse_flags = f;
        }
        if m.type_ == s2c::PRE_CODE_WORLD {
            self.ids.extend(named(&m.payload));
        }
        if m.type_ == s2c::REBOOT {
            return Event::Reboot;
        }
        if matches!(m.type_, s2c::SEVEN | s2c::EIGHT | s2c::SCREEN) {
            match self.view.apply(m.type_, &m.payload) {
                Ok(()) if !self.view.more => return Event::View(self.view.clone()),
                Ok(()) => {}
                Err(e) => {
                    self.note(&format!("# view error {e:?} {:02x}", m.type_), &[]);
                    if self.view_errors.len() < 64 {
                        self.view_errors.push((m.type_, e, m.payload.clone()));
                    }
                }
            }
            return Event::Unknown { type_: m.type_, payload: m.payload };
        }
        if self.grid.apply(m.type_, &m.payload).is_some() {
            return Event::Tiles(self.grid.clone());
        }
        if let Some(e) = crate::effects::parse(m.type_, &m.payload) {
            if let crate::effects::Effect::Vis(v) = &e {
                self.view.apply_vis(v);
                return Event::View(self.view.clone());
            }
            return Event::Effect(e);
        }
        if let Some(e) = crate::sound::parse(m.type_, &m.payload) {
            return Event::Sound(e);
        }
        if let Some(f) = crate::statpanel::parse(m.type_, &m.payload) {
            return Event::Stat(f);
        }
        if matches!(m.type_, 0 | s2c::RSC_ANNOUNCE) {
            return self.file_frame(&m).unwrap_or(Event::Unknown { type_: m.type_, payload: m.payload });
        }
        match m.type_ {
            // Which mob is ours; sent at login and again whenever we change mob.
            s2c::SEVENTY_ONE => {
                self.my_mob = id_at(0);
                let _ = self.view.apply(m.type_, &m.payload);
            }
            s2c::THIRTY_EIGHT => self.client_datum = id_at(0),
            // [u32 mob ref][u32 datum ref][u8]
            s2c::REF_INFO if self.my_mob.is_some() && id_at(0) == self.my_mob => self.my_datum = id_at(4),
            _ => {}
        }
        if m.type_ == crate::ui::s2c::CHOICE && !self.asked.is_empty() {
            self.answered(&m.payload);
        }
        match m.type_ {
            s2c::OUTPUT => postlogin::output_message(&m.payload)
                .map(|s| Event::Output(s.to_string()))
                .unwrap_or(Event::Unknown { type_: m.type_, payload: m.payload }),
            s2c::WORLD_INFO => match WorldInfo::parse(&m.payload) {
                Some(w) => { self.world = Some(w.clone()); Event::WorldInfo(w) }
                None => Event::Unknown { type_: m.type_, payload: m.payload },
            },
            s2c::VERB_DEF => match VerbDef::parse_as(&m.payload, self.sess.wide) {
                Some(v) => {
                    self.verbs.insert(v.id, v.clone());
                    Event::Verb(v)
                }
                None => Event::Unknown { type_: m.type_, payload: m.payload },
            },
            s2c::DATUM => datum::parse_as(&m.payload, self.sess.wide).inspect(|d| self.note_verbs(d))
                .map(Event::Datum)
                .unwrap_or(Event::Unknown { type_: m.type_, payload: m.payload }),
            s2c::FPS => m.payload.get(..4)
                .map(|b| Event::Fps(u32::from_le_bytes(b.try_into().unwrap())))
                .unwrap_or(Event::Unknown { type_: m.type_, payload: m.payload }),
            _ => match crate::ui::Frame::parse(m.type_, &m.payload) {
                Some(f) => Event::Ui(f),
                None => Event::Unknown { type_: m.type_, payload: m.payload },
            },
        }
    }

    /// The resource file ask now in flight, if any. The live test for the
    /// kick-during-a-fetch fix uses it to prove the session frame arrived
    /// mid-download (the driver leaves the ask pending when it surfaces one).
    pub fn file_in_flight(&self) -> Option<u32> {
        self.file
    }

    /// Drain raw frames until `quiet_ms` of silence (cap: frame count).
    ///
    /// Stops early once the session is [`closed`](ByondSession::closed) and
    /// the receive buffer is empty — a dead server should not make the UI
    /// wait out the quiet window. Frames already buffered are still returned.
    fn drain_frames(sess: &mut ByondSession, quiet_ms: u64, cap: usize) -> Vec<handshake::Received> {
        let mut out = Vec::new();
        let deadline = Instant::now() + Duration::from_millis(quiet_ms);
        while Instant::now() < deadline && out.len() < cap {
            let _ = sess.pump();
            while let Ok(Some(m)) = sess.recv_frame() {
                out.push(m);
            }
            if sess.closed && sess.rx.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(quiet_ms.clamp(1, 5)));
        }
        out
    }
}

impl GameSession {
    /// Drain without classification (debug/RE tooling).
    pub fn drain_raw(&mut self, quiet_ms: u64) -> Vec<handshake::Received> {
        GameSession::drain_frames(&mut self.sess, quiet_ms, 4096)
    }
}

impl GameSession {
    /// Raw send for RE probing (type + payload).
    pub fn send_raw(&mut self, ty: u16, payload: &[u8]) -> Result<(), ConnectError> {
        self.note(&format!("# sent {ty:02x}"), payload);
        self.sess.send(ty, payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The 0x00 payloads that must NOT be eaten as a file answer, from bytes
    /// really captured off the wire (PROTOCOL.md "Session end: s2c 0x00"):
    /// - `0100` the kick: re/kickworld's KICK verb (`raw 0000 0100`, kickcap)
    ///   and re/kickmidworld's KICKLATER while a file request was pending
    ///   (`00 0100`, the last frame of kickmidfile.raw, 2027-01-01).
    /// - `0000` the keepalive ack (official-client parity check).
    /// - `0200` is the only file answer ("no such file") — tested below.
    #[test]
    fn session_frames_are_not_file_answers() {
        assert!(!zero_frame_is_file_answer(&[0x01, 0x00]), "the captured kick");
        assert!(!zero_frame_is_file_answer(&[0x00, 0x00]), "the keepalive ack");
        assert!(!zero_frame_is_file_answer(&[]), "empty: no reason, never guessed");
        assert!(!zero_frame_is_file_answer(&[0x01]), "short: no reason, never guessed");
        // A version wall carries the reason plus a u32 (fugue's layout hint):
        // still a session frame, still not a file answer.
        assert!(!zero_frame_is_file_answer(&[0x05, 0x00, 0xea, 0x01, 0x00, 0x00]));
    }

    /// The one captured file answer: `0200`, "no such file" (rsc.rs: the
    /// native per-file query gets a type-0 `0200` reject; PROTOCOL.md: "or
    /// 0x00 `0200` if there is no such file"). It still answers the ask.
    #[test]
    fn no_such_file_is_a_file_answer() {
        assert!(zero_frame_is_file_answer(&[0x02, 0x00]));
    }
}
