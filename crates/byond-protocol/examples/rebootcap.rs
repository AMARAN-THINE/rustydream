//! rebootcap PORT: join rebootworld (a world whose RESTART verb runs
//! `world.Reboot()`), run RESTART, and print every raw frame with an elapsed
//! timestamp until the session closes or 120 s pass. Captures what DreamDaemon
//! sends a logged-in client across a world restart, for PROTOCOL.md.
use byond_protocol::driver::GameSession;
use std::time::Instant;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let port: u16 = a[1].parse().unwrap();
    let start = Instant::now();
    let mut gs = GameSession::connect(std::net::SocketAddr::from(([127, 0, 0, 1], port)).into(), b"rebootcap").unwrap();
    gs.ready().unwrap();
    for _ in 0..4 { let _ = gs.drain(200); }
    let _ = gs.post_ready_handshake(400);
    println!("[{:>7.1}s] > RESTART: {:?}", start.elapsed().as_secs_f64(), gs.run_command("RESTART"));
    for _ in 0..480 {
        if gs.sess.closed { println!("[{:>7.1}s] session closed by server", start.elapsed().as_secs_f64()); break; }
        for f in gs.drain_raw(250) {
            println!("[{:>7.1}s] raw {:04x} ({} bytes) {}", start.elapsed().as_secs_f64(), f.type_, f.payload.len(), f.payload.iter().map(|b| format!("{b:02x}")).collect::<String>());
        }
    }
    println!("[{:>7.1}s] done, closed={}", start.elapsed().as_secs_f64(), gs.sess.closed);
}
