//! replayall FILE: read a framedump capture and report every frame the parsers cannot read.
use byond_protocol::{command::VerbDef, datum, grid::TileGrid, view::View};
fn main() {
    // Long verb numbers: a recording says so itself, older ones need WIDE=1.
    let wide = std::env::var_os("WIDE").is_some() || std::fs::read_to_string(std::env::args().nth(1).unwrap()).unwrap().contains("# wide");
    let (mut v, mut g) = (View::default(), TileGrid::default());
    let mut n = std::collections::BTreeMap::<String, (u32, u32)>::new();
    for l in std::fs::read_to_string(std::env::args().nth(1).unwrap()).unwrap().lines() {
        if l.starts_with('#') {
            continue;
        }
        let mut w = l.split_whitespace();
        let (Some(t), h) = (w.next(), w.next().unwrap_or("")) else { continue };
        let b: Vec<u8> = (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect();
        let ok = match t {
            "07" | "08" => v.apply(u16::from_str_radix(t, 16).unwrap(), &b).map_err(|e| format!("{e:?}")),
            "26" => datum::parse_as(&b, wide).map(|_| ()).ok_or("datum".into()),
            "11" => VerbDef::parse_as(&b, wide).map(|_| ()).ok_or("verb".into()),
            "33" | "34" | "35" | "d8" | "f0" => byond_protocol::effects::parse(u16::from_str_radix(t, 16).unwrap(), &b).map(|_| ()).ok_or("effect".into()),
            "20" | "61" | "14" | "f1" | "3e" => g.apply(u16::from_str_radix(t, 16).unwrap(), &b).map(|_| ()).ok_or("grid".into()),
            _ => continue,
        };
        let c = n.entry(t.to_string()).or_default();
        match ok {
            Ok(()) => c.0 += 1,
            Err(e) => { c.1 += 1; if c.1 <= 6 { println!("{t} {e} len {}: {}", b.len(), &h[..h.len().min(420)]); } }
        }
    }
    println!("(ok, bad) {n:?}; {} objs {} mobs {} turfs eye {:?} origin {:?}", v.objs.len(), v.mobs.len(), g.turfs.len(), v.eye, v.origin);
}
