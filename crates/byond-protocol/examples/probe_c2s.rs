//! c2s input probe: after world-init, send one candidate movement encoding
//! and report whether DD stays connected and what frames come back.
//! Usage: probe_c2s PORT VARIANT   (variants: text, text-enc, t02-cmd,
//! t03-dir, t02-dir, t0c-cmd)
use byond_protocol::driver::GameSession;
use std::io::Write;
use std::net::SocketAddr;

fn main() {
    let port: u16 = std::env::args().nth(1).unwrap().parse().unwrap();
    let variant = std::env::args().nth(2).unwrap();
    let mut gs = GameSession::connect(SocketAddr::from(([127, 0, 0, 1], port)), b"").unwrap();
    gs.ready().unwrap();
    // "exact" mirrors the real client's session-2 frame list, which contains
    // NO 0x3c RSC fetch — every other variant fetches resources first.
    let skip_rsc = std::env::args().nth(2)
        .map(|v| {
            (v.starts_with("exact") && v != "exactrsc") || v == "hthenr" || v == "rscempty"
        })
        .unwrap_or(false);
    if !skip_rsc {
    }
    // absorb world init
    let deadline0 = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let mut quiet = 500u64;
    let mut iters = 0;
    while std::time::Instant::now() < deadline0 {
        let evs = gs.drain(quiet);
        iters += 1;
        eprintln!("absorb iter {iters}: {} events", evs.len());
        quiet = 50;
    }
    eprintln!("init absorbed, sending probe");
    // send the probe
    let sent = match variant.as_str() {
        "text" => {
            // legacy plain text command, NUL-terminated
            gs.sess.stream.write_all(b".north\x00").is_ok()
                && { gs.sess.stream.flush().ok(); true }
        }
        "text-enc" => {
            // ciphered text, no frame header/seq
            let enc = byond_protocol::cipher::encrypt(gs.sess.key, b".north\x00");
            gs.sess.stream.write_all(&enc).is_ok()
                && { gs.sess.stream.flush().ok(); true }
        }
        "t02-cmd" => gs.send_raw(0x02, b".north\x00").is_ok(),
        "t0c-cmd" => gs.send_raw(0x0c, b".north\x00").is_ok(),
        "t03-dir" => gs.send_raw(0x03, &[0x01]).is_ok(),
        "t02-dir" => gs.send_raw(0x02, &[0x01]).is_ok(),
        // verbatim 0x02 frame from the real Windows 516 client capture
        // (session 2, after n/Up/e/space were pressed); 10B plaintext body
        "cap02" => gs.send_raw(0x02, &[0x00, 0x00, 0x01, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00, 0x00]).is_ok(),
        // byte-level experiments around the captured shape
        "cap02-n" => gs.send_raw(0x02, &[0x00, 0x00, 0x01, 0x00, 0x6e, 0xff, 0xff, 0x00, 0x00, 0x00]).is_ok(),
        // Faithful post-login mirror: real client sends 0x0b (final, N u32s),
        // pings, and only THEN input frames. The captured no-key frame
        // (B=1) makes the server move the mob north (MOVELOG dir=1, verified
        // live 2026-12-25). This variant waits 3s, mirrors the handshake with
        // 12 u32s, pings twice, then replays the captured frame.
        "cap02b" => {
            fn pause(gs: &mut byond_protocol::driver::GameSession, ms: u64) {
                std::thread::sleep(std::time::Duration::from_millis(ms));
                let _ = gs.drain_raw(30);
            }
            pause(&mut gs, 3000);
            let twelve: Vec<u8> = (1..=12u32).flat_map(|i| i.to_le_bytes()).collect();
            let _ = gs.sess.send(0x0b, &[0, 0, 0, 0]);
            let _ = gs.sess.send(0x0d, &[0x7f, 0x00]);
            let _ = gs.sess.send(0x19, &[]);
            let _ = gs.sess.send(0x0b, &twelve);
            pause(&mut gs, 500);
            let _ = gs.sess.send(0x0d, &[0x7f, 0x00]);
            pause(&mut gs, 300);
            let _ = gs.send_raw(0x02, &[0x00, 0x00, 0x01, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00, 0x00]);
            pause(&mut gs, 800);
            let _ = gs.send_raw(0x02, &[0x00, 0x00, 0x01, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00, 0x00]);
            true
        }
        // Full grammar scan. Frame layout (from libbyond 0x34bfd0 RE, 2026-12-25):
        //   u16 A | u16 B | u8 C (event type 0..10) | u32 D (value) | u8 N | N submsgs
        //   submsg = u8 subop(0..4) + payload; subop0 = {u8 C, u32 D}; subop3 =
        //   {u16 key, u16/u32 code-idx, str/ref} -> keycode table lookup -> DM KeyDown.
        // Oracle: dmdiff world logs KEYDOWNLOG per client KeyDown.
        "keyscan" => {
            fn pause(gs: &mut byond_protocol::driver::GameSession, ms: u64) {
                std::thread::sleep(std::time::Duration::from_millis(ms));
                let _ = gs.drain_raw(30);
            }
            // mirror the real client's pre-input handshake (four-u32 final 0x0b)
            let _ = gs.sess.send(0x0b, &[0, 0, 0, 0]);
            let _ = gs.sess.send(0x0d, &[0x7f, 0x00]);
            let _ = gs.sess.send(0x19, &[]);
            let _ = gs.sess.send(0x0b, &[1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 4, 0, 0, 0]);
            pause(&mut gs, 400);
            let hdr = |c: u8, d: u32| -> Vec<u8> {
                vec![0, 0, 1, 0, c, (d & 0xff) as u8, ((d >> 8) & 0xff) as u8,
                     ((d >> 16) & 0xff) as u8, ((d >> 24) & 0xff) as u8, 0]
            };
            // baseline: verbatim captured no-key frame
            let _ = gs.send_raw(0x02, &[0x00, 0x00, 0x01, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00, 0x00]);
            pause(&mut gs, 200);
            // scan C (event type) with D='n' (0x6e)
            for c in 1..=10u8 {
                let _ = gs.send_raw(0x02, &hdr(c, 0x6e));
                pause(&mut gs, 150);
            }
            // scan D (keycode) with C=1
            for d in [0x0d, 0x1b, 0x20, 0x6e, 0x77, 0x61, 0x73, 0x64, 0x25] {
                let _ = gs.send_raw(0x02, &hdr(1, d));
                pause(&mut gs, 150);
            }
            // scan subops with N=1
            let subs: Vec<Vec<u8>> = vec![
                // subop0: {u8 C, u32 D} — header-shaped key event as submessage
                vec![0, 0, 1, 0, 0, 0xff, 0xff, 0, 0, 1, 0, 1, 0x6e, 0, 0, 0],
                // subop1: {u32}
                vec![0, 0, 1, 0, 0, 0xff, 0xff, 0, 0, 1, 1, 0x6e, 0, 0, 0],
                // subop2: {NUL-string} -> "n"
                vec![0, 0, 1, 0, 0, 0xff, 0xff, 0, 0, 1, 2, b'n', 0],
                // subop3: {u16 key, u16 code-idx, str} — candidate KeyDown submsg
                vec![0, 0, 1, 0, 0, 0xff, 0xff, 0, 0, 1, 3, 0x6e, 0, 0x01, 0, 0, 0, 0],
                // subop4: {NUL-string}
                vec![0, 0, 1, 0, 0, 0xff, 0xff, 0, 0, 1, 4, b'n', 0],
            ];
            for s in &subs {
                let _ = gs.send_raw(0x02, s);
                pause(&mut gs, 200);
            }
            // ping marker so relay log shows the run finished
            let _ = gs.sess.send(0x0d, &[0x7f, 0x00]);
            true
        }
        // Byte-for-byte mirror of real-client session 2 (relayE capture,
        // decoded 2026-12-25): after ready, exactly
        //   0x0b[00000000], 0x0d[7f00], 0x19[], 0x0b[u32 1, u32 2],
        // then 0x02 input frames. No RSC fetch.
        "exact" => {
            fn pause(gs: &mut byond_protocol::driver::GameSession, ms: u64) {
                std::thread::sleep(std::time::Duration::from_millis(ms));
                let _ = gs.drain_raw(30);
            }
            pause(&mut gs, 2000);
            let _ = gs.sess.send(0x0b, &[0, 0, 0, 0]);
            let _ = gs.sess.send(0x0d, &[0x7f, 0x00]);
            let _ = gs.sess.send(0x19, &[]);
            let _ = gs.sess.send(0x0b, &[1, 0, 0, 0, 2, 0, 0, 0]);
            pause(&mut gs, 400);
            let _ = gs.send_raw(0x02, &[0x00, 0x00, 0x01, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00, 0x00]);
            pause(&mut gs, 500);
            let _ = gs.send_raw(0x02, &[0x00, 0x00, 0x04, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00, 0x00]);
            pause(&mut gs, 500);
            let _ = gs.sess.send(0x0d, &[0x7f, 0x00]);
            true
        }
        // boundary probe: no-RSC + final 0x0b = N×u32 of chosen values.
        // args: probe_c2s PORT exactk N [vals...] ; default vals 1..=N
        "exactk" => {
            fn pause(gs: &mut byond_protocol::driver::GameSession, ms: u64) {
                std::thread::sleep(std::time::Duration::from_millis(ms));
                let _ = gs.drain_raw(30);
            }
            let n: u32 = std::env::args().nth(3).and_then(|s| s.parse().ok()).unwrap_or(1);
            let vals: Vec<u32> = std::env::args().skip(4).filter_map(|s| s.parse().ok()).collect();
            let vals = if vals.is_empty() { (1..=n).collect() } else { vals };
            let payload: Vec<u8> = vals.iter().flat_map(|i| i.to_le_bytes()).collect();
            eprintln!("exactk vals={vals:?}");
            pause(&mut gs, 2000);
            let _ = gs.sess.send(0x0b, &[0, 0, 0, 0]);
            let _ = gs.sess.send(0x0d, &[0x7f, 0x00]);
            let _ = gs.sess.send(0x19, &[]);
            let _ = gs.sess.send(0x0b, &payload);
            pause(&mut gs, 400);
            let _ = gs.send_raw(0x02, &[0x00, 0x00, 0x01, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00, 0x00]);
            pause(&mut gs, 500);
            let _ = gs.sess.send(0x0d, &[0x7f, 0x00]);
            true
        }
        // isolation: exact minus RSC-skip? no — exact WITH 12-u32 final 0x0b
        "exact12" => {
            fn pause(gs: &mut byond_protocol::driver::GameSession, ms: u64) {
                std::thread::sleep(std::time::Duration::from_millis(ms));
                let _ = gs.drain_raw(30);
            }
            pause(&mut gs, 2000);
            let _ = gs.sess.send(0x0b, &[0, 0, 0, 0]);
            let _ = gs.sess.send(0x0d, &[0x7f, 0x00]);
            let _ = gs.sess.send(0x19, &[]);
            let twelve: Vec<u8> = (1..=12u32).flat_map(|i| i.to_le_bytes()).collect();
            let _ = gs.sess.send(0x0b, &twelve);
            pause(&mut gs, 400);
            let _ = gs.send_raw(0x02, &[0x00, 0x00, 0x01, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00, 0x00]);
            pause(&mut gs, 500);
            let _ = gs.sess.send(0x0d, &[0x7f, 0x00]);
            true
        }
        // isolation: WITH rsc fetch, but [1,2] final 0x0b
        "exactrsc" => {
            fn pause(gs: &mut byond_protocol::driver::GameSession, ms: u64) {
                std::thread::sleep(std::time::Duration::from_millis(ms));
                let _ = gs.drain_raw(30);
            }
            pause(&mut gs, 2000);
            let _ = gs.sess.send(0x0b, &[0, 0, 0, 0]);
            let _ = gs.sess.send(0x0d, &[0x7f, 0x00]);
            let _ = gs.sess.send(0x19, &[]);
            let _ = gs.sess.send(0x0b, &[1, 0, 0, 0, 2, 0, 0, 0]);
            pause(&mut gs, 400);
            let _ = gs.send_raw(0x02, &[0x00, 0x00, 0x01, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00, 0x00]);
            pause(&mut gs, 500);
            let _ = gs.sess.send(0x0d, &[0x7f, 0x00]);
            true
        }
        // UI order test: handshake FIRST, then RSC fetch, then movement.
        // (The GTK live viewer uses this order; exactrsc — fetch then
        // handshake — failed to enable movement.)
        "hthenr" => {
            fn pause(gs: &mut byond_protocol::driver::GameSession, ms: u64) {
                std::thread::sleep(std::time::Duration::from_millis(ms));
                let _ = gs.drain_raw(30);
            }
            pause(&mut gs, 500);
            let _ = gs.sess.send(0x0b, &[0, 0, 0, 0]);
            let _ = gs.sess.send(0x0d, &[0x7f, 0x00]);
            let _ = gs.sess.send(0x19, &[]);
            let _ = gs.sess.send(0x0b, &[1, 0, 0, 0, 2, 0, 0, 0]);
            pause(&mut gs, 300);
            pause(&mut gs, 300);
            let _ = gs.send_raw(0x02, &[0x00, 0x00, 0x01, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00, 0x00]);
            pause(&mut gs, 500);
            let _ = gs.send_raw(0x02, &[0x00, 0x00, 0x04, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00, 0x00]);
            pause(&mut gs, 500);
            let _ = gs.sess.send(0x0d, &[0x7f, 0x00]);
            true
        }
        // Official-flow hypothesis: RSC negotiation BEFORE ready, then
        // ready, absorb, handshake, movement. main already did connect;
        // here we do NOT call ready() (main calls it before dispatch —
        // actually main calls gs.ready() up top, so this variant re-tests
        // ordering by fetching rsc first thing after ready+absorb, then
        // redoing the handshake late). If DD keys input-enablement off
        // "handshake processed at end of init", a SECOND handshake after
        // rsc might re-enable it.
        "rscagain" => {
            fn pause(gs: &mut byond_protocol::driver::GameSession, ms: u64) {
                std::thread::sleep(std::time::Duration::from_millis(ms));
                let _ = gs.drain_raw(30);
            }
            // main did: connect, ready, fetch_rsc_files(600), absorb(2s)
            // send handshake AGAIN (second time), then movement
            let _ = gs.sess.send(0x0b, &[0, 0, 0, 0]);
            let _ = gs.sess.send(0x0d, &[0x7f, 0x00]);
            let _ = gs.sess.send(0x19, &[]);
            let _ = gs.sess.send(0x0b, &[1, 0, 0, 0, 2, 0, 0, 0]);
            pause(&mut gs, 400);
            let _ = gs.send_raw(0x02, &[0x00, 0x00, 0x01, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00, 0x00]);
            pause(&mut gs, 500);
            let _ = gs.sess.send(0x0d, &[0x7f, 0x00]);
            true
        }
        // Official resource flow: 0x3c with EMPTY payload (not the
        // per-file bitmap), drain whatever comes, then handshake + move.
        "rscempty" => {
            fn pause(gs: &mut byond_protocol::driver::GameSession, ms: u64) {
                std::thread::sleep(std::time::Duration::from_millis(ms));
                let _ = gs.drain_raw(30);
            }
            let _ = gs.sess.send(0x3c, &[]);
            pause(&mut gs, 800);
            let frames = gs.drain_raw(100);
            eprintln!("rscempty: {} frames after empty 0x3c:", frames.len());
            for f in &frames {
                eprintln!("  type={:02x} len={} payload={}", f.type_, f.payload.len(),
                    f.payload.iter().map(|b| format!("{b:02x}")).collect::<String>());
            }
            let _ = gs.sess.send(0x0b, &[0, 0, 0, 0]);
            let _ = gs.sess.send(0x0d, &[0x7f, 0x00]);
            let _ = gs.sess.send(0x19, &[]);
            let _ = gs.sess.send(0x0b, &[1, 0, 0, 0, 2, 0, 0, 0]);
            pause(&mut gs, 400);
            let _ = gs.send_raw(0x02, &[0x00, 0x00, 0x01, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00, 0x00]);
            pause(&mut gs, 500);
            let _ = gs.sess.send(0x0d, &[0x7f, 0x00]);
            true
        }
        _ => { eprintln!("unknown variant"); std::process::exit(2); }
    };
    eprintln!("sent variant {variant} (ok={sent})");
    let _ = gs.drain(100);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let mut quiet = 300u64;
    let mut nframes = 0usize;
    let mut types: Vec<(u16, usize)> = Vec::new();
    let mut closed = false;
    while std::time::Instant::now() < deadline {
        match gs.drain_raw(quiet) {
            f if f.is_empty() => {}
            frames => {
                for f in frames {
                    nframes += 1;
                    types.push((f.type_, f.payload.len()));
                }
            }
        }
        quiet = 100;
    }
    println!("variant={variant} frames_after={nframes} types={types:?}");
}
