//! walkdump PORT DIR STEPS TYPES: walk, printing frames of the given hex types after each step.
use byond_protocol::driver::GameSession;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let want: Vec<u16> = a[4].split(',').map(|s| u16::from_str_radix(s, 16).unwrap()).collect();
    let mut gs = GameSession::connect(([127, 0, 0, 1], a[1].parse::<u16>().unwrap()).into(), b"").unwrap();
    gs.ready().unwrap();
    let show = |fs: Vec<byond_protocol::handshake::Received>, tag: &str| for f in fs {
        if want.contains(&f.type_) { println!("{tag} {:02x} {}", f.type_, f.payload.iter().map(|b| format!("{b:02x}")).collect::<String>()); }
    };
    for _ in 0..4 { show(gs.drain_raw(250), "init"); }
    let _ = gs.post_ready_handshake(300);
    for i in 0..a[3].parse::<u32>().unwrap() {
        gs.send_move(a[2].parse().unwrap()).unwrap();
        show(gs.drain_raw(220), &format!("step{}", i + 1));
    }
}
