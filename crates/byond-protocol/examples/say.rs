//! say PORT 'COMMAND' ['COMMAND'..]: join, run typed commands, print what the server answers.
use byond_protocol::driver::{Event, GameSession};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut gs = GameSession::connect(([127, 0, 0, 1], a[1].parse::<u16>().unwrap()).into(), b"").unwrap();
    gs.ready().unwrap();
    for _ in 0..4 { let _ = gs.drain(200); }
    let _ = gs.post_ready_handshake(400);
    println!("mob {:?}, commands: {}", gs.my_mob, gs.my_verbs().iter().map(|(r, v)| format!("{}{r:?}", v.name)).collect::<Vec<_>>().join(", "));
    for line in &a[2..] {
        println!("> {line}: {:?}", gs.run_command(line));
        for e in gs.drain(300) { if let Event::Output(s) = e { println!("< {}", s.trim_end()); } }
    }
}
