//! uiprobe PORT SECS RULE..: print all frames; RULE `T:R:HEX` answers each frame of type T with type R.
//! In HEX, `$` is the frame's last u32 and `@` its first.
use byond_protocol::driver::GameSession;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut gs = GameSession::connect(([127, 0, 0, 1], a[1].parse::<u16>().unwrap()).into(), b"").unwrap();
    gs.ready().unwrap();
    for _ in 0..3 { gs.drain_raw(200); }
    let _ = gs.post_ready_handshake(300);
    let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let u = |s: &str| u16::from_str_radix(s, 16).unwrap();
    for _ in 0..a[2].parse::<u32>().unwrap() * 10 {
        for f in gs.drain_raw(100) {
            println!("{:02x} {}", f.type_, hex(&f.payload));
            for r in &a[3..] {
                let p: Vec<&str> = r.split(':').collect();
                if u(p[0]) != f.type_ || f.payload.len() < 4 { continue; }
                let n = f.payload.len();
                let s = p[2].replace("@", &hex(&f.payload[..4])).replace("$", &hex(&f.payload[n - 4..]));
                let b: Vec<u8> = (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect();
                println!("{:02x} {}", 0xfff, hex(&b));
                gs.send_raw(u(p[1]), &b).unwrap();
            }
        }
    }
}
