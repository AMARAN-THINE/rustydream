//! Live check of sound: a small world plays, changes and stops sounds; the real client mixes them
//! into a file, whose levels are compared. Nothing is heard. Skips without BYOND under
//! ~/ss13re/byond-linux.

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const PORT: u16 = 53041;
const DM: &str = r#"
mob/Login()
    var/mob/M = src
    spawn(15)
        // a.wav is one level for a second, so what comes out shows volume and pan
        M << sound('a.wav', repeat = 1, channel = 900)
        sleep(10)
        for(var/sound/S in M.client.SoundQuery())
            world.log << "R query [S.file] [S.channel] [S.repeat] [S.len] [S.offset > 0.5 && S.offset < 1] [S.status]"
        // repeat = 0 would let the loop end, as Goonstation does with its sirens
        var/sound/U = sound(null, repeat = 1, channel = 900, volume = 50)
        U.status = SOUND_UPDATE
        U.pan = -100
        M << U
        sleep(10)
        U.status |= SOUND_PAUSED
        M << U
        sleep(10)
        for(var/sound/S in M.client.SoundQuery())
            world.log << "R paused [S.status == SOUND_PAUSED]"
        U.status = SOUND_UPDATE
        U.pan = 100
        M << U
        sleep(10)
        M << sound(null, channel = 900)
        sleep(5)
        world.log << "R left [length(M.client.SoundQuery())]"
        // 3D, played once
        var/sound/P = sound('a.wav')
        P.x = 3
        P.falloff = 9999
        M << P
        sleep(20)
        // Louder than full is full; Goonstation asks for that in space (LISTENER_ATTEN)
        M << sound('a.wav', volume = 200)
        sleep(20)
        // Nothing comes straight, only what the room gives back; -10000 is off for good
        P = sound('a.wav')
        P.environment = 10
        P.echo = list(-10000, 0, 0)
        M << P
        sleep(30)
        world.log << "R end"
"#;

struct Kill(Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A second at half of full level.
fn wav() -> Vec<u8> {
    let mut b = b"RIFF".to_vec();
    b.extend((36u32 + 44100).to_le_bytes());
    b.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    b.extend(22050u32.to_le_bytes());
    b.extend(44100u32.to_le_bytes());
    b.extend(b"\x02\0\x10\0data");
    b.extend(44100u32.to_le_bytes());
    (0..22050).for_each(|_| b.extend(16384i16.to_le_bytes()));
    b
}

#[test]
fn sounds_of_a_server_are_mixed_as_told() {
    let bin = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join("ss13re/byond-linux/byond/bin");
    if !bin.join("DreamDaemon").exists() {
        eprintln!("skipped: no BYOND");
        return;
    }
    let dir = std::env::temp_dir().join(format!("live_sound_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("t.dme"), DM).unwrap();
    std::fs::write(dir.join("a.wav"), wav()).unwrap();
    let made = Command::new(bin.join("DreamMaker")).arg("t.dme").current_dir(&dir).env("LD_LIBRARY_PATH", &bin).output().unwrap();
    assert!(dir.join("t.dmb").exists(), "{}", String::from_utf8_lossy(&made.stdout));
    let log = dir.join("log");
    let _server = Kill(
        Command::new(bin.join("DreamDaemon")).args(["t.dmb", "-port", &PORT.to_string(), "-trusted"]).current_dir(&dir)
            .env("LD_LIBRARY_PATH", &bin).stdout(std::fs::File::create(&log).unwrap()).stderr(std::fs::File::create(dir.join("err")).unwrap()).spawn().unwrap(),
    );
    std::thread::sleep(Duration::from_secs(2));
    let pcm = dir.join("out.f32");
    let client = Kill(
        Command::new(env!("CARGO_BIN_EXE_ss13-client")).args(["--sound", &PORT.to_string(), "40"])
            .env("SS13_SOUND", format!("file:{}", pcm.display())).stdout(Stdio::null()).spawn().unwrap(),
    );
    let said = || ["log", "err"].map(|f| std::fs::read_to_string(dir.join(f)).unwrap_or_default()).concat();
    let end = Instant::now() + Duration::from_secs(35);
    while !said().contains("R end") && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100));
    }
    drop(client);
    let said = said();
    let r: Vec<&str> = said.lines().filter(|l| l.starts_with("R ")).collect();
    assert_eq!(r, ["R query a.wav 900 1 1 1 0", "R paused 1", "R left 0", "R end"], "{said}");

    // Levels that hold for 50 ms, as (left, right, seconds).
    let raw = std::fs::read(&pcm).unwrap();
    let ears: Vec<(f32, f32)> = raw.chunks_exact(8).map(|b| (f32::from_le_bytes(b[..4].try_into().unwrap()), f32::from_le_bytes(b[4..].try_into().unwrap()))).collect();
    let mut levels: Vec<(f32, f32, f32)> = vec![];
    for run in ears.chunk_by(|a, b| (a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4) {
        if run.len() > 2400 {
            levels.push((run[9].0, run[9].1, run.len() as f32 / 48000.0));
        }
    }
    println!("{levels:.3?}");
    while levels.first().is_some_and(|l| l.0 == 0.0 && l.1 == 0.0) {
        levels.remove(0);
    }
    // DM's pan 100 is 127 of 128 on the wire. A 3D sound at one side is only there.
    let l2 = (0.5f32 * (1.0 / 128.0)).sqrt() * 0.25;
    let r2 = (0.5f32 * (255.0 / 128.0)).sqrt() * 0.25;
    let want = [(0.3536, 0.3536, 1.0), (r2, l2, 1.0), (0.0, 0.0, 1.0), (l2, r2, 1.0), (0.0, 0.0, 0.5), (0.0, 0.5, 1.0), (0.0, 0.0, 1.0), (0.3536, 0.3536, 1.0)];
    assert!(levels.len() >= want.len(), "{levels:?}");
    for (l, w) in levels.iter().zip(want) {
        assert!((l.0 - w.0).abs() < 0.002 && (l.1 - w.1).abs() < 0.002 && (l.2 - w.2).abs() < 0.25, "{l:?} is not {w:?} in {levels:?}");
    }
    // The room rings on after the sound that nobody heard.
    let end = ears.iter().rposition(|e| e.0.abs() > 1e-4).unwrap();
    let ring = &ears[end.saturating_sub(48000)..end];
    let loudest = ring.iter().fold(0f32, |m, e| m.max(e.0.abs()));
    assert!(loudest > 1e-3 && loudest < 0.3 && ring.iter().any(|e| (e.0 - e.1).abs() > 1e-4), "{loudest}");
    let _ = std::fs::remove_dir_all(&dir);
}
