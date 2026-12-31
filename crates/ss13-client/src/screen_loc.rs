//! Where screen objects go: BYOND's `screen_loc`, ref `/atom/movable/var/screen_loc`.
//! `1,1` is the bottom left tile. `x:pixels,y:pixels`; edges by name with an offset
//! (`EAST-1:4,NORTH`), in either order; `CENTER`; and `a to b` fills a rectangle.

/// Positions in game pixels from the bottom left, one per tile. Empty if it cannot be
/// read or is meant for another map control (`mapid:1,1`).
pub fn place(loc: &str, view: (i32, i32)) -> Vec<(i32, i32)> {
    let (from, to) = loc.split_once(" to ").unwrap_or((loc, loc));
    let (Some(a), Some(b)) = (corner(from, view), corner(to, view)) else { return vec![] };
    // Limits what one object of a hostile server can cost.
    let across = |a: i32, b: i32| (0..=(b.div_euclid(32) - a.div_euclid(32)).clamp(0, 63)).map(move |i| a + 32 * i);
    across(a.1, b.1).flat_map(|y| across(a.0, b.0).map(move |x| (x, y))).collect()
}

/// How many tiles it reaches out of the view: left, below, right, above. Only its tiles count, not its pixels (fugue,
/// `ScreenLoc::outside`, measured on BYOND). What is further out than two tiles does not count here: Goonstation has
/// fillers twelve tiles beside the view for wide screens, and the map would become tiny.
pub fn outside(loc: &str, view: (i32, i32)) -> [i32; 4] {
    let (from, to) = loc.split_once(" to ").unwrap_or((loc, loc));
    if place(from, view).is_empty() || place(to, view).is_empty() {
        return [0; 4];
    }
    let mut out = [0; 4];
    for end in [from, to] {
        let tiles: Vec<&str> = end.split(',').map(|a| a.split(':').next().unwrap_or(a)).collect();
        let Some((x, y)) = corner(&tiles.join(","), view) else { continue };
        // Whole ones: Goonstation puts status icons at `EAST+0.4`, and the map must not jump with every stun.
        let up = |px: i32| px.div_euclid(32);
        for (o, by) in out.iter_mut().zip([up(-x), up(-y), up(x) + 1 - view.0, up(y) + 1 - view.1]) {
            *o = (*o).max(by);
        }
    }
    if out.iter().any(|o| *o > 2) { [0; 4] } else { out }
}

#[derive(PartialEq, Clone, Copy)]
enum Axis {
    X,
    Y,
    Both,
}

fn corner(s: &str, view: (i32, i32)) -> Option<(i32, i32)> {
    let mut parts = s.split(',').map(str::trim);
    let (first, second) = (axis(parts.next()?, view)?, parts.next());
    if parts.next().is_some() {
        return None;
    }
    let Some(second) = second else { return (first.0 != Axis::X || first.1 != first.2).then_some((first.1, first.2)) };
    let second = axis(second, view)?;
    // `NORTH,EAST` names y first.
    Some(if first.0 == Axis::Y || second.0 == Axis::X { (second.1, first.2) } else { (first.1, second.2) })
}

/// One coordinate, read as x and as y; `CENTER` and plain numbers fit both.
fn axis(s: &str, (w, h): (i32, i32)) -> Option<(Axis, i32, i32)> {
    let (tiles, px) = s.split_once(':').unwrap_or((s, "0"));
    let px = px.trim().parse::<f32>().ok()?;
    let split = tiles.find(['+', '-']).filter(|&i| i > 0).unwrap_or(tiles.len());
    let (name, off) = tiles.split_at(split);
    let (kind, x, y, off) = match name.trim().to_ascii_uppercase().as_str() {
        "WEST" | "LEFT" => (Axis::X, 1.0, 1.0, off),
        "EAST" | "RIGHT" => (Axis::X, w as f32, w as f32, off),
        "SOUTH" | "BOTTOM" => (Axis::Y, 1.0, 1.0, off),
        "NORTH" | "TOP" => (Axis::Y, h as f32, h as f32, off),
        "CENTER" => (Axis::Both, (w as f32 + 1.0) / 2.0, (h as f32 + 1.0) / 2.0, off),
        "SOUTHWEST" => (Axis::Both, 1.0, 1.0, off),
        "SOUTHEAST" => (Axis::Both, w as f32, 1.0, off),
        "NORTHWEST" => (Axis::Both, 1.0, h as f32, off),
        "NORTHEAST" => (Axis::Both, w as f32, h as f32, off),
        "" if tiles.is_empty() => return None,
        _ => (Axis::Both, 0.0, 0.0, tiles),
    };
    let off = if off.is_empty() { 0.0 } else { off.trim().parse::<f32>().ok()? };
    // Far outside is as good as outside, and cannot overflow.
    let at = |v: f32| (((v + off - 1.0) * 32.0 + px).round()).clamp(-1e6, 1e6) as i32;
    Some((kind, at(x), at(y)))
}

#[cfg(test)]
mod tests {
    use super::{outside, place};

    /// The first five as fugue measured them on BYOND 516, in a view of 7 by 7.
    #[test]
    fn beside_the_view() {
        let v = (7, 7);
        for (loc, by) in [("7,1", [0; 4]), ("8,1", [0, 0, 1, 0]), ("0,4", [1, 0, 0, 0]), ("1,9", [0, 0, 0, 2]), ("7:24,1", [0; 4]), ("WEST+3, NORTH+1", [0, 0, 0, 1]), ("0:16,6", [1, 0, 0, 0]), ("CENTER-1.5,CENTER", [0; 4]), ("EAST+0.4,NORTH-0.7", [0; 4]), ("EAST+1.4,NORTH", [0, 0, 1, 0]), ("WEST-0.4,1", [0; 4]), ("LEFT-12,CENTER", [0; 4]), ("map:8,1", [0; 4]), ("", [0; 4])] {
            assert_eq!(outside(loc, v), by, "{loc}");
        }
    }

    #[test]
    fn forms() {
        let v = (21, 15);
        let one = |s: &str| match place(s, v)[..] {
            [p] => Some(p),
            _ => None,
        };
        assert_eq!(one("1,1"), Some((0, 0)));
        assert_eq!(one("2:4,3:-6"), Some((36, 58)));
        assert_eq!(one("WEST,SOUTH+1"), Some((0, 32)));
        assert_eq!(one("NORTH-1:5,EAST"), Some((640, 421)));
        assert_eq!(one("EAST,NORTH-1:5"), Some((640, 421)));
        assert_eq!(one("CENTER-5:16,SOUTH"), Some((176, 0)));
        assert_eq!(one("CENTER"), Some((320, 224)));
        assert_eq!(one("NORTHEAST"), Some((640, 448)));
        assert_eq!(one("CENTER+1.5,1"), Some((368, 0)));
        let all = place("1,1 to 3,2", v);
        assert_eq!((all.len(), all[5]), (6, (64, 32)));
        assert_eq!(place("WEST,SOUTH to EAST,NORTH", v).len(), 21 * 15);
        for bad in ["", "map:1,1", "1,2,3", "x,y", "1:a,1", "3,3 to"] {
            assert!(place(bad, v).is_empty(), "{bad}");
        }
        assert!(place("1,1 to 99999999,99999999", v).len() <= 4096);
    }
}
