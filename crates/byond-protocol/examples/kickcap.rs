//! kickcap PORT: join kickworld (or any world with a KICK verb that runs
//! `del(src.client)` the way goonstation's on_auth_failed does), run KICK, and
//! print every raw frame until the session closes. Captures what DreamDaemon
//! sends a kicked client, for PROTOCOL.md.
use byond_protocol::driver::GameSession;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let port: u16 = a[1].parse().unwrap();
    let mut gs = GameSession::connect(([127, 0, 0, 1], port).into(), b"kickcap").unwrap();
    gs.ready().unwrap();
    for _ in 0..4 { let _ = gs.drain(200); }
    let _ = gs.post_ready_handshake(400);
    println!("> KICK: {:?}", gs.run_command("KICK"));
    for _ in 0..40 {
        if gs.sess.closed { println!("session closed by server"); break; }
        for f in gs.drain_raw(250) {
            println!("raw {:04x} {}", f.type_, f.payload.iter().map(|b| format!("{b:02x}")).collect::<String>());
        }
    }
    println!("closed={}", gs.sess.closed);
}
