//! chunks PORT ID: ask for one file and print the head of every 0x9f and 0x00 that comes back.
use byond_protocol::{driver::GameSession, rsc};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut gs = GameSession::connect(([127, 0, 0, 1], a[1].parse::<u16>().unwrap()).into(), b"").unwrap();
    gs.ready().unwrap();
    gs.drain_raw(500);
    gs.send_raw(0x3c, &a[2].parse::<u32>().unwrap().to_le_bytes()).unwrap();
    for _ in 0..12 {
        for f in gs.drain_raw(250) {
            if matches!(f.type_, 0 | 0x9f) {
                let p = &f.payload;
                println!("{:02x} {} bytes: {}", f.type_, p.len(), p[..p.len().min(60)].iter().map(|b| format!("{b:02x}")).collect::<String>());
                if f.type_ == 0x9f && p.get(8) == Some(&0) {
                    gs.send_raw(0x9f, &rsc::rsc_ack(u32::from_le_bytes(p[..4].try_into().unwrap()))).unwrap();
                }
            }
        }
    }
}
