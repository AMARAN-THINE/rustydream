//! Live e2e test of the NATIVE 516 client flow: compact 22B hello ->
//! 47B native login -> per-file 0x3c cache query (4-byte payload) ->
//! per-file 0x9f announce (single resource) -> ack -> data frame ->
//! deobfuscate under the announced content key -> PNG signature.
//!
//! Uses ~/ss13re/rscworld (world referencing fresh.dmi). Skips if missing.

use std::net::{SocketAddr, TcpStream};
use std::process::Command;
use std::time::{Duration, Instant};

use byond_protocol::handshake::{self, ByondSession};
use byond_protocol::postlogin::{c2s, s2c};
use byond_protocol::rsc::{self, RscAnnounce, RscData};

const PORT: u16 = 52058;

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
fn live_native_login_per_file_rsc() {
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
        .map(|h| std::path::PathBuf::from(h).join("ss13re/rscworld"));
    let world = match world {
        Some(w) if w.join("dmr.dmb").is_file() => w,
        _ => { eprintln!("rscworld missing; skipping"); return; }
    };

    let addr: SocketAddr = ([127, 0, 0, 1], PORT).into();
    let mut dd = Command::new(bin.join("DreamDaemon"))
        .arg("dmr.dmb").arg(PORT.to_string())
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
        // Native compact hello. pad = first expected TX seq; 0 is fine (our
        // SeqTracker starts at pad and the server seeds from it).
        let t = handshake::nonce();
        let mut sess = ByondSession::connect_native(addr, t, 0)?;

        // Native 47B login (guest, empty ckey) — unlocks per-file 0x3c mode.
        let pay = byond_protocol::login::build_native_login(b"", &byond_protocol::identity::Identity::from_seed(0));
        assert_eq!(pay.len(), 47);
        sess.send(c2s::LOGIN, &pay)?;
        let f = drain(&mut sess, 800, 32);
        let key = f.iter()
            .find(|m| m.type_ == s2c::PRE_CODE_WORLD)
            .and_then(|m| m.payload.get(..4).map(|b| u32::from_le_bytes(b.try_into().unwrap())))
            .ok_or("no rsc key in 0x0e")?;
        eprintln!("rsc content key: {key:#x}");

        // Per-file cache query: 4-byte payload (single u32 key). With the
        // native login this gets a per-file announce (the real client's mode);
        // with the legacy login DD would reject with 0200.
        sess.send(c2s::RSC_FETCH, &[0, 0, 0, 0])?;
        let f = drain(&mut sess, 600, 32);
        let ann_payload = f.iter()
            .find(|m| m.type_ == s2c::RSC_ANNOUNCE)
            .map(|m| m.payload.clone())
            .ok_or("no 0x9f announcement")?;
        let ann = RscAnnounce::parse(&ann_payload).ok_or("announcement parse")?;
        eprintln!("announce: {} size={} action={}", ann.filename, ann.file_size, ann.action);
        assert_eq!(ann.filename, "fresh.dmi");
        assert_eq!(ann.action, "##action=load_rsc");
        assert_eq!(ann.key, key, "per-file announce keys the .rsc content key");
        assert_eq!(ann.file_size, 297); // the bare .dmi, not the whole rsc

        // ack -> data frame carrying the single obfuscated resource
        sess.send(c2s::RSC_ACK, &rsc::rsc_ack(ann.key))?;
        let f = drain(&mut sess, 600, 32);
        let data_payload = f.iter()
            .rev()
            .find(|m| m.type_ == s2c::RSC_ANNOUNCE)
            .map(|m| m.payload.clone())
            .ok_or("no 0x9f data frame")?;
        let data = RscData::parse(&data_payload).ok_or("data parse")?;
        assert_eq!(data.payload.len(), 297, "per-file payload == announced size");

        // per-file data: NOT gzip — obfuscated resource bytes under the
        // announced key (LE u32 of the .rsc content key bytes).
        let plain = data.resource_file()?;
        assert_eq!(&plain[..8], b"\x89PNG\r\n\x1a\n", "resource is not a PNG-dmi");
        eprintln!("decoded fresh.dmi: {} bytes, PNG signature OK", plain.len());
        Ok(())
    })();

    let _ = dd.kill();
    let _ = dd.wait();
    result.expect("live native flow failed");
}
