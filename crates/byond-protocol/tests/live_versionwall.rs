//! Live version-wall test: declare an old BYOND version to a real DreamDaemon
//! and check the rejection is the version wall — session-end reason 5 with a
//! requiredVersion (PROTOCOL.md "Handshake" gate note and "Session end: s2c
//! 0x00"; captured 2026-12-31 against DD 516.1694 with `--example verwall`).
//!
//! Proves against the real DD (this test's world, testworld/test.dmb):
//! - control: a hello declaring 516 gets the normal type-1 handshake response;
//! - a hello declaring 489 gets a type-0 rejection;
//! - the rejection decrypts, checksum-verified, under the key0 of the DECLARED
//!   version (not 516), and the plaintext is exactly testworld's captured
//!   `05 00 ea 01 00 00` = reason 5, requiredVersion 490;
//! - `handshake::version_wall` parses it to Some((5, 490)).
//!
//! The requiredVersion is the WORLD's minimum BYOND version, not a constant of
//! the DD binary: testworld (test.dmb) requires 490 — exactly the example in
//! fugue's dec_s2c_0000_session_end.cpp, so that example is a real capture, not
//! synthetic — while re/walkworld (diff.dmb) requires 514 (`05 00 02 02 00 00`).
//! In both worlds the lowest version that joins equals the requiredVersion. The
//! client's parse/name is version-agnostic (it reads the version from the
//! payload), so it is correct for any world.
//!
//! The raw wire is built here by hand (like examples/verwall.rs) because
//! `ByondSession::connect_with_hello` computes key0 from the 516/276 constants:
//! that is right for the production case (our 516 client rejected by a server
//! that wants more) but it cannot simulate an old-version hello. The production
//! detection path is covered by the unit tests on these same captured bytes.
//!
//! Skips (silently passes) if BYOND assets/world are missing.

use byond_protocol::{cipher, handshake};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::process::Command;
use std::time::{Duration, Instant};

const PORT: u16 = 52118;

/// testworld's captured version-wall plaintext (2026-12-31, DD 516.1694):
/// reason 5, requiredVersion 490 (0x1ea). walkworld's is `05 00 02 02 00 00`
/// (reason 5, required 514) — the version is the world's minimum, not a constant.
const CAPTURED_PLAIN: &[u8] = &[0x05, 0x00, 0xea, 0x01, 0x00, 0x00];
const CAPTURED_VERSION: u32 = 490;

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

/// The production native hello with ONE thing changed: the declared version.
/// Sends it as a type-1 frame and returns `(response type, nonce, wire body)`.
fn raw_hello(port: u16, ver: u32) -> std::io::Result<(u16, u32, Vec<u8>)> {
    let t = handshake::nonce();
    let mut hello = handshake::hello_native(t, 0).to_vec();
    hello[0..4].copy_from_slice(&ver.to_le_bytes());
    let mut out = Vec::with_capacity(4 + hello.len());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&(hello.len() as u16).to_be_bytes());
    out.extend_from_slice(&hello);

    let mut stream = TcpStream::connect(("127.0.0.1", port))?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    stream.write_all(&out)?;
    stream.flush()?;

    let mut hdr = [0u8; 4];
    stream.read_exact(&mut hdr)?;
    let r_type = u16::from_be_bytes([hdr[0], hdr[1]]);
    let len = u16::from_be_bytes([hdr[2], hdr[3]]) as usize;
    let mut wire = vec![0u8; len];
    stream.read_exact(&mut wire)?;
    Ok((r_type, t, wire))
}

#[test]
fn version_wall_against_a_real_dd() {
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

    let result = (|| -> Result<(), String> {
        // Control: the version we ship is accepted — a type-1 handshake response.
        let (r_type, _, _) = raw_hello(PORT, handshake::VERSION).map_err(|e| e.to_string())?;
        if r_type != 1 {
            return Err(format!("control hello (ver {}) got type {r_type}, not the type-1 response", handshake::VERSION));
        }

        // One thing changed: the declared version, below this world's minimum.
        let below = CAPTURED_VERSION - 1; // 489 for testworld
        let (r_type, t, wire) = raw_hello(PORT, below).map_err(|e| e.to_string())?;
        if r_type != 0 {
            return Err(format!("hello ver {below} got type {r_type}, not the type-0 rejection"));
        }
        // The rejection is ciphered under the key0 of the DECLARED version.
        let k0 = cipher::CipherKey(t.wrapping_add((handshake::SUBVERSION << 16).wrapping_add(below)));
        let plain = cipher::decrypt(k0, &wire).ok_or("rejection does not decrypt under the declared version's key0")?;
        if plain != CAPTURED_PLAIN {
            return Err(format!("plaintext {:02x?} is not testworld's captured {CAPTURED_PLAIN:02x?}", plain));
        }
        if handshake::version_wall(&plain) != Some((5, CAPTURED_VERSION)) {
            return Err(format!("version_wall parsed {:02x?} as {:?}", plain, handshake::version_wall(&plain)));
        }
        eprintln!("live version wall: ver {below} rejected (type 0, {} wire bytes), key0({below}) decrypts to testworld's captured {CAPTURED_PLAIN:02x?}, version_wall = (5, {CAPTURED_VERSION}); control ver {} joined", wire.len(), handshake::VERSION);
        Ok(())
    })();

    let _ = dd.kill();
    let _ = dd.wait();
    if let Err(e) = result {
        panic!("live_versionwall failed: {e}");
    }
}
