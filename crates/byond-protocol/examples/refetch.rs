//! refetch PORT: does the server send a resource file again when asked a second
//! time, after the first ask has come? Join, find a datum naming a file, ask
//! for it and wait for it, then ask again and wait. The answer decides whether
//! the client may throw an icon sheet out of memory and ask for it back.
use byond_protocol::driver::{Event, GameSession};
use std::time::Instant;

/// The file a datum names, if any.
fn names_file(events: Vec<Event>) -> Option<u32> {
    events.into_iter().find_map(|e| match e {
        Event::Datum(d) => d.icon_file,
        _ => None,
    })
}

/// Wait up to `secs` for a file with this number; Some(None) is "came, no data".
fn wait_file(gs: &mut GameSession, id: u32, secs: u64) -> Option<Option<usize>> {
    let start = Instant::now();
    while start.elapsed().as_secs() < secs {
        let mut got = None;
        for e in gs.drain(100) {
            if let Event::File { id: f, data } = e {
                if f == id {
                    got = Some(data.map(|d| d.len()));
                    break;
                }
            }
        }
        if got.is_some() {
            return got;
        }
    }
    None
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let port: u16 = a[1].parse().unwrap();
    let mut gs = GameSession::connect(([127, 0, 0, 1], port).into(), b"").unwrap();
    gs.ready().unwrap();
    // A datum naming a file, from anywhere: the login datums may come before
    // or after the handshake, so look in everything that comes.
    let mut id = names_file(gs.drain(300));
    if id.is_none() {
        id = names_file(gs.post_ready_handshake(400));
    }
    let start = Instant::now();
    while id.is_none() && start.elapsed().as_secs() < 30 {
        for e in gs.drain(200) {
            if let Event::Datum(d) = e {
                if let Some(f) = d.icon_file {
                    id = Some(f);
                    break;
                }
            }
        }
    }
    let Some(id) = id else {
        println!("NO-DATUM: the server sent no datum naming a file in 30 s");
        return;
    };
    println!("datum names file {id:#x}");
    // The first ask must come; if it does not, the probe proves nothing.
    gs.request_files([id]);
    match wait_file(&mut gs, id, 30) {
        Some(n) => println!("first ask: {} bytes", n.map(|n| n.to_string()).unwrap_or_else(|| "no data".into())),
        None => {
            println!("NO-FIRST: the file never came in 30 s");
            return;
        }
    }
    // The second ask of the same file, now that the first has come.
    gs.request_files([id]);
    match wait_file(&mut gs, id, 30) {
        Some(n) => println!(
            "REFETCH-YES: the second ask came too ({} bytes) — a thrown-out sheet can be asked for back",
            n.map(|n| n.to_string()).unwrap_or_else(|| "no data".into())
        ),
        None => println!("REFETCH-NO: the second ask got nothing in 30 s — a thrown-out sheet would stay gone"),
    }
}
