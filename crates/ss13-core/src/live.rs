//! The live world as the window draws it: atoms and floor from the connection,
//! icons from the server's resource files, composed into one RGBA picture.

use ss13_draw::{Pixels, Step, ADD, MULTIPLY, SUBTRACT};
use crate::filters::{self, Pic, PlaneShadow};
use std::cell::{Cell, RefCell};
use rustc_hash::FxHashMap as HashMap; // thousands of numbers are looked up for each picture
use std::collections::BTreeMap;
use rustc_hash::FxHashSet as HashSet;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::affine;
use crate::glide::{Glide, Lateness, Pace};
use crate::maptext;
use crate::sight::{self, Field, Kind};
use byond_protocol::command::Ref;
use byond_protocol::effects::{Animation, Effect, Flick, Sequence, Target};
use byond_icons::recipe::Recipe;
use byond_icons::Icon;
use byond_protocol::datum::DatumFrame;
use byond_protocol::driver::Event;
use byond_protocol::grid::TileGrid;
use byond_protocol::view::{Atom, View};

/// Tiles shown to each side of the eye until the server has said otherwise.
const RADIUS: (i32, i32) = (7, 7);

#[derive(Default)]
pub struct LiveModel {
    /// When the picture being drawn will be on the screen; now if nobody says.
    pub shown_at: Option<Instant>,
    /// What the last steps left behind; the camera still shows it on its way.
    gone: Gone,
    /// Icons by file number; `None` while on the way, or if it is not an icon.
    pub icons: HashMap<u32, Option<Icon>>,
    /// Their sheets with the colours multiplied by alpha.
    ready: HashMap<u32, Pixels>,
    /// Paints instead of the processor, once [`LiveModel::use_gpu`] found one.
    gpu: RefCell<Option<ss13_draw::Gpu>>,
    /// How often the chip failed.
    gave_up: Cell<u32>,
    /// [`render_live`] shall not wait for the graphics chip, but give back an empty picture; [`LiveModel::painted`] has it later.
    pub later: Cell<bool>,
    /// Bytes the sheets above take, both copies counted: what [`LiveModel::evict_icons`] limits.
    sheet_bytes: usize,
    /// Most bytes of sheets to keep; 0 is no limit. [`LiveModel::new`] reads SS13_ICONCACHE_MB.
    icon_cap: usize,
    /// When each sheet arrived, or a picture last wanted it: the order sheets are thrown out in.
    used: RefCell<HashMap<u32, Instant>>,
    /// The files the pictures being composed want now; thrown-out ones are asked for again.
    wanted: RefCell<HashSet<u32>>,
    /// Thrown out without a picture wanting them: not asked for again until one does.
    cold: HashSet<u32>,
    /// Icons the server only described, until the files they need are here.
    recipes: HashMap<u32, Recipe>,
    /// 0x26 datum frames by reference.
    pub datums: HashMap<u32, DatumFrame>,
    /// The floor window (0x61, 0x14, 0xf1).
    pub grid: TileGrid,
    /// Every object and mob in view, our own included (0x07, 0x08).
    pub view: View,
    /// The screen in tiles, wide and tall, as last seen away from the edges of the map (0: not yet).
    screen: (i32, i32),
    /// `client.images`: number, appearance and what each is on.
    images: std::collections::BTreeMap<u32, (u32, Target)>,
    animations: HashMap<Target, (Animation, Instant)>,
    glides: HashMap<Target, Glide>,
    /// flick(): when it came, and when it began, which is once its file is here.
    flicks: HashMap<Target, (Flick, Instant, Option<Instant>)>,
    /// The appearance of our client (0x38), for client.glide_size.
    pub client: Option<u32>,
    /// The eye's own.
    camera: Option<Glide>,
    /// How late our own steps come.
    late: Lateness,
    /// When each appearance came: icons that play once begin then.
    came: HashMap<u32, Instant>,
    /// Draw the first frame of every icon (for pictures to compare).
    pub frozen: bool,
    /// Icons that go on for ever go together.
    start: Option<Instant>,
    /// When the picture last drawn needs another frame of an icon.
    next_frame: Cell<Option<Instant>>,
    /// Seconds per server tick (0x37).
    tick: Option<f32>,
    /// Texts already painted, by html and box.
    texts: RefCell<HashMap<(String, [i16; 2]), Option<Rc<Text>>>>,
    /// Pieces of sheets in the colours they were last drawn in; light and tints seldom change.
    tinted: RefCell<Tinted>,
    /// The same for pictures with filters.
    filtered: RefCell<Filtered>,
    /// And for turned and stretched ones.
    turned: RefCell<Turned>,
    /// How many pieces the last picture had.
    many: Cell<usize>,
    /// Whose pictures others copy, by render target: found once per picture.
    sources: RefCell<Option<HashMap<String, u32>>>,
}

impl LiveModel {
    /// The model of a player's window. Sheets of icons are thrown out again past
    /// a limit of memory, least wanted by a picture first, so a world with
    /// pictures of every size (Goonstation's parallax screens are whole z-levels,
    /// 162 MB unpacked each) still fits a small computer. The limit is
    /// SS13_ICONCACHE_MB, 512 megabytes by default; 0 is no limit.
    pub fn new() -> Self {
        let mut m = LiveModel::default();
        let mb = std::env::var("SS13_ICONCACHE_MB").ok().and_then(|v| v.trim().parse::<usize>().ok());
        m.icon_cap = mb.unwrap_or(512) << 20;
        m
    }

    /// The same with the limit set in bytes rather than read from the
    /// environment. For tests.
    #[cfg(test)]
    pub fn with_icon_cap(bytes: usize) -> Self {
        let mut m = LiveModel::default();
        m.icon_cap = bytes;
        m
    }
}

/// A file made ready to draw. The work is in [`Loaded::new`], for any thread.
pub struct Loaded(Content);

enum Content {
    Recipe(u32, Recipe),
    Icon(u32, Option<Sheet>),
}

struct Sheet {
    icon: Icon,
    ready: Pixels,
}

impl Sheet {
    fn new(icon: Icon) -> Sheet {
        let ready = Pixels::new(premultiply(icon.pixels()));
        Sheet { icon, ready }
    }
}

impl Loaded {
    pub fn new(id: u32, data: Option<&[u8]>) -> Loaded {
        if let Some(Err(step)) = data.and_then(Recipe::read) {
            eprintln!("icon {id}: unknown step {step:#x}: {:02x?}", data.unwrap_or_default());
        }
        Loaded(match data.and_then(Recipe::parse) {
            Some(recipe) => Content::Recipe(id, recipe),
            None => Content::Icon(id, data.and_then(|b| Icon::read(std::io::Cursor::new(b)).ok()).map(Sheet::new)),
        })
    }
}

/// Things outside the new view. The server takes them away at the step, the camera arrives later.
/// Without them the row we leave stands there without its lights: bright, and empty.
#[derive(Default)]
struct Gone {
    /// Datum and area.
    turfs: BTreeMap<(u16, u16), (u32, Option<u32>)>,
    /// `View::tile_vis`, and atoms by slot with [`GONE`] set.
    vis: BTreeMap<(u16, u16), Vec<Target>>,
    objs: BTreeMap<u32, Atom>,
    mobs: BTreeMap<u32, Atom>,
    last: Option<Instant>,
}

/// Marks the slot of an atom in [`Gone`]: the server may use the slot again.
const GONE: u32 = 1 << 31;
/// Long enough for the tiles and the atoms of one step to come, whichever is first.
const GONE_FOR: Duration = Duration::from_millis(300);

impl Gone {
    fn tiles(&mut self, old: &TileGrid, new: &TileGrid, now: Instant) {
        if old.z != new.z || old.map != new.map || old.origin.0.abs_diff(new.origin.0) > 1 || old.origin.1.abs_diff(new.origin.1) > 1 {
            *self = Gone::default(); // somewhere else
            return;
        }
        for (at, d) in old.turfs.iter().filter(|(at, _)| !new.turfs.contains_key(at)) {
            self.turfs.insert(*at, (*d, old.areas.get(at).copied()));
            self.last = Some(now);
        }
        let near = |(x, y): (u16, u16)| {
            let off = |v: u16, o: u16, size: u16| (v as i32) < o as i32 - 3 || v as i32 > o as i32 + size as i32 + 2;
            !off(x, new.origin.0, new.window.0) && !off(y, new.origin.1, new.window.1)
        };
        self.turfs.retain(|at, _| near(*at) && !new.turfs.contains_key(at));
        self.vis.retain(|at, _| near(*at));
        for atoms in [&mut self.objs, &mut self.mobs] {
            atoms.retain(|_, a| !a.on_map() || near((a.x, a.y)));
        }
    }

    fn atoms(&mut self, old: &View, new: &View, now: Instant) {
        let left = |t: &Target| match t {
            Target::Obj(n) => old.objs.get(n).is_some_and(|a| new.objs.get(n).is_none_or(|b| a.id != b.id)),
            Target::Mob(n) => old.mobs.get(n).is_some_and(|a| new.mobs.get(n).is_none_or(|b| a.id != b.id)),
            _ => false,
        };
        let marked = |l: &[Target]| -> Vec<Target> {
            l.iter().map(|t| match *t {
                Target::Obj(n) if left(t) => Target::Obj(n | GONE),
                Target::Mob(n) if left(t) => Target::Mob(n | GONE),
                t => t,
            }).collect()
        };
        for (at, l) in old.tile_vis.iter().filter(|(at, _)| !new.tile_vis.contains_key(at)) {
            self.vis.insert(*at, marked(l));
        }
        for (from, to, target) in [(&old.objs, &mut self.objs, Target::Obj as fn(u32) -> Target), (&old.mobs, &mut self.mobs, Target::Mob)] {
            for (n, a) in from.iter().filter(|(n, _)| left(&target(**n))) {
                to.insert(n | GONE, Atom { vis: marked(&a.vis), ..a.clone() });
                self.last = Some(now);
            }
        }
    }
}

#[derive(Default)]
struct Tinted {
    pieces: HashMap<Tint, Rc<Pixels>>,
    /// Pixels in all of them.
    size: usize,
}

/// Four bytes each: 32 MB.
const MAX_TINTED: usize = 8 << 20;

#[derive(Default)]
struct Turned {
    pieces: HashMap<TurnKey, Rc<TurnedPiece>>,
    size: usize,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct TurnKey {
    from: (u64, usize),
    size: (u32, u32),
    turn: [u32; 4],
    /// Where its corner lies between two pixels, in 1/256.
    between: (i32, i32),
}

struct TurnedPiece {
    px: Rc<Pixels>,
    size: (u32, u32),
    /// Its top left corner, from the pixel its bottom left corner went to; y downward.
    at: (i32, i32),
    /// Needed more than once: worth keeping on the chip.
    again: Cell<bool>,
}

/// A turned picture where it goes on the canvas.
struct Placed {
    px: Rc<Pixels>,
    key: Option<(u64, usize)>,
    size: (u32, u32),
    at: (i32, i32),
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Tint {
    file: u32,
    /// Where the piece begins in the sheet.
    first: usize,
    color: [u8; 4],
    /// The bits of the colour matrix.
    matrix: Option<[u32; 20]>,
}

#[derive(Default)]
struct Filtered {
    pieces: HashMap<FilterKey, Rc<Made>>,
    size: usize,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct FilterKey {
    icon: Option<(u32, usize)>,
    text: Option<(String, [i16; 4])>,
    color: [u8; 4],
    matrix: Option<[u32; 20]>,
    filters: String,
}

/// An icon and its text after their filters; `at` is where its bottom left corner is, from that of the icon.
struct Made {
    px: Pixels,
    size: (u32, u32),
    at: (i32, i32),
}

struct Text {
    w: u32,
    h: u32,
    rgba: Vec<u8>,
    ready: Pixels,
}

/// What is on its way at this moment.
#[derive(Default)]
struct Moving {
    /// Animated things as they look now.
    looks: HashMap<Target, DatumFrame>,
    /// Pixels from their tile.
    shifts: HashMap<Target, (i32, i32)>,
    /// Tenths of a second since flick() began; the state is in `looks`.
    flicks: HashMap<Target, f32>,
    camera: (i32, i32),
}

/// How soon a new picture is wanted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Motion {
    Still,
    /// Lights and texts that change bit by bit.
    Animated,
    /// Somebody walks: every picture the screen can show.
    Gliding,
}

impl LiveModel {
    pub fn absorb(&mut self, ev: &Event) {
        self.start.get_or_insert_with(Instant::now);
        match ev {
            Event::Datum(d) => {
                self.came.insert(d.reference, Instant::now());
                self.datums.insert(d.reference, d.clone());
            }
            Event::Tiles(g) => {
                self.gone.tiles(&self.grid, g, Instant::now());
                self.grid = g.clone();
            }
            Event::Fps(ms) => self.tick = Some((*ms as f32 / 1000.0).clamp(0.005, 1.0)),
            Event::View(v) => {
                self.gone.atoms(&self.view, v, Instant::now());
                self.follow(v, Instant::now());
                self.view = v.clone();
                if let (Some(eye), Some(o), (true, _) | (_, true)) = (v.eye, v.origin, v.origin_axes) {
                    let size = |eye: u16, o: u16, map: u16| {
                        let n = 2 * (eye as i32 - o as i32) + 1;
                        (o > 1 && n > 0 && (map == 0 || o as i32 + n - 1 < map as i32)).then_some(n)
                    };
                    let map = self.grid.map;
                    self.screen.0 = size(eye.0, o.0, map.0).filter(|_| v.origin_axes.0).unwrap_or(self.screen.0);
                    self.screen.1 = size(eye.1, o.1, map.1).filter(|_| v.origin_axes.1).unwrap_or(self.screen.1);
                }
                // Slots are used again: what ran on an atom ends with it.
                let view = &self.view;
                self.animations.retain(|t, (a, _)| match t {
                    Target::Obj(n) => view.objs.get(n).is_some_and(|o| o.id == a.id),
                    Target::Mob(n) => view.mobs.get(n).is_some_and(|o| o.id == a.id),
                    _ => true,
                });
                self.flicks.retain(|t, (f, ..)| match t {
                    Target::Obj(n) => view.objs.get(n).is_some_and(|o| o.id == f.id),
                    Target::Mob(n) => view.mobs.get(n).is_some_and(|o| o.id == f.id),
                    _ => true,
                });
            }
            Event::Effect(Effect::Flick(f)) => drop(self.flicks.insert(f.target, (f.clone(), Instant::now(), None))),
            Event::Effect(Effect::Image { id, datum, place }) => drop(self.images.insert(*id, (*datum, *place))),
            Event::Effect(Effect::ImagesGone(ids)) => {
                for id in ids {
                    self.images.remove(id);
                    self.animations.remove(&Target::Image(*id));
                }
            }
            // Shaking of the whole screen (Client) is not drawn yet.
            Event::Effect(Effect::Animate(a)) if a.sequences.is_empty() || a.target == Target::Client => drop(self.animations.remove(&a.target)),
            Event::Effect(Effect::Animate(a)) => drop(self.animations.insert(a.target, (a.clone(), Instant::now()))),
            Event::File { id, data } => self.add_file(Loaded::new(*id, data.as_deref())),
            _ => {}
        }
    }

    pub fn add_file(&mut self, file: Loaded) {
        match file.0 {
            Content::Recipe(id, recipe) => drop(self.recipes.insert(id, recipe)),
            Content::Icon(id, icon) => self.add_icon(id, icon),
        }
        // Make what this file completes; the others wait.
        let icons = &self.icons;
        let made: Vec<_> = self.recipes.iter().filter_map(|(id, r)| Some((*id, r.cook(|f| icons.get(&f)?.as_ref())?))).collect();
        for (id, icon) in made {
            self.recipes.remove(&id);
            self.add_icon(id, Some(Sheet::new(icon)));
        }
    }

    fn add_icon(&mut self, id: u32, sheet: Option<Sheet>) {
        if self.ready.remove(&id).is_some() {
            *self.tinted.borrow_mut() = Tinted::default();
            *self.filtered.borrow_mut() = Filtered::default();
        }
        // A sheet is kept twice: the pixels and the colours multiplied by alpha.
        // Both copies are counted, so the limit is the memory it really takes.
        if let Some(old) = self.icons.get(&id).and_then(|s| s.as_ref()) {
            self.sheet_bytes -= old.pixels().len() * 2;
        }
        let bytes = sheet.as_ref().map_or(0, |s| s.icon.pixels().len() * 2);
        self.sheet_bytes += bytes;
        let (icon, ready) = sheet.map(|s| (s.icon, s.ready)).unzip();
        self.ready.extend(ready.map(|r| (id, r)));
        self.icons.insert(id, icon);
        if bytes > 0 {
            self.used.borrow_mut().insert(id, Instant::now());
        }
    }

    /// Throw out the sheets no picture has wanted for the longest, until the
    /// limit is met again. A sheet thrown out that no picture wants is not
    /// asked for again until one does ([`LiveModel::missing_files`]): the
    /// server has files for things this client never draws — the parallax
    /// screens are pictures of whole z-levels, 162 MB unpacked each — and
    /// asking for those over and over would be worse than drawing without.
    ///
    /// Sheets a picture wants keep their place: they were wanted a moment ago,
    /// so they sort last. Only when everything held is wanted and the wanted
    /// itself is past the limit does a wanted sheet go; it is then asked for
    /// again and comes back a step later.
    pub fn evict_icons(&mut self) {
        if self.icon_cap == 0 || self.sheet_bytes <= self.icon_cap {
            return;
        }
        // Every sheet gets a stamp when it arrives and when a picture wants it,
        // so there should not be one without; if there is, it is kept (thrown out last).
        let mut victims: Vec<(u32, Instant)> = self.icons.iter()
            .filter(|(_, s)| s.is_some())
            .map(|(id, _)| (*id, self.used.borrow().get(id).copied().unwrap_or_else(Instant::now)))
            .collect();
        victims.sort_by_key(|(_, when)| *when);
        for (id, _) in victims {
            if self.sheet_bytes <= self.icon_cap {
                break;
            }
            let Some(sheet) = self.icons.get(&id).and_then(|s| s.as_ref()) else { continue };
            let bytes = sheet.pixels().len() * 2;
            self.icons.remove(&id);
            self.ready.remove(&id);
            self.used.borrow_mut().remove(&id);
            self.sheet_bytes -= bytes;
            if !self.wanted.borrow().contains(&id) {
                self.cold.insert(id);
            }
        }
    }

    /// Remember what the pictures being composed want, so their sheets are kept
    /// and asked for again if thrown out. Once per picture, for every sprite.
    fn note_wanted(&self, sprites: &[Sprite<'_>]) {
        // Far from the limit it does not matter who is used, and a small machine has better things to do.
        if self.icon_cap == 0 || self.sheet_bytes < self.icon_cap / 2 {
            return;
        }
        let now = Instant::now();
        let mut used = self.used.borrow_mut();
        let mut wanted = self.wanted.borrow_mut();
        wanted.clear();
        for s in sprites {
            for id in s.d.icon_file.into_iter().chain(s.d.filters.iter().filter_map(filters::mask_icon)) {
                used.insert(id, now);
                wanted.insert(id);
            }
        }
    }

    /// Begin the glides of what moves with the change to `new`.
    fn follow(&mut self, new: &View, now: Instant) {
        let by = |a: (u16, u16), b: (u16, u16)| (b.0 as i32 - a.0 as i32, b.1 as i32 - a.1 as i32);
        let tick = self.tick.unwrap_or(0.1);
        let eye = self.view.eye.zip(new.eye).filter(|(a, b)| a != b);
        if let (Some(_), Some(c)) = (eye, &self.camera) {
            self.late.step(c, now);
        }
        let slack = self.late.slack();
        let mut leader = None;
        for (old, new, target) in [(&self.view.objs, &new.objs, Target::Obj as fn(u32) -> Target), (&self.view.mobs, &new.mobs, Target::Mob)] {
            for (&slot, b) in new {
                let Some(a) = old.get(&slot) else { continue };
                if (a.x, a.y, a.z, a.id) == (b.x, b.y, b.z, b.id) {
                    continue;
                }
                let target = target(slot);
                let d = self.datums.get(&b.datum);
                // animate_movement: c000 is NO_STEPS
                let steps = a.id == b.id && a.z == b.z && a.on_map() && b.on_map() && d.is_some_and(|d| d.bits & 0xc000 != 0xc000);
                let pace = Pace { glide_size: d.map_or(0.0, |d| d.glide_size), long: d.is_some_and(|d| d.appearance_flags() & 1 != 0), tick, slack };
                let glide = Some(()).filter(|_| steps).and_then(|_| Glide::step(self.glides.get(&target), by((a.x, a.y), (b.x, b.y)), pace, now));
                match glide {
                    Some(g) => drop(self.glides.insert(target, g)),
                    None => drop(self.glides.remove(&target)),
                }
                // Whoever goes the way of the eye takes the camera along; a mob before its vehicle.
                if eye == Some(((a.x, a.y), (b.x, b.y))) {
                    leader = Some(glide);
                }
            }
        }
        self.glides.retain(|t, _| match t {
            Target::Obj(n) => new.objs.contains_key(n),
            Target::Mob(n) => new.mobs.contains_key(n),
            _ => false,
        });
        if let Some((a, b)) = eye {
            let own = self.client.and_then(|d| self.datums.get(&d)).map_or(0.0, |d| d.glide_size);
            let pace = Pace { glide_size: own, long: false, tick, slack };
            self.camera = leader.filter(|_| own <= 0.0).unwrap_or_else(|| Glide::step(self.camera.as_ref(), by(a, b), pace, now));
        }
    }

    /// Forget what is over, and say what goes on.
    pub fn motion(&mut self) -> Motion {
        let now = Instant::now();
        if self.gone.last.is_some_and(|t| now.duration_since(t) > GONE_FOR) && self.camera.as_ref().is_none_or(|c| c.over(now)) {
            self.gone = Gone::default();
        }
        self.animations.retain(|_, (a, came)| {
            let t = came.elapsed().as_secs_f32() * 10.0;
            !a.sequences.iter().all(|s| s.over(t))
        });
        let now = Instant::now();
        self.glides.retain(|_, g| !g.old(now));
        // Those that begin or end now change the picture.
        let mut flicks = std::mem::take(&mut self.flicks);
        let mut changed = false;
        flicks.retain(|t, (f, came, began)| {
            let keep = match (self.flicked(*t, f), &began) {
                (Some((_, length)), Some(b)) => now.duration_since(*b).as_secs_f32() * 10.0 < length,
                (Some(_), None) => {
                    *began = Some(now);
                    changed = true;
                    true
                }
                (None, Some(_)) => false,
                (None, None) => return now.duration_since(*came).as_secs_f32() < 3.0,
            };
            changed |= !keep;
            keep
        });
        self.flicks = flicks;
        if self.glides.values().chain(&self.camera).any(|g| !g.over(now)) {
            Motion::Gliding
        } else if !changed && self.animations.is_empty() && self.next_frame.get().is_none_or(|t| t > now) {
            Motion::Still
        } else {
            Motion::Animated
        }
    }

    /// Seconds per server tick (0x37), as last announced; `None` until one arrives.
    pub fn tick_secs(&self) -> Option<f32> {
        self.tick
    }

    /// Where the middle of the picture is, in pixels of the whole map.
    pub fn center(&self) -> (i32, i32) {
        let (eye, c) = (self.view.eye.unwrap_or_default(), self.moving().camera);
        (eye.0 as i32 * 32 + c.0, eye.1 as i32 * 32 + c.1)
    }

    /// Which frame of its icon it shows now.
    fn frame_now(&self, s: &Sprite, state: &byond_icons::State) -> u32 {
        if self.frozen || state.frames < 2 {
            return 0;
        }
        let now = Instant::now();
        let since = if state.loops > 0 { self.came.get(&s.d.reference) } else { self.start.as_ref() };
        let (frame, stays) = state.frame_at(s.flick.unwrap_or_else(|| since.map_or(0.0, |t| now.duration_since(*t).as_secs_f32() * 10.0)));
        if let Some(s) = stays {
            let next = now + std::time::Duration::from_secs_f32(s / 10.0);
            self.next_frame.set(Some(self.next_frame.get().map_or(next, |t| t.min(next))));
        }
        frame
    }

    fn moving(&self) -> Moving {
        let now = self.shown_at.unwrap_or_else(Instant::now);
        let px = |g: &Glide| {
            let (x, y) = g.offset(now);
            (x.round() as i32, y.round() as i32)
        };
        let mut looks: HashMap<_, _> = self.animations.iter().filter_map(|(target, (a, came))| Some((*target, self.look(*target, &a.sequences, now.duration_since(*came).as_secs_f32() * 10.0)?))).collect();
        let mut flicks = HashMap::default();
        for (target, (f, _, began)) in &self.flicks {
            let (Some(began), Some((state, _))) = (began, self.flicked(*target, f)) else { continue };
            let Some(mut d) = looks.remove(target).or_else(|| self.plain(*target)) else { continue };
            (d.icon_state, d.icon_file) = (state, f.file.or(d.icon_file));
            looks.insert(*target, d);
            flicks.insert(*target, now.duration_since(*began).as_secs_f32() * 10.0);
        }
        Moving {
            looks,
            flicks,
            shifts: self.glides.iter().map(|(t, g)| (*t, px(g))).filter(|(_, s)| *s != (0, 0)).collect(),
            camera: self.camera.as_ref().map_or((0, 0), px),
        }
    }

    /// `target` as its animations have it `t` tenths of a second after they came. Each changes only
    /// what differs between its steps, so that those in parallel add up.
    fn look(&self, target: Target, sequences: &[Sequence], t: f32) -> Option<DatumFrame> {
        let mut d = self.plain(target)?;
        for s in sequences {
            let Some((step, x)) = s.at(t) else { continue };
            let (Some(from), Some(to)) = (self.datums.get(&step.from), self.datums.get(&step.to)) else { continue };
            let ends = || s.steps.iter().filter_map(|s| Some((self.datums.get(&s.from)?, self.datums.get(&s.to)?)));
            let mix = |a: f32, b: f32| a + (b - a) * x;
            for i in 0..4 {
                if ends().any(|(a, b)| a.pixel[i] != b.pixel[i]) {
                    d.pixel[i] = mix(from.pixel[i].into(), to.pixel[i].into()).round() as i16;
                }
                if ends().any(|(a, b)| a.color[i] != b.color[i]) {
                    d.color[i] = mix(from.color[i].into(), to.color[i].into()).round().clamp(0.0, 255.0) as u8;
                }
            }
            if ends().any(|(a, b)| a.matrix != b.matrix) {
                // The identity: no colour matrix.
                let of = |d: &DatumFrame| d.matrix.unwrap_or(std::array::from_fn(|i| (i < 16 && i % 5 == 0) as u8 as f32));
                let (a, b) = (of(from), of(to));
                d.matrix = Some(std::array::from_fn(|i| mix(a[i], b[i])));
            }
            if ends().any(|(a, b)| a.transform != b.transform) {
                let of = |d: &DatumFrame| d.transform.unwrap_or(affine::SAME);
                d.transform = Some(affine::between(&of(from), &of(to), x));
            }
            // What cannot be half one and half the other changes at the start.
            if ends().any(|(a, b)| a.icon_state != b.icon_state || a.icon_file != b.icon_file) {
                (d.icon_state, d.icon_file) = (to.icon_state.clone(), to.icon_file);
            }
            if ends().any(|(a, b)| a.maptext != b.maptext) {
                d.maptext = to.maptext.clone();
            }
        }
        Some(d)
    }

    /// `target` as it is, with its own pixel offsets.
    fn plain(&self, target: Target) -> Option<DatumFrame> {
        let (datum, pixel) = match target {
            Target::Obj(n) => self.view.objs.get(&n).map(|a| (a.datum, Some(a.pixel)))?,
            Target::Mob(n) => self.view.mobs.get(&n).map(|a| (a.datum, Some(a.pixel)))?,
            Target::Image(n) => (self.images.get(&n)?.0, None),
            Target::Turf(n) => (*self.grid.turfs.get(&self.tile(n)?)?, None),
            Target::Client => return None,
        };
        let mut d = self.datums.get(&datum)?.clone();
        d.pixel = pixel.unwrap_or(d.pixel);
        Some(d)
    }

    /// The state that a flick shows and how long it plays; `None` if there is none, or not yet.
    fn flicked(&self, target: Target, f: &Flick) -> Option<(String, f32)> {
        let d = self.plain(target)?;
        let icon = self.icons.get(&f.file.or(d.icon_file)?)?.as_ref()?;
        let name = f.state.clone().unwrap_or(d.icon_state);
        let length = icon.state(&name)?.length();
        Some((name, length))
    }

    /// The state of `icon` that `s` shows: the one for moving things while it glides.
    fn state_of<'i>(&self, s: &Sprite, icon: &'i Icon) -> Option<&'i byond_icons::State> {
        let moving = || icon.moving_state(&s.d.icon_state);
        s.gliding.then(moving).flatten().or_else(|| crate::pick_state(icon, &s.d.icon_state))
    }

    /// The tile of a turf's number.
    fn tile(&self, n: u32) -> Option<(u16, u16)> {
        let w = self.grid.map.0 as u32;
        Some((n.checked_rem(w)? as u16, (n / w).try_into().ok()?))
    }

    fn text(&self, d: &DatumFrame) -> Option<Rc<Text>> {
        if d.maptext.is_empty() {
            return None;
        }
        let mut texts = self.texts.borrow_mut();
        let key = (d.maptext.clone(), [d.maptext_box[0], d.maptext_box[1]]);
        if let Some(t) = texts.get(&key) {
            return t.clone();
        }
        if texts.len() >= 400 {
            texts.clear(); // clocks and counters
        }
        let t = maptext::paint(&key.0, key.1[0], key.1[1]).map(|p| Rc::new(Text { ready: Pixels::new(premultiply(&p.rgba)), w: p.w, h: p.h, rgba: p.rgba }));
        texts.insert(key, t.clone());
        t
    }

    /// [`affine::bend`] on a canvas `high` pixels high with one to a game pixel. The camera moves by whole pixels, so
    /// what stands still in the world stays the same picture.
    fn turned(&self, from: Option<(u64, usize)>, px: &[[u8; 4]], stride: usize, size: (u32, u32), place: (i32, i32), m: &affine::Affine, high: i32) -> Option<Placed> {
        let (x, y) = affine::at(m, place.0 as f32, place.1 as f32);
        let reach = |a: f32, b: f32| a.abs() * size.0 as f32 + b.abs() * size.1 as f32;
        let reach = reach(m[0], m[1]).max(reach(m[3], m[4]));
        if !(reach < 512.0 && x.abs() < 1e5 && y.abs() < 1e5) {
            return None;
        }
        let split = |v: f32| ((v * 256.0).round() as i32).div_euclid(256);
        let rest = |v: f32| ((v * 256.0).round() as i32).rem_euclid(256);
        let key = TurnKey { from: from?, size, turn: [m[0], m[1], m[3], m[4]].map(f32::to_bits), between: (rest(x), rest(y)) };
        let mut all = self.turned.borrow_mut();
        let found = all.pieces.get(&key).cloned();
        let piece = match found {
            Some(p) => {
                p.again.set(true);
                p
            }
            None => {
                // On a canvas of its own, with its corner in the middle.
                let half = reach.ceil() as i32 + 2;
                let to = [m[0], m[1], half as f32 + key.between.0 as f32 / 256.0, m[3], m[4], half as f32 + key.between.1 as f32 / 256.0];
                let b = affine::bend(px, stride, size, (0, 0), &to, (2 * half as u32, 2 * half as u32), 1.0)?;
                if all.size + b.px.len() > MAX_TINTED / 4 {
                    *all = Turned::default();
                }
                all.size += b.px.len();
                let p = Rc::new(TurnedPiece { px: Rc::new(Pixels::new(b.px)), size: b.size, at: (b.at.0 - half, b.at.1 - half), again: Cell::new(false) });
                all.pieces.insert(key, p.clone());
                p
            }
        };
        Some(Placed { px: piece.px.clone(), key: piece.px.key(0).filter(|_| piece.again.get()), size: piece.size, at: (piece.at.0 + split(x), piece.at.1 + high - split(y)) })
    }

    /// The piece of `icon` that `s` shows, recoloured; `None` if it needs no recolouring.
    fn tint(&self, s: &Sprite) -> Option<Rc<Pixels>> {
        let file = s.d.icon_file.filter(|_| s.color != [255; 4] || s.d.matrix.is_some())?;
        let icon = self.icons.get(&file)?.as_ref()?;
        let state = self.state_of(s, icon)?;
        let f = icon.frame(state, crate::dmi_dir(s.dir, state.dirs), self.frame_now(s, state));
        let first = (f.y * icon.sheet_width + f.x) as usize;
        let key = Tint { file, first, color: s.color, matrix: s.d.matrix.map(|m| m.map(f32::to_bits)) };
        let mut t = self.tinted.borrow_mut();
        if let Some(p) = t.pieces.get(&key) {
            return Some(p.clone());
        }
        let made: Vec<_> = icon.crop(&f).chunks_exact(4).map(|p| tinted([p[0], p[1], p[2], p[3]], s.color, s.d.matrix.as_ref())).collect();
        if t.size + made.len() > MAX_TINTED {
            *t = Tinted::default();
        }
        t.size += made.len();
        let made = Rc::new(Pixels::new(made));
        t.pieces.insert(key, made.clone());
        Some(made)
    }

    /// `s` with its filters, which reach past its edges; `None` if it has none that we know.
    /// They work on the icon and the text together, and the colour comes after them.
    fn filtered(&self, s: &Sprite, text: Option<&Text>) -> Option<Rc<Made>> {
        if !s.d.filters.iter().any(filters::known) || (s.color[3] == 0 && s.d.matrix.is_none()) {
            return None;
        }
        let icon = s.d.icon_file.and_then(|i| Some((i, self.icons.get(&i)?.as_ref()?))).and_then(|(id, i)| {
            let state = self.state_of(s, i)?;
            Some((id, i, i.frame(state, crate::dmi_dir(s.dir, state.dirs), self.frame_now(s, state))))
        });
        if icon.is_none() && text.is_none() {
            return None;
        }
        let key = FilterKey {
            icon: icon.as_ref().map(|(id, i, f)| (*id, (f.y * i.sheet_width + f.x) as usize)),
            text: text.map(|_| (s.d.maptext.clone(), s.d.maptext_box)),
            color: s.color,
            matrix: s.d.matrix.map(|m| m.map(f32::to_bits)),
            filters: format!("{:?}", s.d.filters),
        };
        if let Some(m) = self.filtered.borrow().pieces.get(&key) {
            return Some(m.clone());
        }
        let whole = |id: u32| {
            let i = self.icons.get(&id)?.as_ref()?;
            let state = i.state("").or_else(|| i.states.first())?;
            let f = i.frame(state, 0, 0);
            Some(Pic::new(f.width as i32, f.height as i32, premultiply(&i.crop(&f))))
        };
        let mut pic = match &icon {
            Some((_, i, f)) => Pic::new(f.width as i32, f.height as i32, premultiply(&i.crop(f))),
            None => Pic::new(0, 0, vec![]),
        };
        let height = pic.h;
        if let Some(t) = text {
            let at = (s.d.maptext_box[2] as i32, height - s.d.maptext_box[3] as i32 - t.h as i32);
            pic = pic.cover(&Pic::new(t.w as i32, t.h as i32, t.ready.to_vec()), at);
        }
        // A mask whose file is still on its way: not kept.
        let waiting = s.d.filters.iter().filter_map(filters::mask_icon).any(|i| !matches!(self.icons.get(&i), Some(Some(_))));
        let mut pic = pic.apply(&s.d.filters, whole);
        if s.color != [255; 4] || s.d.matrix.is_some() {
            pic.px.iter_mut().for_each(|p| *p = tinted(plain(*p), s.color, s.d.matrix.as_ref()));
        }
        let made = Rc::new(Made { size: (pic.w as u32, pic.h as u32), at: (pic.left, height - pic.top - pic.h), px: Pixels::new(pic.px) });
        if !waiting {
            let mut all = self.filtered.borrow_mut();
            if all.size + made.px.len() > MAX_TINTED {
                *all = Filtered::default();
            }
            all.size += made.px.len();
            all.pieces.insert(key, made.clone());
        }
        Some(made)
    }

    fn obj(&self, n: u32) -> Option<&Atom> {
        if n & GONE != 0 { &self.gone.objs } else { &self.view.objs }.get(&n)
    }

    fn mob(&self, n: u32) -> Option<&Atom> {
        if n & GONE != 0 { &self.gone.mobs } else { &self.view.mobs }.get(&n)
    }

    /// Files that known appearances need and nobody has asked for yet: pass them
    /// to `GameSession::request_files`. Sheets thrown out by [`LiveModel::evict_icons`]
    /// are not asked for again until a picture wants them, a recipe needs them to
    /// be cooked, or a flick still plays them.
    pub fn missing_files(&mut self) -> Vec<u32> {
        if !self.cold.is_empty() {
            let keep: HashSet<u32> = self.wanted.borrow().iter().copied()
                .chain(self.recipes.values().flat_map(Recipe::files))
                .chain(self.flicks.values().filter_map(|f| f.0.file))
                .collect();
            self.cold.retain(|i| !keep.contains(i));
        }
        let mut ids: Vec<u32> = self.datums.values().flat_map(|d| d.icon_file.into_iter().chain(d.filters.iter().filter_map(filters::mask_icon))).chain(self.flicks.values().filter_map(|f| f.0.file)).chain(self.recipes.values().flat_map(Recipe::files)).filter(|i| !self.icons.contains_key(i) && !self.cold.contains(i)).collect();
        ids.sort_unstable();
        ids.dedup();
        self.icons.extend(ids.iter().map(|&i| (i, None)));
        ids
    }

    /// Light and other layers that only change how things look: their master ignores the mouse.
    fn passed(&self) -> Vec<i16> {
        self.masters().filter(|m| m.mouse_opacity() == 0).filter_map(|m| m.plane).collect()
    }

    /// How something looks by itself, with its overlays, for a menu.
    /// A picture that the chip has finished since.
    pub fn painted(&self) -> Option<(ss13_draw::Done, u32, u32)> {
        self.gpu.borrow_mut().as_mut()?.finished(false)
    }

    /// Of the picture, in pixels.
    pub fn size(&self, tile: u32) -> (u32, u32) {
        self.bounds().map_or((0, 0), |b| ((b.2 - b.0 + 1) as u32 * tile, (b.3 - b.1 + 1) as u32 * tile))
    }

    /// In which size [`LiveModel::painted`] gives the pictures; `None`: as they are.
    pub fn show_as(&self, size: Option<(u32, u32)>) {
        if let Some(g) = self.gpu.borrow_mut().as_mut() {
            g.shown = size;
        }
    }

    /// Is there a chip that paints?
    pub fn has_gpu(&self) -> bool {
        self.gpu.borrow().is_some()
    }

    /// What the server wants to know of the mouse on it: moves onto and off it, and moves within it.
    pub fn hovers(&self, r: Ref) -> (bool, bool) {
        let datum = match r {
            Ref::Obj(n) => self.view.objs.get(&n).map(|a| a.datum),
            Ref::Mob(n) => self.view.mobs.get(&n).map(|a| a.datum),
            Ref::Turf(n) => byond_protocol::command::turf_ref_tile(n).and_then(|t| self.grid.turfs.get(&t).copied()),
            _ => None,
        };
        let bits = datum.and_then(|d| self.datums.get(&d)).map_or(0, |d| d.bits);
        (bits & 0x800 != 0, bits & 0x80000 != 0)
    }

    /// Leave the finished pictures in the chip's memory, if it can.
    pub fn share(&self) -> bool {
        self.gpu.borrow_mut().as_mut().is_some_and(|g| {
            g.share = g.can_share;
            g.share
        })
    }

    /// Why no picture can be begun now.
    pub fn why_busy(&self) -> &'static str {
        self.gpu.borrow().as_ref().and_then(|g| g.why_busy()).unwrap_or("no longer")
    }

    /// When what happened to the last picture.
    pub fn journey(&self) -> String {
        self.gpu.borrow().as_ref().map_or(String::new(), |g| g.journey.clone())
    }

    /// How long the last one took to fetch.
    pub fn fetching(&self) -> std::time::Duration {
        self.gpu.borrow().as_ref().map_or(std::time::Duration::ZERO, |g| g.fetching)
    }

    /// It has enough to do.
    pub fn painting(&self) -> bool {
        self.gpu.borrow().as_ref().is_some_and(|g| g.busy())
    }

    /// Let the graphics chip paint, as `SS13_DRAW` says: `gl`, `vulkan`, `cpu`, or nothing for OpenGL if there is a
    /// real chip. Says who paints.
    pub fn use_gpu(&self) -> String {
        let how = std::env::var("SS13_DRAW").unwrap_or_default();
        let api = match how.as_str() {
            "cpu" => return "the processor".into(),
            "vulkan" => ss13_draw::Api::Vulkan,
            _ => ss13_draw::Api::OpenGl,
        };
        match ss13_draw::Gpu::new(api, !how.is_empty()) {
            Ok(g) => {
                let name = g.name().to_string();
                let mut g = g;
                // SS13_SHADOWS: fine or quick, else what suits the chip.
                match std::env::var("SS13_SHADOWS").as_deref() {
                    Ok("fine") => g.quick = false,
                    Ok("quick") => g.quick = true,
                    _ => {}
                }
                *self.gpu.borrow_mut() = Some(g);
                name
            }
            Err(e) => format!("the processor: {e}"),
        }
    }

    fn portrait(&self, d: &DatumFrame, dir: u8) -> Option<(Vec<u8>, u32, u32)> {
        let who = Ref::Null;
        let me = Sprite { d, who, dir, at: (0, 0), color: [255; 4], plane: 0, layer: 0.0, turn: None, flick: None, gliding: false, gone: false, hud: false, always: false };
        let mut parts = vec![];
        self.stack(d, &me, 0, &mut parts);
        let through = self.passed();
        parts.retain(|s| !through.contains(&s.plane));
        let (w, h) = d.icon_file.and_then(|i| self.icons.get(&i)?.as_ref()).map_or((32, 32), |i| (i.width, i.height));
        let mut out = vec![0u8; (w * h * 4) as usize];
        for s in parts {
            let Some((icon, state)) = s.d.icon_file.and_then(|i| self.icons.get(&i)?.as_ref()).and_then(|i| Some((i, self.state_of(&s, i)?))) else { continue };
            let f = icon.frame(state, crate::dmi_dir(s.dir, state.dirs), 0);
            for y in 0..f.height {
                for x in 0..f.width {
                    let (tx, ty) = (x as i32 + s.at.0, h as i32 - s.at.1 - f.height as i32 + y as i32);
                    if !(0..w as i32).contains(&tx) || !(0..h as i32).contains(&ty) {
                        continue;
                    }
                    let from = (((f.y + y) * icon.sheet_width + f.x + x) * 4) as usize;
                    let Some(p) = icon.pixels().get(from..from + 4) else { continue };
                    let to = ((ty as u32 * w + tx as u32) * 4) as usize;
                    let a = p[3] as u32 * s.color[3] as u32 / 255;
                    let under = out[to + 3] as u32 * (255 - a) / 255;
                    if a + under == 0 {
                        continue;
                    }
                    for k in 0..3 {
                        out[to + k] = ((p[k] as u32 * s.color[k] as u32 / 255 * a + out[to + k] as u32 * under) / (a + under)) as u8;
                    }
                    out[to + 3] = (a + under) as u8;
                }
            }
        }
        out.iter().skip(3).step_by(4).any(|a| *a > 0).then_some((out, w, h))
    }

    /// Where the menu's things are, seen from our mob: see [`byond_protocol::command::Spot`].
    pub fn spot(&self, src: Ref, my_mob: Option<u32>) -> Option<byond_protocol::command::Spot> {
        let b = self.view_bounds()?;
        let me = my_mob.and_then(|m| self.view.mobs.get(&m)).filter(|a| a.on_map()).map(|a| (a.x, a.y)).or(self.view.eye)?;
        let place = match src {
            Ref::Obj(n) => self.view.objs.get(&n).filter(|a| a.on_map()).map(|a| (a.x, a.y)),
            Ref::Mob(n) => self.view.mobs.get(&n).filter(|a| a.on_map()).map(|a| (a.x, a.y)),
            Ref::Turf(t) => byond_protocol::command::turf_ref_tile(t),
            _ => None,
        };
        let me = (me.0 as i32, me.1 as i32);
        Some(byond_protocol::command::Spot {
            src,
            away: place.map(|p| (p.0 as i32 - me.0, p.1 as i32 - me.1)),
            myself: matches!(src, Ref::Mob(n) if Some(n) == my_mob),
            seen: (me.0 - b.0, b.2 - me.0, me.1 - b.1, b.3 - me.1),
        })
    }

    /// Left, bottom, right and top tile of the picture: [`LiveModel::view_bounds`], and room for the screen objects beside
    /// the view (a pod's buttons are above it). BYOND enlarges the map for them too; the world stays in the view.
    pub fn bounds(&self) -> Option<(i32, i32, i32, i32)> {
        let v = self.view_bounds()?;
        let size = (v.2 - v.0 + 1, v.3 - v.1 + 1);
        let more = self.view.objs.iter().filter(|(slot, a)| !a.on_map() && self.view.on_screen(**slot)).filter_map(|(_, a)| self.datums.get(&a.datum)).map(|d| crate::screen_loc::outside(&d.screen_loc, size)).fold([0; 4], |m, o| std::array::from_fn(|i| m[i].max(o[i])));
        Some((v.0 - more[0], v.1 - more[1], v.2 + more[2], v.3 + more[3]))
    }

    /// Left, bottom, right and top tile in view; `None` before the server
    /// has said where the eye is.
    pub fn view_bounds(&self) -> Option<(i32, i32, i32, i32)> {
        let (ex, ey) = self.view.eye.map(|(x, y)| (x as i32, y as i32))?;
        let axis = |eye: i32, origin: Option<u16>, seen: i32, radius: i32, map: i32| {
            let size = if seen > 0 { seen } else { 2 * radius + 1 };
            match origin.map(i32::from) {
                // Never told: around the eye.
                None => (eye - size / 2, eye - size / 2 + size - 1),
                // The server stops the screen at the edge of the map; the eye is then off its centre
                // (found by Qwen4, walkworld 2026-12-31: eye (9,2), origin (2,0)).
                Some(o) if o <= 1 && 2 * (eye - o) + 1 < size => (o, o + size - 1),
                Some(o) if seen > 0 && 2 * (eye - o) + 1 > size && o + size - 1 == map => (o, map),
                Some(o) => (o, 2 * eye - o),
            }
        };
        let (o, told) = (self.view.origin, self.view.origin_axes);
        let x = axis(ex, o.map(|o| o.0).filter(|_| told.0), self.screen.0, RADIUS.0, self.grid.map.0.into());
        let y = axis(ey, o.map(|o| o.1).filter(|_| told.1), self.screen.1, RADIUS.1, self.grid.map.1.into());
        Some((x.0, y.0, x.1, y.1))
    }

    /// Every sprite of the picture, bottom first.
    fn sprites<'a>(&'a self, bounds: (i32, i32, i32, i32), moving: &'a Moving, field: Option<&'a Field>) -> Vec<Sprite<'a>> {
        *self.sources.borrow_mut() = None;
        let (x0, y0, x1, y1) = self.view_bounds().unwrap_or(bounds);
        let (left, low) = (bounds.0, bounds.1);
        let on_atoms = self.images.iter().fold(HashMap::<Target, Vec<u32>>::default(), |mut m, (&id, &(_, on))| {
            m.entry(on).or_default().push(id);
            m
        });
        let scene = Scene { model: self, moving, images: on_atoms, field, corner: (left * 32 + moving.camera.0, low * 32 + moving.camera.1) };
        let blank = |d, who, at| Sprite { d, who, dir: d.dir, at, color: [255; 4], plane: 0, layer: 0.0, turn: None, flick: None, gliding: false, gone: false, hud: false, always: false };
        // Two tiles beyond the edge: larger icons reach into the picture.
        let near = |x: u16, y: u16| (x0 - 2..=x1 + 2).contains(&(x as i32)) && (y0 - 2..=y1 + 2).contains(&(y as i32));
        let at = |x: u16, y: u16, p: [i16; 4]| shift(((x as i32 - left) * 32 - moving.camera.0, (y as i32 - low) * 32 - moving.camera.1), p);
        let mut out = Vec::with_capacity(self.many.get() + 64);
        // The server tells of floors a few tiles further than of atoms, lights among them.
        let seen = |x: u16, y: u16| (x0..=x1).contains(&(x as i32)) && (y0..=y1).contains(&(y as i32));
        // Only while the camera is still coming from there.
        let gone = Some(&self.gone).filter(|_| moving.camera != (0, 0));
        let gone_turfs = || gone.into_iter().flat_map(|g| &g.turfs);
        for (&(x, y), i) in self.grid.areas.iter().chain(gone_turfs().filter_map(|(at, t)| Some((at, t.1.as_ref()?)))).filter(|(&(x, y), _)| near(x, y)) {
            if let Some(d) = self.grid.area_datums.get(i).and_then(|r| self.datums.get(r)) {
                let (from, on) = (out.len(), blank(d, Ref::Null, at(x, y, [0; 4])));
                self.stack(d, &on, 0, &mut out);
                scene.hide(Kind::Turf, (x.into(), y.into()), on.at, from, &mut out);
            }
        }
        for ((&(x, y), r), left) in self.grid.turfs.iter().map(|t| (t, false)).chain(gone_turfs().map(|(at, t)| ((at, &t.0), true))).filter(|((&(x, y), _), _)| near(x, y)) {
            let number = y as u32 * self.grid.map.0 as u32 + x as u32;
            let turf = Target::Turf(number);
            if let Some(d) = moving.looks.get(&turf).or_else(|| self.datums.get(r)) {
                let s = Sprite { flick: moving.flicks.get(&turf).copied(), gone: left, ..blank(d, Ref::Turf(byond_protocol::command::turf_ref(x as i32, y as i32)), at(x, y, d.pixel)) };
                let from = out.len();
                let me = self.stack(d, &s, 0, &mut out);
                scene.hide(Kind::Turf, (x.into(), y.into()), at(x, y, [0; 4]), from, &mut out);
                if let Some(me) = me {
                    let vis = self.view.tile_vis.get(&(x, y)).filter(|_| !left).or_else(|| gone.filter(|_| !seen(x, y))?.vis.get(&(x, y)));
                    scene.images(turf, Some((x.into(), y.into())), &me, &mut out);
                    scene.vis(vis.map_or(&[], Vec::as_slice), Some((x.into(), y.into())), &me, 0, &mut out);
                }
            }
        }
        let mut layers = vec![(&self.view.objs, Target::Obj as fn(u32) -> Target, 0), (&self.view.mobs, Target::Mob, 0)];
        if let Some(g) = gone {
            layers.splice(0..0, [(&g.objs, Target::Obj as fn(u32) -> Target, GONE), (&g.mobs, Target::Mob, GONE)]);
        }
        for (atoms, who, mark) in layers {
            // What went away where we still look is really gone.
            let mut order: Vec<_> = atoms.iter().filter(|(_, a)| a.on_map() && near(a.x, a.y) && (mark == 0 || !seen(a.x, a.y))).map(|(&slot, a)| {
                // How many atoms lie above it; the limit is for a damaged chain.
                let (mut depth, mut up) = (0, a.above);
                while let Some(next) = up.and_then(|s| atoms.get(&(s as u32 | mark))).filter(|_| depth < 1000) {
                    (depth, up) = (depth + 1, next.above);
                }
                (a, depth, slot)
            }).collect();
            order.sort_by_key(|&(_, depth, _)| std::cmp::Reverse(depth));
            for (a, _, slot) in order {
                scene.atom(who(slot), at(a.x, a.y, [0; 4]), Some((a.x.into(), a.y.into())), None, 0, &mut out);
            }
        }
        let size = (x1 - x0 + 1, y1 - y0 + 1);
        for (&slot, a) in self.view.objs.iter().filter(|(slot, a)| !a.on_map() && self.view.on_screen(**slot)) {
            // Plane masters (128) are not pictures themselves.
            if let Some(d) = self.datums.get(&a.datum).filter(|d| d.appearance_flags() & 128 == 0) {
                for p in crate::screen_loc::place(&d.screen_loc, size) {
                    scene.atom(Target::Obj(slot), (p.0 + (x0 - left) * 32, p.1 + (y0 - low) * 32), None, None, 0, &mut out);
                }
            }
        }
        self.many.set(out.len());
        // Planes that are only drawn for others to use, and by none that has anything in it.
        let used: HashSet<i16> = out.iter().map(|s| s.plane).collect();
        let masks: Vec<&str> = self.masters().filter(|m| used.contains(&m.plane.unwrap_or(0))).filter_map(mask_of).collect();
        let hidden: Vec<i16> = self.masters().filter(|m| m.render_target.starts_with('*') && !masks.contains(&m.render_target.as_str())).filter_map(|m| m.plane).collect();
        out.retain(|s| !hidden.contains(&s.plane));
        // The blackness goes between the world and the screen objects of plane 0.
        let black = field.is_some_and(|f| f.black().next().is_some());
        out.sort_by(|a, b| a.plane.cmp(&b.plane).then((black && a.plane == 0 && a.hud).cmp(&(black && b.plane == 0 && b.hud))).then(a.layer.total_cmp(&b.layer)));
        out
    }

    /// What our mob can see; `None` before the server has said, and then all is shown.
    fn field(&self, moving: &Moving) -> Option<Field> {
        let bounds = self.view_bounds()?;
        let (sight, eye) = (self.view.sight?, self.view.eye?);
        // Also the tiles that the camera still shows on its way.
        let (cx, cy) = moving.camera;
        let shown = (bounds.0 + cx.div_euclid(32).min(0), bounds.1 + cy.div_euclid(32).min(0), bounds.2 + (cx + 31).div_euclid(32).max(0), bounds.3 + (cy + 31).div_euclid(32).max(0));
        let corner = (shown.0 - sight::MARGIN, shown.1 - sight::MARGIN);
        let width = shown.2 - corner.0 + 1 + sight::MARGIN;
        let height = shown.3 - corner.1 + 1 + sight::MARGIN;
        // What stands on the tiles; those not known are walls.
        let mut tiles = vec![sight::Tile { opaque: true, ..sight::Tile::default() }; (width * height).max(0) as usize];
        let index = |x: u16, y: u16| {
            let (x, y) = (x as i32 - corner.0, y as i32 - corner.1);
            ((0..width).contains(&x) && (0..height).contains(&y)).then(|| (y * width + x) as usize)
        };
        let gone = Some(&self.gone).filter(|_| moving.camera != (0, 0));
        let bright = |area: Option<&u32>| area.and_then(|a| self.datums.get(self.grid.area_datums.get(a)?)).is_none_or(|d| d.luminosity > 0);
        for (&(x, y), (turf, area)) in gone.into_iter().flat_map(|g| &g.turfs).map(|(at, (t, a))| (at, (t, a.as_ref()))).chain(self.grid.turfs.iter().map(|(at, t)| (at, (t, self.grid.areas.get(at))))) {
            if let Some(i) = index(x, y) {
                let d = self.datums.get(turf);
                tiles[i] = sight::Tile { opaque: d.is_some_and(DatumFrame::opacity), glow: d.map_or(0, |d| d.luminosity), bright: bright(area) };
            }
        }
        let still = |a: &&Atom| !((bounds.0..=bounds.2).contains(&(a.x as i32)) && (bounds.1..=bounds.3).contains(&(a.y as i32)));
        let left = gone.into_iter().flat_map(|g| g.objs.values().chain(g.mobs.values())).filter(still);
        for a in self.view.objs.values().chain(self.view.mobs.values()).chain(left).filter(|a| a.on_map()) {
            if let Some((i, d)) = index(a.x, a.y).zip(self.datums.get(&a.datum)) {
                tiles[i].opaque |= d.opacity();
                tiles[i].glow = tiles[i].glow.max(d.luminosity);
            }
        }
        Some(Field::new((eye.0.into(), eye.1.into()), sight, self.view.see_in_dark, shown, |x, y| tiles[((y - corner.1) * width + x - corner.0) as usize]))
    }

    /// For [`EdgeCheck`]: which pixels are of tiles in sight.
    fn seen_pixels(&self, w: u32, h: u32) -> Vec<bool> {
        let moving = self.moving();
        let field = self.bounds().and_then(|b| Some((b, self.field(&moving)?)));
        let (cx, cy) = moving.camera;
        (0..(w * h) as i32).map(|i| (i % w as i32, h as i32 - 1 - i / w as i32)).map(|(x, y)| field.as_ref().is_none_or(|(b, f)| f.sees(b.0 + (x + cx).div_euclid(32), b.1 + (y + cy).div_euclid(32)))).collect()
    }

    /// The pixels a picture covers, relative to the same corner as `at`: left, bottom, right, top. `None` without a picture.
    fn covers(&self, s: &Sprite) -> Option<(i32, i32, i32, i32)> {
        let icon = s.d.icon_file.and_then(|i| self.icons.get(&i)?.as_ref()).map(|i| (s.at.0, s.at.1, i.width as i32, i.height as i32));
        let [_, _, x, y] = s.d.maptext_box.map(i32::from);
        let text = self.text(s.d).map(|t| (s.at.0 + x, s.at.1 + y, t.w as i32, t.h as i32));
        icon.into_iter().chain(text).filter(|b| b.2 > 0 && b.3 > 0).map(|(x, y, w, h)| {
            let Some(t) = &s.turn else { return (x, y, x + w - 1, y + h - 1) };
            let corners = [(x, y), (x + w, y), (x, y + h), (x + w, y + h)].map(|(x, y)| affine::at(t, x as f32, y as f32));
            let (low, high) = (|f: fn(&(f32, f32)) -> f32| corners.iter().map(f).fold(f32::MAX, f32::min).floor() as i32, |f: fn(&(f32, f32)) -> f32| corners.iter().map(f).fold(f32::MIN, f32::max).ceil() as i32);
            (low(|c| c.0), low(|c| c.1), high(|c| c.0).saturating_sub(1), high(|c| c.1).saturating_sub(1))
        }).reduce(join)
    }

    fn masters(&self) -> impl Iterator<Item = &DatumFrame> {
        self.view.objs.values().filter_map(|a| self.datums.get(&a.datum)).filter(|d| d.appearance_flags() & 128 != 0)
    }

    /// An appearance with its underlays and overlays. Those move, tint and sort with their owner
    /// unless they say otherwise. Gives back how it is drawn itself; `None` if it is not to be seen.
    fn stack<'a>(&'a self, d: &'a DatumFrame, on: &Sprite<'a>, depth: u32, out: &mut Vec<Sprite<'a>>) -> Option<Sprite<'a>> {
// `*name` render targets are only pictures for others to use.
        if d.invisibility > self.view.see_invisible && !on.always || d.render_target.starts_with('*') {
            return None;
        }
        // appearance_flags: RESET_COLOR 2, RESET_ALPHA 4
        let (keep_color, keep_alpha) = (d.appearance_flags() & 2 == 0, d.appearance_flags() & 4 == 0);
        let mut color = d.color;
        for i in 0..4 {
            if if i < 3 { keep_color } else { keep_alpha } {
                color[i] = (color[i] as u32 * on.color[i] as u32 / 255) as u8;
            }
        }
        // Turned about the middle of its icon; what is on it turns along, unless RESET_TRANSFORM 8.
        let whole = on.turn.filter(|_| d.appearance_flags() & 8 == 0);
        let own = d.transform.filter(|t| *t != affine::SAME).map(|t| {
            let size = d.icon_file.and_then(|i| self.icons.get(&i)?.as_ref()).map_or((32, 32), |i| (i.width, i.height));
            affine::about(&t, on.at.0 as f32 + size.0 as f32 / 2.0, on.at.1 as f32 + size.1 as f32 / 2.0)
        });
        let turn = match (whole, own) {
            (Some(a), Some(b)) => Some(affine::after(&a, &b)),
            (a, b) => a.or(b),
        };
        let me = Sprite { d, color, turn, plane: d.plane.unwrap_or(on.plane), layer: if d.layer < 0.0 { on.layer } else { d.layer }, ..*on };
        let part = |r: &u32, out: &mut Vec<Sprite<'a>>| {
            if let Some(o) = self.datums.get(r).filter(|_| depth < 8) {
                self.stack(o, &Sprite { dir: if o.fixed_dir() { o.dir } else { me.dir }, at: shift(me.at, o.pixel), flick: None, ..me }, depth + 1, out);
            }
        };
        d.underlays.iter().for_each(|r| part(r, out));
        // A copy of something else's picture (space behind the station).
        let copy = Some(&d.render_source).filter(|n| !n.is_empty()).and_then(|n| {
            let mut sources = self.sources.borrow_mut();
            let all = sources.get_or_insert_with(|| {
                let mut m = HashMap::default();
                for a in self.view.objs.values() {
                    if let Some(d) = self.datums.get(&a.datum).filter(|d| !d.render_target.is_empty() && d.appearance_flags() & 128 == 0) {
                        m.entry(d.render_target.clone()).or_insert(a.datum);
                    }
                }
                m
            });
            self.datums.get(all.get(n)?)
        });
        out.push(match copy {
            Some(of) => Sprite { d: of, dir: of.dir, color: std::array::from_fn(|i| (me.color[i] as u32 * of.color[i] as u32 / 255) as u8), ..me },
            None => me,
        });
        d.overlays.iter().for_each(|r| part(r, out));
        Some(me)
    }
}

/// `at` moved by pixel_x, _y, _w, _z.
fn shift(at: (i32, i32), p: [i16; 4]) -> (i32, i32) {
    (at.0 + p[0] as i32 + p[2] as i32, at.1 + p[1] as i32 + p[3] as i32)
}

fn join(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))
}

/// One picture in the making: the model, what is animated, and the images on each thing.
struct Scene<'a> {
    model: &'a LiveModel,
    moving: &'a Moving,
    images: HashMap<Target, Vec<u32>>,
    field: Option<&'a Field>,
    /// The left bottom corner of the picture in pixels of the map.
    corner: (i32, i32),
}

impl<'a> Scene<'a> {
    /// An object or mob whose tile, or holder, is at `at`, with everything attached to it.
    /// `cell` is that tile, `None` on the screen.
    fn atom(&self, target: Target, at: (i32, i32), cell: Option<(i32, i32)>, on: Option<&Sprite<'a>>, depth: u32, out: &mut Vec<Sprite<'a>>) {
        let (atom, who, kind) = match target {
            Target::Mob(n) if self.model.view.me == Some(n) && on.is_none() => (self.model.mob(n), Ref::Mob(n), Kind::Me),
            Target::Mob(n) if on.is_none() => (self.model.mob(n), Ref::Mob(n), Kind::Mob),
            Target::Mob(n) => (self.model.mob(n), Ref::Mob(n), Kind::Obj), // as fugue: by SEE_OBJS in vis_contents
            Target::Obj(n) => (self.model.obj(n), Ref::Obj(n), Kind::Obj),
            _ => return,
        };
        // An atom can be shown on one that is shown on it.
        let Some(atom) = atom.filter(|_| depth < 8) else { return };
        let moving = self.moving.looks.get(&target);
        let glide = self.moving.shifts.get(&target).filter(|_| atom.on_map()).copied().unwrap_or_default();
        let at = (at.0 + glide.0, at.1 + glide.1);
        let tile = at;
        let Some(d) = moving.or_else(|| self.model.datums.get(&atom.datum)) else { return };
        // A thing in client.screen is where its screen_loc says, whatever its own pixel_x to pixel_z (fugue, hud-anim-world):
        // the game leaves an item in a slot with the shift it had on the floor.
        let at = if cell.is_none() && on.is_none() { at } else { shift(at, moving.map_or(atom.pixel, |d| d.pixel)) };
        let on = on.map_or((([255; 4]), 0, 0.0, None), |s| (s.color, s.plane, s.layer, s.turn));
        let s = Sprite { d, who, dir: atom.dir, at, color: on.0, plane: on.1, layer: on.2, turn: on.3, flick: self.moving.flicks.get(&target).copied(), gliding: glide != (0, 0), gone: false, hud: cell.is_none(), always: kind == Kind::Me && self.field.is_some_and(|f| f.sees_self()) };
        let from = out.len();
        let me = self.model.stack(d, &s, 0, out);
        if let Some(me) = &me {
            self.on_it(target, me, out);
        }
        // Images reach as far as what they are on, for this.
        if let Some(cell) = cell {
            self.hide(kind, cell, tile, from, out);
        }
        // What it shows from elsewhere is seen or not by itself.
        if let Some(me) = &me {
            self.vis(&atom.vis, cell, me, depth, out);
        }
    }

    /// Take the pictures from `from` on out again if they are not to be seen. `tile`: where the tile is drawn.
    fn hide(&self, kind: Kind, cell: (i32, i32), tile: (i32, i32), from: usize, out: &mut Vec<Sprite<'a>>) {
        let Some(field) = self.field.filter(|_| out.len() > from) else { return };
        let over = out[from..].iter().filter_map(|s| self.model.covers(s)).reduce(join).unwrap_or((tile.0, tile.1, tile.0 + 31, tile.1 + 31));
        let (x, y) = self.corner;
        if !field.shows(kind, cell, (over.0.saturating_add(x), over.1.saturating_add(y), over.2.saturating_add(x), over.3.saturating_add(y))) {
            out.truncate(from);
        }
    }

    /// The images on a tile, each seen or not by itself.
    fn images(&self, target: Target, cell: Option<(i32, i32)>, me: &Sprite<'a>, out: &mut Vec<Sprite<'a>>) {
        for id in self.images.get(&target).into_iter().flatten() {
            let from = out.len();
            self.image(*id, me, out);
            if let Some(cell) = cell {
                self.hide(Kind::Obj, cell, me.at, from, out);
            }
        }
    }

    /// The images on an atom.
    fn on_it(&self, target: Target, me: &Sprite<'a>, out: &mut Vec<Sprite<'a>>) {
        self.images.get(&target).into_iter().flatten().for_each(|id| self.image(*id, me, out));
    }

    fn image(&self, id: u32, me: &Sprite<'a>, out: &mut Vec<Sprite<'a>>) {
        let d = self.moving.looks.get(&Target::Image(id)).or_else(|| self.model.datums.get(&self.model.images.get(&id)?.0));
        if let Some(d) = d {
            self.model.stack(d, &Sprite { dir: if d.fixed_dir() { d.dir } else { me.dir }, at: shift(me.at, d.pixel), flick: self.moving.flicks.get(&Target::Image(id)).copied(), always: true, ..*me }, 0, out);
        }
    }

    fn vis(&self, vis: &[Target], cell: Option<(i32, i32)>, me: &Sprite<'a>, depth: u32, out: &mut Vec<Sprite<'a>>) {
        for v in vis {
            self.atom(*v, me.at, cell, Some(me), depth + 1, out);
        }
    }
}

/// `at` is in game pixels from the bottom left of the picture.
#[derive(Clone, Copy)]
struct Sprite<'a> {
    d: &'a DatumFrame,
    /// The atom it belongs to.
    who: Ref,
    dir: u8,
    at: (i32, i32),
    color: [u8; 4],
    plane: i16,
    layer: f32,
    /// Where the pixels of the picture really go: rotated, stretched.
    turn: Option<affine::Affine>,
    /// Tenths of a second since its flick() began.
    flick: Option<f32>,
    /// On its way from tile to tile.
    gliding: bool,
    /// A tile of [`Gone`].
    gone: bool,
    /// On the screen, not in the world.
    hud: bool,
    /// Seen though it is invisible: our own mob with SEE_SELF, and images.
    always: bool,
}

/// BYOND's blend_mode numbers; everything else is drawn as BLEND_OVERLAY.

#[inline(always)]
fn blend(dst: &mut [u8; 4], src: [u8; 4], mode: u8) {
    let clear = 255 - src[3] as u32;
    let scale = |a: u8, b: u32| ((a as u32 * b + 127) / 255) as u8;
    for i in 0..3 {
        dst[i] = match mode {
            ADD => dst[i].saturating_add(src[i]),
            SUBTRACT => dst[i].saturating_sub(src[i]),
            MULTIPLY => scale(dst[i], src[i] as u32 + clear),
            _ => src[i].saturating_add(scale(dst[i], clear)),
        };
    }
    dst[3] = match mode {
        MULTIPLY | SUBTRACT => dst[3],
        ADD => dst[3].max(src[3]),
        _ => src[3].saturating_add(scale(dst[3], clear)),
    };
}

/// Clear pixels change nothing.
fn blend_row(dst: &mut [[u8; 4]], src: &[[u8; 4]], mode: u8) {
    // One loop for each mode: the compiler can then do several pixels at once.
    fn all(dst: &mut [[u8; 4]], src: &[[u8; 4]], f: impl Fn(&mut [u8; 4], [u8; 4])) {
        dst.iter_mut().zip(src).for_each(|(d, s)| f(d, *s));
    }
    match mode {
        ADD => all(dst, src, |d, s| blend(d, s, ADD)),
        SUBTRACT => all(dst, src, |d, s| blend(d, s, SUBTRACT)),
        MULTIPLY => all(dst, src, |d, s| blend(d, s, MULTIPLY)),
        _ => all(dst, src, |d, s| match s[3] {
            0 if s == [0; 4] => {}
            255 => *d = s,
            _ => blend(d, s, 0),
        }),
    }
}

/// The color variable as a 4x5 matrix, rows r, g, b, a, constant.
pub fn recolor(p: [u8; 4], m: &[f32; 20]) -> [u8; 4] {
    let v = p.map(|c| c as f32 / 255.0);
    std::array::from_fn(|i| ((0..4).map(|j| v[j] * m[j * 4 + i]).sum::<f32>() + m[16 + i]).clamp(0.0, 1.0)).map(|c: f32| (c * 255.0).round() as u8)
}

/// The render target that masks a plane: what it covers is not shown (MASK_INVERSE).
fn mask_of(master: &DatumFrame) -> Option<&str> {
    master.filters.iter().find(|f| f.kind == 7 && f.flags == 1 && !f.render_source.is_empty()).map(|f| f.render_source.as_str())
}

/// Colours no longer multiplied by alpha.
fn plain(p: [u8; 4]) -> [u8; 4] {
    let by = |c: u8| (c as u32 * 255 / (p[3] as u32).max(1)).min(255) as u8;
    [by(p[0]), by(p[1]), by(p[2]), p[3]]
}

/// Colours multiplied by alpha, once per sheet rather than once per picture.
fn premultiply(rgba: &[u8]) -> Vec<[u8; 4]> {
    let by = |c: u8, a: u8| (c as u32 * a as u32 / 255) as u8;
    rgba.chunks_exact(4).map(|p| [by(p[0], p[3]), by(p[1], p[3]), by(p[2], p[3]), p[3]]).collect()
}

/// A pixel in the colour of a sprite, multiplied by alpha.
fn tinted(p: [u8; 4], color: [u8; 4], matrix: Option<&[f32; 20]>) -> [u8; 4] {
    let p = matrix.map_or(p, |m| recolor(p, m));
    let a = p[3] as u32 * color[3] as u32 / 255;
    let by = |i: usize| (p[i] as u32 * color[i] as u32 * a / (255 * 255)) as u8;
    [by(0), by(1), by(2), a as u8]
}

/// Rows `top..top + px.len() / w` of a picture `w` wide, colours multiplied by alpha.
struct Strip {
    w: i32,
    top: i32,
    px: Vec<[u8; 4]>,
}

impl Strip {
    fn draw(&mut self, s: &Step) {
        let rows = (self.px.len() / self.w as usize) as i32;
        let (x0, x1) = (s.at.0.max(0), (s.at.0 + s.size.0).min(self.w));
        let (y0, y1) = (s.at.1.max(self.top), (s.at.1 + s.size.1).min(self.top + rows));
        if x0 >= x1 {
            return;
        }
        let n = (x1 - x0) as usize;
        for y in y0..y1 {
            let from = (y - s.at.1) as usize * s.stride + (x0 - s.at.0) as usize;
            let to = ((y - self.top) * self.w + x0) as usize;
            let dst = &mut self.px[to..to + n];
            let Some(src) = s.px.get(from..from + n) else { return };
            blend_row(dst, src, s.mode);
        }
    }
}

/// How a plane with a master is put on the picture.
struct Apart {
    mode: Option<u8>,
    shadow: Option<PlaneShadow>,
    /// The plane whose picture is cut out of it.
    mask: Option<i16>,
    /// Only there for others.
    hidden: bool,
}

/// For `SS13_EDGES`: the last picture before many atoms came and went.
#[derive(Default)]
pub struct EdgeCheck(Option<(Vec<u8>, u32, u32, Vec<bool>)>);

impl EdgeCheck {
    /// Takes in `view`. The server first takes away what a step leaves behind and then moves the eye.
    /// The pictures before the first and after the second must look the same up to the edges, as
    /// the camera (made very slow for this) is still where it was. Tiles that come into sight or go
    /// out of it with the step are counted apart.
    pub fn view(&mut self, model: &mut LiveModel, view: &View, load: impl Fn(&mut LiveModel)) {
        load(model);
        let step = model.view.eye.zip(view.eye).is_some_and(|(a, b)| a.0.abs_diff(b.0).max(a.1.abs_diff(b.1)) == 1);
        if !step && model.view.objs.keys().filter(|k| !view.objs.contains_key(k)).count() > 5 {
            model.camera = None;
            model.glides.clear();
            model.gone = Gone::default();
            let (px, w, h, _) = render_live(model, 32);
            self.0 = Some((px, w, h, model.seen_pixels(w, h)));
        }
        model.absorb(&Event::View(view.clone()));
        let Some((old, w, h, seen)) = self.0.take_if(|_| step) else { return };
        load(model);
        // SS13_EDGES=old: as it was when everything outside the view vanished at once.
        if std::env::var("SS13_EDGES").is_ok_and(|v| v == "old") {
            model.gone = Gone::default();
        }
        let (new, w2, h2, _) = render_live(model, 32);
        let camera = model.moving().camera;
        if (w, h) != (w2, h2) || camera == (0, 0) {
            return;
        }
        let now = model.seen_pixels(w, h);
        let mut n = [[0u32; 2]; 3];
        for (i, (a, b)) in old.chunks_exact(4).zip(new.chunks_exact(4)).enumerate() {
            let (x, y) = (i as u32 % w, i as u32 / w);
            let edge = x < 32 || y < 32 || x >= w - 32 || y >= h - 32;
            let kind = if seen[i] != now[i] { 2 } else { edge as usize };
            n[kind][0] += 1;
            n[kind][1] += (0..3).any(|k| a[k].abs_diff(b[k]) > 24) as u32;
        }
        let part = |v: [u32; 2]| 100.0 * v[1] as f32 / v[0].max(1) as f32;
        println!("step to {:?}: camera {camera:?}, changed {:.1}% at the edge, {:.1}% inside; sight changed on {:.1}% of the picture", view.eye, part(n[1]), part(n[0]), 100.0 * n[2][0] as f32 / seen.len() as f32);
        if std::env::var("STEP").is_ok_and(|v| v == format!("{:?}", view.eye.unwrap())) {
            crate::write_png("/tmp/s-before.png", &old, w, h);
            crate::write_png("/tmp/s-after.png", &new, w, h);
        }
    }
}

/// What the mouse is on, with what BYOND tells `Click(location, control, params)`.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub src: Ref,
    /// For the log.
    pub name: String,
    /// The turf under the cursor.
    pub location: Ref,
    /// `icon-x=..;icon-y=..;screen-loc=x:px,y:px`; the caller adds the buttons and keys.
    pub params: String,
}

/// One line of the right-click menu.
pub struct Listed {
    pub src: Ref,
    pub name: String,
    pub datum: u32,
    pub picture: Option<(Vec<u8>, u32, u32)>,
}

/// Everything on a tile, the topmost first, and the tile itself last; `hit` leads if it is elsewhere
/// (a tall thing from the tile below, a button). BYOND lists only what the mouse is on, but a wrench
/// under a coat is easier to find this way.
pub fn on_tile(model: &LiveModel, hit: &Hit) -> Vec<Listed> {
    let Some(bounds) = model.bounds() else { return vec![] };
    let Ref::Turf(at) = hit.location else { return vec![] };
    let Some(at) = byond_protocol::command::turf_ref_tile(at) else { return vec![] };
    let moving = model.moving();
    let field = model.field(&moving);
    let sprites = model.sprites(bounds, &moving, field.as_ref());
    let datum = |r: Ref| match r {
        Ref::Obj(n) => model.view.objs.get(&n).map(|a| (a.datum, a.dir, a.on_map().then_some((a.x, a.y)))),
        Ref::Mob(n) => model.view.mobs.get(&n).map(|a| (a.datum, a.dir, a.on_map().then_some((a.x, a.y)))),
        Ref::Turf(_) => model.grid.turfs.get(&at).map(|d| (*d, 2, Some(at))),
        _ => None,
    };
    let mut out: Vec<Listed> = vec![];
    for r in std::iter::once(hit.src).chain(sprites.iter().rev().map(|s| s.who)) {
        let Some((d, dir, place)) = datum(r) else { continue };
        let Some(look) = model.datums.get(&d) else { continue };
        if out.iter().any(|l| l.src == r) || r != hit.src && (place != Some(at) || look.mouse_opacity() == 0) || look.name.trim().is_empty() {
            continue;
        }
        if matches!(r, Ref::Turf(_)) && r != hit.location {
            continue;
        }
        out.push(Listed { src: r, name: look.name.clone(), datum: d, picture: model.portrait(look, dir) });
    }
    // The floor is under everything, also when it was hit.
    out.sort_by_key(|l| matches!(l.src, Ref::Turf(_)));
    out
}

/// The topmost picture that is not see-through at surface pixel (`px`, `py`), screen objects
/// included; an overlay counts as its owner. `None` outside the picture or on nothing at all.
///
/// The ref is the view SLOT (the map key), not `Atom.id`: live on 2026-12-30, ref 0 with
/// type 2 hit the mob at slot 0 (id 1), and type 1 ref 0 hit the obj at slot 0 (id 2).
pub fn pick(model: &LiveModel, px: u32, py: u32, tile: u32) -> Option<Hit> {
    let bounds = model.bounds()?;
    // Game pixels from the bottom left, as in Sprite::at.
    let (x, y) = ((px * 32 / tile) as i32, (bounds.3 - bounds.1 + 1) * 32 - 1 - (py * 32 / tile) as i32);
    if x >= (bounds.2 - bounds.0 + 1) * 32 || y < 0 {
        return None;
    }
    let moving = model.moving();
    let field = model.field(&moving);
    let sprites = model.sprites(bounds, &moving, field.as_ref());
    let passed = model.passed();
    let v = model.view_bounds()?;
    // Counted from the corner of the view, the first tile is 1.
    let (vx, vy) = (x - (v.0 - bounds.0) * 32, y - (v.1 - bounds.1) * 32);
    let inside = (0..(v.2 - v.0 + 1) * 32).contains(&vx) && (0..(v.3 - v.1 + 1) * 32).contains(&vy);
    let here = |s: &Sprite| match s.who {
        Ref::Obj(n) | Ref::Mob(n) => n & GONE == 0,
        Ref::Turf(_) => !s.gone,
        _ => true,
    };
    let top = sprites.iter().rev().filter(|s| s.d.mouse_opacity() > 0 && !passed.contains(&s.plane) && here(s) && (inside || s.hud)).find_map(|s| {
        let icon = model.icons.get(&s.d.icon_file?)?.as_ref()?;
        let state = model.state_of(s, icon)?;
        let f = icon.frame(state, crate::dmi_dir(s.dir, state.dirs), model.frame_now(s, state));
        let (x, y) = match &s.turn {
            Some(t) => affine::at(&affine::inverse(t)?, x as f32 + 0.5, y as f32 + 0.5),
            None => (x as f32, y as f32),
        };
        let (ix, iy) = (x.floor() as i32 - s.at.0, y.floor() as i32 - s.at.1);
        if !(0..f.width as i32).contains(&ix) || !(0..f.height as i32).contains(&iy) {
            return None;
        }
        let at = ((f.y + f.height - 1 - iy as u32) * icon.sheet_width + f.x + ix as u32) as usize * 4;
        (s.d.mouse_opacity() == 2 || *icon.pixels().get(at + 3)? > 0).then_some((s, ix + 1, iy + 1))
    })?;
    let (s, ix, iy) = top;
    let location = if inside { Ref::Turf(byond_protocol::command::turf_ref(bounds.0 + (x + moving.camera.0).div_euclid(32), bounds.1 + (y + moving.camera.1).div_euclid(32))) } else { Ref::Null };
    let params = format!("icon-x={ix};icon-y={iy};{}", cell_params(vx, vy));
    let owner = match s.who {
        Ref::Obj(i) => model.view.objs.get(&i).map(|a| a.datum),
        Ref::Mob(i) => model.view.mobs.get(&i).map(|a| a.datum),
        _ => None,
    };
    let name = owner.and_then(|d| model.datums.get(&d)).unwrap_or(s.d).name.clone();
    Some(Hit { src: s.who, name, location, params })
}

thread_local! {
    /// How long the parts of [`render_live`] took, all pictures together: for `--live replay` with SS13_BENCH.
    pub static PARTS: RefCell<Vec<(&'static str, std::time::Duration)>> = const { RefCell::new(vec![]) };
}

struct Watch(std::time::Instant);

impl Watch {
    /// What was done since the last call is called `name`.
    fn lap(&mut self, name: &'static str) {
        let now = std::time::Instant::now();
        let took = now - std::mem::replace(&mut self.0, now);
        PARTS.with_borrow_mut(|p| match p.iter_mut().find(|p| p.0 == name) {
            Some(p) => p.1 += took,
            None => p.push((name, took)),
        });
    }
}

/// The cell under a surface pixel as its `screen-loc` params, WITHOUT the
/// icon-x/icon-y pair: what stock names nothing with over an unrendered
/// (dark) map pixel. Stock 516.1689 (fugue tests/data/hover-world): a pixel
/// where nothing is drawn is "what the letterbox is: no turf is named", and a
/// release there sends "only an UP naming nothing" whose params carry the
/// button, the modifiers and the cell but no icon pair (the encoder erases it:
/// "No icon coordinates when the pointer is over a letterbox/unknown tile").
/// `None` outside the picture, as [`pick`].
pub fn pick_cell(model: &LiveModel, px: u32, py: u32, tile: u32) -> Option<String> {
    let bounds = model.bounds()?;
    // Game pixels from the bottom left, as in Sprite::at and pick.
    let (x, y) = ((px * 32 / tile) as i32, (bounds.3 - bounds.1 + 1) * 32 - 1 - (py * 32 / tile) as i32);
    if x >= (bounds.2 - bounds.0 + 1) * 32 || y < 0 {
        return None;
    }
    let v = model.view_bounds()?;
    Some(cell_params(x - (v.0 - bounds.0) * 32, y - (v.1 - bounds.1) * 32))
}

/// Pixels from the corner of the view; beside it the tiles go on counting, down to 0 and less.
fn cell_params(x: i32, y: i32) -> String {
    format!("screen-loc={}:{},{}:{}", x.div_euclid(32) + 1, x.rem_euclid(32) + 1, y.div_euclid(32) + 1, y.rem_euclid(32) + 1)
}

/// What of a step is inside `to` (left, top, right, bottom); it is then a picture of its own.
fn cut_to<'a>(s: Step<'a>, to: (i32, i32, i32, i32)) -> Option<Step<'a>> {
    let (x0, y0, x1, y1) = (s.at.0.max(to.0), s.at.1.max(to.1), (s.at.0 + s.size.0).min(to.2), (s.at.1 + s.size.1).min(to.3));
    if (x0, y0) == s.at && (x1 - x0, y1 - y0) == s.size {
        return Some(s);
    }
    let first = (y0 - s.at.1) as usize * s.stride + if s.stride == 0 { 0 } else { (x0 - s.at.0) as usize };
    (x0 < x1 && y0 < y1).then(|| Step { px: &s.px[first..], size: (x1 - x0, y1 - y0), at: (x0, y0), key: None, ..s })
}

/// Compose the screen into an RGBA buffer: pixels, width, height and the
/// number of sprites drawn. Screen y is flipped (BYOND y grows upward).
///
/// A plane whose master (a screen object with PLANE_MASTER) has a blend mode is drawn apart and
/// then blended as a whole; that is how lighting darkens the picture. So is one that throws a
/// shadow, and one that is masked by another. Not done: displacement (gravity), render_source of a plane.
pub fn render_live(model: &LiveModel, tile: u32) -> (Vec<u8>, u32, u32, usize) {
    let mut watch = Watch(std::time::Instant::now());
    model.next_frame.set(None);
    let Some(bounds) = model.bounds() else { return (Vec::new(), 0, 0, 0) };
    let (w, h) = model.size(tile);
    let px = |v: i32| (v as f64 * tile as f64 / 32.0).round() as i32;
    // Where the world is drawn, if not everywhere.
    let world = model.view_bounds().filter(|v| *v != bounds).map(|v| (px((v.0 - bounds.0) * 32), h as i32 - px((v.3 + 1 - bounds.1) * 32), px((v.2 + 1 - bounds.0) * 32), h as i32 - px((v.1 - bounds.1) * 32)));
    let masters: HashMap<i16, &DatumFrame> = model.masters().map(|d| (d.plane.unwrap_or(0), d)).collect();
    let moving = model.moving();
    watch.lap("moving");
    let field = model.field(&moving);
    watch.lap("field");
    let sprites = model.sprites(bounds, &moving, field.as_ref());
    // What is being drawn is kept, and asked for again if thrown out.
    model.note_wanted(&sprites);
    watch.lap("sprites");
    // Texts and pictures are kept here while the steps point into them.
    let night = vec![[0, 0, 0, 255]; w as usize];
    let texts: Vec<_> = sprites.iter().map(|s| model.text(s.d).filter(|_| s.color[3] > 0)).collect();
    let made: Vec<_> = sprites.iter().zip(&texts).map(|(s, t)| model.filtered(s, t.as_deref())).collect();
    let tints: Vec<_> = sprites.iter().zip(&made).map(|(s, m)| model.tint(s).filter(|_| m.is_none())).collect();
    let tinted_texts: Vec<Option<Vec<_>>> = sprites.iter().zip(&texts).map(|(s, t)| {
        let t = t.as_ref().filter(|_| s.color != [255; 4] || s.d.matrix.is_some())?;
        Some(t.rgba.chunks_exact(4).map(|p| tinted([p[0], p[1], p[2], p[3]], s.color, s.d.matrix.as_ref())).collect())
    }).collect();
    watch.lap("texts, tints");
    // Rotated and stretched ones, already where they go on the canvas.
    let bent: Vec<_> = sprites.iter().enumerate().map(|(i, s)| {
        let turn = s.turn.as_ref().filter(|_| s.color[3] > 0 || s.d.matrix.is_some())?;
        let bend = |px: &[[u8; 4]], key, stride: u32, size, (x, y): (i32, i32)| {
            let place = (s.at.0 + x, s.at.1 + y);
            let kept = if tile == 32 { model.turned(key, px, stride as usize, size, place, turn, h as i32) } else { None };
            kept.or_else(|| affine::bend(px, stride as usize, size, place, turn, (w, h), tile as f32 / 32.0).map(|b| Placed { px: Rc::new(Pixels::new(b.px)), key: None, size: b.size, at: b.at }))
        };
        let icon = || {
            let file = s.d.icon_file?;
            let (icon, ready) = (model.icons.get(&file)?.as_ref()?, model.ready.get(&file)?);
            let state = model.state_of(s, icon)?;
            let f = icon.frame(state, crate::dmi_dir(s.dir, state.dirs), model.frame_now(s, state));
            match &tints[i] {
                Some(t) => bend(t, t.key(0), f.width, (f.width, f.height), (0, 0)),
                None => bend(ready.get((f.y * icon.sheet_width + f.x) as usize..)?, ready.key((f.y * icon.sheet_width + f.x) as usize), icon.sheet_width, (f.width, f.height), (0, 0)),
            }
        };
        let text = || {
            let t = texts[i].as_ref()?;
            let (px, key) = tinted_texts[i].as_deref().map_or((t.ready.as_slice(), t.ready.key(0)), |p| (p, None));
            bend(px, key, t.w, (t.w, t.h), (s.d.maptext_box[2].into(), s.d.maptext_box[3].into()))
        };
        if let Some(m) = &made[i] {
            return Some([bend(&m.px, m.px.key(0), m.size.0, m.size, m.at), None]);
        }
        Some([icon(), text()])
    }).collect();
    watch.lap("bent");
    let open = |planes: &mut Vec<(i16, Apart, Vec<Step>)>, plane: i16| {
        if planes.last().is_none_or(|p| p.0 != plane) {
            let master = masters.get(&plane);
            planes.push((plane, Apart {
                mode: master.map(|m| m.blend_mode).filter(|m| (ADD..=MULTIPLY).contains(m)),
                shadow: master.and_then(|m| m.filters.iter().find_map(|f| PlaneShadow::new(f, tile))),
                mask: master.and_then(|m| mask_of(m)).and_then(|n| masters.values().find(|m| m.render_target == n)?.plane),
                hidden: master.is_some_and(|m| m.render_target.starts_with('*')),
            }, vec![]));
        }
    };
    // What is out of sight, in plane 0 on top of the world and below the screen objects.
    let mut covered = false;
    let mut cover = |planes: &mut Vec<_>| {
        let mut rest = field.iter().filter(|_| !std::mem::replace(&mut covered, true)).flat_map(Field::black).peekable();
        if rest.peek().is_none() {
            return;
        }
        open(planes, 0);
        let steps = &mut planes.last_mut().unwrap().2;
        for (x, y) in rest {
            let (left, low) = ((x - bounds.0) * 32 - moving.camera.0, (y - bounds.1) * 32 - moving.camera.1);
            let (x0, y0, x1, y1) = (px(left).max(0), h as i32 - px(low + 32), px(left + 32).min(w as i32), h as i32 - px(low));
            if x0 < x1 {
                // One row, used for all.
                let step = Step { px: &night, stride: 0, size: (x1 - x0, y1 - y0), at: (x0, y0), mode: 0, key: None };
                steps.extend(match world {
                    Some(to) => cut_to(step, to),
                    None => Some(step),
                });
            }
        }
    };
    // One list of steps per plane, with the blend mode of a plane that is drawn apart.
    let mut planes: Vec<(i16, Apart, Vec<Step>)> = vec![];
    for (i, (s, text)) in sprites.iter().zip(&texts).enumerate() {
        if s.plane > 0 || s.plane == 0 && s.hud {
            cover(&mut planes);
        }
        open(&mut planes, s.plane);
        let steps = &mut planes.last_mut().unwrap().2;
        // Pictures stand on the bottom edge of their tile.
        let at = |x: i32, y: i32, height: u32| (px(s.at.0 + x), h as i32 - px(s.at.1 + y) - height as i32);
        let mut add = |px, key, stride: u32, size: (u32, u32), at: (i32, i32)| {
            let seen = at.0 < w as i32 && at.1 < h as i32 && at.0 + size.0 as i32 > 0 && at.1 + size.1 as i32 > 0;
            if seen && (s.color[3] > 0 || s.d.matrix.is_some()) {
                let step = Step { px, stride: stride as usize, size: (size.0 as i32, size.1 as i32), at, mode: s.d.blend_mode, key };
                steps.extend(match world.filter(|_| !s.hud) {
                    Some(to) => cut_to(step, to),
                    None => Some(step),
                });
            }
        };
        if s.turn.is_some() {
            for b in bent[i].iter().flatten().flatten() {
                add(b.px.as_slice(), b.key, b.size.0, b.size, b.at);
            }
            continue;
        }
        if let Some(m) = &made[i] {
            add(m.px.as_slice(), m.px.key(0), m.size.0, m.size, at(m.at.0, m.at.1, m.size.1));
            continue;
        }
        let file = s.d.icon_file.and_then(|i| Some((model.icons.get(&i)?.as_ref()?, model.ready.get(&i)?)));
        if let Some((icon, ready, state)) = file.and_then(|(i, ready)| Some((i, ready, model.state_of(s, i)?))) {
            let f = icon.frame(state, crate::dmi_dir(s.dir, state.dirs), model.frame_now(s, state));
            let first = (f.y * icon.sheet_width + f.x) as usize;
            let at = at(0, 0, f.height);
            match (&tints[i], ready.get(first..)) {
                (Some(t), _) => add(t.as_slice(), t.key(0), f.width, (f.width, f.height), at),
                (None, Some(px)) => add(px, ready.key(first), icon.sheet_width, (f.width, f.height), at),
                (None, None) => {}
            }
        }
        // Text is in front of the icon.
        if let Some(t) = text {
            let (px, key) = tinted_texts[i].as_ref().map_or((t.ready.as_slice(), t.ready.key(0)), |p| (p.as_slice(), None));
            add(px, key, t.w, (t.w, t.h), at(s.d.maptext_box[2].into(), s.d.maptext_box[3].into(), t.h));
        }
    }
    let drawn = planes.iter().map(|p| p.2.len()).sum();
    cover(&mut planes);
    watch.lap("steps");
    let mut gpu = model.gpu.borrow_mut();
    if let Some(chip) = gpu.as_mut().filter(|_| tile == 32) {
        let told: Vec<ss13_draw::Plane> = planes.iter().map(|(_, how, steps)| ss13_draw::Plane {
            steps,
            apart: how.mode,
            shadow: how.shadow.as_ref().map(PlaneShadow::told),
            masks: planes.iter().enumerate().filter(|(_, p)| Some(p.0) == how.mask).map(|(i, _)| i).collect(),
            hidden: how.hidden,
        }).collect();
        // What it can not do, the processor does.
        if model.later.get() {
            let begun = chip.begin(w, h, &told).is_some();
            watch.lap("chip");
            if begun {
                return (Vec::new(), 0, 0, drawn);
            }
        } else if let Some(px) = chip.draw(w, h, &told) {
            watch.lap("chip");
            return (px, w, h, drawn);
        }
        if let Some(why) = chip.broken() {
            *gpu = None;
            model.gave_up.set(model.gave_up.get() + 1);
            if model.gave_up.get() > 3 {
                eprintln!("play: the processor draws from now on: {why}");
            } else {
                drop(gpu);
                eprintln!("play: the chip failed, once more with {}: {why}", model.use_gpu());
            }
        }
    }
    let paint = |top: i32, rows: i32| {
        let new = |fill| Strip { w: w as i32, top, px: vec![fill; w as usize * rows as usize] };
        let mut out = new([0, 0, 0, 255]);
        // Used again for every plane: fresh memory is slow the first time it is touched.
        let mut apart = Strip { w: w as i32, top, px: vec![] };
        for (_, how, steps) in planes.iter().filter(|p| !p.1.hidden) {
            if how.mode.is_none() && how.shadow.is_none() && how.mask.is_none() {
                steps.iter().for_each(|s| out.draw(s));
                continue;
            }
            // A shadow comes from rows above and below these too.
            let reach = how.shadow.as_ref().map_or(0, |s| s.reach);
            let size = w as usize * (rows + 2 * reach) as usize;
            apart.top = top - reach;
            apart.px.clear();
            apart.px.resize(size, [0; 4]);
            steps.iter().for_each(|s| apart.draw(s));
            for (_, _, over) in planes.iter().filter(|p| Some(p.0) == how.mask) {
                let mut mask = Strip { w: w as i32, top: apart.top, px: vec![[0; 4]; size] };
                over.iter().for_each(|s| mask.draw(s));
                filters::cut(&mut apart.px, &mask.px);
            }
            let own = w as usize * reach as usize..w as usize * (rows + reach) as usize;
            if let Some(s) = &how.shadow {
                let above = (reach - top).max(0) as usize;
                blend_row(&mut out.px, &s.cast(&apart.px, w as usize, above, (h as i32 - top + reach) as usize), 0);
            }
            blend_row(&mut out.px, &apart.px[own], how.mode.unwrap_or(0));
        }
        out.px
    };
    // Strips on a few cores: the server and others need some too. A small machine needs all it has.
    let cores = std::thread::available_parallelism().map_or(1, |n| if n.get() <= 4 { n.get() } else { (n.get() / 2).max(4) }).min(6) as i32;
    let rows = (h as i32 + cores - 1) / cores;
    let strips: Vec<Vec<[u8; 4]>> = std::thread::scope(|scope| {
        let paint = &paint;
        let all: Vec<_> = (0..cores).map(|i| (i * rows, rows.min(h as i32 - i * rows))).filter(|s| s.1 > 0).map(|(top, n)| scope.spawn(move || paint(top, n))).collect();
        all.into_iter().map(|t| t.join().expect("drawing")).collect()
    });
    (strips.concat().into_flattened(), w, h, drawn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use byond_protocol::datum::DatumFrame;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn blend_modes() {
        let on = |src, mode| {
            let mut d = [100, 200, 50, 255];
            blend(&mut d, src, mode);
            d
        };
        assert_eq!(on([64, 64, 64, 128], 0), [114, 164, 89, 255]); // half-clear grey on top
        assert_eq!(on([100, 100, 100, 255], ADD), [200, 255, 150, 255]);
        assert_eq!(on([128, 128, 128, 255], MULTIPLY), [50, 100, 25, 255]);
        assert_eq!(on([0; 4], MULTIPLY), [100, 200, 50, 255], "nothing there: no change");
        let swap = [0., 1., 0., 0., 1., 0., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0.];
        assert_eq!(recolor([255, 0, 10, 255], &swap), [0, 255, 10, 255]);
    }

    /// Only a name, a file and a layer; the rest is what BYOND sends for a plain object.
    fn datum(reference: u32, name: &str, layer: f32) -> DatumFrame {
        let mut b = reference.to_le_bytes().to_vec();
        b.extend([name.as_bytes(), &[0, 0, 0, 0, 0, 0, 0, 0, 0], &[0; 8], &[2, 4, 0, 0, 0], &[0; 3], &[255, 255, 0, 0], &[0; 6]].concat());
        b.extend(layer.to_le_bytes());
        b.extend([0, 0]);
        byond_protocol::datum::parse(&b).unwrap()
    }

    /// A button above the view, as in Goonstation's pods, makes the picture one tile higher; the world does not reach there.
    #[test]
    fn a_button_beside_the_view_enlarges_the_picture() {
        use byond_protocol::view::Atom;
        let mut m = LiveModel::default();
        let mut png = vec![];
        {
            let mut e = png::Encoder::new(&mut png, 32, 32);
            e.set_color(png::ColorType::Rgba);
            e.write_header().unwrap().write_image_data(&[255; 32 * 32 * 4]).unwrap();
        }
        m.absorb(&Event::File { id: 1, data: Some(png) });
        let mut thing = datum(2, "wall", 2.0);
        thing.icon_file = Some(1);
        let mut button = datum(3, "engine", 9.0);
        (button.icon_file, button.screen_loc) = (Some(1), "WEST+0, NORTH+1".into());
        m.datums.extend([(2, thing), (3, button)]);
        let mut v = byond_protocol::view::View { eye: Some((8, 8)), ..Default::default() };
        // In the row above the view, and in the one above that.
        v.objs.insert(0, Atom { datum: 2, x: 3, y: 16, dir: 2, ..Default::default() });
        v.objs.insert(1, Atom { datum: 2, x: 3, y: 15, dir: 2, ..Default::default() });
        m.absorb(&Event::View(v.clone()));
        assert_eq!((m.view_bounds(), m.size(32)), (Some((1, 1, 15, 15)), (480, 480)));
        v.objs.insert(2, Atom { x: u16::MAX, y: u16::MAX, datum: 3, dir: 2, ..Default::default() });
        m.absorb(&Event::View(v));
        assert_eq!((m.bounds(), m.size(32)), (Some((1, 1, 15, 16)), (480, 512)));
        let hit = pick(&m, 5, 5, 32).expect("the button");
        assert_eq!((hit.src, hit.location, hit.params.as_str()), (Ref::Obj(2), Ref::Null, "icon-x=6;icon-y=27;screen-loc=1:6,16:27"));
        assert!(pick(&m, 2 * 32 + 5, 5, 32).is_none(), "the world ends at the view");
        assert_eq!(pick(&m, 2 * 32 + 5, 32 + 5, 32).map(|h| h.src), Some(Ref::Obj(1)));
        let (rgba, w, ..) = render_live(&m, 32);
        let at = |x: u32, y: u32| rgba[((y * w + x) * 4) as usize];
        assert_eq!((at(5, 5), at(69, 5), at(69, 37)), (255, 0, 255));
    }

    /// Eye at display (2,2), so the picture is (-5,-5)..(9,9). A mob there, an object on the
    /// next tile, one screen object in the bottom left corner. The icon's top half is empty.
    #[test]
    fn pick_hits_the_picture_under_the_mouse() {
        use byond_protocol::view::Atom;
        let mut png = vec![];
        {
            let mut e = png::Encoder::new(&mut png, 32, 32);
            e.set_color(png::ColorType::Rgba);
            let px: Vec<u8> = (0..32 * 32).flat_map(|i| [9, 9, 9, if i < 16 * 32 { 0 } else { 255 }]).collect();
            e.write_header().unwrap().write_image_data(&px).unwrap();
        }
        let mut m = LiveModel::default();
        m.absorb(&Event::File { id: 0, data: Some(png) });
        let mut hud = datum(3, "button", 9.0);
        hud.screen_loc = "1,1".into();
        for d in [datum(1, "mob", 4.0), datum(2, "obj", 3.0), hud, datum(4, "floor", 2.0)] {
            m.datums.insert(d.reference, d);
        }
        let atom = |x, y, datum| Atom { x, y, datum, dir: 2, ..Atom::default() };
        m.view.eye = Some((2, 2));
        m.view.mobs.insert(0, atom(2, 2, 1));
        m.view.objs.insert(7, atom(3, 2, 2));
        m.view.objs.insert(8, atom(u16::MAX, u16::MAX, 3));
        m.grid.turfs.insert((3, 2), 4);
        let at = |x, y| pick(&m, x, y, 32).map(|h| (h.src, h.name));
        assert_eq!(at(7 * 32 + 5, 7 * 32 + 20), Some((Ref::Mob(0), "mob".into())));
        assert_eq!(at(8 * 32 + 5, 7 * 32 + 20), Some((Ref::Obj(7), "obj".into())));
        assert_eq!(at(8 * 32 + 5, 7 * 32 + 5), None, "clear part");
        assert_eq!(at(5, 14 * 32 + 20), Some((Ref::Obj(8), "button".into())));
        assert_eq!(at(10_000, 10_000), None);
        let h = pick(&m, 8 * 32 + 5, 7 * 32 + 20, 32).unwrap();
        assert_eq!((h.location, h.params.as_str()), (Ref::Turf(2 << 16 | 3), "icon-x=6;icon-y=12;screen-loc=9:6,8:12"));
        // An item keeps the shift it had on the floor; in a slot of the screen it does not count, on the map it does.
        m.view.objs.get_mut(&8).unwrap().pixel = [12, 12, 0, 0];
        assert_eq!(pick(&m, 5, 14 * 32 + 20, 32).unwrap().src, Ref::Obj(8));
        m.view.objs.get_mut(&7).unwrap().pixel = [12, 0, 0, 0];
        assert_eq!(pick(&m, 8 * 32 + 5, 7 * 32 + 20, 32).unwrap().src, Ref::Turf(2 << 16 | 3));
        m.view.objs.get_mut(&7).unwrap().pixel = [0; 4];
        // mouse_opacity 0: the floor behind it is hit
        m.datums.get_mut(&2).unwrap().bits |= 0x3000;
        assert_eq!(pick(&m, 8 * 32 + 5, 7 * 32 + 20, 32).unwrap().src, Ref::Turf(2 << 16 | 3));
        m.view.objs.remove(&7);
        assert_eq!(pick(&m, 8 * 32 + 5, 7 * 32 + 20, 32).unwrap().src, Ref::Turf(2 << 16 | 3));
    }

    /// The cell params for an unrendered pixel: the same screen-loc pick writes,
    /// with no icon pair — what a MouseUp or a drop over a dark tile names it with.
    #[test]
    fn pick_cell_names_the_cell_with_nothing_drawn() {
        use byond_protocol::view::Atom;
        let mut png = vec![];
        {
            let mut e = png::Encoder::new(&mut png, 32, 32);
            e.set_color(png::ColorType::Rgba);
            let px: Vec<u8> = (0..32 * 32).flat_map(|i| [9, 9, 9, if i < 16 * 32 { 0 } else { 255 }]).collect();
            e.write_header().unwrap().write_image_data(&px).unwrap();
        }
        let mut m = LiveModel::default();
        m.absorb(&Event::File { id: 0, data: Some(png) });
        let mut hud = datum(3, "button", 9.0);
        hud.screen_loc = "1,1".into();
        for d in [datum(1, "mob", 4.0), datum(2, "obj", 3.0), hud, datum(4, "floor", 2.0)] {
            m.datums.insert(d.reference, d);
        }
        let atom = |x, y, datum| Atom { x, y, datum, dir: 2, ..Atom::default() };
        m.view.eye = Some((2, 2));
        m.view.mobs.insert(0, atom(2, 2, 1));
        m.view.objs.insert(7, atom(3, 2, 2));
        m.grid.turfs.insert((3, 2), 4);
        // On a pixel pick names: the cell is exactly the screen-loc of the hit's params.
        let h = pick(&m, 8 * 32 + 5, 7 * 32 + 20, 32).unwrap();
        let cell = pick_cell(&m, 8 * 32 + 5, 7 * 32 + 20, 32).unwrap();
        assert_eq!(cell, format!("screen-loc={}", h.params.split_once(";screen-loc=").unwrap().1));
        // On the clear part of the icon (pick names nothing — the dark-tile case):
        // the cell is still known, without an icon pair.
        let clear = (8 * 32 + 5, 7 * 32 + 5);
        assert_eq!(pick(&m, clear.0, clear.1, 32), None);
        let cell = pick_cell(&m, clear.0, clear.1, 32).unwrap();
        assert!(cell.starts_with("screen-loc=") && !cell.contains("icon-"), "{cell}");
        // Off the picture: nothing, as for pick.
        assert_eq!(pick_cell(&m, 10_000, 10_000, 32), None);
    }

    fn square() -> Vec<u8> {
        let mut png = vec![];
        let mut e = png::Encoder::new(&mut png, 32, 32);
        e.set_color(png::ColorType::Rgba);
        e.write_header().unwrap().write_image_data(&[255; 32 * 32 * 4]).unwrap();
        png
    }

    /// Goonstation's light and its hidden mask layer lie over everything; their masters ignore the mouse.
    #[test]
    fn clicks_go_through_light() {
        use byond_protocol::view::Atom;
        let mut m = LiveModel::default();
        m.absorb(&Event::File { id: 0, data: Some(square()) });
        let mut light = datum(2, "", 0.0);
        light.plane = Some(-90);
        let mut master = datum(3, "lighting_plane", 0.0);
        master.plane = Some(-90);
        master.screen_loc = "1,1".into();
        master.bits = master.bits & !0x3000 | 128 << 21;
        let seen = master.bits;
        master.bits |= 0x2000;
        let mut wrench = datum(1, "wrench", 3.0);
        wrench.plane = Some(-101);
        for d in [wrench, light, master] {
            m.datums.insert(d.reference, d);
        }
        m.view.eye = Some((8, 8));
        m.view.objs.insert(5, Atom { x: 8, y: 8, datum: 1, dir: 2, ..Atom::default() });
        m.view.objs.insert(6, Atom { x: 8, y: 8, datum: 2, dir: 2, ..Atom::default() });
        m.view.objs.insert(7, Atom { x: u16::MAX, y: u16::MAX, datum: 3, dir: 2, ..Atom::default() });
        let hit = |m: &LiveModel| pick(m, 7 * 32 + 9, 7 * 32 + 9, 32).map(|h| h.src);
        assert_eq!(hit(&m), Some(Ref::Obj(5)));
        m.datums.get_mut(&3).unwrap().bits = seen;
        assert_eq!(hit(&m), Some(Ref::Obj(6)), "a master that takes the mouse");
    }

    /// The server takes away the row we leave before the camera has left it.
    #[test]
    fn the_row_we_leave_stays_until_the_camera_is_there() {
        use byond_protocol::view::Atom;
        let mut m = LiveModel::default();
        m.absorb(&Event::Fps(100));
        m.absorb(&Event::File { id: 0, data: Some(square()) });
        m.datums.insert(1, datum(1, "lamp", 3.0));
        let atom = |x, y| Atom { id: 1, x, y, datum: 1, dir: 2, ..Atom::default() };
        let view = |eye, objs: &[(u32, Atom)]| View { eye: Some(eye), objs: objs.iter().cloned().collect(), ..View::default() };
        // The screen is 15 wide: 1..15, then 2..16.
        m.absorb(&Event::View(view((8, 8), &[(1, atom(1, 8)), (2, atom(8, 8))])));
        assert_eq!(render_live(&m, 32).3, 2);
        m.absorb(&Event::View(view((8, 8), &[])));
        assert_eq!(render_live(&m, 32).3, 0, "taken away where we stand: gone at once");
        m.absorb(&Event::View(view((9, 8), &[])));
        assert_ne!(m.moving().camera, (0, 0));
        assert_eq!(render_live(&m, 32).3, 1, "only the lamp in the row we leave");
        assert_eq!(pick(&m, 9, 7 * 32 + 9, 32), None, "but it is not there to be clicked");
        m.camera = None;
        assert_eq!(render_live(&m, 32).3, 0);
    }

    /// A wall two tiles east of us, an object and a mob behind it, a button of plane 0 over the dark.
    #[test]
    fn walls_hide_what_is_behind() {
        use byond_protocol::view::{sight::*, Atom};
        let mut m = LiveModel::default();
        m.absorb(&Event::File { id: 0, data: Some(square()) });
        let mut wall = datum(2, "wall", 2.0);
        wall.bits |= 1;
        let mut button = datum(5, "button", 1.0);
        button.screen_loc = "15,8".into();
        button.color = [255, 0, 0, 255];
        for d in [datum(1, "floor", 2.0), wall, datum(3, "crate", 3.0), datum(4, "mob", 4.0), button] {
            m.datums.insert(d.reference, d);
        }
        // The screen is 1..15.
        (m.view.eye, m.view.me, m.grid.map, m.grid.window) = (Some((8, 8)), Some(0), (40, 40), (40, 40));
        m.grid.turfs = (0..40).flat_map(|x| (0..40).map(move |y| ((x, y), if x == 10 { 2 } else { 1 }))).collect();
        let atom = |id, x, y, datum| Atom { id, x, y, datum, dir: 2, ..Atom::default() };
        m.view.mobs = [(0, atom(1, 8, 8, 4)), (1, atom(2, 12, 8, 4))].into();
        m.view.objs = [(0, atom(3, 13, 8, 3)), (1, atom(4, u16::MAX, u16::MAX, 5))].into();
        // In the middle of a tile.
        let pixel = |m: &LiveModel, x: usize, y: usize| {
            let (px, w, h, _) = render_live(m, 32);
            let i = ((h as usize - 1 - ((y - 1) * 32 + 16)) * w as usize + (x - 1) * 32 + 16) * 4;
            [px[i], px[i + 1], px[i + 2]]
        };
        let hit = |m: &LiveModel, x: u32, y: u32| pick(m, (x - 1) * 32 + 16, (15 - y) * 32 + 16, 32);
        let named = |h: Option<Hit>| h.map(|h| h.name);
        let (white, black) = ([255; 3], [0; 3]);
        assert_eq!(named(hit(&m, 13, 8)).as_deref(), Some("crate"), "all is shown until the server has said");
        for sight in [0, SEE_SELF | SEE_BLACKNESS] {
            m.view.sight = Some(sight);
            assert_eq!([pixel(&m, 8, 8), pixel(&m, 10, 8), pixel(&m, 11, 8), pixel(&m, 13, 8)], [white, white, black, black]);
            assert_eq!(pixel(&m, 15, 8), [255, 0, 0], "the button is over the black");
            assert_eq!([(10, 8), (12, 8), (13, 8), (11, 3), (15, 8)].map(|(x, y)| named(hit(&m, x, y))), [Some("wall".into()), None, None, None, Some("button".into())]);
            // The menu of a tile behind the wall, however one got there.
            let h = Hit { src: Ref::Null, name: String::new(), location: Ref::Turf(byond_protocol::command::turf_ref(13, 8)), params: String::new() };
            assert!(on_tile(&m, &h).is_empty());
            // And of one in sight: what is on that very tile, not on a neighbour.
            let menu = |x: i32, y: i32| {
                let h = Hit { src: Ref::Null, name: String::new(), location: Ref::Turf(byond_protocol::command::turf_ref(x, y)), params: String::new() };
                on_tile(&m, &h).into_iter().map(|l| l.name).collect::<Vec<_>>()
            };
            assert_eq!((menu(8, 8), menu(7, 7), menu(9, 9)), (vec!["mob".to_string(), "floor".into()], vec!["floor".to_string()], vec!["floor".to_string()]));
        }
        for (sight, seen) in [(SEE_OBJS, [None, Some("crate"), None]), (SEE_MOBS, [Some("mob"), None, None]), (SEE_TURFS, [Some("floor"); 3]), (SEE_THRU, [Some("mob"), Some("crate"), Some("floor")]), (BLIND, [None; 3])] {
            m.view.sight = Some(sight);
            assert_eq!([(12, 8), (13, 8), (11, 3)].map(|(x, y)| named(hit(&m, x, y))), seen.map(|s| s.map(String::from)), "{sight}");
        }
        // The black lies on what mesons show of things, too; the mouse still finds them.
        m.view.sight = Some(SEE_OBJS | SEE_BLACKNESS);
        assert_eq!((pixel(&m, 13, 8), named(hit(&m, 13, 8)).as_deref()), (black, Some("crate")));
        // Leaning over the wall it is seen whole, but where it hangs into the dark it is black.
        m.view.sight = Some(SEE_BLACKNESS);
        m.view.objs.get_mut(&0).unwrap().pixel[0] = -90;
        assert_eq!((pixel(&m, 10, 8), pixel(&m, 11, 8), named(hit(&m, 10, 8)).as_deref()), (white, black, Some("crate")));
        // The wall is opened.
        m.grid.turfs.insert((10, 8), 1);
        assert_eq!((pixel(&m, 12, 8), named(hit(&m, 12, 8)).as_deref()), (white, Some("mob")));
        // Invisible: only we ourselves with SEE_SELF, or who may see it.
        m.datums.get_mut(&4).unwrap().invisibility = 50;
        let mobs = |m: &LiveModel| [8, 12].map(|x| named(hit(m, x, 8)).as_deref() == Some("mob"));
        assert_eq!(mobs(&m), [false, false]);
        m.view.sight = Some(SEE_SELF);
        assert_eq!(mobs(&m), [true, false]);
        m.view.see_invisible = 50;
        assert_eq!(mobs(&m), [true, true]);
    }

    /// Our mob walks east and the eye with it; another mob walks north.
    #[test]
    fn the_camera_walks_with_us() {
        let mut m = LiveModel::default();
        for d in [datum(1, "mob", 4.0)] {
            m.datums.insert(d.reference, d);
        }
        m.absorb(&Event::Fps(25));
        let view = |me: (u16, u16), other: (u16, u16)| {
            let atom = |id, (x, y)| byond_protocol::view::Atom { id, x, y, datum: 1, dir: 2, ..Default::default() };
            View { mobs: [(0, atom(1, me)), (1, atom(2, other))].into(), eye: Some(me), ..View::default() }
        };
        m.absorb(&Event::View(view((20, 20), (22, 20))));
        assert_eq!(m.motion(), Motion::Still);
        m.absorb(&Event::View(view((21, 20), (22, 21))));
        assert_eq!(m.motion(), Motion::Gliding);
        // Time passes between the steps of this test: what must hold is that we stay in the middle.
        let now = m.moving();
        assert_eq!(now.camera, now.shifts[&Target::Mob(0)]);
        assert!((-32..-20).contains(&now.camera.0) && now.camera.1 == 0, "{:?}", now.camera);
        assert!(now.shifts[&Target::Mob(1)].1 < -20);
        // A teleport is a jump.
        m.absorb(&Event::View(view((40, 20), (22, 21))));
        assert_eq!((m.moving().camera, m.moving().shifts.get(&Target::Mob(0))), ((0, 0), None));
    }

    /// A 0x07 with an eye and a centred origin: the window is the origin plus
    /// the screen, not a mirror of the eye (same pixels here, but the shape of
    /// the fix). Bytes captured from DreamDaemon 516.1694 on 2026-12-30 (the
    /// `WALK` fixture in byond-protocol's view.rs tests).
    #[test]
    fn bounds_start_at_the_origin() {
        let mut v = byond_protocol::view::View::default();
        v.apply(7, &hex("0b14001400010306020000000000000000000000000042140013000d00000106000000150014001300000001060000001500ffff00000106000000150004010600000015001a000000000000000000")).unwrap();
        let mut m = LiveModel::default();
        m.absorb(&Event::View(v));
        // eye (20,19), origin (13,12): 2*(eye-origin)+1 = 15 both ways, so the
        // 15x15 window starts at the origin.
        assert_eq!(m.bounds(), Some((13, 12, 27, 26)));
    }

    /// The walkworld edge case, live on 2026-12-31: eye (9,2), origin (2,0) —
    /// the eye is clamped near the map's bottom edge, so mirroring it used to
    /// give a 15x5 window and the mob drew outside it. The screen size keeps
    /// its 15 floor.
    #[test]
    fn clamped_eye_keeps_the_full_screen() {
        let mut m = LiveModel::default();
        // The eye/origin the server sent while walking walkworld (seen on
        // stderr 2026-12-31, and as the raw step6 frame above): x-only origin,
        // the eye clamped near the map's bottom edge. The old eye-mirroring
        // gave a 15x5 window there and the mob drew outside it; now x anchors
        // at the origin and y stays centred on the eye.
        let v = byond_protocol::view::View {
            eye: Some((9, 2)),
            origin: Some((2, 0)),
            origin_axes: (true, false),
            ..Default::default()
        };
        m.absorb(&Event::View(v));
        assert_eq!(m.bounds(), Some((2, -5, 16, 9)));
    }

    /// Goonstation's login 0x07 (captured fixture in view.rs): eye (288,8),
    /// origin (279,0), flags 0xcf — x-only again. The x axis says 19 wide
    /// (2*9+1), so the screen grows from 15 to 19; y was never carried and
    /// stays centred on the eye.
    #[test]
    fn screen_grows_to_a_bigger_view() {
        let mut v = byond_protocol::view::View::default();
        v.apply(7, &hex("cf200120010800080001030048204400000000000000000000004220010800170104a30000005909000077020030040000000000000000000000000000000000002b012b0100018401000017e0200108000100018401000017e0ffff0000018401000017e002018401000017e0fbb30000018401000017e000000000000000000000018401000017e00100026e7103000000")).unwrap();
        let mut m = LiveModel::default();
        m.absorb(&Event::View(v));
        assert_eq!(m.bounds(), Some((279, 1, 297, 15)));
    }

    /// re/walkworld/floor.dmi, a real icon captured from DreamDaemon 516.1694:
    /// a 32x32 PNG, one state. The model keeps a sheet twice (the pixels and
    /// the colours multiplied by alpha), so one is 32*32*4*2 = 8192 bytes.
    const FLOOR_DMI: &str = "89504e470d0a1a0a0000000d4948445200000020000000200806000000737a7af40000005d49444154789cedd7a11180301044d1cd0e3e263a1a8da688d44b25748041631030a962cd7feae49f5975a5ade353c8fbdc5ae6d1fa1609b8ce4356980910138499003141980910138499003141980910138499008595daf7d87b3e037e097b08eee7254e9f0000000049454e44ae426082";

    /// Past the limit, the sheets no picture wanted for the longest are thrown
    /// out first, and the memory counted is both copies of a sheet.
    #[test]
    fn the_least_wanted_sheet_is_thrown_out_first() {
        let floor = hex(FLOOR_DMI);
        let mut m = LiveModel::with_icon_cap(8192 * 2);
        for id in [1, 2, 3] {
            m.add_file(Loaded::new(id, Some(&floor)));
        }
        assert_eq!(m.sheet_bytes, 8192 * 3, "three sheets of 8192 bytes");
        // When each was last wanted: 1 the longest ago.
        let now = Instant::now();
        m.used.borrow_mut().insert(1, now - Duration::from_secs(3));
        m.used.borrow_mut().insert(2, now - Duration::from_secs(2));
        m.used.borrow_mut().insert(3, now - Duration::from_secs(1));
        m.evict_icons();
        assert_eq!(m.sheet_bytes, 8192 * 2, "down to the limit");
        assert!(!m.icons.contains_key(&1), "the least wanted went");
        assert!(m.icons.contains_key(&2) && m.icons.contains_key(&3), "the others stay");
        assert!(m.cold.contains(&1), "and it is not asked for again");
        assert!(!m.cold.contains(&2) && !m.cold.contains(&3));
    }

    /// A sheet thrown out that no picture wants is not asked for again — the
    /// server has files for things this client never draws, like the parallax
    /// screens — until a picture wants it, and then it is asked for.
    #[test]
    fn a_sheet_thrown_out_unwanted_is_not_asked_for_again() {
        let floor = hex(FLOOR_DMI);
        let mut m = LiveModel::with_icon_cap(4096); // less than one sheet
        let mut d = datum(1, "parallax screen", 0.0);
        d.icon_file = Some(5);
        m.datums.insert(1, d);
        m.add_file(Loaded::new(5, Some(&floor)));
        m.evict_icons();
        assert!(m.cold.contains(&5), "thrown out, never wanted");
        assert!(m.missing_files().is_empty(), "never drawn, never asked again");
        // A picture wants it now (the player walked onto its z-level): asked for.
        m.wanted.borrow_mut().insert(5);
        assert_eq!(m.missing_files(), vec![5]);
        assert!(!m.cold.contains(&5), "and no longer cold");
    }

    /// A sheet thrown out while a picture wants it (the limit is past everything
    /// on screen) comes back the same: it is not marked cold, and the pixels are
    /// the same as before.
    #[test]
    fn the_picture_is_the_same_after_a_sheet_comes_back() {
        use byond_protocol::view::Atom;
        let floor = hex(FLOOR_DMI);
        let mut m = LiveModel::with_icon_cap(4096); // less than one sheet
        let mut d = datum(1, "mob", 4.0);
        d.icon_file = Some(7);
        m.datums.insert(1, d);
        m.add_file(Loaded::new(7, Some(&floor)));
        m.view.eye = Some((2, 2));
        m.view.mobs.insert(0, Atom { x: 2, y: 2, datum: 1, dir: 2, ..Atom::default() });
        let (buf1, w, h, drawn1) = render_live(&m, 32);
        assert!(drawn1 > 0 && w > 0 && h > 0, "the mob is drawn");
        m.evict_icons();
        assert!(!m.icons.contains_key(&7), "thrown out under pressure");
        assert!(!m.cold.contains(&7), "but it was wanted: it comes back");
        let (_, _, _, drawn2) = render_live(&m, 32);
        assert!(drawn2 < drawn1, "with the sheet gone the mob is not drawn");
        m.add_file(Loaded::new(7, Some(&floor)));
        let (buf3, _, _, drawn3) = render_live(&m, 32);
        assert_eq!(drawn3, drawn1);
        assert_eq!(buf3, buf1, "the same pixels");
    }

    /// Every .dmi under a directory, sorted.
    fn all_dmis(dir: &str) -> Vec<std::path::PathBuf> {
        let mut out = vec![];
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let e = e.unwrap().path();
                if e.is_dir() {
                    walk(&e, out);
                } else if e.extension().is_some_and(|x| x == "dmi") {
                out.push(e);
                }
            }
        }
        walk(std::path::Path::new(dir), &mut out);
        out.sort();
        out
    }

    /// The resident set of this process in kibibytes, by the field of
    /// /proc/self/status.
    fn resident(key: &str) -> usize {
        std::fs::read_to_string("/proc/self/status").unwrap().lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|v| v.split_whitespace().next())
            .map(|v| v.parse::<usize>().unwrap() / 1024)
            .unwrap_or(0)
    }

    /// How much memory the sheets of a real resource take with no limit (the
    /// model of the old viewer, and what a small computer cannot afford): every
    /// .dmi under ~/ss13re/goonstation/icons is loaded, and the resident set is
    /// reported. Run on its own, in its own process:
    /// `cargo test --bin ss13-client measure_icon_memory -- --ignored --nocapture --test-threads=1`
    #[test]
    #[ignore]
    fn measure_icon_memory() {
        let dir = format!("{}/ss13re/goonstation/icons", std::env::var("HOME").unwrap());
        if !std::path::Path::new(&dir).is_dir() {
            eprintln!("no {dir}: the measurement needs the Goonstation icons");
            return;
        }
        let files = all_dmis(&dir);
        let mut m = LiveModel::default();
        let (before, t0) = (resident("VmRSS:"), Instant::now());
        for (n, f) in files.iter().enumerate() {
            let data = std::fs::read(f).unwrap();
            m.add_file(Loaded::new(n as u32 + 1, Some(&data)));
        }
        let held = m.icons.values().filter_map(|s| s.as_ref()).map(|i| i.pixels().len()).sum::<usize>();
        let sheets = m.icons.values().filter(|s| s.is_some()).count();
        println!(
            "no limit: {} files in {:.1} s: {} sheets held, {:.0} MB of pixels kept twice = {:.0} MB; RSS {} -> {} MB, peak {} MB",
            files.len(), t0.elapsed().as_secs_f64(), sheets,
            held as f64 / 1e6, held as f64 / 5e5, before, resident("VmRSS:"), resident("VmHWM:")
        );
        assert!(sheets > 1000, "only {sheets} of {} files became sheets", files.len());
    }

    /// The same measurement with the limit of a player's window
    /// ([`LiveModel::with_icon_cap`], 512 MB as by default): sheets past the
    /// limit are thrown out as they arrive, least wanted first, the way the
    /// play loop does it. The tracked memory must stay at the limit plus the
    /// sheet being thrown out; the resident set corroborates. Run on its own,
    /// in its own process, like [`measure_icon_memory`].
    #[test]
    #[ignore]
    fn measure_icon_memory_capped() {
        let dir = format!("{}/ss13re/goonstation/icons", std::env::var("HOME").unwrap());
        if !std::path::Path::new(&dir).is_dir() {
            eprintln!("no {dir}: the measurement needs the Goonstation icons");
            return;
        }
        let files = all_dmis(&dir);
        let cap = 512 << 20;
        let mut m = LiveModel::with_icon_cap(cap);
        let (before, t0) = (resident("VmRSS:"), Instant::now());
        let mut biggest = 0;
        for (n, f) in files.iter().enumerate() {
            let data = std::fs::read(f).unwrap();
            m.add_file(Loaded::new(n as u32 + 1, Some(&data)));
            biggest = biggest.max(m.icons.values().filter_map(|s| s.as_ref()).map(|i| i.pixels().len() * 2).max().unwrap_or(0));
            m.evict_icons(); // the play loop does this every step
        }
        let sheets = m.icons.values().filter(|s| s.is_some()).count();
        println!(
            "limit {} MB: {} files in {:.1} s: {} sheets held, {} MB tracked; the sheet being thrown out is {} MB; RSS {} -> {} MB, peak {} MB",
            cap >> 20, files.len(), t0.elapsed().as_secs_f64(), sheets,
            m.sheet_bytes as f64 / 1e6, biggest as f64 / 1e6,
            before, resident("VmRSS:"), resident("VmHWM:")
        );
        assert!(m.sheet_bytes <= cap + biggest, "the limit plus the sheet being thrown out: {} > {}", m.sheet_bytes, cap + biggest);
    }
}
