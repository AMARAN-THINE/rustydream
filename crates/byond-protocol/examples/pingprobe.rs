//! Ping probe: log in, absorb world-init, then send 0x0d pings at known
//! instants and record EVERY frame that comes back, with timestamps, so the
//! reply shape (if any) and the round-trip time can be measured.
//! Usage: cargo run -p byond-protocol --example pingprobe -- PORT [SECS]
use byond_protocol::driver::GameSession;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

fn main() {
    let mut args = std::env::args().skip(1);
    let port: u16 = args.next().unwrap().parse().unwrap();
    let secs: u64 = args.next().map(|s| s.parse().unwrap()).unwrap_or(10);
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();

    let mut gs = GameSession::connect(addr, b"pingprobe").expect("connect");
    let _ = gs.fetch_rsc_bundle(800);
    gs.ready().expect("ready");
    let t0 = Instant::now();
    // absorb the world-init burst
    let mut quiet = 500;
    while t0.elapsed() < Duration::from_secs(3) {
        let evs = gs.drain(quiet);
        if !evs.is_empty() {
            eprintln!("{:>8.3}s init: {} events", t0.elapsed().as_secs_f64(), evs.len());
        }
        quiet = 50;
    }
    eprintln!("{:>8.3}s init absorbed; probing", t0.elapsed().as_secs_f64());

    // Send a ping every 2 s; also one burst of 5 back-to-back pings at 4 s
    // to see whether replies pair 1:1 with sends.
    let deadline = Instant::now() + Duration::from_secs(secs);
    let mut next = Instant::now() + Duration::from_millis(500);
    let mut burst_done = false;
    let mut sent = 0u32;
    let start = Instant::now();
    while Instant::now() < deadline {
        if Instant::now() >= next {
            let at = start.elapsed().as_secs_f64();
            gs.sess.send(0x0d, &[0x7f, 0x00]).expect("send ping");
            sent += 1;
            eprintln!("{at:>8.3} send ping #{sent}");
            next = Instant::now() + Duration::from_secs(2);
        }
        if !burst_done && start.elapsed().as_secs_f64() >= 4.0 {
            burst_done = true;
            for i in 0..5 {
                gs.sess.send(0x0d, &[0x7f, 0x00]).expect("send burst ping");
                eprintln!("{:>8.3} send burst #{i}", start.elapsed().as_secs_f64());
            }
            sent += 5;
        }
        let _ = gs.sess.pump();
        while let Ok(Some(m)) = gs.sess.recv_frame() {
            let at = start.elapsed().as_secs_f64();
            let hx: Vec<String> = m.payload.iter().map(|b| format!("{b:02x}")).collect();
            eprintln!("{at:>8.3} RECV type={:04x} len={} payload=[{}]", m.type_, m.payload.len(), hx.join(" "));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    eprintln!("done: {sent} pings sent");
}
