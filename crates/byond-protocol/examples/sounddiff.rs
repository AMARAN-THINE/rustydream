//! Differential sound capture vs re/soundworld: run one verb at a time,
//! print every non-output frame that follows it.
use byond_protocol::driver::{Event, GameSession};
use std::net::SocketAddr;
fn hex(p: &[u8]) -> String { p.iter().map(|b| format!("{b:02x}")).collect() }
fn dump(gs: &mut GameSession, phase: &str) {
    for ev in gs.drain(400) {
        match ev {
            Event::Unknown { type_, payload } if type_ != 0x37 =>
                println!("{phase} {:02x} len {} {}", type_, payload.len(), hex(&payload)),
            Event::Output(s) => println!("{phase} OUTPUT {}", s.trim_end()),
            _ => {}
        }
    }
}
fn main() {
    let port: u16 = std::env::args().nth(1).unwrap().parse().unwrap();
    let mut gs = GameSession::connect(SocketAddr::from(([127,0,0,1],port)), b"").unwrap();
    gs.fetch_rsc_bundle(700).ok();
    gs.ready().unwrap();
    for _ in 0..4 { dump(&mut gs, "LOGIN"); }
    let _ = gs.post_ready_handshake(300);
    for cmd in ["BEEP", "BEEPCH 5", "BEEPCH 0", "BEEPCH 200", "BEEPREP 2", "BEEPREP 0", "BEEP", "BEEPVOL 25"] {
        println!("{:?} -> {:?}", cmd, gs.run_command(cmd));
        dump(&mut gs, cmd);
    }
}
