//! End-to-end movement test via the driver API (not raw probe frames).
//! Usage: move_test PORT
//! Connects, readies, runs the captured post-ready handshake (no RSC fetch),
//! sends N then E movement, and prints returned events (move echoes ride
//! 0x07/0x08 deltas).
use byond_protocol::driver::{self, GameSession};
use byond_protocol::postlogin::dir;
use std::net::SocketAddr;

fn main() {
    let port: u16 = std::env::args().nth(1).unwrap().parse().unwrap();
    let mut gs = GameSession::connect(SocketAddr::from(([127, 0, 0, 1], port)), b"").unwrap();
    gs.ready().unwrap();
    // absorb world-init burst
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let mut quiet = 300u64;
    while std::time::Instant::now() < deadline {
        let _ = gs.drain(quiet);
        quiet = 50;
    }
    let evs = gs.post_ready_handshake(400);
    eprintln!("handshake events: {}", evs.len());
    std::thread::sleep(std::time::Duration::from_millis(300));
    gs.send_move(dir::NORTH).unwrap();
    eprintln!("sent move NORTH");
    let evs = gs.drain(400);
    for e in &evs {
        eprintln!("  N-echo: {e:?}");
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
    gs.send_move(dir::EAST).unwrap();
    eprintln!("sent move EAST");
    let evs = gs.drain(1500);
    for e in &evs {
        eprintln!("  E-echo: {e:?}");
    }
}
