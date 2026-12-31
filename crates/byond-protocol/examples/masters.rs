//! masters FILE: list the screen objects of a recorded session, with what colours the picture.
use byond_protocol::{datum, view::View};
fn main() {
    let (mut v, mut d) = (View::default(), std::collections::BTreeMap::new());
    for l in std::fs::read_to_string(std::env::args().nth(1).unwrap()).unwrap().lines() {
        let Some((t, h)) = l.split_once(' ') else { continue };
        let b: Vec<u8> = (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect();
        match t {
            "07" | "08" => drop(v.apply(u16::from_str_radix(t, 16).unwrap(), &b)),
            "26" => drop(datum::parse(&b).map(|x| d.insert(x.reference, x))),
            _ => {}
        }
    }
    for a in v.objs.values().filter(|a| !a.on_map()) {
        let Some(x) = d.get(&a.datum) else { println!("no datum {}", a.datum); continue };
        println!("{:?} loc={:?} icon={:?}/{:?} plane={:?} layer={} flags={:x} blend={} color={:?} matrix={:?} filters={} src={:?} dst={:?} vis={:x}", x.name, x.screen_loc, x.icon_file, x.icon_state, x.plane, x.layer, x.appearance_flags(), x.blend_mode, x.color, x.matrix, x.filters.len(), x.render_source, x.render_target, x.vis_flags);
    }
}
