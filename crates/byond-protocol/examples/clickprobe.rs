//! Click-frame probe: after world-init, print every atom in view (slot,
//! position, datum name), then send raw 0x02 candidate frames given as hex
//! bytes and report the replies. DreamDaemon's CLICKLOG/OBJCLICK/TURFCLICK
//! lines show what the DM Click() procs actually received.
//!
//! Usage: clickprobe PORT [--inspect] [HEXBYTES...]
use byond_protocol::datum::DatumFrame;
use byond_protocol::driver::{Event, GameSession};
use std::collections::HashMap;
use std::net::SocketAddr;

fn main() {
    let port: u16 = std::env::args().nth(1).unwrap().parse().unwrap();
    let args: Vec<String> = std::env::args().skip(2).collect();
    let mut gs = GameSession::connect(SocketAddr::from(([127, 0, 0, 1], port)), b"").unwrap();
    gs.ready().unwrap();
    // Same path as the GTK viewer: no RSC fetch on the gameplay session.
    let mut datums: HashMap<u32, DatumFrame> = HashMap::new();
    let mut views = Vec::new();
    let verbose = args.iter().any(|a| a == "--verbose");
    for ev in gs.post_ready_handshake(400) {
        if verbose {
            match &ev {
                Event::Unknown { type_, payload } => println!(
                    "init: unknown {type_:02x} len={}: {}",
                    payload.len(),
                    payload.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
                ),
                other => println!("init: {other:?}"),
            }
        }
        if let Event::Datum(d) = &ev {
            datums.insert(d.reference, d.clone());
        }
        if let Event::View(v) = &ev {
            views.push(v.clone());
        }
    }
    // One extra drain to catch stragglers, then stop.
    for ev in gs.drain(200) {
        if let Event::Datum(d) = &ev {
            datums.insert(d.reference, d.clone());
        }
        if let Event::View(v) = &ev {
            views.push(v.clone());
        }
    }
    let v = views.last();
    let name = |r: u32| datums.get(&r).map(|d| d.name.clone()).unwrap_or_else(|| "?".into());
    let (mobs, objs) = match v {
        Some(v) => (&v.mobs, &v.objs),
        None => (&Default::default(), &Default::default()),
    };
    for (tag, map) in [("mob", mobs), ("obj", objs)] {
        for (slot, a) in map.iter() {
            println!(
                "{tag} slot={slot} xy=({},{},{}) above={:?} dir={} datum={} name={:?} verbs={:?}",
                a.x, a.y, a.z, a.above, a.dir, a.datum, name(a.datum),
                datums.get(&a.datum).map(|d| d.verbs.clone())
            );
        }
    }
    if args.iter().any(|a| a == "--inspect") {
        return;
    }
    // Send each hex argument as one 0x02 plaintext frame.
    for hex in args.iter().filter(|a| !a.starts_with("--")) {
        let bytes: Vec<u8> = hex
            .split_whitespace()
            .map(|b| u8::from_str_radix(b, 16).expect("hex byte"))
            .collect();
        println!(">> 0x02 {}", hex);
        if let Err(e) = gs.send_raw(0x02, &bytes) {
            println!("!! send failed: {e:?}");
        }
        std::thread::sleep(std::time::Duration::from_millis(400));
        for ev in gs.drain(150) {
            match ev {
                Event::Output(s) => println!("<< output: {}", s.trim_end()),
                Event::Unknown { type_, payload } => {
                    println!(
                        "<< unknown {type_:02x} len={}: {}",
                        payload.len(),
                        payload.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
                    );
                }
                other => println!("<< {other:?}"),
            }
        }
    }
}
