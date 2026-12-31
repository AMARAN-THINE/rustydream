//! verwall PORT [VER SUB BUILD]: connect to DreamDaemon claiming the given BYOND
//! version fields instead of 516/276/1694, and print every frame until the
//! session closes. The point: capture the version wall — s2c 0x00 with the
//! reason fugue's dec_s2c_0000_session_end.cpp annotates as 4/5 "Version %u is
//! required" — as real bytes, one variable at a time (only the hello's version
//! fields change; everything else is the normal native flow).
//!
//! Usage: cargo run -p byond-protocol --example verwall -- PORT [VER SUB BUILD]
use byond_protocol::{cipher, handshake, identity, login, postlogin};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" ")
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let port: u16 = a.get(1).expect("usage: verwall PORT [VER SUB BUILD]").parse().unwrap();
    let ver: u32 = a.get(2).map(|s| s.parse().unwrap()).unwrap_or(489);
    let sub: u32 = a.get(3).map(|s| s.parse().unwrap()).unwrap_or(276);
    let build: u32 = a.get(4).map(|s| s.parse().unwrap()).unwrap_or(1694);
    println!("== claiming ver={ver} sub={sub} build={build} to 127.0.0.1:{port}");

    // The native 22-byte hello, same shape as handshake::hello_native but with
    // the version fields we were given (handshake.rs: [ver][sub][T][pad][build]).
    let t = handshake::nonce();
    let mut hello = [0u8; handshake::HELLO_NATIVE_LEN];
    hello[0..4].copy_from_slice(&ver.to_le_bytes());
    hello[4..8].copy_from_slice(&sub.to_le_bytes());
    hello[8..12].copy_from_slice(&t.to_le_bytes());
    hello[12..14].copy_from_slice(&0u16.to_le_bytes()); // pad = first expected TX seq
    hello[14..18].copy_from_slice(&build.to_le_bytes());

    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    stream.set_write_timeout(Some(Duration::from_secs(5))).unwrap();

    // Type-1 hello: plain pre-seq frame, exactly as ByondSession::connect_with_hello.
    let mut out = Vec::with_capacity(4 + hello.len());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&(hello.len() as u16).to_be_bytes());
    out.extend_from_slice(&hello);
    stream.write_all(&out).expect("send hello");
    stream.flush().unwrap();

    // The response: plain pre-seq frame, payload ciphered with key0.
    let mut hdr = [0u8; 4];
    if let Err(e) = stream.read_exact(&mut hdr) {
        println!("no handshake response ({e}) — the server closed or never answered");
        return;
    }
    let r_type = u16::from_be_bytes([hdr[0], hdr[1]]);
    let len = u16::from_be_bytes([hdr[2], hdr[3]]) as usize;
    println!("response: type {r_type} len {len}");
    if len == 0 || len > 65536 {
        println!("absurd length; stopping here");
        return;
    }
    let mut wire = vec![0u8; len];
    stream.read_exact(&mut wire).unwrap();
    // key0 from the version fields WE sent (the server reads them from the hello).
    let k0 = cipher::CipherKey(t.wrapping_add((sub << 16).wrapping_add(ver)));
    // A non-type-1 reply is a rejection. Dump the raw wire, then try key0:
    // PROTOCOL.md says handshake rejections can be plaintext or key0-ciphered.
    if r_type != 1 {
        println!("REJECTION type {r_type}: raw wire = {}", hex(&wire));
        match cipher::decrypt(k0, &wire) {
            Some(p) => println!("  as key0-plain = {}", hex(&p)),
            None => println!("  not decryptable under key0 (likely plaintext)"),
        }
        // Keep reading: the server may close, or may keep talking.
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            let mut b = [0u8; 4096];
            match stream.read(&mut b) {
                Ok(0) => { println!("  server closed"); break; }
                Ok(n) => { println!("  extra bytes: {}", hex(&b[..n])); }
                Err(_) => break,
            }
        }
        return;
    }
    let Some(plain) = cipher::decrypt(k0, &wire) else {
        println!("decrypt failed — wrong key0 guess");
        return;
    };
    println!("response plain: {}", hex(&plain));
    if plain.len() < 12 {
        println!("too short to parse");
        return;
    }
    let sv = u32::from_le_bytes(plain[0..4].try_into().unwrap());
    let min = u32::from_le_bytes(plain[4..8].try_into().unwrap());
    println!("server version field: {sv}; server min version field: {min}");

    // Spin loop A, then X, exactly as handshake::parse_response (lenient: no
    // version check — we are here to see what an old version gets).
    let mut off = 11usize;
    loop {
        if off + 4 > plain.len() {
            println!("truncated in spin A");
            return;
        }
        let v = u32::from_le_bytes(plain[off..off + 4].try_into().unwrap());
        off += 4;
        if (v.wrapping_add(0x71bd_632f) & 0x0400_8000) == 0 {
            break;
        }
    }
    if off + 4 > plain.len() {
        println!("truncated before X");
        return;
    }
    let x = u32::from_le_bytes(plain[off..off + 4].try_into().unwrap());
    let key = cipher::CipherKey(k0.0.wrapping_add(x));
    println!("final key derived; X = {x:#x}");

    // A session, ready for frames — on the raw wire, not a library
    // ByondSession: this tool exists to see bytes, and the session's fields
    // are private (it grew `early`/`proof` for account logins, so a struct
    // literal no longer builds). The frames below are exactly what
    // ByondSession::send/pump/recv_frame put on the wire: TX
    // `[u16 seq][hdr][enc]` via handshake::frame; server replies `[hdr][enc]`
    // with no seq, via handshake::take_frame.
    let mut seq = handshake::SeqTracker::with_pad(0);
    let mut rx: Vec<u8> = Vec::new();
    let mut closed = false;
    // ByondSession::send advances the tracker only after the write succeeded,
    // and linearly only when the SERVER's version is <= 0x19c (516 → rotate).
    let linear = sv <= 0x19c;

    // The normal native login, then READY, then watch.
    let who = identity::Identity::from_seed(0);
    match send_raw(&mut stream, key, &mut seq, linear, postlogin::c2s::LOGIN, &login::build_native_login(b"", &who)) {
        Ok(()) => println!("> login sent"),
        Err(e) => println!("> login send failed: {e:?}"),
    }
    let _ = send_raw(&mut stream, key, &mut seq, linear, postlogin::c2s::READY, &postlogin::ready());
    println!("> ready sent");

    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline && !closed {
        // pump: take only what is already buffered, like ByondSession::pump —
        // a blocking read here would wait out the 5 s read timeout.
        stream.set_nonblocking(true).unwrap();
        let mut buf = [0u8; 65536];
        loop {
            match stream.read(&mut buf) {
                Ok(0) => {
                    // The server closed; what came before the end is in `rx`.
                    closed = true;
                    break;
                }
                Ok(n) => rx.extend_from_slice(&buf[..n]),
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut => break,
                // EINTR: a signal, not a dead peer — retry the read.
                Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    println!("read error: {e}");
                    closed = true;
                    break;
                }
            }
        }
        stream.set_nonblocking(false).unwrap();
        // Decode whole frames from rx, like ByondSession::recv_frame.
        loop {
            match handshake::take_frame(key, &rx) {
                Ok(Some((m, rest))) => {
                    println!("raw {:04x} [{}] {}", m.type_, m.payload.len(), hex(&m.payload));
                    rx = rest.to_vec();
                }
                Ok(None) => break,
                Err(_) => {
                    println!("checksum mismatch — the key is wrong or the stream desynced");
                    closed = true;
                    break;
                }
            }
        }
        if !closed {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    println!("closed = {closed}");
}

/// One TX frame on the wire, and the tracker advanced only once the server took
/// it — exactly what ByondSession::send does (minus the account-proof holdback,
/// which a guest login never has).
fn send_raw(
    stream: &mut TcpStream,
    key: cipher::CipherKey,
    seq: &mut handshake::SeqTracker,
    linear: bool,
    type_: u16,
    payload: &[u8],
) -> std::io::Result<()> {
    let f = handshake::frame(key, seq.next(), type_, payload);
    stream.write_all(&f).and_then(|()| stream.flush())?;
    seq.advance(linear);
    Ok(())
}
