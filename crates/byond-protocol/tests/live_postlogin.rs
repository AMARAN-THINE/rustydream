//! Live end-to-end test of the full post-login flow against DreamDaemon:
//! login -> burst1 -> 0x3c rsc fetch -> 0xb7 ready -> burst2 (world init,
//! datum frames) -> 0x0b/0x0d/0x19. Skips if BYOND assets are missing.

use std::net::{SocketAddr, TcpStream};
use std::process::Command;
use std::time::{Duration, Instant};

use byond_protocol::handshake::{self, ByondSession};
use byond_protocol::postlogin::{self, c2s, s2c};

const PORT: u16 = 51997;

fn home() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME").map(std::path::PathBuf::from)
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

/// Collect frames until quiet for `quiet` ms.
fn drain(sess: &mut ByondSession, quiet_ms: u64, cap: usize) -> Vec<handshake::Received> {
    let mut out = Vec::new();
    let deadline = Instant::now() + Duration::from_millis(quiet_ms);
    while Instant::now() < deadline && out.len() < cap {
        let _ = sess.pump();
        while let Ok(Some(m)) = sess.recv_frame() {
            out.push(m);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    out
}

#[test]
fn live_full_postlogin_flow() {
    let bin = match home() {
        Some(h) => {
            let d = h.join("ss13re/byond-linux/byond/bin");
            if d.join("DreamDaemon").is_file() { d } else {
                eprintln!("BYOND assets missing; skipping"); return;
            }
        }
        None => { eprintln!("no HOME; skipping"); return; }
    };
    let world = home().unwrap().join("ss13re/testworld");
    if !world.join("test.dmb").is_file() {
        eprintln!("test world missing; skipping"); return;
    }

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
        let t = handshake::nonce();
        let mut sess = ByondSession::connect_pad(addr, t, 0)?;

        // login
        let pay = byond_protocol::login::build_login(b"tester").ok_or("no region solution")?;
        sess.send(c2s::LOGIN, &pay)?;
        let f = drain(&mut sess, 800, 32);
        let types: Vec<u16> = f.iter().map(|m| m.type_).collect();
        eprintln!("burst1: {types:x?}");
        assert!(types.contains(&s2c::TOPIC_TREE), "no 0x3b topic tree in burst1");
        assert!(types.contains(&s2c::PRE_CODE_WORLD), "no 0x0e in burst1");

        // rsc fetch (EMPTY payload — 4-byte payload gets us disconnected!)
        sess.send(c2s::RSC_FETCH, &postlogin::rsc_fetch())?;
        let f = drain(&mut sess, 600, 32);
        eprintln!("rsc: {:?} -> {:?}", f.iter().map(|m| m.type_).collect::<Vec<_>>(),
                              f.first().map(|m| m.payload.len()));
        assert!(f.iter().any(|m| m.type_ == s2c::RSC_ANNOUNCE), "no 0x9f resource announcement");

        // ready -> world init burst
        sess.send(c2s::READY, &postlogin::ready())?;
        let f = drain(&mut sess, 1000, 64);
        let types: Vec<u16> = f.iter().map(|m| m.type_).collect();
        eprintln!("burst2: {types:x?}");
        assert!(types.contains(&s2c::FPS), "no 0x37 fps frame");
        assert!(types.contains(&s2c::WORLD_INFO), "no 0x72 world info");
        assert!(types.contains(&s2c::OUTPUT), "no 0x27 output");

        // world info parses
        let wi = f.iter().find(|m| m.type_ == s2c::WORLD_INFO).unwrap();
        let info = postlogin::WorldInfo::parse(&wi.payload).expect("world info parse");
        assert_eq!(info.name, "test");
        assert_eq!(info.rsc_md5, "d41d8cd98f00b204e9800998ecf8427e");

        // datum frames present with known type names
        let mut datum_names = Vec::new();
        for m in f.iter().filter(|m| m.type_ == s2c::DATUM) {
            if let Some(h) = postlogin::DatumHeader::parse(&m.payload) {
                datum_names.push(h.type_name.to_string());
            }
        }
        eprintln!("datums: {datum_names:?}");
        assert!(datum_names.iter().any(|n| n == "turf"), "no turf datum streamed");
        assert!(datum_names.iter().any(|n| n == "mob"), "no mob datum streamed");

        // tail exchanges
        sess.send(c2s::INFO_REQ, &postlogin::info_request(1))?;
        let f = drain(&mut sess, 500, 16);
        eprintln!("0x0b -> {:x?}", f.iter().map(|m| m.type_).collect::<Vec<_>>());
        assert!(f.iter().any(|m| m.type_ == s2c::SIX_E || m.type_ == s2c::REF_INFO),
                "no reply to 0x0b");

        sess.send(c2s::PING, &postlogin::ping())?;
        drain(&mut sess, 300, 16);
        sess.send(c2s::FINAL, &[])?;
        let f = drain(&mut sess, 500, 16);
        eprintln!("0x19 -> {:x?}", f.iter().map(|m| m.type_).collect::<Vec<_>>());
        assert!(f.iter().any(|m| m.type_ == s2c::EIGHTEEN), "no 0x18 reply to 0x19");
        Ok(())
    })();

    let _ = dd.kill();
    let _ = dd.wait();
    result.expect("live post-login flow failed");
}
