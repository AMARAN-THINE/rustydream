use byond_protocol::driver::GameSession;
use std::net::SocketAddr;
fn main() {
    let port: u16 = std::env::args().nth(1).unwrap().parse().unwrap();
    let mut gs = GameSession::connect(SocketAddr::from(([127,0,0,1],port)), b"").unwrap();
    gs.ready().unwrap();
    let secs: u64 = std::env::var("SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(3);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    let mut quiet = 700u64;
    while std::time::Instant::now() < deadline {
        for f in gs.drain_raw(quiet) {
            eprintln!("frame {:02x} len {}", f.type_, f.payload.len());
            if f.type_ == 0x08 || f.type_ == 0x07 || f.type_ == 0x26 {
                println!("{:02x} len={} {}", f.type_, f.payload.len(),
                    f.payload.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" "));
            }
        }
        quiet = 50;
    }
}
