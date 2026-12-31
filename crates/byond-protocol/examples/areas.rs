//! areas FILE: the area datums of a recorded session, and how often each icon is in view.
use byond_protocol::{datum, grid::TileGrid, view::View};
fn main() {
    let (mut v, mut g, mut d) = (View::default(), TileGrid::default(), std::collections::BTreeMap::new());
    for l in std::fs::read_to_string(std::env::args().nth(1).unwrap()).unwrap().lines() {
        let Some((t, h)) = l.split_once(' ') else { continue };
        let b: Vec<u8> = (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect();
        let n = u16::from_str_radix(t, 16).unwrap();
        match n {
            7 | 8 => drop(v.apply(n, &b)),
            0x26 => drop(datum::parse(&b).map(|x| d.insert(x.reference, x))),
            _ => drop(g.apply(n, &b)),
        }
    }
    let show = |x: &datum::DatumFrame| format!("{:?} icon={:?}/{:?} plane={:?} layer={} blend={} color={:?} invis={} lum={} flags={:x} matrix={:?}", x.name, x.icon_file, x.icon_state, x.plane, x.layer, x.blend_mode, x.color, x.invisibility, x.luminosity, x.appearance_flags(), x.matrix);
    println!("== areas");
    for r in g.areas.values().collect::<std::collections::BTreeSet<_>>() {
        let a = g.area_datums.get(r).and_then(|a| d.get(a));
        println!("{r}: {}", a.map_or("?".into(), show));
        for o in a.iter().flat_map(|a| &a.overlays).filter_map(|o| d.get(o)) { println!("     + {}", show(o)); }
    }
    let mut n = std::collections::BTreeMap::<String, u32>::new();
    fn walk(d: &std::collections::BTreeMap<u32, datum::DatumFrame>, r: u32, f: &mut dyn FnMut(&datum::DatumFrame), depth: u32) {
        if let Some(x) = d.get(&r).filter(|_| depth < 6) { f(x); for o in x.overlays.iter().chain(&x.underlays) { walk(d, *o, f, depth + 1); } }
    }
    for r in g.turfs.values().chain(v.objs.values().filter(|a| a.on_map()).map(|a| &a.datum)) {
        walk(&d, *r, &mut |x| *n.entry(show(&datum::DatumFrame { name: String::new(), matrix: x.matrix.map(|_| [0.; 20]), color: [0; 4], ..x.clone() })).or_default() += 1, 0);
    }
    let mut n: Vec<_> = n.into_iter().map(|(a, b)| (b, a)).collect();
    n.sort(); n.reverse();
    for (c, s) in n.iter().take(24) { println!("{c} x {}", s.replace("[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]", "yes")); }
}
