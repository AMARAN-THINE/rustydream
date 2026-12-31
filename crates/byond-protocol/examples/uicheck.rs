//! uicheck FILE: parse a dump of `TYPE HEX` lines and count interface and sound frames that do and do not fit.
use byond_protocol::ui::Frame;
fn main() {
    let types = [0x39, 0x3f, 0x62, 0x79, 0x84, 0x92, 0xa7, 0xa8, 0xa9, 0x6a, 0x6d, 0xfd, 0xaf, 0xb0, 0xb1, 0xb2, 0xb4, 0xfe];
    let mut n = std::collections::BTreeMap::new();
    for l in std::fs::read_to_string(std::env::args().nth(1).unwrap()).unwrap().lines() {
        let Some((t, h)) = l.split_once(' ') else { continue };
        let Ok(t) = u16::from_str_radix(t, 16) else { continue };
        if !types.contains(&t) || h.len() % 2 != 0 { continue; }
        let Some(b) = (0..h.len() / 2).map(|i| u8::from_str_radix(h.get(2 * i..2 * i + 2)?, 16).ok()).collect::<Option<Vec<u8>>>() else { continue };
        let e: &mut (u32, u32) = n.entry(t).or_default();
        if Frame::parse(t, &b).is_some() || byond_protocol::sound::parse(t, &b).is_some() || byond_protocol::statpanel::parse(t, &b).is_some() { e.0 += 1 } else { e.1 += 1; println!("refused {l:.200}") }
    }
    for (t, (ok, bad)) in n { println!("{t:02x}: {ok} fit, {bad} refused"); }
}
