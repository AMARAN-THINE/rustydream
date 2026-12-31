//! What the player can see: line of sight past opaque things, and BYOND's own darkness (`luminosity`,
//! `see_in_dark`; not Goonstation's light, which is a picture like any other).
//!
//! The server sends everything on the screen, also what is behind walls, and the client hides it by `mob.sight`.
//! Rules, and the recordings of the real client in `tests/data/sight-stock.txt`, are from fugue
//! (shell/mapvisibility.cpp, tests/data/visibility-world and darkness-world, commit 5a1db95, Unlicense).
use byond_protocol::view::sight::*;

/// Left, bottom, right, top, all included.
pub type Rect = (i32, i32, i32, i32);

/// What a tile and the things on it do to light.
#[derive(Clone, Copy, Default)]
pub struct Tile {
    pub opaque: bool,
    /// The highest luminosity of the turf and the things on it.
    pub glow: u8,
    /// Its area has luminosity.
    pub bright: bool,
}

/// Whose turn it is to be hidden.
#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Turf,
    Obj,
    Mob,
    /// Our own mob.
    Me,
}

/// How far beyond the picture tiles count: a light of 6 reaches five tiles.
pub const MARGIN: i32 = 5;

/// Which tiles can be seen.
pub struct Field {
    sight: u32,
    /// The tiles on the picture; the arrays go [`MARGIN`] further.
    shown: Rect,
    width: usize,
    height: usize,
    /// In line of sight.
    open: Vec<bool>,
    /// Neither dark nor out of reach of a lamp.
    lit: Vec<bool>,
}

impl Field {
    /// `tile` says what is on each tile of `shown` and [`MARGIN`] tiles around it.
    pub fn new(eye: (i32, i32), sight: u32, see_in_dark: u8, shown: Rect, mut tile: impl FnMut(i32, i32) -> Tile) -> Field {
        let (x0, y0) = (shown.0 - MARGIN, shown.1 - MARGIN);
        let (width, height) = ((shown.2 - x0 + 1 + MARGIN).max(1) as usize, (shown.3 - y0 + 1 + MARGIN).max(1) as usize);
        let tiles: Vec<Tile> = (0..width * height).map(|i| tile(x0 + (i % width) as i32, y0 + (i / width) as i32)).collect();
        let eye = (eye.0 - x0, eye.1 - y0);
        let wall: Vec<bool> = tiles.iter().map(|t| t.opaque).collect();
        let open = if sight & SEE_THRU != 0 { vec![true; wall.len()] } else { in_sight(width, height, eye, &wall) };
        let mut glow: Vec<u8> = tiles.iter().zip(&open).map(|(t, o)| if *o { t.glow } else { 0 }).collect();
        if (0..width as i32).contains(&eye.0) && (0..height as i32).contains(&eye.1) {
            let i = eye.1 as usize * width + eye.0 as usize;
            glow[i] = glow[i].max(see_in_dark);
        }
        spread(&mut glow, width, &open, &wall, sight & SEE_THRU != 0);
        let lit = tiles.iter().zip(&glow).map(|(t, g)| t.bright || *g > 0).collect();
        Field { sight, shown, width, height, open, lit }
    }

    /// SEE_SELF shows our own mob also when it is invisible.
    pub fn sees_self(&self) -> bool {
        self.sight & SEE_SELF != 0
    }

    fn index(&self, x: i32, y: i32) -> Option<usize> {
        let (x, y) = (x - self.shown.0 + MARGIN, y - self.shown.1 + MARGIN);
        ((0..self.width as i32).contains(&x) && (0..self.height as i32).contains(&y)).then(|| y as usize * self.width + x as usize)
    }

    /// Whether a tile is seen, apart from the flags that show turfs, objects or mobs anywhere.
    pub fn sees(&self, x: i32, y: i32) -> bool {
        self.sight & BLIND == 0 && self.index(x, y).is_some_and(|i| self.open[i] && self.lit[i])
    }

    /// Whether something on tile `at` that is drawn over the pixels `over` of the map is seen. It is seen whole
    /// or not at all: whole if any tile it is drawn on is in sight. Light counts only where it stands.
    pub fn shows(&self, kind: Kind, at: (i32, i32), over: Rect) -> bool {
        let anywhere = match kind {
            Kind::Turf => SEE_TURFS,
            Kind::Obj => SEE_OBJS,
            Kind::Mob => SEE_MOBS,
            Kind::Me => SEE_MOBS | SEE_SELF,
        };
        if self.sight & BLIND != 0 {
            return false;
        }
        if self.sight & anywhere != 0 {
            return true;
        }
        if !self.index(at.0, at.1).is_some_and(|i| self.lit[i]) {
            return false;
        }
        let (x0, y0) = (over.0.div_euclid(32).max(self.shown.0), over.1.div_euclid(32).max(self.shown.1));
        let (x1, y1) = (over.2.div_euclid(32).min(self.shown.2), over.3.div_euclid(32).min(self.shown.3));
        (y0..=y1).any(|y| (x0..=x1).any(|x| self.index(x, y).is_some_and(|i| self.open[i])))
    }

    /// With SEE_BLACKNESS unseen tiles are painted black, over what hangs into them; not for those who see everything.
    pub fn black(&self) -> impl Iterator<Item = (i32, i32)> + '_ {
        const ALL: u32 = SEE_TURFS | SEE_OBJS | SEE_MOBS;
        let on = self.sight & SEE_BLACKNESS != 0 && self.sight & ALL != ALL;
        let (x0, y0, x1, y1) = self.shown;
        (y0..=y1).filter(move |_| on).flat_map(move |y| (x0..=x1).map(move |x| (x, y))).filter(|&(x, y)| !self.sees(x, y))
    }
}

fn around(i: usize, width: usize, len: usize) -> impl Iterator<Item = usize> {
    let (x, y) = ((i % width) as isize, (i / width) as isize);
    let (w, h) = (width as isize, (len / width) as isize);
    (-1..=1).flat_map(move |dy| (-1..=1).map(move |dx| (dx, dy))).filter(|d| *d != (0, 0)).filter_map(move |(dx, dy)| ((0..w).contains(&(x + dx)) && (0..h).contains(&(y + dy))).then(|| ((y + dy) * w + x + dx) as usize))
}

/// Two passes outward from the eye, by rings that are squares and by rings that are diamonds; a tile is reached from
/// a clear neighbour one ring nearer. Then the walls between or in the corner of what was reached.
fn in_sight(width: usize, height: usize, eye: (i32, i32), wall: &[bool]) -> Vec<bool> {
    const WALL: i32 = -1;
    let len = width * height;
    let pass = |far: &dyn Fn(i32, i32) -> i32, only: Option<&[i32]>| {
        let ring = |i: usize| far(((i % width) as i32 - eye.0).abs(), ((i / width) as i32 - eye.1).abs());
        let mut order: Vec<(i32, usize)> = (0..len).map(|i| (ring(i), i)).collect();
        order.sort_unstable();
        let mut reached = vec![0; len];
        for (d, i) in order {
            if d > 0 && (wall[i] || only.is_none_or(|o| o[i] != 0)) && around(i, width, len).any(|n| reached[n] == d - 1) {
                reached[i] = if wall[i] { WALL } else { d };
            }
        }
        reached
    };
    let square = pass(&|x, y| x.max(y), None);
    let mut open: Vec<bool> = pass(&|x, y| x + y, Some(&square)).iter().map(|v| *v != 0).collect();
    if (0..width as i32).contains(&eye.0) && (0..height as i32).contains(&eye.1) {
        open[eye.1 as usize * width + eye.0 as usize] = true;
    }
    let borders: Vec<usize> = (0..len).filter(|&i| wall[i] && !open[i]).filter(|&i| {
        let (x, y) = ((i % width) as i32, (i / width) as i32);
        let at = |v: &[bool], dx: i32, dy: i32| (0..width as i32).contains(&(x + dx)) && (0..height as i32).contains(&(y + dy)) && v[(y + dy) as usize * width + (x + dx) as usize];
        let side = |dx, dy| at(&open, dx, dy) && at(wall, dx, dy);
        at(&open, -1, 0) && at(&open, 1, 0) || at(&open, 0, -1) && at(&open, 0, 1)
            || [(-1, -1), (-1, 1), (1, -1), (1, 1)].iter().any(|&(dx, dy)| at(&open, dx, dy) && !at(wall, dx, dy) && side(dx, 0) && side(0, dy))
    }).collect();
    borders.into_iter().for_each(|i| open[i] = true);
    open
}

/// Light loses one with each tile, and only goes where we can see. Walls take it and keep it.
fn spread(glow: &mut [u8], width: usize, open: &[bool], wall: &[bool], through: bool) {
    let own = glow.to_vec();
    for level in (2..=glow.iter().copied().max().unwrap_or(0)).rev() {
        for i in 0..glow.len() {
            if glow[i] != level || !through && wall[i] && own[i] != level {
                continue;
            }
            for n in around(i, width, glow.len()) {
                if open[n] && glow[n] < level - 1 {
                    glow[n] = level - 1;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const STOCK: &str = include_str!("../tests/data/sight-stock.txt");

    /// The tile at 1-based (x, y) of a mask whose first row is the top one.
    fn cell(mask: &str, x: i32, y: i32) -> bool {
        let rows: Vec<&str> = mask.split('/').collect();
        rows[rows.len() - y as usize].as_bytes()[x as usize - 1] != b'0'
    }

    /// 80 rooms with random walls: view() of the real server from (5, 6).
    #[test]
    fn walls_hide_as_in_byond() {
        let mut n = 0;
        for l in STOCK.lines().filter_map(|l| l.strip_prefix("view ")) {
            let (walls, mask) = l.split_once(' ').unwrap();
            let walls: Vec<(i32, i32)> = walls.split(',').map(|w| w.split_once(':').unwrap()).map(|(x, y)| (x.parse().unwrap(), y.parse().unwrap())).collect();
            let f = Field::new((5, 6), 0, 2, (1, 1, 11, 11), |x, y| Tile { opaque: walls.contains(&(x, y)) || !(1..=11).contains(&x) || !(1..=11).contains(&y), glow: 0, bright: true });
            // Column 11 is out of the range of that view().
            for (x, y) in (1..=11).flat_map(|y| (1..=10).map(move |x| (x, y))) {
                assert_eq!(f.sees(x, y), cell(mask, x, y), "({x},{y}) of {l}");
            }
            n += 1;
        }
        assert_eq!(n, 80);
    }

    /// 32 pictures of the real client: dark rooms, lamps, walls, and mob.sight.
    #[test]
    fn darkness_and_sight_as_in_byond() {
        let mut n = 0;
        for l in STOCK.lines().filter_map(|l| l.strip_prefix("dark ")) {
            let [config, mask, markers] = l.split(' ').collect::<Vec<_>>()[..] else { panic!("{l}") };
            let p: HashMap<&str, &str> = config.split('&').map(|c| c.split_once('=').unwrap()).collect();
            let get = |k: &str, or: i32| p.get(k).map_or(or, |v| v.parse().unwrap());
            let size = get("size", 9);
            let sight = match p["sight"] {
                "normal" => 0,
                "blackness" => SEE_BLACKNESS,
                "objs" => SEE_OBJS,
                "turfs" => SEE_TURFS,
                "ghost" => SEE_TURFS | SEE_OBJS | SEE_MOBS,
                "through" => SEE_THRU,
                "self" => SEE_SELF,
                other => panic!("{other}"),
            };
            let eye = (get("eyex", 5), get("eyey", 5));
            let lamp = (get("lampx", 3), get("lampy", 5));
            let shown = (eye.0 - 4, eye.1 - 4, eye.0 + 4, eye.1 + 4);
            let f = Field::new(eye, sight, get("see", 0) as u8, shown, |x, y| {
                let inside = (1..=size).contains(&x) && (1..=size).contains(&y);
                let wall = get("wall", 0) == 1 && x == get("wallx", 6) && !(p.get("door") == Some(&"open") && y == 5);
                // The server tells of light 6 tiles from the eye here.
                let told = (x - eye.0).abs().max((y - eye.1).abs()) <= 6;
                Tile { opaque: !inside || wall, glow: if (x, y) == lamp && told { get("lamp", 0) as u8 } else { 0 }, bright: inside && get("ambient", 1) == 1 }
            });
            let over = |(x, y): (i32, i32), dx: i32| (x * 32 + dx, y * 32, x * 32 + dx + 31, y * 32 + 31);
            for (x, y) in (0..81).map(|i| (i % 9, i / 9)) {
                let at = (shown.0 + x, shown.1 + y);
                assert_eq!(f.shows(Kind::Turf, at, over(at, 0)), cell(mask, x + 1, y + 1), "{at:?} of {l}");
            }
            let seen: Vec<&str> = markers.split(',').collect();
            assert_eq!(f.shows(Kind::Me, eye, over(eye, 0)), seen.contains(&"observer"), "{l}");
            assert_eq!(f.shows(Kind::Obj, (8, 5), over((8, 5), get("offset", 0))), seen.contains(&"target"), "{l}");
            if get("lamp_invisible", 0) == 0 {
                assert_eq!(f.shows(Kind::Obj, lamp, over(lamp, 0)), seen.contains(&"lamp"), "{l}");
            }
            n += 1;
        }
        assert_eq!(n, 32);
    }

    /// The flags one by one, behind a wall at x = 6; from fugue's sceneAndSight and sight-flags-world.
    #[test]
    fn flags_and_big_things() {
        let field = |sight| Field::new((5, 5), sight, 2, (1, 1, 9, 9), |x, _| Tile { opaque: x == 6, glow: 0, bright: true });
        let behind = (8 * 32, 5 * 32, 8 * 32 + 31, 5 * 32 + 31);
        for sight in [0, SEE_BLACKNESS, SEE_SELF, 0x40, 0x100, SEE_MOBS, SEE_OBJS, SEE_TURFS, SEE_THRU, BLIND] {
            let f = field(sight);
            for (kind, flag) in [(Kind::Mob, SEE_MOBS), (Kind::Obj, SEE_OBJS), (Kind::Turf, SEE_TURFS), (Kind::Me, SEE_MOBS | SEE_SELF)] {
                assert_eq!(f.shows(kind, (8, 5), behind), sight & (flag | SEE_THRU) != 0, "{sight:x}");
            }
            assert_eq!(f.shows(Kind::Turf, (6, 5), (6 * 32, 5 * 32, 6 * 32 + 31, 5 * 32 + 31)), sight != BLIND, "the wall itself");
        }
        // Reaching over the wall's tile: seen whole. Just not reaching it: not.
        assert!(field(0).shows(Kind::Obj, (8, 5), (7 * 32 - 1, 5 * 32, 8 * 32, 5 * 32 + 31)));
        assert!(!field(0).shows(Kind::Obj, (8, 5), (7 * 32, 5 * 32, 8 * 32, 5 * 32 + 31)));
        assert_eq!(field(0).black().count(), 0);
        assert_eq!(field(SEE_BLACKNESS).black().count(), 27);
        assert_eq!(field(SEE_BLACKNESS | SEE_OBJS | SEE_MOBS).black().count(), 27);
        assert_eq!(field(SEE_BLACKNESS | SEE_OBJS | SEE_MOBS | SEE_TURFS).black().count(), 0);
    }

    /// Whatever the server says: no panic, no endless loop.
    #[test]
    fn odd_input() {
        for eye in [(-100_000, 5), (i32::from(u16::MAX), 0), (3, 3)] {
            let f = Field::new(eye, 0, 255, (0, 0, 4, 4), |x, y| Tile { opaque: (x + y) % 3 == 0, glow: 255, bright: false });
            assert!(!f.sees(i32::MAX - 100, 0));
            f.shows(Kind::Obj, (0, 0), (-1 << 20, -1 << 20, 1 << 20, 1 << 20));
        }
        Field::new((0, 0), 0, 0, (5, 5, 0, 0), |_, _| Tile::default());
    }
}
