//! Raw-frame movement probe: connect, ready, post-ready handshake, then send
//! movement and print EVERY received frame's full payload bytes (for RE of the
//! post-move s2c frames). Usage: move_probe PORT [MOVES]
//!   MOVES = comma list of n/s/e/w (default "n").
use byond_protocol::driver::GameSession;
use byond_protocol::postlogin::dir;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" ")
}

fn dump(frames: &[byond_protocol::handshake::Received]) {
    for f in frames {
        println!("frame type=0x{:02x} len={} {}", f.type_, f.payload.len(), hex(&f.payload));
    }
}

fn main() {
    let port: u16 = std::env::args().nth(1).unwrap().parse().unwrap();
    let moves: String = std::env::args().nth(2).unwrap_or_else(|| "n".into());
    let mut gs = GameSession::connect(SocketAddr::from(([127, 0, 0, 1], port)), b"").unwrap();
    gs.ready().unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut quiet = 300u64;
    while Instant::now() < deadline {
        let _ = gs.drain(quiet);
        quiet = 50;
    }
    let evs = gs.post_ready_handshake(400);
    eprintln!("handshake events: {}", evs.len());
    std::thread::sleep(Duration::from_millis(300));
    for m in moves.split(',') {
        let d = match m.trim().to_ascii_lowercase().as_str() {
            "n" => dir::NORTH,
            "s" => dir::SOUTH,
            "e" => dir::EAST,
            "w" => dir::WEST,
            other => { eprintln!("bad dir {other}"); continue }
        };
        println!("=== sending move {} ===", m.trim());
        gs.send_move(d).unwrap();
        let mut frames = Vec::new();
        let dl = Instant::now() + Duration::from_millis(700);
        let mut q = 100u64;
        while Instant::now() < dl {
            frames.extend(gs.drain_raw(q));
            q = 50;
        }
        dump(&frames);
    }
    // trailing drain
    let mut frames = gs.drain_raw(500);
    dump(&frames);
}
