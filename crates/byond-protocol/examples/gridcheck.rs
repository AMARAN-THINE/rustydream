//! gridcheck PORT: walk in all 8 directions on the 60x60 test map whose turf is
//! "ab"[(x/4 + y/4) % 2] (c at 30,30) and compare every tile we hold with it.
use byond_protocol::driver::{Event, GameSession};
fn main() {
    let port: u16 = std::env::args().nth(1).unwrap().parse().unwrap();
    let mut gs = GameSession::connect(([127, 0, 0, 1], port).into(), b"").unwrap();
    let mut names = std::collections::HashMap::new();
    gs.ready().unwrap();
    let mut evs = Vec::new();
    for _ in 0..5 { evs.extend(gs.drain(250)); }
    evs.extend(gs.post_ready_handshake(300));
    let (mut bad, mut checked, mut windows) = (0, 0, 0);
    for (d, steps) in [(0u16, 1), (4, 7), (1, 7), (8, 14), (2, 14), (5, 9), (10, 9), (6, 9), (9, 9)] {
        for _ in 0..steps {
            if d != 0 { gs.send_move(d).unwrap(); evs.extend(gs.drain(130)); }
            let mut moved = false;
            for e in evs.drain(..) {
                match e {
                    Event::Datum(t) => { names.insert(t.reference, t.icon_state); }
                    Event::Tiles(_) => moved = true,
                    Event::Unknown { type_: t @ (0x14 | 0x61 | 0xf1 | 0x3e), payload } => { bad += 1; println!("refused frame {t:02x} len {} at {:?}", payload.len(), gs.grid.origin); }
                    _ => {}
                }
            }
            if !moved { continue; }
            windows += 1;
            for (&(x, y), r) in &gs.grid.turfs {
                let (bx, by) = (x + 1, y + 1);
                let want = if (bx, by) == (30, 30) { "obj" } else if (bx / 4 + by / 4) % 2 == 0 { "turf" } else { "mob" };
                checked += 1;
                if names.get(r).map(String::as_str) != Some(want) && (bx, by) != (27, 31) { bad += 1; if bad < 6 { println!("wrong at {bx},{by}: {:?} want {want}", names.get(r)); } }
            }
        }
        println!("dir {d}: window at {:?}, {} tiles, wrong so far {bad}", gs.grid.origin, gs.grid.turfs.len());
    }
    println!("{windows} windows, {checked} tiles compared, {bad} wrong; changed tile 27,31 is {:?}", gs.grid.turfs.get(&(26, 30)).and_then(|r| names.get(r)));
}
