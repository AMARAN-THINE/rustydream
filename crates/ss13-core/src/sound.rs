//! Sound. The window hands over events and gets back files to fetch and answers to send; decoding
//! and mixing have threads of their own, so that nothing here can hold up drawing.
//!
//! libsndfile (ogg, wav, ..), libopenmpt (xm, mod, ..) and libpulse-simple (also PipeWire's) are
//! looked for when the first sound comes. Without them, or without a sound server, time goes on in
//! silence, and the server is tried again now and then.
//!
//! `SS13_SOUND=off`: no sound. `SS13_SOUND=file:PATH`: into PATH, raw stereo f32 at 48 kHz.
//!
//! What `/sound`'s vars do is what the real client does with them: dreamseeker.exe 516 passes them to
//! FMOD Ex 4.32 (its functions at 0x422580, 0x423c90 and 0x4243f0), and how loud that gets was
//! measured with FMOD itself. The numbers are in STATUS.md, the reverb in reverb.rs.
//!
//! Not done: `pitch` (Goonstation only copies it), `params`, sounds that follow an atom, MIDI. Of
//! `echo` only Direct and Room count, as in FMOD's software. What we chose is marked "our choice".

use crate::reverb::{level, Reverb, Room};
use byond_protocol::driver::Event;
use byond_protocol::sound::{query_reply, status, Environment, Place, Playing, Sound, SoundEvent};
use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(crate) const RATE: u32 = 48000;
/// 10 ms, mixed at a time.
pub(crate) const BLOCK: usize = RATE as usize / 100;
/// Decoded sounds kept, in samples (2 bytes each).
const KEEP: usize = 64 << 20;
/// The longest sound decoded, in samples: 24 minutes of stereo.
const LONGEST: usize = 128 << 20;
const MOST_VOICES: usize = 128;

enum Msg {
    Play(Box<Sound>),
    Query(u32),
    Decoded(u32, Option<Pcm>),
}

enum Out {
    Need(u32),
    Reply(u16, Vec<u8>),
}

pub struct Sounds {
    mixer: Sender<Msg>,
    decoder: Sender<(u32, Option<Vec<u8>>)>,
    out: Receiver<Out>,
    asked: HashSet<u32>,
    need: Vec<u32>,
    replies: Vec<(u16, Vec<u8>)>,
}

impl Sounds {
    pub fn new() -> Self {
        let to = std::env::var("SS13_SOUND").unwrap_or_default();
        Self::with(move || -> Box<dyn Sink> {
            if to == "off" {
                Box::new(Silence::default())
            } else if let Some(p) = to.strip_prefix("file:") {
                match std::fs::File::create(p) {
                    Ok(f) => Box::new(ToFile(f, Silence::default())),
                    Err(e) => {
                        eprintln!("sound: {p}: {e}");
                        Box::new(Silence::default())
                    }
                }
            } else {
                Box::new(Speakers { pulse: None, tried: None, silence: Silence::default() })
            }
        })
    }

    /// `sink` is made on the sound thread.
    fn with(sink: impl FnOnce() -> Box<dyn Sink> + Send + 'static) -> Self {
        let (mixer, msgs) = channel();
        let (decoder, files) = channel::<(u32, Option<Vec<u8>>)>();
        let (tx, out) = channel();
        // Both end when their channel closes. If a thread cannot start there is no sound, no more.
        let done = mixer.clone();
        let _ = std::thread::Builder::new().name("sound-decode".into()).spawn(move || {
            let decode = Decoders::load();
            for (id, bytes) in files {
                let pcm = bytes.and_then(|b| {
                    let pcm = decode.decode(&b);
                    if pcm.is_none() {
                        eprintln!("sound: cannot play file {id} ({} bytes, {:02x?})", b.len(), &b[..b.len().min(4)]);
                    }
                    pcm
                });
                if done.send(Msg::Decoded(id, pcm)).is_err() {
                    break;
                }
            }
        });
        let _ = std::thread::Builder::new().name("sound".into()).spawn(move || run(msgs, tx, sink()));
        Sounds { mixer, decoder, out, asked: HashSet::new(), need: vec![], replies: vec![] }
    }

    pub fn absorb(&mut self, ev: &Event) {
        match ev {
            Event::Sound(SoundEvent::Play(s)) => drop(self.mixer.send(Msg::Play(s.clone()))),
            Event::Sound(SoundEvent::Query(id)) => drop(self.mixer.send(Msg::Query(*id))),
            Event::File { id, data } if self.asked.remove(id) => drop(self.decoder.send((*id, data.clone()))),
            _ => {}
        }
    }

    fn poll(&mut self) {
        for o in self.out.try_iter() {
            match o {
                Out::Need(id) if self.asked.insert(id) => self.need.push(id),
                Out::Need(_) => {}
                Out::Reply(t, p) => self.replies.push((t, p)),
            }
        }
    }

    /// For `GameSession::request_files`; each one is named once.
    pub fn missing_files(&mut self) -> Vec<u32> {
        self.poll();
        std::mem::take(&mut self.need)
    }

    /// For `GameSession::send_raw`. DM code waits for these.
    pub fn replies(&mut self) -> Vec<(u16, Vec<u8>)> {
        self.poll();
        std::mem::take(&mut self.replies)
    }
}

fn run(msgs: Receiver<Msg>, out: Sender<Out>, mut sink: Box<dyn Sink>) {
    let mut m = Mixer::new(out);
    let mut block = [0.0; 2 * BLOCK];
    let mut quiet = 0;
    loop {
        // With nothing to play this thread sleeps, after a second in which the last sound gets out.
        if quiet > 100 {
            let Ok(msg) = msgs.recv() else { return };
            m.take(msg);
        }
        loop {
            match msgs.try_recv() {
                Ok(msg) => m.take(msg),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        quiet = if m.idle() { quiet + 1 } else { 0 };
        m.mix(&mut block);
        sink.write(&block);
    }
}

/// A decoded sound, never empty.
pub(crate) struct Pcm {
    pub data: Vec<i16>,
    pub channels: usize,
    pub rate: f64,
}

impl Pcm {
    fn frames(&self) -> usize {
        self.data.len() / self.channels
    }
    fn at(&self, frame: usize) -> [f32; 2] {
        let i = frame.min(self.frames() - 1) * self.channels;
        [self.data[i], self.data[i + self.channels.min(2) - 1]].map(|s| s as f32 / 32768.0)
    }
}

struct Voice {
    s: Sound,
    /// It comes from `s.place`. At 0,0,0 a sound does not, unless it was elsewhere before.
    three_d: bool,
    /// How many of `s.files` turned out unusable.
    tried: usize,
    pcm: Option<Arc<Pcm>>,
    /// In frames of `pcm`.
    pos: f64,
    /// Repeat 2, on the way back.
    back: bool,
    /// Of each ear, then of each into the reverb, at the end of the last block; `None` before the first.
    gain: Option<[f32; 4]>,
    /// Fades out during the next block and is gone.
    stop: bool,
    started: u64,
}

fn elsewhere(p: Option<Place>) -> bool {
    p.is_some_and(|p| p.atom.is_some() || p.pos != [0.0; 3])
}

impl Voice {
    fn new(s: Sound, started: u64) -> Voice {
        Voice { three_d: elsewhere(s.place), s, tried: 0, pcm: None, pos: 0.0, back: false, gain: None, stop: false, started }
    }

    /// SOUND_UPDATE: what the new one leaves open stays as it was.
    fn update(&mut self, new: &Sound) {
        let old = std::mem::replace(&mut self.s, new.clone());
        self.three_d = (elsewhere(new.place) || elsewhere(old.place)) && (new.place.is_some() || new.echo.is_some());
        let s = &mut self.s;
        (s.files, s.channel) = (old.files, old.channel);
        s.pan = s.pan.or(old.pan);
        s.place = s.place.or(old.place);
        s.echo = s.echo.or(old.echo);
        if s.frequency.abs() < 1e-4 {
            s.frequency = old.frequency;
        }
        match &self.pcm {
            Some(p) if new.offset.is_some() => self.pos = self.begin(p),
            Some(_) => {}
            None => self.s.offset = new.offset.or(old.offset),
        }
    }

    /// Times the normal speed, and its sign the direction.
    fn speed(&self, pcm: &Pcm) -> f64 {
        match self.s.frequency as f64 {
            f if f.abs() < 1e-4 => 1.0,
            f if f.abs() <= 100.0 => f,
            hz => hz / pcm.rate,
        }
    }

    /// Where `offset`, in seconds of the file, is: counted from the end if it plays backwards.
    fn begin(&self, pcm: &Pcm) -> f64 {
        let last = pcm.frames() as f64 - 1.0;
        let at = (self.s.offset.unwrap_or(0.0) as f64 * pcm.rate).clamp(0.0, last);
        if self.s.frequency < 0.0 { last - at } else { at }
    }

    fn paused(&self) -> bool {
        self.s.status & status::PAUSED != 0
    }

    /// Left, right. FMOD's laws, found by trying: of a mono sound both ears together have the same
    /// power at any place; of a stereo sound pan only makes the other side softer.
    fn target(&self, mono: bool) -> [f32; 2] {
        let volume = self.s.volume.min(1.0);
        let ears = |pan: f32| [((1.0 - pan) / 2.0).max(0.0).sqrt(), ((1.0 + pan) / 2.0).max(0.0).sqrt()];
        match self.s.place.filter(|_| self.three_d) {
            Some(p) => {
                let d = p.pos.iter().map(|c| c * c).sum::<f32>().sqrt();
                if d > 1e9 {
                    return [0.0; 2];
                }
                if p.pos[0] == 0.0 && p.pos[2] == 0.0 {
                    return [0.9354 * volume; 2]; // right here, above or below
                }
                let near = p.falloff.max(0.001);
                let side = 1.0 - (p.pos[0] / d).powi(2);
                let pan = (1.0 - side * side).max(0.0).sqrt().copysign(p.pos[0]);
                ears(pan).map(|e| e * volume * (near / d).min(1.0))
            }
            None => {
                let pan = self.s.pan.unwrap_or(0.0);
                if mono { ears(pan).map(|e| e * volume) } else { [(1.0 - pan).min(1.0) * volume, (1.0 + pan).min(1.0) * volume] }
            }
        }
    }

    /// Adds a block to `out`, and mono to `room`. `false`: it is over.
    fn mix(&mut self, out: &mut [f32], room: &mut [f32], all: &Master) -> bool {
        let Some(pcm) = self.pcm.clone() else { return !self.stop };
        let paused = self.paused() || all.status & status::PAUSED != 0;
        if paused && self.gain.is_none_or(|g| g == [0.0; 4]) {
            self.gain = Some([0.0; 4]);
            return !self.stop;
        }
        let one = pcm.channels == 1;
        let goal = if self.stop || paused || (self.s.status | all.status) & status::MUTE != 0 {
            [0.0; 4]
        } else {
            let [l, r] = self.target(one).map(|g| g * all.volume);
            let (direct, wet) = self.s.echo.map_or((1.0, 1.0), |e| (level(e[0].min(0.0)), level(e[2].min(0.0))));
            [l * direct, r * direct, l * wet, r * wet]
        };
        let from = self.gain.replace(goal).unwrap_or(goal);
        let len = pcm.frames() as f64;
        let step = self.speed(&pcm) * pcm.rate * all.speed / RATE as f64;
        let frames = out.len() / 2;
        let mut left = true;
        for (i, (o, room)) in out.chunks_exact_mut(2).zip(room).enumerate() {
            let (a, t) = (self.pos as usize, self.pos.fract() as f32);
            let next = if a + 1 >= pcm.frames() && self.s.repeat == 1 { 0 } else { a + 1 };
            let (x, y) = (pcm.at(a), pcm.at(next));
            let mut v = [x[0] + (y[0] - x[0]) * t, x[1] + (y[1] - x[1]) * t];
            if self.three_d && !one {
                v = [v[0] + v[1]; 2]; // both channels from the same place
            }
            // Slides to a new volume in one block, or it would click.
            let k = (i + 1) as f32 / frames as f32;
            let g: [f32; 4] = std::array::from_fn(|n| from[n] + (goal[n] - from[n]) * k);
            o[0] += v[0] * g[0];
            o[1] += v[1] * g[1];
            *room += (v[0] * g[2] + v[1] * g[3]) * std::f32::consts::FRAC_1_SQRT_2;
            self.pos += if self.back { -step } else { step };
            if self.pos >= 0.0 && self.pos < len {
                continue;
            }
            match self.s.repeat {
                0 => {
                    left = false;
                    break;
                }
                1 => self.pos = self.pos.rem_euclid(len),
                _ => {
                    let p = self.pos.rem_euclid(2.0 * len);
                    self.back ^= true;
                    self.pos = if p < len { p } else { 2.0 * len - p };
                }
            }
            self.pos = self.pos.min(len - 1e-6).max(0.0);
        }
        left && !self.stop
    }
}

/// SOUND_UPDATE on channel 0: for all sounds, also those to come.
struct Master {
    volume: f32,
    speed: f64,
    status: u8,
}

struct Mixer {
    master: Master,
    reverb: Reverb,
    /// In the order they came: the first on a channel plays, the others there wait for it.
    voices: Vec<Voice>,
    /// `None`: cannot be played. With the time of the last use.
    files: HashMap<u32, (Option<Arc<Pcm>>, u64)>,
    asked: HashSet<u32>,
    out: Sender<Out>,
    /// In blocks.
    now: u64,
}

impl Mixer {
    fn new(out: Sender<Out>) -> Self {
        Mixer { master: Master { volume: 1.0, speed: 1.0, status: 0 }, reverb: Reverb::new(), voices: vec![], files: HashMap::new(), asked: HashSet::new(), out, now: 0 }
    }

    fn take(&mut self, m: Msg) {
        match m {
            Msg::Play(s) => self.play(*s),
            Msg::Query(id) => {
                let (t, p) = query_reply(id, &self.playing());
                let _ = self.out.send(Out::Reply(t, p));
            }
            Msg::Decoded(id, pcm) => {
                self.asked.remove(&id);
                self.files.insert(id, (pcm.map(Arc::new), self.now));
                self.forget_old();
            }
        }
    }

    fn forget_old(&mut self) {
        let size = |f: &(Option<Arc<Pcm>>, u64)| f.0.as_ref().map_or(0, |p| p.data.len());
        let mut all: usize = self.files.values().map(size).sum();
        while all > KEEP {
            let unused = self.files.iter().filter(|(_, f)| f.0.as_ref().is_some_and(|p| Arc::strong_count(p) == 1) && f.1 != self.now);
            let Some((&id, _)) = unused.min_by_key(|(_, f)| f.1) else { break };
            all -= self.files.remove(&id).as_ref().map_or(0, size);
        }
    }

    fn play(&mut self, s: Sound) {
        // One room for all sounds, from now on.
        let room = match &s.environment {
            Environment::Custom(v) => Some(Some(Room::custom(v))),
            Environment::Preset(n) if *n < -1 => Some(None),
            Environment::Preset(n) => usize::try_from(*n).ok().and_then(Room::preset).map(Some),
        };
        if let Some(room) = room {
            self.reverb.set(room);
        }
        let on = |v: &Voice| !v.stop && (s.channel == 0 || v.s.channel == s.channel);
        if s.status & status::UPDATE != 0 {
            if s.channel == 0 {
                (self.master.volume, self.master.status) = (s.volume.min(1.0), s.status);
                if s.frequency > 0.0 && s.frequency <= 10.0 {
                    self.master.speed = s.frequency as f64;
                }
            } else if let Some(v) = self.voices.iter_mut().find(|v| on(v)) {
                // What plays, not what waits. An update never starts a sound, even with a file.
                v.update(&s);
            }
            return;
        }
        if s.files.is_empty() {
            // `sound(null, environment = 3)` changes the room and stops nothing.
            if s.channel != 0 || room.is_none_or(|r| r.is_none()) {
                self.voices.iter_mut().filter(|v| on(v)).for_each(|v| v.stop = true);
            }
            return;
        }
        if s.channel != 0 && !s.wait {
            self.voices.iter_mut().filter(|v| on(v)).for_each(|v| v.stop = true);
        }
        self.voices.push(Voice::new(s, self.now));
        if self.voices.len() > MOST_VOICES {
            let least = (0..self.voices.len()).min_by_key(|&i| self.voices[i].s.priority).unwrap_or(0);
            self.voices.remove(least);
        }
        // Those that wait are fetched ahead too.
        for i in 0..self.voices.len() {
            self.load(i);
        }
    }

    /// `false`: it can not be played.
    fn load(&mut self, i: usize) -> bool {
        let v = &mut self.voices[i];
        while v.pcm.is_none() {
            let Some(&id) = v.s.files.get(v.tried) else { return false };
            match self.files.get_mut(&id) {
                Some((Some(p), used)) => {
                    *used = self.now;
                    v.pos = v.begin(p);
                    v.pcm = Some(p.clone());
                }
                Some((None, _)) => v.tried += 1,
                None => {
                    if self.asked.insert(id) {
                        let _ = self.out.send(Out::Need(id));
                    }
                    return true;
                }
            }
        }
        true
    }

    /// Nothing will be heard until the next message.
    fn idle(&self) -> bool {
        let paused = self.master.status & status::PAUSED != 0;
        !self.reverb.rings() && self.voices.iter().all(|v| (paused || v.paused()) && v.pcm.is_some() && v.gain == Some([0.0; 4]))
    }

    fn mix(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        let mut room = [0.0; BLOCK];
        self.now += 1;
        let mut busy = HashSet::new();
        let mut i = 0;
        while i < self.voices.len() {
            let known = self.load(i);
            let v = &mut self.voices[i];
            // A short sound whose file took 3 s to come would only confuse: our choice.
            let late = v.gain.is_none() && v.s.repeat == 0 && self.now - v.started > 300 && !v.s.wait
                && v.pcm.as_ref().is_some_and(|p| (p.frames() as f64) < 5.0 * p.rate);
            let mut keep = known && !late;
            if keep && (v.stop || v.s.channel == 0 || busy.insert(v.s.channel)) {
                keep = v.mix(out, &mut room, &self.master);
            }
            if keep { i += 1 } else { drop(self.voices.remove(i)) }
        }
        self.reverb.add(&room, out);
        for s in out {
            *s = s.clamp(-1.0, 1.0);
        }
    }

    fn playing(&self) -> Vec<Playing> {
        let mut seen = HashSet::new();
        // Times the speed, not divided by it: so does the real one (0x424d78).
        let time = |v: &Voice, frames: f64, p: &Pcm| (frames / p.rate * v.speed(p).abs()) as f32;
        let len = |v: &Voice| v.pcm.as_ref().map_or(0.0, |p| time(v, p.frames() as f64, p));
        let first = self.voices.iter().filter(|v| !v.stop && (v.s.channel == 0 || seen.insert(v.s.channel)));
        first.map(|v| Playing {
            channel: v.s.channel,
            file: v.s.files.get(v.tried).copied().unwrap_or(0xffff),
            repeat: v.s.repeat,
            offset: v.pcm.as_ref().map_or(0.0, |p| time(v, if v.s.frequency < 0.0 { p.frames() as f64 - v.pos } else { v.pos }, p)),
            len: len(v),
            wait: if v.s.channel == 0 { 0.0 } else { self.voices.iter().filter(|w| !w.stop && w.s.channel == v.s.channel).skip(1).map(len).sum() },
            paused: v.paused(),
        }).collect()
    }
}

/// Takes a block and returns when it is time for the next one.
trait Sink {
    fn write(&mut self, block: &[f32]);
}

#[derive(Default)]
struct Silence(Option<Instant>);
impl Sink for Silence {
    fn write(&mut self, block: &[f32]) {
        let now = Instant::now();
        let at = self.0.filter(|&t| now.saturating_duration_since(t) < Duration::from_millis(200)).unwrap_or(now)
            + Duration::from_secs_f64(block.len() as f64 / 2.0 / RATE as f64);
        std::thread::sleep(at.saturating_duration_since(now));
        self.0 = Some(at);
    }
}

struct ToFile(std::fs::File, Silence);
impl Sink for ToFile {
    fn write(&mut self, block: &[f32]) {
        let bytes: Vec<u8> = block.iter().flat_map(|s| s.to_le_bytes()).collect();
        let _ = std::io::Write::write_all(&mut self.0, &bytes);
        self.1.write(block);
    }
}

struct Speakers {
    pulse: Option<Pulse>,
    tried: Option<Instant>,
    silence: Silence,
}
impl Sink for Speakers {
    fn write(&mut self, block: &[f32]) {
        if self.pulse.is_none() && self.tried.is_none_or(|t| t.elapsed() > Duration::from_secs(10)) {
            let first = self.tried.replace(Instant::now()).is_none();
            match Pulse::open() {
                Ok(p) => self.pulse = Some(p),
                Err(e) if first => eprintln!("sound: silent, {e}"),
                Err(_) => {}
            }
        }
        if !self.pulse.as_ref().is_some_and(|p| p.write(block)) {
            self.pulse = None;
            self.silence.write(block);
        }
    }
}

// The C libraries. Loaded when needed, so that the client starts without them.

extern "C" {
    fn dlopen(file: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(lib: *mut c_void, name: *const c_char) -> *mut c_void;
}

pub(crate) fn library(name: &CStr) -> Option<*mut c_void> {
    // SAFETY: a valid name; 2 is RTLD_NOW.
    Some(unsafe { dlopen(name.as_ptr(), 2) }).filter(|l| !l.is_null())
}

/// SAFETY: `F` must be the function's C type; the library is never closed.
pub(crate) unsafe fn function<F: Copy>(lib: *mut c_void, name: &CStr) -> Option<F> {
    assert_eq!(size_of::<F>(), size_of::<*mut c_void>());
    let f = dlsym(lib, name.as_ptr());
    (!f.is_null()).then(|| std::mem::transmute_copy(&f))
}

#[cfg(not(target_os = "android"))]
#[repr(C)]
struct PaSpec {
    format: c_int,
    rate: u32,
    channels: u8,
}
#[cfg(not(target_os = "android"))]
#[repr(C)]
struct PaBuffer {
    max: u32,
    target: u32,
    prebuf: u32,
    min_request: u32,
    fragment: u32,
}
#[cfg(not(target_os = "android"))]
type PaNew = unsafe extern "C" fn(*const c_char, *const c_char, c_int, *const c_char, *const c_char, *const PaSpec, *const c_void, *const PaBuffer, *mut c_int) -> *mut c_void;
#[cfg(not(target_os = "android"))]
type PaWrite = unsafe extern "C" fn(*mut c_void, *const c_void, usize, *mut c_int) -> c_int;

#[cfg(target_os = "android")]
use crate::android_sound::Pulse;

/// Stays on the sound thread.
#[cfg(not(target_os = "android"))]
struct Pulse {
    stream: *mut c_void,
    write: PaWrite,
    free: unsafe extern "C" fn(*mut c_void),
}

#[cfg(not(target_os = "android"))]
impl Pulse {
    fn open() -> Result<Pulse, String> {
        let lib = library(c"libpulse-simple.so.0").ok_or("no libpulse-simple.so.0")?;
        // SAFETY: types as in pulse/simple.h; every pointer lives through the call.
        unsafe {
            let new: PaNew = function(lib, c"pa_simple_new").ok_or("no pa_simple_new")?;
            let write = function(lib, c"pa_simple_write").ok_or("no pa_simple_write")?;
            let free = function(lib, c"pa_simple_free").ok_or("no pa_simple_free")?;
            // 5: 32 bit float, little endian; 1: playback. 40 ms ahead, and 20 before it begins.
            let spec = PaSpec { format: 5, rate: RATE, channels: 2 };
            let block = (8 * BLOCK) as u32;
            let buffer = PaBuffer { max: u32::MAX, target: 4 * block, prebuf: 2 * block, min_request: u32::MAX, fragment: u32::MAX };
            let mut e = 0;
            let stream = new(std::ptr::null(), c"ss13re".as_ptr(), 1, std::ptr::null(), c"game".as_ptr(), &spec, std::ptr::null(), &buffer, &mut e);
            if stream.is_null() { Err(format!("no sound server (PulseAudio error {e})")) } else { Ok(Pulse { stream, write, free }) }
        }
    }

    fn write(&self, block: &[f32]) -> bool {
        let mut e = 0;
        // SAFETY: `stream` is open, and the size is that of `block`.
        unsafe { (self.write)(self.stream, block.as_ptr().cast(), size_of_val(block), &mut e) >= 0 }
    }
}

#[cfg(not(target_os = "android"))]
impl Drop for Pulse {
    fn drop(&mut self) {
        // SAFETY: open until now.
        unsafe { (self.free)(self.stream) }
    }
}

#[repr(C)]
#[derive(Default)]
struct SfInfo {
    frames: i64,
    rate: c_int,
    channels: c_int,
    format: c_int,
    sections: c_int,
    seekable: c_int,
}
#[repr(C)]
struct SfIo {
    len: extern "C" fn(*mut c_void) -> i64,
    seek: extern "C" fn(i64, c_int, *mut c_void) -> i64,
    read: extern "C" fn(*mut c_void, i64, *mut c_void) -> i64,
    write: extern "C" fn(*const c_void, i64, *mut c_void) -> i64,
    tell: extern "C" fn(*mut c_void) -> i64,
}
struct Memory<'a>(&'a [u8], usize);

// SAFETY of these: libsndfile gives back the `Memory` that `sndfile()` passed, on the same thread.
extern "C" fn mem_len(m: *mut c_void) -> i64 {
    unsafe { &*m.cast::<Memory>() }.0.len() as i64
}
extern "C" fn mem_seek(to: i64, from: c_int, m: *mut c_void) -> i64 {
    let m = unsafe { &mut *m.cast::<Memory>() };
    let base = match from {
        1 => m.1 as i64,
        2 => m.0.len() as i64,
        _ => 0,
    };
    m.1 = base.saturating_add(to).clamp(0, m.0.len() as i64) as usize;
    m.1 as i64
}
extern "C" fn mem_read(to: *mut c_void, n: i64, m: *mut c_void) -> i64 {
    let m = unsafe { &mut *m.cast::<Memory>() };
    let n = (n.max(0) as usize).min(m.0.len() - m.1);
    unsafe { std::ptr::copy_nonoverlapping(m.0[m.1..].as_ptr(), to.cast(), n) };
    m.1 += n;
    n as i64
}
extern "C" fn mem_write(_: *const c_void, _: i64, _: *mut c_void) -> i64 {
    0
}
extern "C" fn mem_tell(m: *mut c_void) -> i64 {
    unsafe { &*m.cast::<Memory>() }.1 as i64
}

struct SndFile {
    open: unsafe extern "C" fn(*const SfIo, c_int, *mut SfInfo, *mut c_void) -> *mut c_void,
    read: unsafe extern "C" fn(*mut c_void, *mut i16, i64) -> i64,
    close: unsafe extern "C" fn(*mut c_void) -> c_int,
}
struct OpenMpt {
    open: unsafe extern "C" fn(*const c_void, usize, *const c_void, *mut c_void, *const c_void, *mut c_void, *mut c_int, *mut *const c_char, *const c_void) -> *mut c_void,
    read: unsafe extern "C" fn(*mut c_void, i32, usize, *mut i16) -> usize,
    close: unsafe extern "C" fn(*mut c_void),
}
/// Instead of its own, which prints.
extern "C" fn mpt_log(_: *const c_char, _: *mut c_void) {}
struct Decoders(Option<SndFile>, Option<OpenMpt>);

impl Decoders {
    fn load() -> Self {
        // SAFETY: types as in sndfile.h and libopenmpt.h.
        unsafe {
            let sf = library(c"libsndfile.so.1").and_then(|l| {
                Some(SndFile { open: function(l, c"sf_open_virtual")?, read: function(l, c"sf_readf_short")?, close: function(l, c"sf_close")? })
            });
            let mpt = library(c"libopenmpt.so.0").and_then(|l| {
                Some(OpenMpt { open: function(l, c"openmpt_module_create_from_memory2")?, read: function(l, c"openmpt_module_read_interleaved_stereo")?, close: function(l, c"openmpt_module_destroy")? })
            });
            Decoders(sf, mpt)
        }
    }

    fn decode(&self, b: &[u8]) -> Option<Pcm> {
        #[cfg(target_os = "android")]
        if let Some(p) = crate::android_sound::decode(b, LONGEST).filter(|p| p.frames() > 0) {
            return Some(p);
        }
        self.sndfile(b).or_else(|| self.openmpt(b)).filter(|p| p.frames() > 0)
    }

    fn sndfile(&self, b: &[u8]) -> Option<Pcm> {
        let f = self.0.as_ref()?;
        let io = SfIo { len: mem_len, seek: mem_seek, read: mem_read, write: mem_write, tell: mem_tell };
        let (mut info, mut memory) = (SfInfo::default(), Memory(b, 0));
        // SAFETY: `io` and `memory` outlive the handle; 16 is SFM_READ.
        unsafe {
            let h = (f.open)(&io, 16, &mut info, (&raw mut memory).cast());
            if h.is_null() {
                return None;
            }
            let n = info.channels.max(1) as usize;
            let data = read_all(n, |to, frames| (f.read)(h, to, frames as i64).max(0) as usize);
            (f.close)(h);
            (1000..=768_000).contains(&info.rate).then_some(Pcm { data, channels: n, rate: info.rate as f64 })
        }
    }

    fn openmpt(&self, b: &[u8]) -> Option<Pcm> {
        let f = self.1.as_ref()?;
        let null = std::ptr::null_mut::<c_void>();
        // SAFETY: the library copies what it needs of `b`; the other arguments may be null.
        unsafe {
            let h = (f.open)(b.as_ptr().cast(), b.len(), mpt_log as *const c_void, null, null, null, std::ptr::null_mut(), std::ptr::null_mut(), null);
            if h.is_null() {
                return None;
            }
            let data = read_all(2, |to, frames| (f.read)(h, RATE as i32, frames, to));
            (f.close)(h);
            Some(Pcm { data, channels: 2, rate: RATE as f64 })
        }
    }
}

/// `read(to, frames)` fills up to `frames` and says how many; 0 is the end.
fn read_all(channels: usize, mut read: impl FnMut(*mut i16, usize) -> usize) -> Vec<i16> {
    const FRAMES: usize = 4096;
    let (mut data, mut part) = (vec![], vec![0i16; FRAMES * channels]);
    while data.len() < LONGEST {
        let n = read(part.as_mut_ptr(), FRAMES).min(FRAMES);
        if n == 0 {
            break;
        }
        data.extend_from_slice(&part[..n * channels]);
    }
    data.shrink_to_fit();
    data
}

/// `--sound PORT SECS [T:COMMAND]..`: a client without a window, for tests; see `SS13_SOUND`.
pub fn check(args: &[String]) {
    use byond_protocol::driver::GameSession;
    let number = |i: usize| args.get(i).and_then(|a| a.parse::<u16>().ok()).expect("--sound PORT SECS [T:COMMAND]..");
    let (port, secs) = (number(0), number(1));
    let mut commands: Vec<(f64, &str)> = args[2..].iter().filter_map(|a| a.split_once(':')).filter_map(|(t, c)| Some((t.parse().ok()?, c))).collect();
    let mut gs = GameSession::connect(([127, 0, 0, 1], port).into(), b"").expect("connect");
    gs.ready().expect("ready");
    let mut sounds = Sounds::new();
    let mut events = gs.post_ready_handshake(300);
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(secs.into()) {
        commands.retain(|&(t, c)| {
            let later = start.elapsed().as_secs_f64() < t;
            if !later {
                let _ = gs.run_command(c);
            }
            later
        });
        for ev in std::mem::take(&mut events) {
            if let Event::Output(s) = &ev {
                print!("{s}");
            }
            if let Event::Sound(e) = &ev {
                println!("[sound {:.2}] {e:?}", start.elapsed().as_secs_f64());
            }
            sounds.absorb(&ev);
        }
        gs.request_files(sounds.missing_files());
        for (t, p) in sounds.replies() {
            let _ = gs.send_raw(t, &p);
        }
        events = gs.drain(5);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use byond_protocol::sound::{Environment, Place};

    fn sound(file: u32, channel: u16) -> Sound {
        Sound {
            files: if file == 0 { vec![] } else { vec![file] },
            repeat: 0, wait: false, channel, volume: 1.0, pan: None, frequency: 0.0, priority: 0, status: 0,
            environment: Environment::Preset(-1), place: None, echo: None, offset: None, pitch: 0.0, params: String::new(),
        }
    }
    /// File 1: a second of 0.5 at 48 kHz. File 2: 0.1 s that climbs from 0 to 0.5 at 24 kHz, stereo.
    fn mixer() -> (Mixer, Receiver<Out>) {
        let (tx, rx) = channel();
        let mut m = Mixer::new(tx);
        m.take(Msg::Decoded(1, Some(Pcm { data: vec![16384; 48000], channels: 1, rate: 48000.0 })));
        m.take(Msg::Decoded(2, Some(Pcm { data: (0..4800).map(|i| ((i / 2) * 16384 / 2400) as i16).collect(), channels: 2, rate: 24000.0 })));
        (m, rx)
    }
    fn mix(m: &mut Mixer, blocks: usize) -> Vec<f32> {
        let mut all = vec![];
        for _ in 0..blocks {
            let mut b = [0.0; 2 * BLOCK];
            m.mix(&mut b);
            all.extend(b);
        }
        all
    }
    /// The last sample of each ear.
    fn ends(v: &[f32]) -> (f32, f32) {
        (v[v.len() - 2], v[v.len() - 1])
    }
    fn near(a: (f32, f32), b: (f32, f32)) {
        assert!((a.0 - b.0).abs() < 0.003 && (a.1 - b.1).abs() < 0.003, "{a:?} is not {b:?}");
    }
    const MID: f32 = 0.35355; // 0.5 at the same power in both ears

    #[test]
    fn plays_at_its_volume_and_place_and_ends() {
        let (mut m, _rx) = mixer();
        m.play(sound(1, 0));
        let v = mix(&mut m, 101);
        near((v[0], v[1]), (MID, MID));
        near((v[2 * 47999], v[2 * 48000]), (MID, 0.0));
        assert!(m.voices.is_empty());
        for (volume, pan, want) in [(0.5, 0.0, (MID / 2.0, MID / 2.0)), (1.0, -1.0, (0.5, 0.0)), (1.0, 1.0, (0.0, 0.5)), (2.0, 0.5, (0.25, 0.433))] {
            let (mut m, _rx) = mixer();
            m.play(Sound { volume, pan: Some(pan), ..sound(1, 0) });
            near(ends(&mix(&mut m, 2)), want);
        }
    }

    /// Measured with FMOD Ex 4.32.1 as dreamseeker.exe uses it, 2026-12-31: a mono level of 1.
    #[test]
    fn places_are_as_loud_as_in_fmod() {
        let (r2, near_by) = (0.7071, 9999.0);
        for (pos, falloff, l, r) in [
            ([5.0, 0.0, 0.0], near_by, 0.0, 1.0), ([-1.0, 0.0, 0.0], near_by, 1.0, 0.0), ([0.0, 0.0, 1.0], near_by, r2, r2),
            ([0.0, 0.0, -1.0], near_by, r2, r2), ([1.0, 0.0, 1.0], near_by, 0.2588, 0.9659), ([1.0, 0.0, 3.0], near_by, 0.5311, 0.8473),
            ([3.0, 0.0, 1.0], near_by, 0.0501, 0.9987), ([1.0, 1.0, 1.0], near_by, 0.3568, 0.9342), ([1.0, 3.0, 1.0], near_by, 0.5401, 0.8416),
            ([0.0, 0.0, 5.0], 1.0, 0.1414, 0.1414), ([0.0, 0.0, 5.0], 2.0, 0.2828, 0.2828), ([0.0; 3], 1.0, r2, r2),
        ] {
            let place = Some(Place { pos, falloff, ..Default::default() });
            let (mut m, _rx) = mixer();
            m.play(Sound { place, ..sound(1, 7) });
            let e = ends(&mix(&mut m, 2));
            near((e.0 * 2.0, e.1 * 2.0), (l, r));
            // Moved to where we stand it is a little louder; and then it is no longer anywhere.
            for want in [if pos == [0.0; 3] { r2 } else { 0.9354 }, r2] {
                m.play(Sound { place: Some(Place::default()), status: status::UPDATE, ..sound(0, 7) });
                let e = ends(&mix(&mut m, 2));
                near((e.0 * 2.0, e.1 * 2.0), (want, want));
            }
        }
        // Stereo: both channels from there, added up; pan leaves the near side alone.
        let mut b = Voice::new(Sound { pan: Some(0.5), ..sound(3, 0) }, 0);
        assert_eq!(b.target(false), [0.5, 1.0]);
        b.pcm = Some(Arc::new(Pcm { data: [16384, 8192].repeat(4800), channels: 2, rate: 48000.0 }));
        b.update(&Sound { place: Some(Place { pos: [0.0, 0.0, 1.0], falloff: 1.0, ..Default::default() }), ..sound(0, 0) });
        let (mut out, mut room) = ([0.0; 2 * BLOCK], [0.0; BLOCK]);
        b.mix(&mut out, &mut room, &Master { volume: 1.0, speed: 1.0, status: 0 });
        near(ends(&out), (1.0607 / 2.0, 1.0607 / 2.0));
    }

    #[test]
    fn rooms_and_echo() {
        // After 0.2 s of sound: what is there, and 0.1 s after its end.
        let hear = |environment: Environment, echo: Option<(f32, f32)>| {
            let (mut m, _rx) = mixer();
            m.take(Msg::Decoded(3, Some(Pcm { data: (0..9600).map(|i| if i / 40 % 2 == 0 { 16384 } else { -16384 }).collect(), channels: 1, rate: 48000.0 })));
            let echo = echo.map(|(direct, room)| std::array::from_fn(|i| [direct, 0.0, room].get(i).copied().unwrap_or(-10000.0)));
            m.play(Sound { environment, echo, ..sound(3, 0) });
            let power = |v: &[f32]| (v.iter().map(|s| s * s).sum::<f32>() / v.len() as f32).sqrt();
            let v = mix(&mut m, 40);
            assert!(m.reverb.rings() == (power(&v[2 * 14400..]) > 0.0));
            // The first echo takes 12 ms.
            (power(&v[..800]), power(&v[2 * 14400..2 * 19200]))
        };
        let dry = hear(Environment::Preset(-1), None);
        assert!((dry.0 - MID).abs() < 0.01 && dry.1 == 0.0, "{dry:?}");
        let hall = hear(Environment::Preset(5), None);
        assert!(hall.1 > 0.02 && hall.1 < 0.2, "{hall:?}");
        // echo[0] is what comes straight, echo[2] what the room gives back; the rest does nothing.
        let far = hear(Environment::Preset(5), Some((-10000.0, 0.0)));
        assert!(far.0 < 0.001 && (far.1 / hall.1 - 1.0).abs() < 0.01, "{far:?}");
        let less = hear(Environment::Preset(5), Some((0.0, -2000.0)));
        assert!((less.0 - MID).abs() < 0.03 && (less.1 / hall.1 - 0.1).abs() < 0.01, "{less:?}");
        assert_eq!(hear(Environment::Preset(5), Some((0.0, -10000.0))).1, 0.0);
    }

    #[test]
    fn speed_direction_and_repeat() {
        let at = |s: Sound, ms: usize| {
            let (mut m, _rx) = mixer();
            m.play(s);
            (ends(&mix(&mut m, ms / 10)).0, m.voices.len())
        };
        let near = |a: (f32, usize), b: f32, n| assert!((a.0 - b).abs() < 0.003 && a.1 == n, "{a:?} is not {b}");
        near(at(sound(2, 0), 50), 0.25, 1);
        near(at(Sound { frequency: 0.5, ..sound(2, 0) }, 100), 0.25, 1);
        near(at(Sound { frequency: 48000.0, ..sound(2, 0) }, 20), 0.2, 1);
        near(at(Sound { frequency: -1.0, ..sound(2, 0) }, 20), 0.4, 1);
        near(at(Sound { frequency: -1.0, ..sound(2, 0) }, 120), 0.0, 0);
        near(at(Sound { repeat: 1, ..sound(2, 0) }, 230), 0.15, 1);
        near(at(Sound { repeat: 2, ..sound(2, 0) }, 130), 0.35, 1);
        near(at(Sound { repeat: 2, ..sound(2, 0) }, 230), 0.15, 1);
        // Seconds of the file whatever the speed, from the end if backwards.
        near(at(Sound { offset: Some(0.06), ..sound(2, 0) }, 20), 0.4, 1);
        near(at(Sound { offset: Some(0.06), frequency: 0.5, ..sound(2, 0) }, 40), 0.4, 1);
        near(at(Sound { offset: Some(0.06), frequency: -1.0, ..sound(2, 0) }, 20), 0.1, 1);
        for f in [f32::MAX, f32::MIN, 1e-30, 100.0] {
            for repeat in 0..3 {
                let (mut m, _rx) = mixer();
                m.play(Sound { environment: Environment::Preset(23), frequency: f, repeat, offset: Some(-f), ..sound(2, 1) });
                assert!(mix(&mut m, 30).iter().all(|s| s.is_finite()));
            }
        }
    }

    #[test]
    fn channels_replace_queue_update_and_stop() {
        let (mut m, _rx) = mixer();
        let long = || Sound { repeat: 1, ..sound(1, 5) };
        m.play(long());
        m.play(Sound { volume: 0.5, ..long() });
        near(ends(&mix(&mut m, 2)), (MID / 2.0, MID / 2.0)); // the second instead of the first
        m.play(Sound { repeat: 1, ..sound(1, 6) });
        near(ends(&mix(&mut m, 2)), (MID * 1.5, MID * 1.5)); // another channel: both
        m.play(sound(0, 6));
        near(ends(&mix(&mut m, 2)), (MID / 2.0, MID / 2.0));

        let pos = m.voices[0].pos;
        let up = |status| Sound { status: status | status::UPDATE, repeat: 1, ..sound(0, 5) };
        m.play(up(0));
        near(ends(&mix(&mut m, 1)), (MID, MID));
        assert_eq!(m.voices[0].pos, pos + BLOCK as f64, "goes on where it was");
        m.play(up(status::PAUSED));
        near(ends(&mix(&mut m, 2)), (0.0, 0.0));
        let pos = m.voices[0].pos;
        mix(&mut m, 5);
        assert!(m.voices[0].pos == pos && m.idle());
        assert!(m.playing()[0].paused);
        m.play(up(status::MUTE));
        near(ends(&mix(&mut m, 2)), (0.0, 0.0));
        assert_eq!(m.voices[0].pos, pos + 2.0 * BLOCK as f64, "muted, but goes on");
        m.play(Sound { offset: Some(0.5), ..up(0) });
        assert_eq!(m.voices[0].pos, 24000.0);
        // sound(null) on channel 0
        m.play(sound(0, 0));
        near(ends(&mix(&mut m, 2)), (0.0, 0.0));
        assert!(m.voices.is_empty() && m.idle());

        // An update of a channel where nothing plays does nothing, even with a file.
        m.play(up(0));
        m.play(Sound { files: vec![1], ..up(0) });
        assert!(m.voices.is_empty());
        // Speed 0 and no pan in an update: as it was. Another file: still the old sound.
        m.play(Sound { frequency: 0.5, pan: Some(-1.0), ..long() });
        mix(&mut m, 1);
        m.play(Sound { files: vec![2], ..up(0) });
        near(ends(&mix(&mut m, 1)), (0.5, 0.0));
        assert_eq!((m.voices.len(), m.voices[0].pos), (1, BLOCK as f64));
        // Channel 0: all of them, also later ones.
        m.play(Sound { channel: 0, volume: 0.5, frequency: 2.0, ..up(0) });
        near(ends(&mix(&mut m, 2)), (0.25, 0.0));
        assert_eq!(m.voices[0].pos, 3.0 * BLOCK as f64);
        m.play(Sound { repeat: 1, pan: Some(1.0), ..sound(1, 0) });
        near(ends(&mix(&mut m, 2)), (0.25, 0.25));
        m.play(Sound { channel: 0, ..up(status::PAUSED) });
        near(ends(&mix(&mut m, 2)), (0.0, 0.0));
        assert!(m.idle());
        // A room alone stops nothing.
        m.play(Sound { environment: Environment::Preset(3), ..sound(0, 0) });
        assert!(m.voices.iter().all(|v| !v.stop) && m.voices.len() == 2);
    }

    #[test]
    fn waits_for_the_channel_and_answers_queries() {
        let (mut m, rx) = mixer();
        m.play(sound(1, 5));
        m.play(Sound { wait: true, frequency: 0.5, ..sound(2, 5) });
        mix(&mut m, 50);
        assert_eq!(m.playing(), [Playing { channel: 5, file: 1, repeat: 0, offset: 0.5, len: 1.0, wait: 0.05, paused: false }]);
        m.take(Msg::Query(9));
        assert!(matches!(rx.try_recv(), Ok(Out::Reply(0xfd, p)) if p[..6] == [9, 0, 0, 0, 1, 0]));
        mix(&mut m, 60);
        let p = m.playing();
        assert!(p.len() == 1 && p[0].file == 2 && (p[0].offset - 0.025).abs() < 0.005, "{p:?}");
    }

    #[test]
    fn files_are_asked_for_once_and_bad_ones_passed_over() {
        let (mut m, rx) = mixer();
        m.play(Sound { files: vec![7, 1], ..sound(7, 3) });
        m.play(sound(7, 4));
        let asked: Vec<u32> = rx.try_iter().map(|o| match o { Out::Need(id) => id, _ => 0 }).collect();
        assert_eq!(asked, [7]);
        assert!(mix(&mut m, 3).iter().all(|&s| s == 0.0));
        m.play(Sound { files: vec![], volume: 0.5, status: status::UPDATE, ..sound(7, 3) });
        m.take(Msg::Decoded(7, None));
        near(ends(&mix(&mut m, 1)), (MID / 2.0, MID / 2.0)); // the other file, at the later volume
        assert_eq!(m.voices.len(), 1);
        // Too late for a short sound.
        m.play(sound(8, 9));
        mix(&mut m, 400);
        m.take(Msg::Decoded(8, Some(Pcm { data: vec![9; 480], channels: 1, rate: 48000.0 })));
        assert!(mix(&mut m, 1).iter().all(|&s| s == 0.0));
        // Many sounds do not pile up.
        (0..1000).for_each(|_| m.play(sound(9, 0)));
        assert!(m.voices.len() <= MOST_VOICES);
    }

    #[test]
    fn old_files_are_forgotten_but_not_what_plays() {
        let (mut m, rx) = mixer();
        m.play(Sound { repeat: 1, ..sound(1, 1) });
        mix(&mut m, 1);
        for id in 10..13 {
            m.take(Msg::Decoded(id, Some(Pcm { data: vec![0; KEEP / 2], channels: 1, rate: 48000.0 })));
            mix(&mut m, 1);
        }
        assert!(m.files.contains_key(&1) && !m.files.contains_key(&10) && m.files.contains_key(&12));
        rx.try_iter().for_each(drop);
        m.play(sound(10, 2));
        assert!(matches!(rx.try_recv(), Ok(Out::Need(10))));
    }

    /// Through the threads and the libraries: 0.2 s of 440 Hz as ogg, the peaks in the file counted.
    #[test]
    fn an_ogg_file_comes_out_as_sound() {
        let ogg = include_bytes!("../tests/data/a440.ogg").to_vec();
        let d = Decoders::load();
        assert!(d.decode(b"OggS nothing").is_none() && d.decode(&[]).is_none());
        (0..ogg.len()).step_by(97).for_each(|n| drop(d.decode(&ogg[..n])));

        struct Send(Sender<Vec<f32>>, Silence);
        impl Sink for Send {
            fn write(&mut self, b: &[f32]) {
                let _ = self.0.send(b.to_vec());
                self.1.write(b);
            }
        }
        let (tx, rx) = channel();
        let mut s = Sounds::with(move || Box::new(Send(tx, Silence::default())));
        s.absorb(&Event::Sound(SoundEvent::Play(Box::new(sound(4, 0)))));
        let end = Instant::now() + Duration::from_secs(5);
        let mut all: Vec<f32> = vec![];
        while Instant::now() < end && !(all.len() > 9600 * 2 && ends(&all) == (0.0, 0.0) && all.iter().any(|&s| s > 0.05)) {
            for id in s.missing_files() {
                assert_eq!(id, 4);
                s.absorb(&Event::File { id, data: Some(ogg.clone()) });
            }
            all.extend(rx.try_iter().flatten());
            std::thread::sleep(Duration::from_millis(5));
        }
        let left: Vec<f32> = all.chunks(2).map(|c| c[0]).collect();
        let up = left.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        assert!((86..=90).contains(&up), "{up} waves, not 88");
    }

    /// `SOUNDS=folder`, `--ignored`: decodes every file there.
    #[test]
    #[ignore]
    fn every_file_of_a_folder_can_be_decoded() {
        let (d, mut dirs, mut n) = (Decoders::load(), vec![std::path::PathBuf::from(std::env::var("SOUNDS").unwrap())], HashMap::new());
        while let Some(dir) = dirs.pop() {
            for f in std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()) {
                let kind = f.extension().unwrap_or_default().to_string_lossy().into_owned();
                if f.is_dir() {
                    dirs.push(f);
                } else if !["txt", "json"].contains(&kind.as_str()) {
                    let ok = d.decode(&std::fs::read(&f).unwrap());
                    if ok.is_none() { println!("not {}", f.display()) }
                    let e: &mut (u32, u32, f64) = n.entry(kind).or_default();
                    if let Some(p) = ok { (e.0, e.2) = (e.0 + 1, e.2.max(p.frames() as f64 / p.rate)) } else { e.1 += 1 }
                }
            }
        }
        println!("(decoded, not, longest in s): {n:?}");
        assert!(n.values().all(|e| e.1 == 0));
    }
}
