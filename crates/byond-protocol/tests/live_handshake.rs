//! Live end-to-end test against a local DreamDaemon (516.1694).
//!
//! Spawns DreamDaemon on the test world with a fresh port, runs the full
//! handshake + key agreement, then exchanges an encrypted frame. Skips
//! (silently passes) if the BYOND Linux server assets aren't present.

use std::net::{SocketAddr, TcpStream};
use std::process::Command;
use std::time::{Duration, Instant};

use byond_protocol::handshake::{self, ByondSession};

const PORT: u16 = 51993;

fn home() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME").map(std::path::PathBuf::from)
}

fn bin_dir() -> Option<std::path::PathBuf> {
    let dir = home()?.join("ss13re/byond-linux/byond/bin");
    dir.join("DreamDaemon").is_file().then_some(dir)
}

fn world_dir() -> Option<std::path::PathBuf> {
    let dir = home()?.join("ss13re/testworld");
    dir.join("test.dmb").is_file().then_some(dir)
}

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
fn full_handshake_and_encrypted_frame() {
    let (bin, world) = match (bin_dir(), world_dir()) {
        (Some(b), Some(w)) => (b, w),
        _ => {
            eprintln!("BYOND assets missing; skipping live test");
            return;
        }
    };

    let addr: SocketAddr = ([127, 0, 0, 1], PORT).into();

    let mut dd = Command::new(bin.join("DreamDaemon"))
        .arg("test.dmb")
        .arg(PORT.to_string())
        .current_dir(&world)
        .env("LD_LIBRARY_PATH", &bin)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn DreamDaemon");

    if !wait_port(addr, Duration::from_secs(10)) {
        let _ = dd.kill();
        panic!("DreamDaemon did not open port {PORT}");
    }

    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        let t = handshake::nonce();
        let mut sess: ByondSession = ByondSession::connect(addr, t)?;
        assert_eq!(sess.server_version, 516);
        assert_ne!(sess.key.0, handshake::key0(t).0, "X must change the key");

        // Send a plain type-0 encrypted frame (verified shape pre-Login:
        // server replies type-0 with plaintext 00 00 under the final key).
        sess.send(0, &[0, 0])?;
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(100));
            if sess.pump()? > 0 { break; }
        }
        let msg = sess.recv_frame()?;
        assert!(msg.is_some(), "expected an encrypted reply frame");
        let msg = msg.unwrap();
        assert_eq!(msg.type_, 0);
        assert_eq!(msg.payload, vec![0, 0]);
        Ok(())
    })();

    let _ = dd.kill();
    let _ = dd.wait();
    result.expect("live handshake failed");
}

/// Live test: full handshake + type-0x1a login -> server accepts and streams
/// post-login data (type-0x3b topic tree first). Skips if assets missing.
#[test]
fn live_login_accepted() {
    let (bin, world) = match (bin_dir(), world_dir()) {
        (Some(b), Some(w)) => (b, w),
        _ => {
            eprintln!("BYOND assets missing; skipping live test");
            return;
        }
    };

    let port: u16 = 51995;
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();

    let mut dd = Command::new(bin.join("DreamDaemon"))
        .arg("test.dmb")
        .arg(port.to_string())
        .current_dir(&world)
        .env("LD_LIBRARY_PATH", &bin)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn DreamDaemon");

    if !wait_port(addr, Duration::from_secs(10)) {
        let _ = dd.kill();
        panic!("DreamDaemon did not open port {port}");
    }

    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        let t = handshake::nonce();
        let mut sess: ByondSession = ByondSession::connect(addr, t)?;
        assert_eq!(sess.server_version, 516);

        let pay = byond_protocol::login::build_login(b"tester")
            .ok_or("no region solution")?;
        sess.send(26, &pay)?;

        // Collect frames for a bit; a rejected login replies type-0 `06 00`
        // then closes. An accepted login streams 0x3b (topic tree) etc.
        let mut seen_accept = false;
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(100));
            if sess.pump()? > 0 {
                while let Some(m) = sess.recv_frame()? {
                    eprintln!("frame type={} len={} payload={:?} (raw {} bytes)", m.type_, m.payload.len(), &m.payload[..m.payload.len().min(24)], sess.rx.len());
                    if m.type_ == 0 && m.payload == vec![6, 0] {
                        return Err("login REJECTED (06 00)".into());
                    }
                    if m.type_ != 0 {
                        seen_accept = true;
                        break;
                    }
                }
            }
            if seen_accept { break; }
        }
        assert!(seen_accept, "no post-login frames from server");
        Ok(())
    })();

    let _ = dd.kill();
    let _ = dd.wait();
    result.expect("live login failed");
}
