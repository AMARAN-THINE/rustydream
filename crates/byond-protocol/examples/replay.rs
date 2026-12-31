//! replay FILE: apply captured `.. 07 HEX` / `.. 08 HEX` lines to a View and report what does not fit.
use byond_protocol::view::View;
fn main() {
    let (mut v, mut ok, mut bad) = (View::default(), 0, 0);
    for l in std::fs::read_to_string(std::env::args().nth(1).unwrap()).unwrap().lines() {
        let w: Vec<&str> = l.split_whitespace().collect();
        let [.., t @ ("07" | "08"), h] = w[..] else { continue };
        let b: Vec<u8> = (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect();
        match v.apply(t.parse().unwrap(), &b) {
            Ok(()) => ok += 1,
            Err(e) => { bad += 1; if bad <= 12 { println!("{t} {e:?} len {} {}", b.len(), &h[..h.len().min(240)]); } }
        }
    }
    println!("{ok} fit, {bad} do not; {} objs, {} mobs, eye {:?}", v.objs.len(), v.mobs.len(), v.eye);
}
