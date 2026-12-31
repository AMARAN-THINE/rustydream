//! What a recording (SS13_RECORD) uses, and what of it we cannot read: `usage FILE`.
use std::collections::BTreeMap;
fn main() {
    let text = std::fs::read(std::env::args().nth(1).expect("a recording")).unwrap();
    let mut n: BTreeMap<String, usize> = BTreeMap::new();
    let mut add = |k: String| *n.entry(k).or_default() += 1;
    let mut view = byond_protocol::view::View::default();
    for l in String::from_utf8_lossy(&text).lines().filter(|l| !l.starts_with('#')) {
        let (t, p) = l.split_once(' ').unwrap_or((l, ""));
        let Ok(t) = u16::from_str_radix(t, 16) else { continue };
        let b: Vec<u8> = (0..p.len() / 2).filter_map(|i| u8::from_str_radix(&p[2 * i..2 * i + 2], 16).ok()).collect();
        match t {
            0x26 => match byond_protocol::datum::parse(&b) {
                None => add("26 unread".into()),
                Some(d) => {
                    for f in &d.filters {
                        let on = if d.appearance_flags() & 128 != 0 { format!("PLANE {:?} {} -> {}", d.plane, d.screen_loc, d.render_target) } else { d.name.clone() };
                        add(format!("filter {} on {on}: size {:?} color {:?} at {},{} offset {:?} flags {} icon {:?} source {:?}", f.kind, f.size, f.color, f.x, f.y, f.offset, f.flags, f.icon, f.render_source));
                    }
                    if !d.render_source.is_empty() { add(format!("{} render_source {} plane {:?}", d.name, d.render_source, d.plane)) }
                    if d.appearance_flags() & 32 != 0 { add("KEEP_TOGETHER".into()) }
                    if !d.render_target.is_empty() { add(format!("{} render_target {} plane {:?}", d.name, d.render_target, d.plane)) }
                    if d.luminosity > 0 { add("luminosity".into()) }
                }
            },
            7 | 8 => if let Err(e) = view.apply(t, &b) { add(format!("{t:02x} {e:?}")) },
            _ => {
                let known = byond_protocol::effects::parse(t, &b).is_some() || byond_protocol::sound::parse(t, &b).is_some() || byond_protocol::ui::Frame::parse(t, &b).is_some();
                if !known { add(format!("frame {t:02x} not in effects, sound, ui")) }
            }
        }
    }
    n.iter().for_each(|(k, v)| println!("{v:7} {k}"));
}
