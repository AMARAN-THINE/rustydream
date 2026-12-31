//! promptflow PORT VERB [pick-index]: ready, run VERB, and answer its
//! input() prompt through the list-choice flow, printing every raw frame:
//! 0x62 prompt -> 0x64 choices_request -> 0x3f names -> 0x63 choice_lookup
//! -> 0x39 ref -> 0x62 prompt_reply. Used to capture the flow's bytes.
use byond_protocol::{driver::GameSession, ui};

fn hex(p: &[u8]) -> String {
    p.iter().map(|b| format!("{b:02x}")).collect::<String>()
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let port: u16 = a.first().and_then(|s| s.parse().ok()).expect("PORT");
    let verb = a.get(1).cloned().expect("VERB");
    let pick: usize = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
    // "flow": 0x63 lookup then 0x62 with the returned ref. "text": answer the
    // chosen name as plain text (0x62 argument 4), skipping the lookup.
    // "bare": look up the name without the space BYOND puts after it.
    let mode = a.get(3).cloned().unwrap_or_else(|| "flow".into());

    let mut gs =
        GameSession::connect(([127, 0, 0, 1], port).into(), b"").unwrap();
    gs.ready().unwrap();
    for _ in 0..3 {
        let _ = gs.drain(200);
    }
    let _ = gs.post_ready_handshake(400);

    println!("> {verb}: {:?}", gs.run_command(&verb));

    // FIFO of prompts waiting for choices, and lookups waiting for a ref.
    let mut asked: Vec<u32> = Vec::new();
    let mut lookups: Vec<(u32, String)> = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while std::time::Instant::now() < deadline {
        // Only here: a second reader (gs.drain) would swallow the replies.
        for f in gs.drain_raw(300) {
            println!("raw {:04x} {}", f.type_, hex(&f.payload));
            match ui::Frame::parse(f.type_, &f.payload) {
                Some(ui::Frame::Prompt(p)) if p.is_list() => {
                    println!(
                        "  list prompt id {} title {:?} default {:?} mask {:08x} scope {:02x}{:02x}",
                        p.id, p.title, p.default, p.accepts.mask, p.accepts.scope[0], p.accepts.scope[1]
                    );
                    let (t, payload) = ui::choices_request(p.id, "", 0);
                    println!("  -> {:04x} {}", t, hex(&payload));
                    gs.send_raw(t, &payload).unwrap();
                    asked.push(p.id);
                }
                Some(ui::Frame::Choices(names)) => {
                    println!("  choices: {names:?}");
                    if let Some(id) = asked.first().copied() {
                        asked.remove(0);
                        let name = names.get(pick).cloned().unwrap_or_default();
                        if mode == "text" {
                            let (t, payload) = ui::prompt_reply(id, &ui::Value::Text(name.clone()));
                            println!("  -> {:04x} {} (text reply {name:?})", t, hex(&payload));
                            gs.send_raw(t, &payload).unwrap();
                        } else {
                            let (t, mut payload) = ui::choice_lookup(id, &name);
                            if let Some(text) = mode.strip_prefix('=') {
                                payload = [text.as_bytes(), &[0], &id.to_le_bytes(), &[0; 4]].concat();
                            }
                            if mode == "bare" {
                                // The name as it is, as we sent it before 2026-12-31.
                                payload = [name.as_bytes(), &[0], &id.to_le_bytes(), &[0; 4]].concat();
                            }
                            println!("  -> {:04x} {} (lookup {name:?})", t, hex(&payload));
                            gs.send_raw(t, &payload).unwrap();
                            lookups.push((id, name));
                        }
                    }
                }
                Some(ui::Frame::Choice(value, n)) => {
                    println!("  choice value {value:?} n {n}");
                    if let Some((id, name)) = lookups.first().cloned() {
                        lookups.remove(0);
                        if !matches!(value, ui::Value::Null) {
                            let (t, payload) = ui::prompt_reply(id, &value);
                            println!("  -> {:04x} {} (reply for {name:?})", t, hex(&payload));
                            gs.send_raw(t, &payload).unwrap();
                        } else {
                            println!("  server says: no such choice");
                        }
                    }
                }
                _ => {}
            }
        }
    }
}
