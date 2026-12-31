//! capcmd PORT 'COMMAND' ['COMMAND'..]: ready, run command lines, and print
//! every reply frame as raw hex plus parsed output. Complements framedump
//! (which cannot send commands) — used to capture 0x27 say-replies etc.
use byond_protocol::driver::{Event, GameSession};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut gs = GameSession::connect(([127, 0, 0, 1], a[1].parse::<u16>().unwrap()).into(), b"").unwrap();
    gs.ready().unwrap();
    for _ in 0..4 { let _ = gs.drain(200); }
    let _ = gs.post_ready_handshake(400);
    for line in &a[2..] {
        println!("> {line}: {:?}", gs.run_command(line));
        // raw frames of this reply window
        for f in gs.drain_raw(400) {
            println!("raw {:04x} {}", f.type_, f.payload.iter().map(|b| format!("{b:02x}")).collect::<String>());
        }
        for e in gs.drain(200) {
            if let Event::Output(s) = e { println!("< {}", s.trim_end()); }
        }
    }
}
