//! Live end-to-end test of the RSC resource download pipeline:
//! login -> C 0x3c (00000000) -> S 0x9f announcement -> C 0x9f ack ->
//! S 0x9f data -> deobfuscate -> parse .rsc container -> PNG payload.
//! Uses ~/ss13re/rscworld (world referencing fresh.dmi). Skips if missing.

use std::net::{SocketAddr, TcpStream};
use std::process::Command;
use std::time::{Duration, Instant};

use byond_protocol::handshake::{self, ByondSession};
use byond_protocol::postlogin::{c2s, s2c};
use byond_protocol::rsc::{self, RscAnnounce, RscData, RscFile};

const PORT: u16 = 51998;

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
fn live_rsc_download_and_decode() {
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
        let t = handshake::nonce();
        let mut sess = ByondSession::connect_pad(addr, t, 0)?;

        let pay = byond_protocol::login::build_login(b"tester").ok_or("no region solution")?;
        sess.send(c2s::LOGIN, &pay)?;
        let f = drain(&mut sess, 800, 32);
        // burst1 carries the pre-code world frame announcing the rsc key
        let key = f.iter()
            .find(|m| m.type_ == s2c::PRE_CODE_WORLD)
            .and_then(|m| m.payload.get(..4).map(|b| u32::from_le_bytes(b.try_into().unwrap())))
            .ok_or("no rsc key in 0x0e")?;
        eprintln!("rsc content key: {key:#x}");

        // bundle-mode cache query: payload >= 5 bytes (see rsc module docs).
        // (The native 516 client's 4-byte per-file query gets a 0200 reject
        // from our protocol generation.)
        sess.send(c2s::RSC_FETCH, &[0, 0, 0, 0, 0])?;
        let f = drain(&mut sess, 600, 32);
        let ann_payload = f.iter()
            .find(|m| m.type_ == s2c::RSC_ANNOUNCE)
            .map(|m| m.payload.clone())
            .ok_or("no 0x9f announcement")?;
        let ann = RscAnnounce::parse(&ann_payload).ok_or("announcement parse")?;
        eprintln!("announce: {} size={} action={}", ann.filename, ann.file_size, ann.action);
        assert_eq!(ann.filename, "resources");
        assert_eq!(ann.action, "##action=load_rsc");
        assert_eq!(ann.file_size as usize, 329); // whole dmr.rsc

        // ack -> data frame (gzip bundle)
        sess.send(c2s::RSC_ACK, &rsc::rsc_ack(ann.key))?;
        let f = drain(&mut sess, 600, 32);
        let data_payload = f.iter()
            .rev()
            .find(|m| m.type_ == s2c::RSC_ANNOUNCE)
            .map(|m| m.payload.clone())
            .ok_or("no 0x9f data frame")?;
        let data = RscData::parse(&data_payload).ok_or("data parse")?;

        // gunzip -> .rsc container -> entry
        let plain = data.resource_file()?;
        let file = RscFile::parse(&plain).ok_or("rsc container parse")?;
        // Bundle-mode container: flags 0x83, entries obfuscated under the
        // on-disk .rsc content key (announced via 0x0e), while the container
        // key field itself carries an unidentified checksum.
        assert_eq!(file.flags, 0x83);
        let entry = file.entries.first().ok_or("no rsc entry")?;
        assert_eq!(entry.name, "fresh.dmi");
        assert_eq!(entry.data.len(), 297);
        let entry_plain = rsc::rsc_deobfuscate(entry.data, key);
        assert_eq!(&entry_plain[..8], b"\x89PNG\r\n\x1a\n", "entry is not a PNG-dmi");
        eprintln!("decoded fresh.dmi: {} bytes, PNG signature OK (container key {:#010x})", entry_plain.len(), file.content_key);
        Ok(())
    })();

    let _ = dd.kill();
    let _ = dd.wait();
    result.expect("live rsc flow failed");
}
