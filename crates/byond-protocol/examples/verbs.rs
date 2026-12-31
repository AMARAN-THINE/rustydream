//! `cargo run --example verbs PORT` — connect, absorb world init, print the
//! verbs the session knows (0x11 defs, datum verb lists, my_verbs pairs).
use byond_protocol::driver::{Event, GameSession};
use std::net::SocketAddr;

fn main() {
    let port: u16 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(51850);
    let mut gs = GameSession::connect(SocketAddr::from(([127, 0, 0, 1], port)), b"").expect("connect");
    gs.ready().expect("ready");
    let mut events = gs.post_ready_handshake(500);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while std::time::Instant::now() < deadline {
        events.extend(gs.drain(200));
    }
    let mut verb_defs = 0;
    let mut datums_with_verbs = 0;
    for e in &events {
        match e {
            Event::Verb(v) => {
                verb_defs += 1;
                println!("verb def: id={} name={:?} category={:?} argc={}", v.id, v.name, v.category, v.args.len());
            }
            Event::Datum(d) if !d.verbs.is_empty() => {
                datums_with_verbs += 1;
                println!("datum ref={} name={:?} verbs={:?}", d.reference, d.name, d.verbs);
            }
            _ => {}
        }
    }
    println!("--- {} verb defs, {} datums with verbs", verb_defs, datums_with_verbs);
    println!("my_verbs:");
    for (r, v) in gs.my_verbs() {
        println!("  {:?} id={} name={:?} category={:?} argc={}", r, v.id, v.name, v.category, v.args.len());
    }
}
