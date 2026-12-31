//! Live check of the 0x6d sound frames against a real DreamDaemon running
//! re/soundworld (port 52199). The driver decodes them into [`Event::Sound`];
//! the raw payloads were captured byte-exact from DD 516.1694 on 2026-12-31
//! with examples/sounddiff.rs and are asserted in src/sound.rs's unit tests:
//!
//!   default play     01 00 00 00 00 00 00 ff 00   (file 1, vol 100)
//!   volume 50        01 00 00 00 00 00 00 7f 00
//!   volume 25        01 00 00 00 00 00 00 40 00
//!   stop sound(null) ff ff 00 00 00 00 00 ff 00
//!
//! This test proves the frames really arrive over a real socket and decode to
//! the right [`Sound`] fields.
//!
//! Skips if BYOND assets or re/soundworld are missing.
#![allow(dead_code)]

use std::net::{SocketAddr, TcpStream};
use std::process::Command;
use std::time::{Duration, Instant};

use byond_protocol::driver::{Event, GameSession};
use byond_protocol::sound::{Sound, SoundEvent};

const PORT: u16 = 52199;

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

/// Collect the [`Sound`] of every s2c 0x6d play frame seen while draining.
fn sound_frames(gs: &mut GameSession) -> Vec<Sound> {
    let mut out = Vec::new();
    for ev in gs.drain(500) {
        if let Event::Sound(SoundEvent::Play(s)) = ev {
            out.push(*s);
        }
    }
    out
}

#[test]
fn live_sound_frames() {
    let home = match std::env::var_os("HOME") {
        Some(h) => std::path::PathBuf::from(h),
        None => { eprintln!("no HOME; skipping"); return; }
    };
    let bin = home.join("ss13re/byond-linux/byond/bin");
    let world = home.join("ss13re/re/soundworld");
    if !bin.join("DreamDaemon").is_file() || !world.join("diff.dmb").is_file() {
        eprintln!("BYOND assets or re/soundworld missing; skipping");
        return;
    }

    let addr: SocketAddr = ([127, 0, 0, 1], PORT).into();
    let mut dd = Command::new(bin.join("DreamDaemon"))
        .arg("diff.dmb").arg(PORT.to_string())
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
        let mut gs = GameSession::connect(addr, b"")?;
        gs.fetch_rsc_bundle(700).ok();
        gs.ready()?;

        // Login plays sound('beep.wav') -> one default play frame: file 1, volume byte ff.
        let mut frames = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        while frames.is_empty() && Instant::now() < deadline {
            frames = sound_frames(&mut gs);
        }
        assert_eq!(frames.len(), 1, "login sound: expected 1 frame, got {}", frames.len());
        let s = &frames[0];
        assert_eq!(s.files, [1], "login frame files: {:?}", s.files);
        // The parser consumed the whole 9-byte payload (else no event) and volume is byte/255.
        assert_eq!((s.volume * 255.0).round() as u32, 255, "login frame volume byte: {}", s.volume);
        assert_eq!((s.repeat, s.channel, s.wait, s.place), (0, 0, false, None), "login frame rest: {s:?}");
        eprintln!("login sound: file {:?} volume {}", s.files, s.volume);

        let _ = gs.post_ready_handshake(300);
        assert!(gs.my_verbs().iter().any(|(_, v)| v.name == "BEEPVOL"), "BEEPVOL verb missing");

        // volume 50 -> only the volume byte changes (ff -> 7f = 127/255).
        gs.run_command("BEEPVOL 50")?;
        let frames = sound_frames(&mut gs);
        assert_eq!(frames.len(), 1, "BEEPVOL 50: got {} frames", frames.len());
        assert_eq!(frames[0].files, [1], "vol50 files: {:?}", frames[0].files);
        assert_eq!((frames[0].volume * 255.0).round() as u32, 127, "vol50 volume byte: {}", frames[0].volume);

        // stop: sound(null) -> no files.
        gs.run_command("BEEPSTOP")?;
        let frames = sound_frames(&mut gs);
        assert_eq!(frames.len(), 1, "BEEPSTOP: got {} frames", frames.len());
        assert!(frames[0].files.is_empty(), "stop frame should carry no file: {:?}", frames[0].files);

        Ok(())
    })();

    let _ = dd.kill();
    let _ = dd.wait();
    if let Err(e) = result {
        panic!("live_sound failed: {e}");
    }
}
