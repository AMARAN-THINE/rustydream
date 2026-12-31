//! framedump PORT TYPE[,TYPE..]: print the start-up frames of the given types (hex), raw,
//! for SECS seconds (environment, default 2).
use byond_protocol::driver::GameSession;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let want: Vec<u16> = a[2].split(',').map(|s| u16::from_str_radix(s, 16).unwrap()).collect();
    let mut gs = GameSession::connect(([127, 0, 0, 1], a[1].parse::<u16>().unwrap()).into(), b"").unwrap();
    gs.ready().unwrap();
    let secs: u64 = std::env::var("SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(2);
    for _ in 0..secs * 4 {
        for f in gs.drain_raw(250) {
            if want.contains(&f.type_) {
                println!("{:02x} {}", f.type_, f.payload.iter().map(|b| format!("{b:02x}")).collect::<String>());
            }
        }
    }
}
