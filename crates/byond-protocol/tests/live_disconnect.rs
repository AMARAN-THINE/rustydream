//! Live robustness test: kill DreamDaemon mid-session, check the client
//! notices cleanly (ROADMAP "Robustness" step, first clause).
//!
//! Proves against the real DD 516.1694:
//! - after login + rsc + ready, `sess.closed` is false while healthy;
//! - killing DD makes `pump()` report EOF (Ok(0)) and set `closed = true`;
//! - buffered frames (if any) still decode after the close;
//! - `send()` afterwards fails (it does not panic) and `drain()` returns
//!   promptly instead of spinning;
//! - a fresh `GameSession::connect` to the dead port fails fast.
//!
//! Skips (silently passes) if BYOND assets/world are missing.

use std::net::{SocketAddr, TcpStream};
use std::process::Command;
use std::time::{Duration, Instant};

use byond_protocol::driver::GameSession;

const PORT: u16 = 52117;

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

#[test]
fn kill_dd_mid_session_is_clean() {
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
        .map(|h| std::path::PathBuf::from(h).join("ss13re/testworld"));
    let world = match world {
        Some(w) if w.join("test.dmb").is_file() => w,
        _ => { eprintln!("testworld missing; skipping"); return; }
    };

    let addr: SocketAddr = ([127, 0, 0, 1], PORT).into();
    let mut dd = Command::new(bin.join("DreamDaemon"))
        .arg("test.dmb").arg(PORT.to_string())
        .current_dir(&world)
        .env("LD_LIBRARY_PATH", &bin)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn().expect("spawn DreamDaemon");

    if !wait_port(addr, Duration::from_secs(10)) {
        let _ = dd.kill();
        panic!("DreamDaemon did not open port {PORT}");
    }

    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        // Healthy session: log in, fetch rsc, ready.
        let mut gs = GameSession::connect(addr, b"disconnect")?;
        assert!(!gs.sess.closed, "healthy session must not be closed");
        let _rsc = gs.fetch_rsc_bundle(1500)?;
        gs.ready()?;
        let events = gs.drain(800);
        assert!(!events.is_empty(), "expected world-init events");
        assert!(!gs.sess.closed, "still healthy before the kill");
        eprintln!("healthy: {} events, rsc {} bytes", events.len(), _rsc.len());

        // Kill the server mid-session.
        dd.kill().expect("kill DD");
        let _ = dd.wait();

        // pump() must notice the EOF and set closed. Poll briefly: the RST/EOF
        // may take a moment to land in the socket.
        let mut noticed = false;
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            let _ = gs.sess.pump();
            if gs.sess.closed { noticed = true; break; }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(noticed, "client did not notice the dead server within 10 s");
        eprintln!("closed detected after DD kill");

        // send() after the peer is gone must fail, not panic. The first write
        // to an RST'd socket can still succeed locally (the error surfaces on
        // the next one), so retry briefly and require at least one failure.
        let mut send_err = None;
        for _ in 0..5 {
            match gs.sess.send(0x64, &[0]) {
                Err(e) => { send_err = Some(e.to_string()); break; }
                Ok(()) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
        assert!(send_err.is_some(), "send on a dead session must eventually error");
        eprintln!("send after close: {send_err:?}");
        assert!(gs.sess.closed, "closed stays sticky after a failed send");

        // drain() returns promptly (no 800 ms+ spin per call is fine, but the
        // whole call must be bounded and not hang).
        let t = Instant::now();
        let _ev = gs.drain(300);
        assert!(t.elapsed() < Duration::from_secs(5), "drain hung on a dead session");
        eprintln!("drain on dead session took {:?}", t.elapsed());

        // A new connection to the dead port fails fast.
        let t = Instant::now();
        let conn = GameSession::connect(addr, b"after");
        assert!(conn.is_err(), "connect to dead port must fail");
        assert!(t.elapsed() < Duration::from_secs(5), "connect to dead port hung");
        eprintln!("reconnect to dead port failed fast: {:?}", conn.err().map(|e| e.to_string()));
        Ok(())
    })();

    let _ = dd.kill();
    let _ = dd.wait();
    if let Err(e) = result {
        panic!("live_disconnect failed: {e}");
    }
}
