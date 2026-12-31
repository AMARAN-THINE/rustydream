//! Live test: a refused account login is answered with s2c 0x00 `06 00`
//! (reason 6), and then the server closes the connection. Captured 2026-12-31
//! with `byond-protocol --example account` against DreamDaemon 516.1694; this
//! test re-captures those bytes from a real DD on every run, so the sentence
//! ss13-client's link.rs shows for `[06 00]` stays tied to a real frame.
//!
//! No real account and no hub are involved: the voucher's hub address is a port
//! where nobody listens (the same pattern as examples/account.rs), so nothing
//! contacts BYOND's hub. Skips (silently passes) if the BYOND Linux server
//! assets aren't present.

use std::net::{SocketAddr, TcpStream};
use std::process::Command;
use std::time::{Duration, Instant};

use byond_protocol::{account::Key, handshake, hub::Voucher, identity::Identity};

const PORT: u16 = 51999;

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
fn live_refused_account_gets_reason_6() {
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
        // A made-up account, built exactly as examples/account.rs builds it: the
        // key file holds a made-up name and a proof that proves nothing, and the
        // hub address is a port where nobody listens — so the server cannot
        // verify the key and must refuse it.
        let file = std::env::temp_dir().join("live-refusal-account");
        let name = "Live Refusal Person";
        let proof: String = name
            .bytes()
            .chain([0])
            .chain((0..12).map(|i| ((i as u32) * 23 + 5) as u8))
            .map(|b| format!("{b:02x}"))
            .collect();
        byond_protocol::account::private(&file, &format!("name={name}\nproof={proof}\ninstall=262781\ninner=1badb002\n"))
            .map_err(|e| format!("write key file: {e}"))?;
        let who = Identity::from_seed(7);
        let mut sess = handshake::ByondSession::connect_native(addr, handshake::nonce(), 0)?;
        let login = sess.login_account(
            Voucher { key: Key::load(&file).map_err(|e| format!("load key: {e}"))?, hub: "127.0.0.1:9".into() },
            &who,
        );
        // Whether the login call itself reported the refusal or not, the server's
        // answer is on the wire: s2c 0x00 `06 00`, then the connection closes.
        let mut seen = None;
        for _ in 0..8 {
            match sess.recv_frame()? {
                Some(m) if m.type_ == 0 && m.payload == vec![6, 0] => {
                    seen = Some(m);
                    break;
                }
                Some(_) => continue,
                None => break,
            }
        }
        // Return the miss as an Err, never panic in here: a panic would skip
        // the `dd.kill()` below and leave a DreamDaemon on the port (this
        // happened once with an early version of this test, 2026-12-31).
        let m = seen.ok_or("expected s2c 0x00 [06 00] after a refused account login")?;
        eprintln!(
            "refusal frame: {:#06x} {:02x?} (login_account said: {})",
            m.type_,
            m.payload,
            match &login {
                Ok(()) => "ok — the refusal is only on the wire".to_string(),
                Err(e) => format!("err: {e}"),
            }
        );
        Ok(())
    })();

    let _ = dd.kill();
    let _ = dd.wait();
    result.expect("live refusal capture failed");
}
