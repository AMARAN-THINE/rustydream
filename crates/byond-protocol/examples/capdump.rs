//! Raw frame capture tool: native login → rsc bundle → ready → drain.
//! Usage: cargo run -p byond-protocol --example capdump -- PORT OUTFILE [DRAIN_SECS]
//! Writes one line per received frame: `TYPE HEXBYTES...`.
use byond_protocol::driver::GameSession;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

fn main() {
    let mut args = std::env::args().skip(1);
    let port: u16 = args.next().unwrap().parse().unwrap();
    let out = args.next().unwrap();
    let drain_s: u64 = args.next().map(|s| s.parse().unwrap()).unwrap_or(4);
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();

    let mut gs = GameSession::connect(addr, b"").expect("connect+login");
    match gs.fetch_rsc_bundle(800) {
        Ok(b) => eprintln!("rsc bundle: {} bytes", b.len()),
        Err(e) => eprintln!("rsc fetch failed (continuing): {e:?}"),
    }
    gs.ready().expect("ready");

    let mut frames = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(drain_s);
    while Instant::now() < deadline {
        let _ = gs.sess.pump();
        while let Ok(Some(m)) = gs.sess.recv_frame() {
            frames.push((m.type_, m.payload));
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let mut s = String::new();
    for (t, p) in &frames {
        let hx: Vec<String> = p.iter().map(|b| format!("{b:02x}")).collect();
        s.push_str(&format!("{t:04x} {}\n", hx.join(" ")));
    }
    std::fs::write(&out, s).unwrap();
    eprintln!("wrote {} frames to {out}", frames.len());
}
