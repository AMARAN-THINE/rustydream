//! rebootrejoin PORT: join rebootworld, run RESTART (world.Reboot()), wait for
//! the s2c 0x1e frame, then prove how a client gets back in: drop the old
//! session and make a FRESH connection + login to the same port. Prints the
//! new session's world-init event count and whether verbs arrive again.
use byond_protocol::driver::GameSession;
use std::time::{Duration, Instant};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], a[1].parse::<u16>().unwrap()));
    let start = Instant::now();
    let mut gs = GameSession::connect(addr, b"rebootrejoin").unwrap();
    gs.ready().unwrap();
    for _ in 0..4 { let _ = gs.drain(200); }
    let _ = gs.post_ready_handshake(400);
    println!("[{:>6.1}s] > RESTART: {:?}", start.elapsed().as_secs_f64(), gs.run_command("RESTART"));
    // Wait for 0x1e (empty payload) or close, up to 20 s.
    let mut saw_1e = false;
    for _ in 0..80 {
        if gs.sess.closed { println!("[{:>6.1}s] old session CLOSED by server", start.elapsed().as_secs_f64()); break; }
        for f in gs.drain_raw(250) {
            println!("[{:>6.1}s] raw {:04x} ({})", start.elapsed().as_secs_f64(), f.type_, f.payload.len());
            if f.type_ == 0x1e { saw_1e = true; }
        }
        if saw_1e { break; }
    }
    println!("[{:>6.1}s] saw 0x1e = {saw_1e}, old closed = {}", start.elapsed().as_secs_f64(), gs.sess.closed);
    drop(gs);
    std::thread::sleep(Duration::from_millis(500));
    // Fresh connection to the same port: does the (re)booted world take a new login?
    match GameSession::connect(addr, b"rebootrejoin2") {
        Ok(mut gs2) => {
            println!("[{:>6.1}s] fresh connect OK", start.elapsed().as_secs_f64());
            match gs2.ready() {
                Ok(_) => println!("[{:>6.1}s] fresh ready OK", start.elapsed().as_secs_f64()),
                Err(e) => println!("[{:>6.1}s] fresh ready FAILED: {e:?}", start.elapsed().as_secs_f64()),
            }
            let ev = gs2.post_ready_handshake(1500);
            println!("[{:>6.1}s] fresh post_ready: {} events, verbs now {}", start.elapsed().as_secs_f64(), ev.len(), gs2.my_verbs().len());
            for e in ev.iter().take(8) { println!("    ev {:?}", format!("{e:?}").chars().take(90).collect::<String>()); }
        }
        Err(e) => println!("[{:>6.1}s] fresh connect FAILED: {e:?}", start.elapsed().as_secs_f64()),
    }
}
