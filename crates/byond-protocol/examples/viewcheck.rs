//! viewcheck PORT ROUNDS: walk about at random, then compare everything in view with the
//! server's own list. The world needs a verb `truth` that prints `T name|x|y|dir|px|py|seen`
//! for each named atom (1-based x and y; seen = 1 if the player's view() has it) and
//! freezes the world, and a verb `go` that lets it move again.
use byond_protocol::driver::{Event, GameSession};
use std::collections::HashMap;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut gs = GameSession::connect(([127, 0, 0, 1], a[1].parse::<u16>().unwrap()).into(), b"").unwrap();
    gs.ready().unwrap();
    let mut datums = HashMap::new();
    let (mut checked, mut wrong, mut missing) = (0, 0, 0);
    let mut seed = 7u32;
    for _ in 0..a[2].parse().unwrap() {
        let mut events = gs.post_ready_handshake(100);
        let _ = gs.run_command("go");
        for _ in 0..8 {
            seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
            gs.send_move([1, 2, 4, 8, 5, 6, 9, 10][(seed >> 16) as usize % 8]).unwrap();
            events.extend(gs.drain(110));
        }
        gs.run_command("truth").unwrap();
        events.extend(gs.drain(700));
        let mut truth: Vec<Vec<String>> = vec![];
        for e in &events {
            match e {
                Event::Datum(d) => drop(datums.insert(d.reference, d.name.clone())),
                Event::Output(s) => truth.extend(s.lines().filter_map(|l| l.strip_prefix("T ")).map(|l| l.split('|').map(str::to_string).collect())),
                _ => {}
            }
        }
        let have: HashMap<&str, String> = gs.view.objs.values().chain(gs.view.mobs.values()).filter(|a| a.on_map())
            .map(|a| (datums.get(&a.datum).map_or("?", |s| s.as_str()), format!("{}|{}|{}|{}|{}", a.x + 1, a.y + 1, a.dir, a.pixel[0], a.pixel[1])))
            .collect();
        for t in &truth {
            let real = t[1..6].join("|");
            match have.get(t[0].as_str()) {
                Some(h) if *h == real => checked += 1,
                Some(h) => { wrong += 1; if wrong < 15 { println!("WRONG {} client {h} server {real}", t[0]); } }
                None if t[6] == "1" => { missing += 1; if missing < 15 { println!("MISSING {} {real}", t[0]); } }
                None => {}
            }
        }
        let extra = have.keys().filter(|n| !truth.iter().any(|t| t[0] == **n)).count();
        println!("eye {:?} origin {:?}: {} in the client, {} on the server, {extra} unknown to it", gs.view.eye, gs.view.origin, have.len(), truth.len());
    }
    println!("{checked} right, {wrong} wrong, {missing} missing, {} frames not understood", gs.view_errors.len());
}
