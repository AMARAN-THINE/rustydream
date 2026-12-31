//! kickmidfile PORT [MODE] [N]: the capture for the ROADMAP "Robustness"
//! clause that was open on 2027-01-01 — "a kick during an RSC download
//! (0x00 consumed as a file ack) untested".
//!
//! MODE=kick (default): join kickmidworld, queue N resource-file requests for
//! a file the server has (the server answers every ask — the refetch capture),
//! then run KICKLATER (the world deletes this client 1 s later). Prints every
//! classified event with its offset and writes every raw frame to
//! kickmidfile.raw, so we can see whether the kick (s2c 0x00 `0100`) arrived
//! while a request was pending, and what the driver made of it:
//!   - swallowed (the bug): a File event with NO data at the kick offset — an
//!     ask for a file that exists can only answer that way if a session frame
//!     was eaten as "no such file" — and NO Unknown{0} event;
//!   - surfaced (fixed): an Unknown{0, `0100`} event at the kick offset and no
//!     phantom File{None} for it.
//! MODE=bogus: ask for a file number the server does not have and print the
//! 0x00 answer verbatim — the captured shape of the "no such file" reply.
//! MODE=kickother: join and run KICKOTHERS (deletes every other client) — for
//! the --play demo: the window is mid-download when the kick lands.
use byond_protocol::driver::{Event, GameSession};
use std::time::{Duration, Instant};

fn names_file(events: Vec<Event>) -> Option<u32> {
    events.into_iter().find_map(|e| match e {
        Event::Datum(d) => d.icon_file,
        _ => None,
    })
}

/// The file a datum names, waiting up to `secs` for one.
fn find_file(gs: &mut GameSession, secs: u64) -> Option<u32> {
    let mut id = names_file(gs.drain(300));
    if id.is_none() {
        id = names_file(gs.post_ready_handshake(400));
    }
    let start = Instant::now();
    while id.is_none() && start.elapsed().as_secs() < secs {
        for e in gs.drain(200) {
            if let Event::Datum(d) = e {
                if let Some(f) = d.icon_file {
                    id = Some(f);
                    break;
                }
            }
        }
    }
    id
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let port: u16 = a[1].parse().unwrap();
    let mode = a.get(2).map(|s| s.as_str()).unwrap_or("kick");
    let n: usize = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(3000);
    let mut gs = GameSession::connect(([127, 0, 0, 1], port).into(), b"kickmidfile").unwrap();
    gs.ready().unwrap();
    // Every raw frame, for the capture: the recording shows the 0x00 even when
    // the driver consumes it as a file answer.
    gs.record = Some(std::fs::File::create("kickmidfile.raw").unwrap());

    if mode == "kickother" {
        for _ in 0..4 { let _ = gs.drain(200); }
        let _ = gs.post_ready_handshake(400);
        println!("> KICKOTHERS: {:?}", gs.run_command("KICKOTHERS"));
        for _ in 0..10 {
            if gs.sess.closed { break; }
            let _ = gs.drain(250);
        }
        println!("closed={}", gs.sess.closed);
        return;
    }

    let bogus = mode == "bogus";
    let id = if bogus { 0x0BADF00Du32 } else { find_file(&mut gs, 30).expect("no datum naming a file") };
    println!("mode={mode} file id={id:#x}{}{}", if bogus { " (not in the world)" } else { "" }, "");

    let t0 = Instant::now();
    if bogus {
        gs.request_file_first(id);
    } else {
        // N asks for the same file: answered one at a time, so the queue keeps
        // a request in flight for as long as it takes.
        gs.request_files(std::iter::repeat(id).take(n));
        println!("> KICKLATER: {:?}", gs.run_command("KICKLATER"));
    }

    let mut file_none = 0usize;
    let mut file_data = 0usize;
    let mut unknown0: Vec<String> = Vec::new();
    let mut first_offset: Option<Duration> = None;
    let mut last_file_offset: Option<Duration> = None;
    let mut closed_at: Option<Duration> = None;
    let limit = if bogus { 5 } else { 6 };
    while t0.elapsed().as_secs() < limit {
        for ev in gs.poll() {
            let at = t0.elapsed();
            first_offset.get_or_insert(at);
            match &ev {
                Event::File { id, data } => {
                    match data {
                        Some(d) => {
                            file_data += 1;
                            last_file_offset = Some(at);
                            if file_data <= 3 || file_data % 500 == 0 {
                                println!("[{:>7.1} s] file {id:#x}: {} bytes", at.as_secs_f64(), d.len());
                            }
                        }
                        None => {
                            file_none += 1;
                            println!("[{:>7.1} s] file {id:#x}: NO DATA  <-- a 0x00 answered the ask", at.as_secs_f64());
                        }
                    }
                }
                Event::Unknown { type_: 0, payload } => {
                    println!("[{:>7.1} s] SessionEnd 0x00 [{}]", at.as_secs_f64(), hex(payload));
                    unknown0.push(hex(payload));
                }
                Event::Unknown { type_: t, payload } => {
                    println!("[{:>7.1} s] other {t:#04x} {} bytes", at.as_secs_f64(), payload.len());
                }
                _ => {}
            }
        }
        if closed_at.is_none() && gs.sess.closed {
            closed_at = Some(t0.elapsed());
            println!("[{:>7.1} s] session closed by the server", closed_at.unwrap().as_secs_f64());
        }
        // After the close, let the buffered frames surface, then stop.
        if closed_at.is_some() && t0.elapsed().as_secs_f64() > closed_at.unwrap().as_secs_f64() + 1.0 && gs.poll().is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    println!(
        "SUMMARY mode={mode} files_with_data={file_data} files_no_data={file_none} \
         session_end_events={:?} first_event={:?} last_file={:?} closed={}",
        unknown0,
        first_offset.map(|d| format!("{:.1}s", d.as_secs_f64())),
        last_file_offset.map(|d| format!("{:.1}s", d.as_secs_f64())),
        gs.sess.closed,
    );
    let _ = gs.record.take();
}
