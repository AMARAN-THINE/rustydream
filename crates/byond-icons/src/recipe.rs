//! `DDMI` files: icons made at run time with /icon procs, sent as the steps to make them.
//! Every step, and what it does to each pixel, compared with what DreamDaemon 516.1694 says of its own
//! icons (GetPixel): tests/recipes.rs.
//!
//! `DDMI [u32 length]`, then a small stack program:
//! * `01 [u32 file]`: push that icon, ffff an empty one. `05 [text z]`: push a text.
//! * `08 05 [state z] 40 [dir][frame][moving]`: only that state of the icon (each ff = all), unnamed
//! * `03 [r][g][b][a]`: push a colour
//! * `42 [how]`: Blend() the top onto the one below: 0 add, 1 subtract, 2 or, 3 and, 4 multiply,
//!   7 overlay, 8 underlay. `4d [how][i16 x][i16 y]`: the same, with its lower left corner on that pixel (1, 1: in place)
//! * `41 [dir][frame][moving][u32 delay]`: Insert() of icon and state name on top into the one below
//! * `43 [f32; 3]` SetIntensity (-1: as red), `44 [dir]` Flip, `45 [f32]` Turn, `47 [dir][u16 n][wrap]`
//!   Shift, `48 [u8 0]` SwapColor, `49 [i16; 4]` DrawBox, `4a [n][f32; n]` MapColors, `4b [u16 w][u16 h]`
//!   Scale, `4c [i16; 4]` Crop
//!
//! Directions are numbered as in icons: south, north, east, west, then the diagonals.
use crate::{Icon, State};

#[derive(Debug, Clone, PartialEq)]
enum Op {
    Icon(u32),
    Text(String),
    Only { dir: u8, frame: u8, moving: u8 },
    Color([u8; 4]),
    Blend(u8, i32, i32),
    Insert { dir: u8, frame: u8, moving: u8 },
    Intensity([f32; 3]),
    Flip(u8),
    Turn(f32),
    Shift(u8, i32, bool),
    Swap,
    Box([i32; 4]),
    Map(Box<[f32; 20]>),
    Scale(u32, u32),
    Crop([i32; 4]),
}

/// A parsed file: fetch [`Recipe::files`], then [`Recipe::cook`].
#[derive(Debug, Clone, PartialEq)]
pub struct Recipe(Vec<Op>);

const EMPTY: u32 = 0xffff;
const ALL: u8 = 255;
/// Icons larger than this are refused, to be safe from a broken recipe.
const LARGEST: u32 = 4096;

type Px = [u8; 4];

/// One state, taken apart: the picture for frame f and direction d is `images[f * dirs + d]`.
#[derive(Clone)]
struct Pic {
    state: State,
    images: Vec<Vec<Px>>,
}

#[derive(Clone)]
struct Pics {
    w: u32,
    h: u32,
    states: Vec<Pic>,
}

enum Item {
    Icon(Pics),
    Color(Px),
    Text(String),
}

impl Recipe {
    /// `None` if it is no recipe; `Some(Err(code))` if it has a step nobody has seen yet.
    pub fn read(b: &[u8]) -> Option<Result<Recipe, u8>> {
        let mut r = b.strip_prefix(b"DDMI")?;
        if u32::from_le_bytes(take(&mut r)?) as usize != r.len() {
            return None;
        }
        let r = &mut r;
        let mut ops = vec![];
        while !r.is_empty() {
            let [code] = take(r)?;
            ops.push(match code {
                1 => Op::Icon(u32::from_le_bytes(take(r)?)),
                3 => Op::Color(take(r)?),
                5 => {
                    let end = r.iter().position(|&c| c == 0)?;
                    let text = String::from_utf8_lossy(&r[..end]).into_owned();
                    *r = &r[end + 1..];
                    Op::Text(text)
                }
                8 => continue,
                0x40 => {
                    let [dir, frame, moving] = take(r)?;
                    Op::Only { dir, frame, moving }
                }
                0x41 => {
                    let [dir, frame, moving] = take(r)?;
                    take::<4>(r)?;
                    Op::Insert { dir, frame, moving }
                }
                0x42 => Op::Blend(take::<1>(r)?[0], 0, 0),
                0x43 => Op::Intensity([float(r)?, float(r)?, float(r)?]),
                0x44 => Op::Flip(take::<1>(r)?[0]),
                0x45 => Op::Turn(float(r)?),
                0x47 => Op::Shift(take::<1>(r)?[0], u16::from_le_bytes(take(r)?).into(), take::<1>(r)?[0] != 0),
                0x48 => {
                    take::<1>(r)?;
                    Op::Swap
                }
                0x49 => Op::Box([short(r)?, short(r)?, short(r)?, short(r)?]),
                0x4a => {
                    let n = take::<1>(r)?[0] as usize;
                    let v = (0..n).map(|_| float(r)).collect::<Option<Vec<_>>>()?;
                    // Rows red, green, blue, alpha, constant; short ones leave alpha alone.
                    let mut m = [0.0; 20];
                    match n {
                        9 | 12 => {
                            for (i, f) in v.iter().enumerate() {
                                m[if i < 9 { i / 3 * 4 } else { 16 } + i % 3] = *f;
                            }
                            m[15] = 1.0;
                        }
                        16 | 20 => m[..n].copy_from_slice(&v),
                        _ => return Some(Err(code)),
                    }
                    Op::Map(Box::new(m))
                }
                0x4b => Op::Scale(u16::from_le_bytes(take(r)?).into(), u16::from_le_bytes(take(r)?).into()),
                0x4c => Op::Crop([short(r)?, short(r)?, short(r)?, short(r)?]),
                0x4d => Op::Blend(take::<1>(r)?[0], short(r)? - 1, short(r)? - 1),
                _ => return Some(Err(code)),
            });
        }
        Some(Ok(Recipe(ops)))
    }

    pub fn parse(b: &[u8]) -> Option<Recipe> {
        Recipe::read(b)?.ok()
    }

    pub fn files(&self) -> impl Iterator<Item = u32> + '_ {
        self.0.iter().filter_map(|o| if let Op::Icon(file) = o { Some(*file) } else { None }).filter(|f| *f != EMPTY)
    }

    /// `None`: a file is not here yet, or it makes no sense.
    pub fn cook<'a>(&self, icon: impl Fn(u32) -> Option<&'a Icon>) -> Option<Icon> {
        let mut stack = vec![];
        for op in &self.0 {
            match op {
                Op::Icon(EMPTY) => stack.push(Item::Icon(Pics { w: 0, h: 0, states: vec![] })),
                Op::Icon(file) => stack.push(Item::Icon(Pics::of(icon(*file)?))),
                Op::Text(t) => stack.push(Item::Text(t.clone())),
                Op::Color(c) => stack.push(Item::Color(*c)),
                Op::Blend(how, x, y) => {
                    let (top, Item::Icon(mut under)) = (stack.pop()?, stack.pop()?) else { return None };
                    under.blend(&top, *how, *x, *y)?;
                    stack.push(Item::Icon(under));
                }
                Op::Only { dir, frame, moving } => {
                    let (Item::Text(name), Item::Icon(all)) = (stack.pop()?, stack.pop()?) else { return None };
                    stack.push(Item::Icon(all.only(&name, *dir, *frame, *moving)));
                }
                Op::Insert { dir, frame, moving } => {
                    let (Item::Text(name), Item::Icon(new), Item::Icon(mut into)) = (stack.pop()?, stack.pop()?, stack.pop()?) else { return None };
                    into.insert(new, name, *dir, *frame, *moving);
                    stack.push(Item::Icon(into));
                }
                Op::Swap => {
                    let (Item::Color(new), Item::Color(old), Some(Item::Icon(i))) = (stack.pop()?, stack.pop()?, stack.last_mut()) else { return None };
                    i.each(|p| if p == old { new } else { p });
                }
                Op::Box(b) => {
                    let (Item::Color(c), Some(Item::Icon(i))) = (stack.pop()?, stack.last_mut()) else { return None };
                    let (xs, ys) = (b[0].min(b[2])..=b[0].max(b[2]), b[1].min(b[3])..=b[1].max(b[3]));
                    i.redraw(i.w, i.h, |p, x, y| if xs.contains(&(x + 1)) && ys.contains(&(y + 1)) { c } else { p.get(x, y) });
                }
                _ => {
                    let Some(Item::Icon(i)) = stack.last_mut() else { return None };
                    let (w, h) = (i.w as i32, i.h as i32);
                    match op {
                        Op::Intensity(v) => {
                            let by = v.map(|f| if f < 0.0 { v[0] } else { f });
                            i.each(|p| [byte(p[0] as f32 * by[0]), byte(p[1] as f32 * by[1]), byte(p[2] as f32 * by[2]), p[3]]);
                        }
                        Op::Map(m) => i.each(|p| {
                            if p[3] == 0 && m[19] <= 0.0 {
                                return [0; 4];
                            }
                            std::array::from_fn(|c| byte((0..4).map(|j| p[j] as f32 * m[j * 4 + c]).sum::<f32>() + m[16 + c] * 255.0))
                        }),
                        Op::Flip(dir) => {
                            let (dx, dy) = step(*dir);
                            // As with Turn().
                            if w != h && dx != 0 && dy != 0 {
                                continue;
                            }
                            // Diagonals mirror along the other diagonal's line.
                            i.redraw(i.w, i.h, |p, x, y| match (dx, dy) {
                                (0, _) => p.get(x, h - 1 - y),
                                (_, 0) => p.get(w - 1 - x, y),
                                (a, b) if a == b => p.get(h - 1 - y, w - 1 - x),
                                _ => p.get(y, x),
                            });
                        }
                        Op::Shift(dir, n, wrap) => {
                            let ((dx, dy), n) = (step(*dir), *n);
                            i.redraw(i.w, i.h, |p, x, y| {
                                let (x, y) = (x - dx * n, y - dy * n);
                                if *wrap { p.get(x.rem_euclid(w.max(1)), y.rem_euclid(h.max(1))) } else { p.get(x, y) }
                            });
                        }
                        Op::Turn(angle) => i.turn(*angle),
                        Op::Scale(w, h) if (1..=LARGEST).contains(w) && (1..=LARGEST).contains(h) => i.scale(*w, *h),
                        Op::Crop([x1, y1, x2, y2]) => {
                            // Edges: left, top, right, bottom, counted from the top left corner.
                            let (x, y) = (*x1.min(x2), h - *y1.max(y2));
                            let (w, h) = (x1.abs_diff(*x2), y1.abs_diff(*y2));
                            if w.max(h) > LARGEST {
                                return None;
                            }
                            i.redraw(w, h, |p, px, py| p.get(px + x, py + y));
                        }
                        _ => return None,
                    }
                }
            }
        }
        match (stack.pop(), stack.pop()) {
            (Some(Item::Icon(i)), None) => i.finish(),
            _ => None,
        }
    }
}

fn take<const N: usize>(r: &mut &[u8]) -> Option<[u8; N]> {
    let (a, b) = r.split_first_chunk()?;
    *r = b;
    Some(*a)
}

fn float(r: &mut &[u8]) -> Option<f32> {
    take(r).map(f32::from_le_bytes).filter(|f| f.is_finite())
}

fn short(r: &mut &[u8]) -> Option<i32> {
    take(r).map(|b| i16::from_le_bytes(b).into())
}

fn byte(f: f32) -> u8 {
    (f + 0.5).clamp(0.0, 255.0) as u8
}

/// Right and up for the number of a direction.
fn step(dir: u8) -> (i32, i32) {
    [(0, -1), (0, 1), (1, 0), (-1, 0), (1, -1), (-1, -1), (1, 1), (-1, 1)].get(dir as usize).copied().unwrap_or_default()
}

/// One picture; y goes up from the lower left corner. Clear outside.
struct View<'a> {
    px: &'a [Px],
    w: i32,
    h: i32,
}

impl View<'_> {
    fn get(&self, x: i32, y: i32) -> Px {
        if (0..self.w).contains(&x) && (0..self.h).contains(&y) { self.px[((self.h - 1 - y) * self.w + x) as usize] } else { [0; 4] }
    }
}

impl Pic {
    /// The picture for a direction and frame it may not have.
    fn image(&self, dir: u32, frame: u32) -> &[Px] {
        let dirs = self.state.dirs.max(1);
        let dir = match dir {
            d if d < dirs => d,
            4 | 6 if dirs == 4 => 2,
            5 | 7 if dirs == 4 => 3,
            _ => 0,
        };
        self.images.get((frame % self.state.frames.max(1) * dirs + dir) as usize).map_or(&[], Vec::as_slice)
    }

    /// With at least so many directions and frames.
    fn widen(&mut self, dirs: u32, frames: u32) {
        let (dirs, frames) = (dirs.max(self.state.dirs).max(1), frames.max(self.state.frames).max(1));
        if (dirs, frames) != (self.state.dirs, self.state.frames) {
            self.images = (0..frames).flat_map(|f| (0..dirs).map(move |d| (d, f))).map(|(d, f)| self.image(d, f).to_vec()).collect();
            (self.state.dirs, self.state.frames) = (dirs, frames);
        }
    }
}

impl Pics {
    fn of(icon: &Icon) -> Pics {
        let states = icon.states.iter().map(|s| {
            let n = s.dirs.max(1) * s.frames.max(1);
            let images = (0..n).map(|i| icon.crop(&icon.frame(s, i % s.dirs.max(1), i / s.dirs.max(1))).as_chunks().0.to_vec()).collect();
            Pic { state: State { dirs: s.dirs.max(1), frames: s.frames.max(1), ..s.clone() }, images }
        });
        Pics { w: icon.width, h: icon.height, states: states.collect() }
    }

    fn finish(self) -> Option<Icon> {
        let n: u32 = self.states.iter().map(|s| s.images.len() as u32).sum();
        let (w, h) = (self.w, self.h);
        if n == 0 || w == 0 || h == 0 {
            return None;
        }
        let mut image = vec![0; (n * w * h * 4) as usize];
        let all = self.states.iter().flat_map(|s| &s.images);
        for (i, px) in all.enumerate() {
            for (y, row) in px.chunks_exact(w as usize).enumerate() {
                let at = (y as u32 * n * w + i as u32 * w) as usize * 4;
                image[at..at + row.len() * 4].copy_from_slice(row.as_flattened());
            }
        }
        let mut first = 0;
        let states = self.states.into_iter().map(|s| {
            let state = State { first, ..s.state };
            first += s.images.len() as u32;
            state
        });
        Some(Icon { width: w, height: h, sheet_width: n * w, sheet_height: h, has_metadata: true, states: states.collect(), image, names: Default::default() })
    }

    fn each(&mut self, f: impl Fn(Px) -> Px) {
        self.states.iter_mut().flat_map(|s| &mut s.images).flatten().for_each(|p| *p = f(*p));
    }

    /// Every picture anew: `f` gives the pixel at x, y (up) from the old picture.
    fn redraw(&mut self, w: u32, h: u32, f: impl Fn(&View, i32, i32) -> Px) {
        let (ow, oh) = (self.w as i32, self.h as i32);
        for px in self.states.iter_mut().flat_map(|s| &mut s.images) {
            let old = View { px, w: ow, h: oh };
            let new = (0..h as i32).rev().flat_map(|y| (0..w as i32).map(move |x| (x, y))).map(|(x, y)| f(&old, x, y)).collect();
            *px = new;
        }
        (self.w, self.h) = (w, h);
    }

    /// Just this state, unnamed. All of them if it is not there.
    fn only(self, name: &str, dir: u8, frame: u8, moving: u8) -> Pics {
        let fits = |s: &&Pic, name: &str| s.state.name == name && (moving == ALL || s.state.movement == (moving == 1));
        let any = |name: &str| self.states.iter().find(|s| fits(s, name)).or_else(|| self.states.iter().find(|s| s.state.name == name));
        let Some(s) = any(name) else { return self };
        let s = s.clone();
        let (dirs, frames) = (if dir == ALL { s.state.dirs } else { 1 }, if frame == ALL { s.state.frames } else { 1 });
        let from = |d: u32, f: u32| s.image(if dir == ALL { d } else { dir.into() }, if frame == ALL { f } else { frame.into() }).to_vec();
        let images = (0..frames).flat_map(|f| (0..dirs).map(move |d| (d, f))).map(|(d, f)| from(d, f)).collect();
        let delay = if frame == ALL { s.state.delay.clone() } else { vec![] };
        let state = State { name: String::new(), first: 0, dirs, frames, delay, movement: false, ..s.state.clone() };
        Pics { w: self.w, h: self.h, states: vec![Pic { state, images }] }
    }

    fn blend(&mut self, top: &Item, how: u8, dx: i32, dy: i32) -> Option<()> {
        let top = match top {
            Item::Color(c) => {
                mix([0; 4], *c, how)?;
                self.each(|p| mix(p, *c, how).unwrap_or(p));
                return Some(());
            }
            Item::Icon(t) => t,
            Item::Text(_) => return None,
        };
        mix([0; 4], [0; 4], how)?;
        let (w, h) = (self.w as i32, self.h as i32);
        for s in &mut self.states {
            let same = top.states.iter().find(|t| t.state.name == s.state.name);
            let Some(t) = same.or_else(|| top.states.first()) else { continue };
            if t.state.frames > s.state.frames {
                (s.state.delay, s.state.loops, s.state.rewind) = (t.state.delay.clone(), t.state.loops, t.state.rewind);
            }
            s.widen(t.state.dirs, t.state.frames);
            let dirs = s.state.dirs;
            for (i, px) in s.images.iter_mut().enumerate() {
                let t = View { px: t.image(i as u32 % dirs, i as u32 / dirs), w: top.w as i32, h: top.h as i32 };
                for (n, p) in px.iter_mut().enumerate() {
                    let (x, y) = (n as i32 % w - dx, h - 1 - n as i32 / w - dy);
                    if (0..t.w).contains(&x) && (0..t.h).contains(&y) {
                        *p = mix(*p, t.get(x, y), how)?;
                    }
                }
            }
        }
        Some(())
    }

    fn insert(&mut self, new: Pics, name: String, dir: u8, frame: u8, moving: u8) {
        let Some(from) = new.states.iter().find(|s| s.state.name.is_empty()).or_else(|| new.states.first()) else { return };
        if self.states.is_empty() {
            (self.w, self.h) = (new.w, new.h);
        }
        let fit = |px: &[Px]| {
            let v = View { px, w: new.w as i32, h: new.h as i32 };
            (0..self.h as i32).rev().flat_map(|y| (0..self.w as i32).map(move |x| (x, y))).map(|(x, y)| v.get(x, y)).collect::<Vec<_>>()
        };
        let mut from = from.clone();
        from.images.iter_mut().for_each(|p| *p = fit(p));
        from.state.movement = moving == 1;
        from.state.name = name;
        let old = self.states.iter().position(|s| s.state.name == from.state.name && s.state.movement == from.state.movement);
        if dir == ALL && frame == ALL {
            match old {
                Some(i) => self.states[i] = from,
                None => self.states.push(from),
            }
            return;
        }
        let blank = vec![[0; 4]; (self.w * self.h) as usize];
        let i = old.unwrap_or_else(|| {
            self.states.push(Pic { state: State { dirs: 1, frames: 1, ..from.state.clone() }, images: vec![blank.clone()] });
            self.states.len() - 1
        });
        let dirs = match dir {
            ALL => from.state.dirs,
            0 => 1,
            1..=3 => 4,
            _ => 8,
        };
        let frames = if frame == ALL { from.state.frames } else { frame as u32 + 1 };
        let s = &mut self.states[i];
        let (had_dirs, had) = (s.state.dirs, s.state.frames);
        s.widen(dirs, frames);
        let dirs = s.state.dirs;
        for (n, px) in s.images.iter_mut().enumerate() {
            let (d, f) = (n as u32 % dirs, n as u32 / dirs);
            if (dir == ALL || d == dir as u32) && (frame == ALL || f == frame as u32) {
                *px = from.image(if dir == ALL { d } else { 0 }, if frame == ALL { f } else { 0 }).to_vec();
            } else if old.is_none() || f >= had || d >= had_dirs {
                px.clone_from(&blank);
            }
        }
    }

    /// Clockwise about the middle.
    fn turn(&mut self, angle: f32) {
        // DreamDaemon leaves icons alone that are not square.
        if self.w != self.h {
            return;
        }
        let (s, c) = angle.to_radians().sin_cos();
        let mid = (self.w as f32 - 1.0) / 2.0;
        self.redraw(self.w, self.h, |p, x, y| {
            let (x, y) = (x as f32 - mid, y as f32 - mid);
            p.get((x * c - y * s + mid).round() as i32, (x * s + y * c + mid).round() as i32)
        });
    }

    /// Smaller: each new pixel is the mean of what it covers. Larger: the nearest.
    fn scale(&mut self, w: u32, h: u32) {
        let range = |i: i32, old: u32, new: u32| {
            let f = old as f32 / new as f32;
            let from = i as f32 * f;
            if f < 1.0 { (from.floor(), from.floor() + 1.0) } else { (from, from + f) }
        };
        let (ow, oh) = (self.w, self.h);
        let part = |i: i32, r: (f32, f32)| (((i + 1) as f32).min(r.1) - (i as f32).max(r.0)).max(0.0);
        self.redraw(w, h, |p, x, y| {
            // Counted from the top.
            let (xs, ys) = (range(x, ow, w), range(h as i32 - 1 - y, oh, h));
            // Clear pixels have no colour to give.
            let (mut sum, mut all, mut seen) = ([0.0f32; 4], 0.0, 0.0);
            for sy in ys.0 as i32..(ys.1.ceil() as i32).min(p.h) {
                for sx in xs.0 as i32..(xs.1.ceil() as i32).min(p.w) {
                    let much = part(sx, xs) * part(sy, ys);
                    let c = p.get(sx, p.h - 1 - sy);
                    c.iter().zip(&mut sum).for_each(|(c, s)| *s += *c as f32 * much);
                    all += much;
                    seen += if c[3] > 0 { much } else { 0.0 };
                }
            }
            if seen <= 0.0 { [0; 4] } else { [byte(sum[0] / seen), byte(sum[1] / seen), byte(sum[2] / seen), byte(sum[3] / all)] }
        });
    }
}

/// Blend() for one pixel, `t` onto `b`.
fn mix(b: Px, t: Px, how: u8) -> Option<Px> {
    let mul = |a: u8, b: u8| ((a as u32 * b as u32 + 127) / 255) as u8;
    let each = |f: fn(u8, u8) -> u8| [f(b[0], t[0]), f(b[1], t[1]), f(b[2], t[2]), mul(b[3], t[3])];
    Some(match how {
        0 | 3 => each(u8::saturating_add),
        1 => each(u8::saturating_sub),
        2 => {
            // Where only one of them is, that one.
            if b[3] == 0 { t } else if t[3] == 0 { b } else { [b[0].saturating_add(t[0]), b[1].saturating_add(t[1]), b[2].saturating_add(t[2]), over(b, t)[3]] }
        }
        4 => std::array::from_fn(|i| mul(b[i], t[i])),
        7 => over(b, t),
        8 => over(t, b),
        _ => return None,
    })
}

/// The colour below counts in full however clear it is, but not where nothing is.
fn over(b: Px, t: Px) -> Px {
    if b[3] == 0 || t[3] == 0 {
        return if t[3] == 0 { b } else { t };
    }
    let ta = t[3] as u32;
    let c = |t: u8, b: u8| ((t as u32 * ta + b as u32 * (255 - ta) + 127) / 255) as u8;
    [c(t[0], b[0]), c(t[1], b[1]), c(t[2], b[2]), c(255, b[3])]
}

#[cfg(test)]
mod tests {
    use super::*;
    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }
    fn icon(name: &str, image: Vec<u8>) -> Icon {
        let states = vec![State { name: name.into(), first: 0, dirs: 1, frames: 1, delay: vec![], loops: 0, rewind: false, movement: false }];
        Icon { width: 2, height: 1, sheet_width: 2, sheet_height: 1, has_metadata: true, states, image, names: Default::default() }
    }

    #[test]
    fn goonstation_arm() {
        // skin colour multiplied in, then the blood on top
        let file = hex("44444d493700000001d7180000080561726d5f6c6566740040ffffff03ffe2adff420401d7180000080561726d5f6c6566745f626c6f6f640040ffffff4207");
        let r = Recipe::parse(&file).unwrap();
        assert_eq!(r.files().collect::<Vec<_>>(), [0x18d7, 0x18d7]);
        let mut base = icon("arm_left", vec![255, 255, 255, 255, 0, 0, 0, 0]);
        base.states.push(State { name: "arm_left_blood".into(), ..base.states[0].clone() });
        let i = r.cook(|_| Some(&base)).unwrap();
        // both states share one picture here, so the "blood" is the same white
        assert_eq!((i.width, i.image.as_slice()), (2, &[255, 255, 255, 255, 0, 0, 0, 0][..]));
        assert!((0..file.len()).all(|n| Recipe::parse(&file[..n]).is_none()));
    }
}
