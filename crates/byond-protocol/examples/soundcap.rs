//! Capture frames around sound() in re/soundworld: login sound + BEEP verb.
use byond_protocol::driver::{Event, GameSession};
use std::net::SocketAddr;
fn dump(gs: &mut GameSession, phase: &str) {
    for ev in gs.drain(400) {
        match ev {
            Event::Unknown { type_, payload } => {
                let hex: String = payload.iter().take(200).map(|b| format!("{b:02x}")).collect();
                println!("{phase} UNKNOWN {:02x} len {} {}", type_, payload.len(), hex);
            }
            Event::Output(s) => println!("{phase} OUTPUT {}", s.trim_end()),
            _ => {}
        }
    }
}
fn main() {
    let port: u16 = std::env::args().nth(1).unwrap().parse().unwrap();
    let mut gs = GameSession::connect(SocketAddr::from(([127,0,0,1],port)), b"").unwrap();
    match gs.fetch_rsc_bundle(700) { Ok(b) => eprintln!("rsc bundle {} bytes", b.len()), Err(e) => eprintln!("rsc fetch failed: {e}") }
    gs.ready().unwrap();
    for _ in 0..4 { dump(&mut gs, "LOGIN"); }
    let _ = gs.post_ready_handshake(300);
    println!("mob {:?}, verbs: {:?}", gs.my_mob, gs.my_verbs().iter().map(|(_,v)| v.name.clone()).collect::<Vec<_>>());
    for i in 0..2 {
        println!("{:?} BEEP", gs.run_command("BEEP"));
        dump(&mut gs, &format!("BEEP{i}"));
    }
}
