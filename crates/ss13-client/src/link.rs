//! What the window needs to know about the connection: where to, how long an answer takes, and why it ended.
use std::net::{SocketAddr, ToSocketAddrs};
use std::time::{Duration, Instant};

/// What `--play` was given: a bare port means this PC; `host:port` means that address.
/// The host may be a name (resolved with the system resolver) or an IP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Here(u16),
    There { host: String, port: u16 },
}

impl Target {
    pub fn parse(s: &str) -> Option<Target> {
        // A bare number is a port on this PC. `host:port` splits at the LAST colon
        // so an IPv6 literal like `[::1]:51601` also works.
        if let Ok(port) = s.parse::<u16>() {
            // Port 0 is not a connectable port; treat it as a mistake in what was typed.
            return (port != 0).then_some(Target::Here(port));
        }
        let (host, port) = s.rsplit_once(':')?;
        let port = port.parse::<u16>().ok()?;
        if port == 0 {
            return None;
        }
        // Brackets around an IPv6 literal come off as a pair; a bare host keeps its colons.
        let host: &str = if host.starts_with('[') {
            host.strip_prefix('[')?.strip_suffix(']')?
        } else {
            host
        };
        if host.is_empty() {
            return None;
        }
        Some(Target::There { host: host.to_string(), port })
    }

    /// The addresses to connect to, in order. A name is resolved here (all its
    /// addresses: `localhost` can come back as `::1` first while the server
    /// listens on IPv4 only, so every one gets a try), and a bad name gives one
    /// clear error before any retrying starts.
    pub fn resolve(&self) -> Result<Vec<SocketAddr>, String> {
        match self {
            Target::Here(port) => Ok(vec!(([127, 0, 0, 1], *port).into())),
            Target::There { host, port } => {
                let addrs: Vec<SocketAddr> = (host.as_str(), *port)
                    .to_socket_addrs()
                    .map_err(|e| format!("cannot resolve {host}: {e}"))?
                    .collect();
                if addrs.is_empty() {
                    return Err(format!("{host} has no address"));
                }
                Ok(addrs)
            }
        }
    }

    /// How the target is written in messages ("port 51601" / "hub.example.com:51601").
    pub fn label(&self) -> String {
        match self {
            Target::Here(port) => format!("port {port}"),
            Target::There { host, port } => format!("{host}:{port}"),
        }
    }
}

/// How often a liveness probe goes out while the session is up, and how long
/// an echo is waited for before the probe is forgotten. A tag is only unique
/// until it wraps (every 65536 probes), so a stale pending entry must not
/// outlive its echo either.
const PING_EVERY: Duration = Duration::from_secs(3);
const PING_TIMEOUT: Duration = Duration::from_secs(10);
/// Pending probes kept; the oldest go first past this.
const PING_KEPT: usize = 8;

/// The ping: a liveness probe, c2s 0x8f `[tag u16 LE][value u32 LE]`, answered
/// by s2c 0x90 carrying the SAME body back. Names and layout from fugue's
/// proto/msg.h (`Probe = 0x8f … answered with ProbeEcho carrying the same
/// body`; `ProbeEcho = 0x90`), confirmed by capture 2027-01-01 against DD
/// 516.1694 on re/statusworld (`byond-protocol --example probeping`, port
/// 52331): six tagged probes, six verbatim echoes — tag 1 / value 0x11223345
/// came back as exactly `01 00 45 33 22 11` — RTT 59.7–65.8 ms; an
/// EMPTY probe echoed EMPTY (port 52332), as fugue's "empty for DreamDaemon's
/// own idle probe" says; DD's log stayed clean (no `BUG: Network message
/// underflow` lines like the c2s 0x0d ping runs printed). The server's own
/// 0x8f was NOT seen in a 12 s idle run — echoing it back (the same body as
/// c2s 0x90, per fugue and PROTOCOL.md) is implemented from the documents,
/// not observed. The c2s 0x0d "ping" of the post-ready handshake is NOT a
/// latency source: DD never answers it (PROTOCOL.md "Ping (c2s 0x0d)").
pub struct Pinger {
    /// The tag counter; the first probe sent carries 1.
    tag: u16,
    /// A running counter for the echoed `value` field — the server copies the
    /// body back verbatim (captured); the number itself means nothing to it.
    value: u32,
    /// When the next probe is due.
    next: Instant,
    /// Probes sent and not yet echoed: (tag, when sent), oldest first.
    pending: Vec<(u16, Instant)>,
    /// The round trip of the last echo that matched a probe we sent.
    pub last: Option<Duration>,
}

impl Pinger {
    pub fn new() -> Self {
        Pinger { tag: 0, value: 0, next: Instant::now(), pending: Vec::new(), last: None }
    }

    /// The probe body to send now, if one is due. Records the tag and the time
    /// so the echo can be turned into a round trip; drops probes whose echo
    /// never came (PING_TIMEOUT) and keeps the list bounded (PING_KEPT).
    pub fn probe(&mut self, now: Instant) -> Option<Vec<u8>> {
        if now < self.next {
            return None;
        }
        self.tag = self.tag.wrapping_add(1);
        self.value = self.value.wrapping_add(1);
        let mut body = Vec::with_capacity(6);
        body.extend_from_slice(&self.tag.to_le_bytes());
        body.extend_from_slice(&self.value.to_le_bytes());
        self.pending.push((self.tag, now));
        self.pending.retain(|(_, at)| now.saturating_duration_since(*at) < PING_TIMEOUT);
        if self.pending.len() > PING_KEPT {
            self.pending.drain(..self.pending.len() - PING_KEPT);
        }
        self.next = now + PING_EVERY;
        Some(body)
    }

    /// An s2c 0x90 echo. Only the captured six-byte body carries a tag; an
    /// echo of an empty probe, or any other body, is ignored — never guessed.
    /// Returns the round trip when the tag matches a probe still pending.
    pub fn echo(&mut self, payload: &[u8], now: Instant) -> Option<Duration> {
        if payload.len() != 6 {
            return None;
        }
        let tag = u16::from_le_bytes([payload[0], payload[1]]);
        let at = self.pending.iter().position(|(t, _)| *t == tag)?;
        let rtt = now.saturating_duration_since(self.pending.remove(at).1);
        self.last = Some(rtt);
        Some(rtt)
    }
}

/// The bar's ping word: the last measured round trip, or an em dash — never a guess.
pub fn ping_text(rtt: Option<Duration>) -> String {
    match rtt {
        Some(d) => format!("Ping: {} ms", d.as_millis()),
        None => "Ping: —".to_string(),
    }
}

/// The reason in a SessionEnd payload — an s2c 0x00 frame that arrives with no
/// file in flight: `[reason u16 LE]`. A payload under 2 bytes carries no
/// reason and is ignored — never guessed. Layout: fugue's
/// dec_s2c_0000_session_end.cpp (a hint), confirmed by the 2027-01-01 capture
/// from re/kickworld: the KICK verb's `del(src.client)` — the same call
/// goonstation's on_auth_failed makes when an auth gate fails — drew frame
/// `0000` with payload `01 00`, then the server closed TCP.
pub fn session_end_reason(payload: &[u8]) -> Option<u16> {
    payload.get(..2).map(|b| u16::from_le_bytes([b[0], b[1]]))
}

/// The reasons that end a session. 0 is the harmless keepalive ack (`00 00`,
/// seen in the official-client flow — PROTOCOL.md "Official-client parity
/// check"); 2 is the RSC "no such file" answer (`02 00`, PROTOCOL.md), which
/// only means something during a fetch and must never read as a kick. Every
/// other reason ≥ 1 ends the session; 1 is the captured kick (the server
/// deleted this client).
pub fn ends_session(payload: &[u8]) -> Option<u16> {
    session_end_reason(payload).filter(|r| *r != 0 && *r != 2)
}

/// What the player reads after the server ends the session. Only reason 1 is
/// proven (the re/kickworld capture above: a DM `del(client)` kick); other
/// numbers are shown as numbers — their meaning is not ours to guess.
pub fn kick_text(reason: u16) -> String {
    match reason {
        1 => "Kicked from server (reason 1)".to_string(),
        n => format!("Server ended the session (reason {n})"),
    }
}

/// The status line's pieces. `None` has not arrived yet: a dash, never a guess.
/// (`eye` is the 0x07 header's own-mob tile; `tick` the 0x37 announcement.)
pub fn pos_text(eye: Option<(u16, u16)>) -> String {
    match eye {
        // The 0x07 header's eye is 0-based; DM coordinates — what the server's own
        // logs print, and what a player compares against — are 1-based. Proven
        // 2026-12-31 against re/statusworld (POSLOG (5,5,1) while the raw
        // eye read 4,4) and re/walkworld (spawn (3,3) -> eye (2,2)).
        Some((x, y)) => format!("Pos: {}, {}", x + 1, y + 1),
        None => "Pos: —".to_string(),
    }
}

pub fn tick_text(tick: Option<f32>) -> String {
    match tick {
        Some(s) => format!("Tick: {} ms", (s * 1000.0).round() as i32),
        None => "Tick: —".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::LiveModel;
    use byond_protocol::driver::Event;

    #[test]
    fn target_parses_port_and_host_port() {
        // The old form: a bare port on this PC.
        assert_eq!(Target::parse("51601"), Some(Target::Here(51601)));
        // An address: name or IP with a port.
        assert_eq!(
            Target::parse("hub.example.com:51601"),
            Some(Target::There { host: "hub.example.com".into(), port: 51601 })
        );
        assert_eq!(
            Target::parse("192.168.1.5:1234"),
            Some(Target::There { host: "192.168.1.5".into(), port: 1234 })
        );
        // IPv6 literal in brackets (split at the LAST colon).
        assert_eq!(
            Target::parse("[::1]:51601"),
            Some(Target::There { host: "::1".into(), port: 51601 })
        );
        // Not targets.
        assert_eq!(Target::parse("0"), None); // port 0 is not connectable
        assert_eq!(Target::parse("65536"), None);
        assert_eq!(Target::parse("host:"), None);
        assert_eq!(Target::parse(":51601"), None);
        assert_eq!(Target::parse("host:port"), None);
        assert_eq!(Target::parse(""), None);
    }

    #[test]
    fn target_labels_and_loopback_resolution() {
        assert_eq!(Target::Here(51601).label(), "port 51601");
        assert_eq!(Target::There { host: "h.example".into(), port: 1 }.label(), "h.example:1");
        // A bare port resolves to this PC (checked live against a real DD:
        // re/walkworld/address_check.sh joins via 127.0.0.1).
        assert_eq!(Target::Here(51601).resolve().unwrap(), vec!(([127, 0, 0, 1], 51601).into()));
        // "localhost" resolves through the system resolver, all its addresses.
        // On this box it comes back with ::1 first while DreamDaemon listens on
        // IPv4 only — found live 2027-01-01 (the client sat retrying ::1); that
        // is why reconnect() tries every address.
        let a = Target::There { host: "localhost".into(), port: 51601 }.resolve().unwrap();
        assert!(!a.is_empty());
        assert!(a.iter().all(|x| x.port() == 51601));
        // A name that does not exist gives an error naming it (live: play_check.sh
        // asserts this message on stderr and exit code 1).
        let e = Target::There { host: "no.such.host.invalid".into(), port: 1 }.resolve();
        let msg = e.unwrap_err();
        assert!(msg.contains("no.such.host.invalid"), "{msg}");
    }

    #[test]
    fn session_end_from_captured_kick_bytes() {
        // Captured 2027-01-01 from re/kickworld (DreamDaemon 516.1694): the KICK
        // verb's `del(src.client)` — the same call goonstation's on_auth_failed
        // makes when an auth gate fails — drew s2c frame `0000` with payload
        // `01 00`, then the server closed TCP (kickcap: "session closed by
        // server", closed=true). Reason 1 = the server deleted this client.
        assert_eq!(session_end_reason(&[0x01, 0x00]), Some(1));
        assert_eq!(ends_session(&[0x01, 0x00]), Some(1));
        // The keepalive ack from the official-client parity capture (PROTOCOL.md
        // "Official-client parity check": "then 0x00 `[00 00]` keepalive acks"):
        // harmless, never a kick.
        assert_eq!(session_end_reason(&[0x00, 0x00]), Some(0));
        assert_eq!(ends_session(&[0x00, 0x00]), None);
        // The RSC "no such file" answer (PROTOCOL.md: "or 0x00 `0200` if there
        // is no such file"): only means something during a fetch, where the driver
        // answers it with Event::File — it must never read as a session end here.
        assert_eq!(ends_session(&[0x02, 0x00]), None);
        // A payload too short to hold a reason: ignored, never guessed.
        assert_eq!(session_end_reason(&[]), None);
        assert_eq!(session_end_reason(&[0x01]), None);
        assert_eq!(ends_session(&[0x01]), None);
    }

    #[test]
    fn kick_text_names_only_the_proven_reason() {
        // Reason 1 is the captured kick; every other number is shown as a number.
        assert_eq!(kick_text(1), "Kicked from server (reason 1)");
        assert_eq!(kick_text(9), "Server ended the session (reason 9)");
    }

    #[test]
    fn ping_echo_from_captured_bytes() {
        // Captured 2027-01-01 against DD 516.1694 on re/statusworld (port 52331,
        // `byond-protocol --example probeping`): the c2s 0x8f probe with tag 1 and
        // value 0x11223345 came back as s2c 0x90 with EXACTLY these six bytes —
        // the body verbatim, tag first.
        let mut p = Pinger::new();
        let t0 = Instant::now();
        let body = p.probe(t0).expect("the first probe is due at once");
        assert_eq!(body, vec![0x01, 0x00, 0x01, 0x00, 0x00, 0x00], "tag 1, value 1, little endian");
        // Not due again until PING_EVERY has passed.
        assert!(p.probe(t0 + Duration::from_millis(100)).is_none());
        // The captured echo, 65.8 ms after the send — the RTT probeping measured.
        let captured = [0x01u8, 0x00, 0x45, 0x33, 0x22, 0x11];
        let rtt = p.echo(&captured, t0 + Duration::from_millis(66)).expect("the echo of our tag");
        assert!((rtt.as_secs_f64() * 1000.0 - 66.0).abs() < 1.0, "{rtt:?}");
        assert_eq!(p.last, Some(rtt));
        // The echo is consumed: the same tag twice is one round trip, not two.
        assert!(p.echo(&captured, t0 + Duration::from_millis(70)).is_none());
        // An echo of a tag we never sent changes nothing — the last measurement stands.
        let t1 = t0 + Duration::from_secs(3);
        p.probe(t1).expect("the second probe is due");
        assert!(p.echo(&[0x09, 0x00, 0x00, 0x00, 0x00, 0x00], t1).is_none());
        assert_eq!(p.last, Some(rtt));
        // The EMPTY echo of an empty probe (captured on port 52332: `RECV type=0090
        // len=0 payload=[]`) carries no tag: ignored, never guessed. So is any
        // body that is not the captured six bytes.
        assert!(p.echo(&[], t1).is_none());
        assert!(p.echo(&[0x01], t1).is_none());
        assert!(p.echo(&[0x01, 0x00, 0x45, 0x33, 0x22], t1).is_none());
        assert_eq!(p.last, Some(rtt));
    }

    #[test]
    fn ping_tag_wraps_and_stale_probes_are_forgotten() {
        // The tag is a wrapping u16: after 0xFFFF comes 0.
        let mut p = Pinger::new();
        p.tag = u16::MAX;
        let t0 = Instant::now();
        let body = p.probe(t0).expect("due");
        assert_eq!(u16::from_le_bytes([body[0], body[1]]), 0);
        // A probe whose echo never comes is forgotten by a later probe, so a
        // recycled tag can never match an old send (and the list stays bounded).
        let mut q = Pinger::new();
        let t1 = Instant::now();
        q.probe(t1).expect("due"); // tag 1, pending at t1
        // Far later (past PING_TIMEOUT): the next probe prunes the stale one.
        q.next = t1 + PING_TIMEOUT * 2;
        q.probe(q.next).expect("due again");
        assert!(!q.pending.iter().any(|(t, _)| *t == 1), "the stale probe is forgotten");
        // And the late echo of it is ignored now.
        assert!(q.echo(&[0x01, 0x00, 0x00, 0x00, 0x00, 0x00], q.next).is_none());
    }

    #[test]
    fn ping_text_shows_the_measured_round_trip_or_nothing() {
        assert_eq!(ping_text(None), "Ping: —");
        // The captured loopback samples (probing on port 52331): 59.7–65.8 ms.
        assert_eq!(ping_text(Some(Duration::from_secs_f64(0.0597))), "Ping: 59 ms");
        assert_eq!(ping_text(Some(Duration::from_secs_f64(0.0658))), "Ping: 65 ms");
        assert_eq!(ping_text(Some(Duration::from_micros(62_200))), "Ping: 62 ms");
    }

    #[test]
    fn probe_frames_reach_the_loop_as_unknown() {
        // The ping arms only ever see the frames if the driver lets 0x8f/0x90
        // through as Event::Unknown. Run the captured types/payloads past every
        // parser classify() tries before the fall-through, and require that
        // none of them claims them.
        for ty in [0x8fu16, 0x90] {
            for payload in [&[][..], &[0x01u8, 0x00, 0x45, 0x33, 0x22, 0x11][..]] {
                assert!(byond_protocol::effects::parse(ty, payload).is_none(), "effects must not claim {ty:#x}");
                assert!(byond_protocol::sound::parse(ty, payload).is_none(), "sound must not claim {ty:#x}");
                assert!(byond_protocol::ui::Frame::parse(ty, payload).is_none(), "ui must not claim {ty:#x}");
                let mut grid = byond_protocol::grid::TileGrid::default();
                assert!(grid.apply(ty, payload).is_none(), "grid must not claim {ty:#x}");
            }
        }
    }



    #[test]
    fn status_texts_from_captured_values() {
        // Eyes from fixtures captured off the wire and unit-tested in byond-protocol's
        // view.rs (captured_walk fixture: eye (0x14,0x13); another capture: (0x82,0xcb)).
        // The bar shows DM coordinates, i.e. the wire eye + 1 (see pos_text).
        assert_eq!(pos_text(Some((0x14, 0x13))), "Pos: 21, 20");
        assert_eq!(pos_text(Some((0x82, 0xcb))), "Pos: 131, 204");
        // The statusworld live run: DD logged (5,5,1) while the wire eye was (4,4).
        assert_eq!(pos_text(Some((4, 4))), "Pos: 5, 5");
        // Before the first 0x07 says anything, no position is guessed.
        assert_eq!(pos_text(None), "Pos: —");
        // 0x37 as captured from testworld (capdump 2026-12-31): first u32 `64 00 00 00` = 100.
        // PROTOCOL.md's capture has `19 00 00 00` = 25. The driver takes payload[..4].
        let mut m = LiveModel::default();
        m.absorb(&Event::Fps(u32::from_le_bytes([0x64, 0x00, 0x00, 0x00])));
        assert_eq!(m.tick_secs(), Some(0.1));
        assert_eq!(tick_text(m.tick_secs()), "Tick: 100 ms");
        m.absorb(&Event::Fps(25));
        assert_eq!(tick_text(m.tick_secs()), "Tick: 25 ms");
        // And none at all before a 0x37 arrives.
        assert_eq!(tick_text(LiveModel::default().tick_secs()), "Tick: —");
    }
}
