//! Liveness-probe ping capture. fugue's proto/msg.h (Unlicense) names the
//! ping frames: `Probe = 0x8f` in BOTH directions and `ProbeEcho = 0x90`,
//! "the server echoes it as S2C::ProbeEcho carrying the same body". The
//! previous round's ping attempts used c2s 0x0d, which DD never answered
//! (PROTOCOL.md "Ping (c2s 0x0d)"); 0x0d is apparently not the ping.
//!
//! This tool, after world-init:
//!  * sends c2s 0x8f every 2 s, body `[tag u16][value u32]` (tag counts from
//!    1), or an EMPTY body with shape `empty`, and logs EVERY frame that comes
//!    back with a timestamp, so the reply shape is observed, not assumed;
//!  * when the server sends its own s2c 0x8f probe, echoes the SAME body back
//!    as c2s 0x90 (per fugue) and counts it.
//!
//! Usage: cargo run -p byond-protocol --example probeping -- PORT [SECS] [tagged|empty]
use byond_protocol::driver::GameSession;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

fn main() {
    let mut args = std::env::args().skip(1);
    let port: u16 = args.next().unwrap().parse().unwrap();
    let secs: u64 = args.next().map(|s| s.parse().unwrap()).unwrap_or(12);
    let shape = args.next().unwrap_or_else(|| "tagged".to_string());
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();

    let mut gs = GameSession::connect(addr, b"probeping").expect("connect");
    gs.ready().expect("ready");
    let t0 = Instant::now();
    let mut quiet = 500;
    while t0.elapsed() < Duration::from_secs(3) {
        let _ = gs.drain(quiet);
        quiet = 50;
    }
    eprintln!("{:>7.3}s init absorbed; probing ({shape})", t0.elapsed().as_secs_f64());

    let start = Instant::now();
    let deadline = start + Duration::from_secs(secs);
    let mut next = start + Duration::from_millis(500);
    let mut tag: u16 = 0;
    let mut sent = 0u32;
    let mut server_probes = 0u32;
    let mut echoed = 0u32;
    // (tag, instant sent) for tagged probes, so an echo can be turned into an RTT
    let mut sent_times: Vec<(u16, Instant)> = Vec::new();
    let mut rtts: Vec<(u16, f64)> = Vec::new();
    let mut n0x90 = 0u32;

    while Instant::now() < deadline {
        if Instant::now() >= next {
            sent += 1;
            let at = start.elapsed().as_secs_f64();
            if shape == "empty" {
                gs.send_raw(0x8f, &[]).expect("send empty probe");
                eprintln!("{at:>7.3} send EMPTY probe #{sent}");
            } else {
                tag = tag.wrapping_add(1);
                let value = 0x1122_3344u32.wrapping_add(sent);
                let mut body = Vec::with_capacity(6);
                body.extend_from_slice(&tag.to_le_bytes());
                body.extend_from_slice(&value.to_le_bytes());
                gs.send_raw(0x8f, &body).expect("send probe");
                sent_times.push((tag, Instant::now()));
                eprintln!("{at:>7.3} send probe #{sent} tag={tag} value={value:08x}");
            }
            next = Instant::now() + Duration::from_secs(2);
        }
        let _ = gs.sess.pump();
        while let Ok(Some(m)) = gs.sess.recv_frame() {
            let at = start.elapsed().as_secs_f64();
            let hx: Vec<String> = m.payload.iter().map(|b| format!("{b:02x}")).collect();
            eprintln!(
                "{at:>7.3} RECV type={:04x} len={} payload=[{}]",
                m.type_,
                m.payload.len(),
                hx.join(" ")
            );
            match m.type_ {
                0x8f => {
                    server_probes += 1;
                    // Echo the server's probe body back as c2s 0x90 (fugue).
                    match gs.send_raw(0x90, &m.payload) {
                        Ok(()) => {
                            echoed += 1;
                            eprintln!("{at:>7.3} echoed server probe ({} bytes) as c2s 0x90", m.payload.len());
                        }
                        Err(e) => eprintln!("{at:>7.3} echo FAILED: {e:?}"),
                    }
                }
                0x90 => {
                    n0x90 += 1;
                    if m.payload.len() == 6 {
                        let t = u16::from_le_bytes([m.payload[0], m.payload[1]]);
                        let v = u32::from_le_bytes([m.payload[2], m.payload[3], m.payload[4], m.payload[5]]);
                        let rtt = sent_times
                            .iter()
                            .find(|(st, _)| *st == t)
                            .map(|(_, at0)| at0.elapsed().as_secs_f64() * 1000.0);
                        match rtt {
                            Some(ms) => {
                                eprintln!("{at:>7.3} ECHO of tag {t}: value={v:08x} RTT={ms:.1} ms");
                                rtts.push((t, ms));
                            }
                            None => eprintln!("{at:>7.3} ECHO of tag {t}: value={v:08x} (tag not one we sent)"),
                        }
                    }
                }
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }

    eprintln!("\n== summary ==");
    eprintln!(
        "sent {sent} probes; s2c 0x8f server probes seen: {server_probes}, echoed as c2s 0x90: {echoed}"
    );
    eprintln!("s2c 0x90 frames received: {n0x90}");
    if rtts.is_empty() {
        eprintln!("no tagged echoes: RTT not measurable with this shape");
    } else {
        let mut ms: Vec<f64> = rtts.iter().map(|(_, m)| *m).collect();
        ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
        eprintln!(
            "RTT samples: {:?}",
            rtts.iter().map(|(t, m)| (*t, (*m * 10.0).round() / 10.0)).collect::<Vec<_>>()
        );
        eprintln!("RTT min/med/max: {:.1} / {:.1} / {:.1}", ms[0], ms[ms.len() / 2], ms[ms.len() - 1]);
    }
}
