//! Does client.screen (0x76) say the same as the object list (0x08)? `hudcheck RECORDING`
use byond_protocol::view::View;
use std::collections::BTreeMap;
fn main() {
    let text = std::fs::read_to_string(std::env::args().nth(1).unwrap()).unwrap();
    let (mut v, mut hud, mut order) = (View::default(), BTreeMap::<u32, (u8, u16, u32)>::new(), Vec::<u32>::new());
    let mut n = BTreeMap::<String, u32>::new();
    let mut said = 0;
    for l in text.lines().filter(|l| !l.starts_with('#')) {
        let Some((t, b)) = l.split_once(' ') else { continue };
        let Ok(t) = u16::from_str_radix(t, 16) else { continue };
        let b: Vec<u8> = (0..b.len() / 2).filter_map(|i| u8::from_str_radix(b.get(i * 2..i * 2 + 2)?, 16).ok()).collect();
        let mut add = |s: String| *n.entry(s).or_default() += 1;
        match t {
            7 | 8 | 0x71 => {
                if v.apply(t, &b).is_err() { add(format!("bad {t:x}")); }
                if t == 8 && !v.more {
                    let (mut same, mut old, mut none, mut extra) = (0, 0, 0, 0);
                    for (s, (k, id, d)) in &hud {
                        if *k != 2 { continue }
                        match v.objs.get(s) { Some(a) if a.id == *id && a.datum == *d => same += 1, Some(a) if a.id == *id => old += 1, Some(_) => { extra += 0; none += 1 }, None => none += 1 }
                    }
                    extra += v.objs.iter().filter(|(s, a)| !a.on_map() && !hud.contains_key(s)).count();
                    said += 1;
                    if said % 400 == 0 { println!("08 #{said}: hud {}, same {same}, other look {old}, not in 08 {none}; in 08 off the map but not hud {extra}", hud.len()); }
                }
            }
            0x76 => {
                let mut r = &b[..];
                while !r.is_empty() {
                    if r[0] == 1 {
                        let i = u32::from_le_bytes(r[3..7].try_into().unwrap()) as usize;
                        if i < order.len() {
                            let s = order.remove(i);
                            hud.remove(&s);
                            add(format!("removed; in objs {}", v.objs.get(&s).map_or("no".into(), |a| format!("yes, on map {}", a.on_map()))));
                        } else { add("remove beyond the end".into()); }
                        r = &r[9..];
                    } else {
                        let (k, s, id, d) = (r[3], u32::from_le_bytes(r[4..8].try_into().unwrap()), u16::from_le_bytes(r[8..10].try_into().unwrap()), u32::from_le_bytes(r[10..14].try_into().unwrap()));
                        add(format!("op {} kind {k} known {} ; in objs {}", r[0], hud.contains_key(&s), v.objs.get(&s).map_or("no".into(), |a| format!("same atom {}, on map {}", a.id == id, a.on_map()))));
                        if hud.insert(s, (k, id, d)).is_none() { order.push(s); }
                        r = &r[14..];
                    }
                }
            }
            _ => {}
        }
    }
    n.iter().for_each(|(k, n)| println!("{n:6} {k}"));
}
