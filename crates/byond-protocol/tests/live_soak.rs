//! ROADMAP "Robustness" — the input-flood half: 100k c2s 0x02 frames
//! (moves, clicks, verb calls) at a real DreamDaemon, then proof the world
//! still answers.
//!
//! What "no desync" means here, on both sides of the wire:
//! * TX — every encrypted frame carries a seq (SeqTracker); the server drops
//!   a client whose seq goes wrong. All `send`s returning Ok and the session
//!   never closing across the whole flood is the seq staying aligned.
//! * RX — `recv_frame` PANICS on a checksum mismatch (handshake.rs), so the
//!   test dying there is the desync signal; and every 0x07/0x08 we see must
//!   still parse (`view_errors` empty); and no frame type we don't know may
//!   appear (the allowlist below is documented, not a habit).
//! * After the flood a move must still echo (0x07 with a new eye / Tiles),
//!   i.e. the stream is live, not merely uncrashed.
//!
//! Pacing: this test does NOT send at full speed, because DreamDaemon 516.1694
//! drops clients that sustain roughly 2000+ inputs/s — silently (no s2c frame,
//! nothing in world.log). Measured 2027-01-01 with examples/floodprobe.rs
//! against walkworld; the table is in PROTOCOL.md "Input floods". 50 frames
//! per ~55 ms (~900/s) was measured safe over 6000 frames; the real client
//! never comes close (key repeat ~30/s).
//!
//! Mix per input (walkworld): ~96% moves (mostly EAST/NORTH so the mob keeps
//! moving and Move() logs), 2% kind-3 clicks on turfs near the eye (no Click()
//! proc there -> silent, but parsed), 2% `say` verb frames (SAYLOG + 0x27 back).
//!
//! Env: SOAK_INPUTS (default 100000) to scale down for a quick run.
//! Skips if BYOND assets or walkworld are missing.

use std::collections::HashMap;
use std::net::{SocketAddr, TcpStream};
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::time::{Duration, Instant};

use byond_protocol::command::{self, Arg, Ref};
use byond_protocol::driver::{Event, GameSession};
use byond_protocol::postlogin::dir;

const PORT: u16 = 52073;
const BATCH: usize = 50;

/// Frame types the driver leaves `Unknown` that this test tolerates, with the
/// reason. 0x6a is the stat panel: PROTOCOL.md "Status panel" (Pingle, 2026-12-31)
/// documents the layout and `statpanel.rs` parses it — that file is not merged
/// into this copy yet, so the driver reports it Unknown. walkworld sends it
/// sporadically while a mob moves (2 frames per 600 moves, measured).
const KNOWN_UNDECODED: &[(u16, &str)] = &[(0x6a, "statpanel; statpanel.rs (Pingle) not merged into this copy yet")];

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

/// The move dirs: mostly east/north (open lanes from the spawn), with west,
/// south and diagonals mixed in so refused moves are exercised too.
const DIRS: [u16; 10] = [dir::EAST, dir::NORTH, dir::EAST, dir::SOUTH, dir::EAST, dir::WEST, dir::EAST, dir::NORTH, dir::NORTHEAST, dir::EAST];

/// Stop the `script`+DreamDaemon process group: SIGTERM first (DD flushes
/// what it has and exits), SIGKILL the group if it lingers. The pty made
/// world.log line buffered, so the evidence is in the file either way.
fn stop_dd(dd: &mut std::process::Child) {
    let pid = dd.id() as i32;
    let _ = Command::new("kill").args(["-TERM", &format!("-{pid}")]).status();
    for _ in 0..100 {
        match dd.try_wait() {
            Ok(Some(st)) => { eprintln!("DD exit status: {st:?}"); return; }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => { eprintln!("try_wait: {e}"); return; }
        }
    }
    eprintln!("DD did not exit on SIGTERM in 10 s; SIGKILL the group");
    let _ = Command::new("kill").args(["-KILL", &format!("-{pid}")]).status();
    let _ = dd.wait();
}

#[test]
fn live_soak_100k_inputs_no_desync() {
    let home = match std::env::var_os("HOME") {
        Some(h) => std::path::PathBuf::from(h),
        None => { eprintln!("no HOME; skipping"); return; }
    };
    let bin = home.join("ss13re/byond-linux/byond/bin");
    if !bin.join("DreamDaemon").is_file() { eprintln!("BYOND assets missing; skipping"); return; }
    let world = home.join("ss13re/re/walkworld");
    if !world.join("diff.dmb").is_file() { eprintln!("walkworld missing; skipping"); return; }

    let target: usize = std::env::var("SOAK_INPUTS").ok()
        .and_then(|s| s.parse().ok()).unwrap_or(100_000);

    let addr: SocketAddr = ([127, 0, 0, 1], PORT).into();
    let ddlog = std::env::temp_dir().join(format!("live_soak_dd_{PORT}.log"));
    // DreamDaemon fully buffers world.log when its stdout is a plain file and
    // may never flush it (measured 2027-01-01: fdinfo pos 0 after 14 s with a
    // client connected; SIGTERM did not flush either). Under `script` (a pty)
    // stdout is line buffered and every world.log line lands at once — so run
    // it there. Lines then carry CR (the pty); substring counts are unaffected.
    let cmdline = format!("{} diff.dmb {PORT}", bin.join("DreamDaemon").display());
    let mut dd = Command::new("script")
        .args(["-qec", &cmdline, "/dev/null"])
        .current_dir(&world)
        .env("LD_LIBRARY_PATH", &bin)
        .stdout(std::process::Stdio::from(
            std::fs::File::create(&ddlog).expect("create dd log")))
        .stderr(std::process::Stdio::null())
        // New process group: `script` and DreamDaemon get one pid to signal.
        .process_group(0)
        .spawn().expect("spawn script/DreamDaemon");

    if !wait_port(addr, Duration::from_secs(15)) {
        stop_dd(&mut dd);
        panic!("DreamDaemon did not open port {PORT}");
    }

    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        let t0 = Instant::now();
        let mut gs = GameSession::connect(addr, b"soak")?;
        gs.ready()?;
        for _ in 0..4 { let _ = gs.drain(250); }
        for e in gs.post_ready_handshake(400) {
            if let Event::Output(s) = &e { eprint!("output: {s}"); }
        }
        for _ in 0..4 { let _ = gs.drain(250); }
        assert!(!gs.sess.closed, "session died before the flood");
        assert!(gs.my_mob.is_some(), "no mob ref (0x71) — the world did not finish initialising");

        // The `say` verb with its own src, built once: kind 2, text arg "soak".
        let (say_src, sayv) = gs.my_verbs().into_iter()
            .find(|(_, v)| v.matches("say"))
            .map(|(r, v)| (r, v.clone()))
            .ok_or("no say verb in walkworld")?;
        let say_frame = command::verb(sayv.id, say_src, &[Arg::Text(b"soak".to_vec())]);

        let mut last: Option<(&'static str, usize)> = None;
        let mut sent = 0usize;
        let mut clicks = 0usize;
        let mut says = 0usize;
        let mut evs_by_kind: HashMap<&'static str, u64> = HashMap::new();
        let mut unknown_types: HashMap<u16, u64> = HashMap::new();
        let mut outputs = 0u64;

        while sent < target {
            let eye = gs.view.eye.unwrap_or((2, 2));
            let n = BATCH.min(target - sent);
            for k in 0..n {
                let i = sent + k;
                let slot = i % 50;
                let r = if slot == 49 {
                    // say verb frame
                    says += 1;
                    gs.send_command(&say_frame)
                } else if slot == 24 {
                    // click on a turf near the eye (silent: no Click() proc)
                    let c = ((i / 50) % 5) as i32;
                    let x = (eye.0 as i32 + c - 2).clamp(0, 39);
                    let y = (eye.1 as i32 + (c % 3) - 1).clamp(0, 39);
                    let p = command::turf_ref(x, y);
                    clicks += 1;
                    gs.send_click(Ref::Turf(p), Ref::Turf(p), "soak", "p")
                } else {
                    gs.send_move(DIRS[i % DIRS.len() as usize])
                };
                r.map_err(|e| format!("send failed at input {i} (t={:.1}s): {e}", t0.elapsed().as_secs_f64()))?;
                if gs.sess.closed {
                    return Err(format!("session closed after {i} inputs (last event {last:?}, {evs_by_kind:?}, t={:.1}s)", t0.elapsed().as_secs_f64()).into());
                }
            }
            sent += n;
            for e in gs.drain(50) {
                let kind: &'static str = match e {
                    Event::Output(_) => { outputs += 1; "output" }
                    Event::View(_) => "view",
                    Event::Tiles(_) => "tiles",
                    Event::Datum(_) => "datum",
                    Event::Verb(_) => "verb",
                    Event::Ui(_) => "ui",
                    Event::Effect(_) => "effect",
                    Event::Sound(_) => "sound",
                    Event::Fps(_) => "fps",
                    Event::WorldInfo(_) => "worldinfo",
                    Event::File { .. } => "file",
                    Event::Stat(_) => "stat",
                    Event::Reboot => "reboot",
                    Event::Closed => "closed",
                    Event::Unknown { type_: t, .. } => {
                        *unknown_types.entry(t).or_default() += 1;
                        "unknown"
                    }
                };
                *evs_by_kind.entry(kind).or_default() += 1;
                last = Some((kind, sent));
            }
            if gs.sess.closed {
                return Err(format!("session closed (EOF/RST seen while draining) after ~{sent} inputs, last event {last:?}, {evs_by_kind:?}, t={:.1}s", t0.elapsed().as_secs_f64()).into());
            }
            if sent % (BATCH * 100) == 0 {
                eprintln!("soak: {sent}/{target} sent, {:.0}s in, events {evs_by_kind:?}, outputs {outputs}, unknown {unknown_types:?}, view_errors {}",
                    t0.elapsed().as_secs_f64(), gs.view_errors.len());
            }
        }

        // Let the server finish whatever it still has to say.
        for _ in 0..40 {
            let evs = gs.drain(500);
            let n_evs = evs.len();
            for e in evs {
                let kind = match e {
                    Event::Unknown { type_: t, .. } => { *unknown_types.entry(t).or_default() += 1; "unknown" }
                    Event::Output(_) => { outputs += 1; "output" }
                    _ => "other",
                };
                *evs_by_kind.entry(kind).or_default() += 1;
            }
            if n_evs == 0 { break; }
        }

        eprintln!("soak done: {sent} sent ({clicks} clicks, {says} says) in {:.1}s; events {evs_by_kind:?}; outputs {outputs}; unknown types {unknown_types:?}; view_errors {:?}",
            t0.elapsed().as_secs_f64(), gs.view_errors);

        assert!(!gs.sess.closed, "session closed by the server during the flood");
        assert_eq!(sent, target);
        assert!(gs.view_errors.is_empty(), "view frames stopped parsing: {:?}", gs.view_errors);
        let stray: Vec<_> = unknown_types.iter()
            .filter(|(t, _)| !KNOWN_UNDECODED.iter().any(|(k, _)| k == *t))
            .collect();
        assert!(stray.is_empty(), "undecoded frame types appeared during the flood: {stray:?} (allowed: {KNOWN_UNDECODED:?})");

        // Liveness: a move after the flood must still echo.
        let eye_before = gs.view.eye;
        let mut moved = false;
        for d in [dir::WEST, dir::WEST, dir::NORTH, dir::SOUTH] {
            gs.send_move(d)?;
            for e in gs.drain(600) {
                match e {
                    Event::View(v) if v.eye != eye_before => moved = true,
                    Event::Tiles(_) => moved = true,
                    _ => {}
                }
            }
            if moved { break; }
        }
        assert!(moved, "world did not answer a move after {target} inputs");
        Ok(())
    })();

    stop_dd(&mut dd);

    // Server-side evidence from world.log (informational first: a SIGKILLed
    // DD can lose buffered stdout, so the flow error must be reported before
    // any assert that depends on the log).
    let mut walklogin = 0usize;
    let mut movelog = 0usize;
    #[allow(unused_assignments)]
    let mut saylog = 0usize;
    if let Ok(log) = std::fs::read_to_string(&ddlog) {
        let count = |pat: &str| log.lines().filter(|l| l.contains(pat)).count();
        walklogin = count("WALKLOGIN");
        movelog = count("MOVELOG");
        saylog = count("SAYLOG");
        eprintln!("DD log {}: WALKLOGIN={} MOVELOG={} SAYLOG={}", ddlog.display(), walklogin, movelog, saylog);
    } else {
        eprintln!("note: could not read DD log {}", ddlog.display());
    }

    result.expect("live soak failed");
    assert!(walklogin >= 1, "never logged in (DD log {ddlog:?})");
    // The server must have processed a real share of the flood (it drops some
    // at walls/edges; ~96% were moves, most of those refused near edges).
    assert!(movelog > 1000, "DD only logged {movelog} moves — the flood never reached the world (DD log {ddlog:?})");
}
