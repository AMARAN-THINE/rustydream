//! `bubble RECORDING`: the overlays of our own mob around each command about typing (does the bubble come and go?).
use byond_protocol::{command::VerbDef, datum, view::View};
use std::collections::HashMap;
fn main() {
    let text = std::fs::read_to_string(std::env::args().nth(1).unwrap()).unwrap();
    let wide = text.contains("# wide");
    let (mut v, mut verbs, mut looks, mut last) = (View::default(), HashMap::new(), HashMap::new(), String::new());
    let mut time = String::new();
    for l in text.lines() {
        if let Some(t) = l.strip_prefix("# time ") { time = t.into(); }
        let sent = l.strip_prefix("# sent ");
        let Some((t, h)) = sent.unwrap_or(l).split_once(' ') else { continue };
        let Ok(t) = u16::from_str_radix(t, 16) else { continue };
        let b: Vec<u8> = (0..h.len() / 2).filter_map(|i| u8::from_str_radix(h.get(2 * i..2 * i + 2)?, 16).ok()).collect();
        if sent.is_some() {
            if t == 2 && b.first() == Some(&2) {
                let name: String = verbs.get(&(u32::from(b[2]) | u32::from(b[3]) << 8 | u32::from(b[1]) << 16)).cloned().unwrap_or_default();
                if ["typing", ".say", ".me", ".emote", ".whisper"].iter().any(|w| name.to_ascii_lowercase().contains(w)) || name == "say" { println!("{time} sent {name}"); }
            }
            continue;
        }
        match t {
            0x11 => if let Some(d) = VerbDef::parse_as(&b, wide) { verbs.insert(d.id, d.name); },
            0x26 => if let Some(d) = datum::parse_as(&b, wide) { looks.insert(d.reference, d); },
            7 | 8 | 0x71 => drop(v.apply(t, &b)),
            _ => continue,
        }
        let Some(d) = v.me.and_then(|m| v.mobs.get(&m)).and_then(|a| looks.get(&a.datum)) else { continue };
        let mut on: Vec<String> = d.overlays.iter().filter_map(|o| looks.get(o)).map(|o| o.icon_state.clone()).filter(|s| ["typing", "speech", "bubble", "emote"].iter().any(|w| s.contains(w))).collect();
        on.sort();
        let now = format!("{on:?}");
        if now != last { println!("{time}   on me: {now}"); last = now; }
    }
}
