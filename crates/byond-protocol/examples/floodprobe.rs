//! floodprobe PORT COUNT [BATCH] [QUIET_MS]: send COUNT c2s 0x02 move frames
//! as fast as the socket takes them, BATCH per group, pumping QUIET_MS between
//! groups; print how far we got, what came back, and stop at the first close.
//! RE tool for the "server closes a flooding client" question (2027-01-01).
//!
//! Answer: DreamDaemon 516.1694 silently closes the TCP connection when a
//! client sustains roughly >= 2.4k c2s 0x02 frames/s; measured deaths at 500
//! - 1500 sent, survivors at <= 2000 burst and <= ~1.9k/s paced (b100q50).
//! No warning frame, nothing in world.log. Full table in PROTOCOL.md
//! "Input floods". Keep real-client pacing well below 1800/s.
use byond_protocol::driver::GameSession;
use byond_protocol::postlogin::dir;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let port: u16 = a[1].parse().unwrap();
    let count: usize = a.get(2).map(|s| s.parse().unwrap()).unwrap_or(5000);
    let batch: usize = a.get(3).map(|s| s.parse().unwrap()).unwrap_or(500);
    let quiet: u64 = a.get(4).map(|s| s.parse().unwrap()).unwrap_or(20);
    let dirs = [dir::EAST, dir::NORTH, dir::WEST, dir::SOUTH];
    let t0 = Instant::now();
    let mut gs = GameSession::connect(SocketAddr::from(([127, 0, 0, 1], port)), b"").unwrap();
    gs.ready().unwrap();
    for _ in 0..4 { let _ = gs.drain(250); }
    for e in gs.post_ready_handshake(400) { if let byond_protocol::driver::Event::Output(s) = &e { eprint!("out: {s}"); } }
    for _ in 0..4 { let _ = gs.drain(250); }
    eprintln!("joined in {:.1}s, closed={}", t0.elapsed().as_secs_f64(), gs.sess.closed);
    if count == 0 {
        // idle dump: what does the server say on its own, and what are the
        // frames our driver leaves Unknown?
        let mut tally: HashMap<u16, u64> = HashMap::new();
        let mut samples: HashMap<u16, String> = HashMap::new();
        let dl = Instant::now() + Duration::from_secs(30);
        while Instant::now() < dl && !gs.sess.closed {
            for f in gs.drain_raw(500) {
                *tally.entry(f.type_).or_default() += 1;
                if !samples.contains_key(&f.type_) {
                    samples.insert(f.type_, f.payload.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" "));
                }
            }
        }
        eprintln!("idle 30s tally:");
        let mut ks: Vec<u16> = tally.keys().copied().collect();
        ks.sort();
        for k in ks {
            eprintln!("  {:02x} x{} {}", k, tally[&k], samples[&k]);
        }
        return;
    }
    let mut sent = 0usize;
    let mut types: HashMap<u16, u64> = HashMap::new();
    let mut samples: HashMap<u16, String> = HashMap::new();
    while sent < count && !gs.sess.closed {
        let n = batch.min(count - sent);
        for k in 0..n {
            if let Err(e) = gs.send_move(dirs[(sent + k) % 4]) {
                eprintln!("SEND ERR at {sent}: {e:?} after {:.1}s", t0.elapsed().as_secs_f64());
                sent += k + 1;
                break;
            }
        }
        sent += n;
        // pump raw: tally frame types, keep one payload sample of each kind
        let frames = gs.drain_raw(quiet);
        for f in &frames {
            *types.entry(f.type_).or_default() += 1;
            if !samples.contains_key(&f.type_) {
                samples.insert(f.type_, f.payload.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" "));
            }
        }
        if !frames.is_empty() {
            eprintln!("t={:.2}s sent={sent} back={}", t0.elapsed().as_secs_f64(), frames.len());
        }
    }
    eprintln!("STOPPED at sent={sent} closed={} after {:.1}s; frame types seen:", gs.sess.closed, t0.elapsed().as_secs_f64());
    let mut ks: Vec<u16> = types.keys().copied().collect();
    ks.sort();
    for k in ks { eprintln!("  {:02x} x{} {}", k, types[&k], samples[&k]); }
    // what is still buffered?
    let rest = gs.drain_raw(300);
    eprintln!("{} more frames after close:", rest.len());
    for f in rest.iter().take(20) {
        eprintln!("  type={:02x} len={} {}", f.type_, f.payload.len(),
            f.payload.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" "));
    }
}
