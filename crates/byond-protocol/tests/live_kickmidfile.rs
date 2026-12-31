//! Live regression test: the kick that lands while resource-file requests are
//! in flight (ROADMAP "Robustness", the clause open on 2027-01-01: "a kick
//! during an RSC download (0x00 consumed as a file ack) untested").
//!
//! Proves against the real DD 516.1694 on re/kickmidworld:
//! - with a queue of file asks in flight, KICKLATER's `del(src.client)` draws
//!   s2c 0x00 `0100` (the captured kick) — and the driver SURFACES it as
//!   Event::Unknown{0, [01 00]} instead of eating it as a "no such file"
//!   answer (pre-fix the capture showed `file 0x0: NO DATA` and no session
//!   event at all; see PROTOCOL.md "Session end: s2c 0x00");
//! - no phantom File{None} event: an ask for a file that exists only answers
//!   with data (the refetch capture), so a File{None} during this run would
//!   mean a session frame was eaten;
//! - the ask was really pending when the kick surfaced (file_in_flight), and
//!   real file answers arrived before it — the kick landed mid-download;
//! - the session closes after the kick, and a "no such file" ask (a file the
//!   server does not have) still answers with File{None} via `0200` — the
//!   captured shape, unchanged by the fix.
//!
//! Skips (silently passes) if BYOND assets or the world are missing.

use std::net::{SocketAddr, TcpStream};
use std::process::Command;
use std::time::{Duration, Instant};

use byond_protocol::driver::{Event, GameSession};

const PORT: u16 = 52129;

fn wait_port(addr: SocketAddr, timeout: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if TcpStream::connect(addr).is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// The file a datum names, waiting up to `secs` for one. The login datums may
/// come before or after the handshake, so look in everything that comes — the
/// same way the refetch capture tool does it.
fn find_file(gs: &mut GameSession, secs: u64) -> Option<u32> {
    let named = |events: Vec<Event>| events.into_iter().find_map(|e| match e {
        Event::Datum(d) => d.icon_file,
        _ => None,
    });
    let mut id = named(gs.drain(300));
    if id.is_none() {
        id = named(gs.post_ready_handshake(400));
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

#[test]
fn kick_during_file_fetch_surfaces() {
    let bin = match std::env::var_os("HOME") {
        Some(h) => {
            let d = std::path::PathBuf::from(h).join("ss13re/byond-linux/byond/bin");
            if d.join("DreamDaemon").is_file() { d } else {
                eprintln!("BYOND assets missing; skipping"); return;
            }
        }
        None => { eprintln!("no HOME; skipping"); return; }
    };
    let world = std::env::var_os("HOME")
        .map(|h| std::path::PathBuf::from(h).join("ss13re/re/kickmidworld"));
        // re/kickmidworld ships its compiled diff.dmb, so no compile step here.
    let world = match world {
        Some(w) if w.join("diff.dmb").is_file() => w,
        _ => { eprintln!("kickmidworld missing; skipping"); return; }
    };

    let addr: SocketAddr = ([127, 0, 0, 1], PORT).into();
    let mut dd = Command::new(bin.join("DreamDaemon"))
        .arg("diff.dmb").arg(PORT.to_string())
        .current_dir(&world)
        .env("LD_LIBRARY_PATH", &bin)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn().expect("spawn DreamDaemon");

    if !wait_port(addr, Duration::from_secs(15)) {
        let _ = dd.kill();
        panic!("DreamDaemon did not open port {PORT}");
    }

    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        let mut gs = GameSession::connect(addr, b"kickmidfile-test")?;
        gs.ready()?;
        // find_file does its own first drain + handshake: the login datums may
        // come in either, and draining them away first would lose the icon file.
        let id = find_file(&mut gs, 30).ok_or("no datum naming a file")?;
        // A queue far longer than the 1 s until the kick: measured ~25 small
        // answers a second on this box, so 400 asks keep a request in flight
        // for ~16 s — the kick lands mid-download, not at the end of the queue.
        gs.request_files(std::iter::repeat(id).take(400));
        assert!(gs.file_in_flight().is_some(), "the first ask must be in flight");
        assert_eq!(gs.run_command("KICKLATER")?, (), "KICKLATER must run");

        let t0 = Instant::now();
        let mut file_data = 0usize;
        let mut file_none = 0usize;
        let mut kick: Option<(Duration, Vec<u8>)> = None;
        let mut kick_at_in_flight: Option<Option<u32>> = None;
        while t0.elapsed().as_secs() < 20 {
            for ev in gs.poll() {
                let at = t0.elapsed();
                match &ev {
                    Event::File { data, .. } => {
                        if data.is_some() { file_data += 1; } else { file_none += 1; }
                    }
                    Event::Unknown { type_: 0, payload } if payload == &[0x01, 0x00][..] => {
                        if kick.is_none() {
                            // The ask must still be pending: the fix leaves it
                            // alone when it surfaces the kick (the session is
                            // closing; the file's own answer would complete it).
                            kick_at_in_flight = Some(gs.file_in_flight());
                            kick = Some((at, payload.clone()));
                        }
                    }
                    _ => {}
                }
            }
            if kick.is_some() && gs.sess.closed && gs.poll().is_empty() && t0.elapsed().as_secs_f64() > 1.5 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        eprintln!("file_data={file_data} file_none={file_none} kick={kick:?} in_flight={kick_at_in_flight:?} closed={}", gs.sess.closed);

        // The kick surfaced, with the ask still pending — mid-download.
        let (at, payload) = kick.expect("the kick 0x00 `0100` never surfaced as an event");
        assert_eq!(payload, vec![0x01, 0x00], "the captured kick payload");
        assert_eq!(kick_at_in_flight, Some(Some(id)), "a file ask must still be in flight when the kick surfaced");
        // Real file answers arrived before it: the queue was running.
        assert!(file_data >= 5, "expected file answers before the kick, got {file_data}");
        assert!(at < Duration::from_secs(10), "the kick should land within the run, took {at:?}");
        // No phantom: an ask for a file that exists never answers File{None}
        // (the refetch capture) — pre-fix the eaten kick WAS one.
        assert_eq!(file_none, 0, "a session frame was eaten as a file answer");
        // The session closes after the kick.
        assert!(gs.sess.closed, "the server must close after the kick");
        Ok(())
    })();

    // Second part, while the same DD is still up: the "no such file" answer
    // still works — an ask for a file the server does not have answers
    // File{None} via the captured `0200` shape, unchanged by the fix. (DD
    // closes the session after that reject, as rsc.rs documents for the
    // native generation.)
    let result2 = (|| -> Result<(), Box<dyn std::error::Error>> {
        let mut gs = GameSession::connect(addr, b"kickmidfile-bogus")?;
        gs.ready()?;
        for _ in 0..4 { let _ = gs.drain(200); }
        let _ = gs.post_ready_handshake(400);
        gs.request_file_first(0x0BADF00Du32);
        let t0 = Instant::now();
        let mut answered = None;
        while t0.elapsed().as_secs() < 8 && answered.is_none() {
            for ev in gs.poll() {
                if let Event::File { id, data } = ev {
                    if id == 0x0BADF00Du32 {
                        answered = Some(data);
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        eprintln!("bogus answer: {answered:?}");
        assert_eq!(answered, Some(None), "the bogus ask must answer File{{None}} via `0200`");
        Ok(())
    })();
    let _ = dd.kill();
    let _ = dd.wait();
    result.expect("kick-during-fetch test failed");
    result2.expect("no-such-file answer test failed");
}
