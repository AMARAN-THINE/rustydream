//! Follow things by name through a recorded round: `ghosts RECORDING NAME [FROM-TIME]`
use byond_protocol::{datum::{self, DatumFrame}, effects, view::View};
use std::collections::{BTreeMap, HashMap};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let text = std::fs::read_to_string(&a[1]).unwrap();
    let from: u64 = a.get(3).map_or(0, |t| t.parse().unwrap());
    let (mut v, mut looks, mut time, mut last) = (View::default(), HashMap::<u32, DatumFrame>::new(), 0u64, BTreeMap::<u32, String>::new());
    let mut bad = BTreeMap::<String, u32>::new();
    for l in text.lines() {
        if let Some(t) = l.strip_prefix("# time ") {
            time = t.trim().parse().unwrap_or(time);
            continue;
        }
        if l.starts_with("# sent 0") && time >= from {
            println!("{time} {}", &l[2..l.len().min(60)]);
        }
        let Some((t, h)) = l.split_once(' ') else { continue };
        let Ok(t) = u16::from_str_radix(t, 16) else { continue };
        let b: Vec<u8> = (0..h.len() / 2).filter_map(|i| u8::from_str_radix(h.get(i * 2..i * 2 + 2)?, 16).ok()).collect();
        match t {
            0x26 => match datum::parse(&b) {
                Some(d) => drop(looks.insert(d.reference, d)),
                None => *bad.entry("26".into()).or_default() += 1,
            },
            7 | 8 | 0x71 | 0x76 => {
                if let Err(e) = v.apply(t, &b) {
                    *bad.entry(format!("{t:x} {e:?}")).or_default() += 1;
                    if time >= from { println!("{time} REJECTED {t:x} {e:?} {} bytes {}", b.len(), &h[..h.len().min(160)]); }
                }
            }
            0x33..=0x35 | 0xd8 | 0xf0 => match effects::parse(t, &b) {
                Some(effects::Effect::Vis(l)) => v.apply_vis(&l),
                Some(e) => {
                    let s = format!("{e:?}");
                    if time >= from && s.contains(&a[2]) { println!("{time} {t:x} {}", &s[..s.len().min(300)]); }
                }
                None => *bad.entry(format!("{t:x} unread")).or_default() += 1,
            },
            _ => {}
        }
        let mut now = BTreeMap::new();
        for (kind, all) in [("obj", &v.objs), ("mob", &v.mobs)] {
            for (s, o) in all {
                let Some(d) = looks.get(&o.datum).filter(|d| d.name.contains(&a[2])) else { continue };
                now.insert(*s, format!("{kind} {:?} id {} look {:x} state {:?} at {:?} layer {:?} plane {:?} screen_loc {:?} listed {} pixel {:?} eye {:?}", d.name, o.id, o.datum, d.icon_state, o.on_map().then_some((o.x, o.y, o.z)), d.layer, d.plane, d.screen_loc, v.screen.as_ref().is_some_and(|l| l.contains(s)), o.pixel, v.eye));
            }
        }
        if time >= from {
            for (s, n) in &now { if last.get(s).map(|l| l.split(" eye").next()) != Some(n.split(" eye").next()) { println!("{time} {t:x}: {s:x} {n}"); } }
            for s in last.keys().filter(|s| !now.contains_key(s)) { println!("{time} {t:x}: {s:x} gone"); }
        }
        last = now;
    }
    println!("{bad:?}");
}
