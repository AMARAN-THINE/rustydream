//! Ping payload variants: which 0x0d shape gets a reply from DD?
//! Usage: pingvar PORT VARIANT
use byond_protocol::driver::GameSession;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

fn main() {
    let mut a = std::env::args().skip(1);
    let port: u16 = a.next().unwrap().parse().unwrap();
    let variant = a.next().unwrap();
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
    let mut gs = GameSession::connect(addr, b"pingvar").expect("connect");
    let _ = gs.fetch_rsc_bundle(800);
    gs.ready().expect("ready");
    let t0 = Instant::now();
    let mut quiet = 300;
    while t0.elapsed() < Duration::from_secs(3) { gs.drain(quiet); quiet = 50; }
    eprintln!("init absorbed");
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut next = Instant::now();
    let mut n = 0u32;
    while Instant::now() < deadline {
        if Instant::now() >= next {
            let payload: Vec<u8> = match variant.as_str() {
                "empty" => vec![],
                "u32" => (n as u32).to_le_bytes().to_vec(),
                "u16" => (n as u16).to_le_bytes().to_vec(),
                "7f00" => vec![0x7f, 0x00],
                "7f00-u32" => { let mut v = vec![0x7f, 0x00]; v.extend_from_slice(&(n as u32).to_le_bytes()); v },
                "u64" => { let mut v = Vec::new(); v.extend_from_slice(&(n as u64).to_le_bytes()); v },
                _ => panic!("unknown variant"),
            };
            let at = t0.elapsed().as_secs_f64();
            match gs.sess.send(0x0d, &payload) {
                Ok(()) => eprintln!("{at:>7.3} send 0x0d [{variant}] n={n} payload={}", payload.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")),
                Err(e) => eprintln!("{at:>7.3} SEND ERROR [{variant}]: {e:?}"),
            }
            n += 1;
            next = Instant::now() + Duration::from_millis(1500);
        }
        let _ = gs.sess.pump();
        while let Ok(Some(m)) = gs.sess.recv_frame() {
            let at = t0.elapsed().as_secs_f64();
            let hx: Vec<String> = m.payload.iter().map(|b| format!("{b:02x}")).collect();
            eprintln!("{at:>7.3} RECV type={:04x} len={} [{}]", m.type_, m.payload.len(), hx.join(" "));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    eprintln!("closed={} sent={n}", gs.sess.closed);
}
