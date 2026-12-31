//! Live e2e of the high-level GameSession driver against ~/ss13re/testworld
//! (native hello + native login + rsc bundle + ready + parsed Events).
//! Skips if BYOND assets/world are missing.

use std::net::{SocketAddr, TcpStream};
use std::process::Command;
use std::time::{Duration, Instant};

use byond_protocol::driver::{Event, GameSession};

const PORT: u16 = 52059;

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
fn live_driver_flow() {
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
        let mut gs = GameSession::connect(addr, b"driver")?;
        eprintln!("rsc key from 0x0e: {:?}", gs.rsc_key.map(|k| format!("{k:#x}")));

        gs.ready()?;
        let events = gs.drain(1000);
        let mut datum_names = Vec::new();
        let mut saw_world = false;
        let mut saw_output = false;
        let mut saw_atoms = false;
        let mut saw_fps = false;
        for ev in &events {
            match ev {
                Event::WorldInfo(w) => {
                    saw_world = true;
                    assert_eq!(w.name, "test");
                }
                Event::Output(s) => { saw_output = true; eprint!("output: {s}"); }
                Event::Datum(d) => datum_names.push(d.name.clone()),
                Event::View(v) => {
                    saw_atoms = true;
                    eprintln!("view: eye {:?}, {} objs, {} mobs", v.eye, v.objs.len(), v.mobs.len());
                }
                Event::Fps(f) => { saw_fps = true; assert_eq!(*f, 100); }
                _ => {}
            }
        }
        assert!(saw_world, "no world info event");
        assert!(saw_output, "no output event");
        assert!(saw_fps, "no fps event");
        assert!(saw_atoms, "no view event");
        assert!(gs.view_errors.is_empty(), "{:?}", gs.view_errors);
        assert!(datum_names.contains(&"turf".to_string()), "no turf datum: {datum_names:?}");
        assert!(datum_names.contains(&"mob".to_string()), "no mob datum: {datum_names:?}");
        eprintln!("world={} output={} fps={} atoms={} datums={}",
                  saw_world, saw_output, saw_fps, saw_atoms, datum_names.len());
        // world cached on the session
        assert!(gs.world.as_ref().map(|w| w.name == "test").unwrap_or(false));
        Ok(())
    })();

    let _ = dd.kill();
    let _ = dd.wait();
    result.expect("live driver flow failed");
}
