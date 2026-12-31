//! BYOND 516.1694 handshake & per-connection session key.
//!
//! Fully reverse-engineered against DreamDaemon 516.1694 (libbyond.so;
//! see ~/ss13re/PROTOCOL.md "Handshake & key agreement") and live-verified:
//! the server RX-verifies and TX-encrypts frames under the derived key.
//!
//! Client → server: a type-1 frame with a 190-byte hello (see `hello`).
//! Both sides compute `key0 = T + (sub << 16) + ver`.
//!
//! Server → client: a type-1 frame whose payload is encrypted with key0.
//! Plaintext layout:
//!
//! ```text
//! [u32le server_ver][u32le 490][3 bytes]
//! [spin u32s...]   // until (v + 0x71bd632f) & 0x4008000 == 0
//! [u32le X]        // server's random key contribution
//! [spin u32s...]   // until (v + 0x17db36e3) & 0x402000 == 0
//! ```
//!
//! Both sides then use `final key = key0 + X` for all ciphered traffic.

use crate::cipher::{self, CipherKey};

/// Protocol version we speak.
pub const VERSION: u32 = 516;
/// Sub-version (must be <= 0x204 server-side).
pub const SUBVERSION: u32 = 276;
/// Build number in the hello tail.
pub const BUILD: u32 = 1694;
/// Payload length of the type-1 hello.
pub const HELLO_LEN: usize = 190;

/// Spin-loop terminators. These are the *server's emission conditions*
/// (clock helper 0x4c2ff0): loop A emits while `(v + 0x71bd632f) &
/// 0x4008000 != 0`, loop B while `(v + 0x17db36e3) & 0x402000 != 0`, so the
/// last emitted word of each run satisfies `== 0`. The client mirrors these
/// (its loop-B check is the doubled form `(2v + 0x2fb66dc6) & 0x804000`).
const SPIN_A_ADD: u32 = 0x71bd_632f;
const SPIN_A_MASK: u32 = 0x0400_8000; // (v+ADD) & MASK == 0 → stop
const SPIN_B_ADD: u32 = 0x17db_36e3;
const SPIN_B_MASK: u32 = 0x0040_2000; // (v+ADD) & MASK == 0 → stop

/// Build the 190-byte type-1 hello payload for the given client nonce T.
pub fn hello(t: u32) -> [u8; HELLO_LEN] {
    hello_with_pad(t, 0)
}

/// Hello with an explicit "pad" field.
///
/// The u16 at payload offset 12 is NOT padding: it is the **first expected
/// TX sequence number**. The server initializes its expected-seq word
/// (conn+0x14) from it, so the client's first post-handshake frame (login)
/// must carry `seq == pad`. Live-verified: pad=0x1234 + login seq=0 →
/// DreamDaemon logs "BUG: Sequence number 1234 expected but 0 received" and
/// drops the login.
pub fn hello_with_pad(t: u32, pad: u16) -> [u8; HELLO_LEN] {
    let mut p = [0u8; HELLO_LEN];
    p[0..4].copy_from_slice(&VERSION.to_le_bytes());
    p[4..8].copy_from_slice(&SUBVERSION.to_le_bytes());
    p[8..12].copy_from_slice(&t.to_le_bytes());
    p[12..14].copy_from_slice(&pad.to_le_bytes());
    p[16..20].copy_from_slice(&BUILD.to_le_bytes());
    // p[20..188] stays zero; last 4 bytes:
    p[186..190].copy_from_slice(&1.0f32.to_le_bytes());
    p
}

/// Length of the native 516 client's compact hello payload.
pub const HELLO_NATIVE_LEN: usize = 22;

/// The native 516 client's compact hello (live-decoded 2026-12-24):
/// `[u32 ver=516][u32 sub=276][u32 T][u16 pad][u32 build=1694][4×00]` (22 B).
///
/// Same key agreement as [`hello_with_pad`] (key0 = T + (sub<<16) + ver) and
/// the same `pad` = first expected TX seq semantics. The server's burst and
/// per-file rsc behaviour do NOT depend on hello length — only the login
/// payload does (see [`crate::login::build_native_login`]).
pub fn hello_native(t: u32, pad: u16) -> [u8; HELLO_NATIVE_LEN] {
    let mut p = [0u8; HELLO_NATIVE_LEN];
    p[0..4].copy_from_slice(&VERSION.to_le_bytes());
    p[4..8].copy_from_slice(&SUBVERSION.to_le_bytes());
    p[8..12].copy_from_slice(&t.to_le_bytes());
    p[12..14].copy_from_slice(&pad.to_le_bytes());
    p[14..18].copy_from_slice(&BUILD.to_le_bytes());
    p
}

/// Initial key both sides compute from the hello: T + (sub << 16) + ver.
pub fn key0(t: u32) -> CipherKey {
    CipherKey(
        t.wrapping_add((SUBVERSION << 16).wrapping_add(VERSION)),
    )
}

/// Errors from parsing the encrypted handshake response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandshakeError {
    /// Response could not be decrypted / failed the wire checksum.
    DecryptFailed,
    /// Response was truncated before X or before end of spin loops.
    Truncated,
    /// Server version field did not match what we sent.
    VersionMismatch(u32),
    /// Too many spin u32s — response is garbage or the server is hostile.
    SpinRunaway(usize),
}

/// Parse a decrypted handshake-response payload and derive the final key.
///
/// Returns `(final_key, server_version, spin_a_count, spin_b_count)`.
pub fn parse_response(plain: &[u8], client_key0: CipherKey) -> Result<(CipherKey, u32, usize, usize), HandshakeError> {
    if plain.len() < 12 {
        return Err(HandshakeError::Truncated);
    }
    let sv = u32::from_le_bytes(plain[0..4].try_into().unwrap());
    if sv != VERSION {
        return Err(HandshakeError::VersionMismatch(sv));
    }
    // plain[4..8] = server min version (observed 490), plain[8..11] = 3 small
    // bytes (observed 01 01 01); uninteresting for key derivation.
    let mut off = 11usize;
    let mut spins = 0usize;

    // Spin loop A: read u32s until (v + SPIN_A_ADD) & SPIN_A_MASK == 0.
    loop {
        let v = take_u32(plain, &mut off)?;
        spins += 1;
        if (v.wrapping_add(SPIN_A_ADD) & SPIN_A_MASK) == 0 {
            break;
        }
        if spins > 4096 {
            return Err(HandshakeError::SpinRunaway(spins));
        }
    }
    let spin_a = spins;

    // X — the server's key contribution.
    let x = take_u32(plain, &mut off)?;
    let final_key = CipherKey(client_key0.0.wrapping_add(x));

    // Spin loop B: (v + SPIN_B_ADD) & MASK == 0.
    spins = 0;
    loop {
        let v = take_u32(plain, &mut off)?;
        spins += 1;
        if (v.wrapping_add(SPIN_B_ADD) & SPIN_B_MASK) == 0 {
            break;
        }
        if spins > 4096 {
            return Err(HandshakeError::SpinRunaway(spins));
        }
    }

    Ok((final_key, sv, spin_a, spins))
}

fn take_u32(plain: &[u8], off: &mut usize) -> Result<u32, HandshakeError> {
    if *off + 4 > plain.len() {
        return Err(HandshakeError::Truncated);
    }
    let v = u32::from_le_bytes(plain[*off..*off + 4].try_into().unwrap());
    *off += 4;
    Ok(v)
}

/// Post-handshake TX sequence rotation (server side, libbyond 0x48cfd5).
///
/// After accepting a frame with seq `s`, the server's expected value becomes
/// `(s * 0x43d4) mod 65521`, mapping 0 → 1. (65521 = 0xfff1 is prime and
/// 0x43d4 generates the full multiplicative group, so the chain is a single
/// 65520-cycle over all nonzero u16 values.) A special server-side gate
/// (conn+0x18 <= 0x19c) instead uses `s + 1`; not hit on 516 worlds.
///
/// Live-verified over 31 consecutive transitions walked via wrong-seq probes
/// plus a real-Windows-client capture chain (0x5035 → 0x89b3 → 0x049e → …).
pub fn seq_rotate(s: u16) -> u16 {
    let n = u32::from(s) * 0x43d4 % 0xfff1;
    if n == 0 { 1 } else { n as u16 }
}

/// Post-handshake sequence counter.
///
/// Frames are `[u16 seq][hdr][enc payload]`. The server's expected seq starts
/// at the hello pad field (see `hello_with_pad`); the first TX frame must use
/// it. Each accepted frame rotates the expectation via [`seq_rotate`].
/// Mismatched frames are dropped (server logs "BUG: Sequence number %4X
/// expected but %4X received") and the connection is closed on the next
/// frame — so getting this wrong is silent and fatal.
#[derive(Debug, Clone, Default)]
pub struct SeqTracker {
    next: u16,
}

impl SeqTracker {
    /// Tracker seeded with the hello pad value.
    pub fn with_pad(pad: u16) -> Self {
        Self { next: pad }
    }

    /// Sequence value for the next frame.
    pub fn next(&self) -> u16 {
        self.next
    }

    /// Advance after a frame was accepted. `linear` mirrors the server's
    /// gate (server version <= 0x19c → linear; 516 → rotate).
    pub fn advance(&mut self, linear: bool) {
        self.next = if linear {
            self.next.wrapping_add(1)
        } else {
            seq_rotate(self.next)
        };
    }
}

/// One encrypted post-handshake frame on the wire.
///
/// ```text
/// [u16 seq][u16be type][u16be len = payload.len()+1][encrypted payload+ck]
/// ```
pub fn frame(key: CipherKey, seq: u16, type_: u16, payload: &[u8]) -> Vec<u8> {
    let enc = cipher::encrypt(key, payload);
    let mut out = Vec::with_capacity(4 + enc.len());
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(&type_.to_be_bytes());
    out.extend_from_slice(&((enc.len()) as u16).to_be_bytes()); // len includes checksum
    out.extend_from_slice(&enc);
    out
}

/// A received, decrypted post-handshake message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Received {
    pub type_: u16,
    pub payload: Vec<u8>,
}

/// Wire checksum failure — the key is wrong or the stream desynced. Fatal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChecksumMismatch;

/// Pull one encrypted frame from the receive buffer.
///
/// Server→client frames carry **no seq field** (live-verified: a type-0
/// reply arrived as `00 00 00 03 ..` = [type][len][wire]) — only our TX
/// frames are `[u16 seq][hdr][enc]`.
///
/// Returns `Ok(Some((msg, rest)))` / `Ok(None)` if incomplete / `Err` if the
/// checksum or key is wrong.
pub fn take_frame(key: CipherKey, buf: &[u8]) -> Result<Option<(Received, &[u8])>, ChecksumMismatch> {
    if buf.len() < 4 {
        return Ok(None);
    }
    let mut type_ = u16::from_be_bytes([buf[0], buf[1]]);
    let mut len = u16::from_be_bytes([buf[2], buf[3]]) as usize;
    let mut head = 4;
    // Over 64 KB: `[00a0][0006][u16be type][u32be len]`, then the message.
    if type_ == 0xa0 && len == 6 {
        let Some(b) = buf.get(4..10) else { return Ok(None) };
        type_ = u16::from_be_bytes([b[0], b[1]]);
        len = u32::from_be_bytes([b[2], b[3], b[4], b[5]]) as usize;
        head = 10;
    }
    let Some(wire) = buf.get(head..head + len) else { return Ok(None) };
    let payload = cipher::decrypt(key, wire).ok_or(ChecksumMismatch)?;
    Ok(Some((Received { type_, payload }, &buf[head + len..])))
}


// ---------------------------------------------------------------------------
// End-to-end client handshake
// ---------------------------------------------------------------------------

use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A version wall: the server refusing the connection because the client's
/// BYOND version is too old. Payload `[reason u16 LE][requiredVersion u32 LE]`,
/// reason 4 or 5 — fugue's `dec_s2c_0000_session_end.cpp` annotates 4/5 as
/// "Version %u is required", and the capture below confirms it. Returns
/// `(reason, requiredVersion)` for a 4/5 payload at least 6 bytes long; `None`
/// for any other reason or a body too short to carry the version (never guessed).
///
/// Captured 2026-12-31 against DreamDaemon 516.1694 (`byond-protocol --example
/// verwall`). The requiredVersion is the WORLD's minimum BYOND version, not a
/// constant of the binary: re/walkworld (diff.dmb) answers a hello < 514 with
/// key0-ciphered plaintext `05 00 02 02 00 00` (reason 5, required 514), while
/// testworld (test.dmb) answers a hello < 490 with `05 00 ea 01 00 00`
/// (reason 5, required 490 — exactly fugue's documented example, so that example
/// is a real capture, not synthetic). In both worlds the lowest version that
/// joins equals the requiredVersion. The same payload shape is what a
/// mid-session s2c 0x00 SessionEnd carries (PROTOCOL.md "Version wall").
pub fn version_wall(plain: &[u8]) -> Option<(u16, u32)> {
    if plain.len() < 6 {
        return None;
    }
    let reason = u16::from_le_bytes([plain[0], plain[1]]);
    if reason != 4 && reason != 5 {
        return None;
    }
    let version = u32::from_le_bytes(plain[2..6].try_into().unwrap());
    Some((reason, version))
}

/// Errors from the live handshake.
#[derive(Debug)]
pub enum ConnectError {
    /// The account was not accepted; trying again does not help.
    Account(String),
    /// Its admins do not permit this client; see [`crate::barred`].
    Barred,
    Io(std::io::Error),
    Handshake(HandshakeError),
    /// Server closed the connection during the handshake.
    Closed,
    /// The server refused because the client's BYOND version is too old:
    /// `[reason 4 or 5][requiredVersion]` (see [`version_wall`]). Captured
    /// 2026-12-31 against DD 516.1694.
    VersionRequired { reason: u16, version: u32 },
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectError::Account(why) => write!(f, "signing in: {why}"),
            ConnectError::Barred => f.write_str(crate::barred::WHY),
            ConnectError::Io(e) => write!(f, "io: {e}"),
            ConnectError::Handshake(e) => write!(f, "handshake: {e:?}"),
            ConnectError::Closed => write!(f, "connection closed during handshake"),
            ConnectError::VersionRequired { reason, version } => {
                write!(f, "server requires BYOND version {version} (reason {reason})")
            }
        }
    }
}
impl std::error::Error for ConnectError {}

impl From<std::io::Error> for ConnectError {
    fn from(e: std::io::Error) -> Self {
        ConnectError::Io(e)
    }
}
impl From<HandshakeError> for ConnectError {
    fn from(e: HandshakeError) -> Self {
        ConnectError::Handshake(e)
    }
}

/// A wall-clock-ish random u32 nonce source for the client's T field.
pub fn nonce() -> u32 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    // Mix a little: T only needs uniqueness per connection.
    nanos ^ (nanos >> 13) ^ (std::process::id() as u32)
}

/// A post-handshake session: final cipher key + seq counter + raw stream.
pub struct ByondSession {
    pub stream: TcpStream,
    /// Final session key (key0 + X).
    pub key: CipherKey,
    /// Sequence tracker for outgoing frames.
    pub seq: SeqTracker,
    /// Server version from the handshake response.
    pub server_version: u32,
    /// Buffered unread receive bytes.
    pub rx: Vec<u8>,
    /// Verbs have numbers of four bytes in 0x11, 0x26 and c2s 0x02 (from fugue, net/handshake.h; seen on a public Goonstation server).
    pub wide: bool,
    /// The server knows returning players by a number in their login.
    pub knows_numbers: bool,
    /// Came while we were logging in with an account.
    early: std::collections::VecDeque<Received>,
    /// With an account: for when the server wants proof.
    proof: Option<Proof>,
    /// The server closed the connection (TCP EOF or reset) or a write failed.
    /// Sticky: once set, it stays set. Buffered [`rx`](Self::rx) bytes may
    /// still hold complete frames — drain those first
    /// ([`recv_frame`](Self::recv_frame) keeps working), then the session is
    /// over. Live-proven in `tests/live_disconnect.rs` (DD killed mid-session).
    pub closed: bool,
}

/// How far we are with proving who we are (0x1c asks, c2s 0x36 answers, s2c 0x36 accepts and changes the cipher).
struct Proof {
    by: crate::hub::Voucher,
    cert: crate::hub::Certificate,
    asked: Option<std::sync::mpsc::Receiver<Result<Vec<u8>, crate::hub::HubError>>>,
    /// Between our answer and its acceptance: what is sent then would come under the wrong key, so it waits here.
    held: Option<Vec<(u16, Vec<u8>)>>,
    failed: Option<String>,
}

const PROOF_WANTED: u16 = 0x1c;
const PROOF: u16 = 0x36;

impl ByondSession {
    /// Log in with an account, and see through what the server asks about it. A server that is not on the hub asks nothing.
    pub fn login_account(&mut self, by: crate::hub::Voucher, who: &crate::identity::Identity) -> Result<(), ConnectError> {
        let cert = crate::hub::Certificate::new()?;
        let number = if self.knows_numbers { cert.number } else { 0 };
        self.send(0x1a, &by.key.login(who, number))?;
        self.proof = Some(Proof { by, cert, asked: None, held: None, failed: None });
        // It asks within a moment, or begins.
        let (start, mut at) = (std::time::Instant::now(), 0);
        while start.elapsed() < Duration::from_secs(if self.proving() { 40 } else { 2 }) && !self.closed {
            self.pump()?;
            // Asked or accepted: that is dealt with in here; anything else is for others.
            if let Some(m) = self.next_frame()? {
                self.early.push_back(m);
                if !self.proving() {
                    break;
                }
            }
            at += 1;
            std::thread::sleep(Duration::from_millis(5.min(at)));
        }
        match self.proof.as_mut().and_then(|p| p.failed.take()) {
            Some(why) => Err(ConnectError::Account(why)),
            None if self.closed => {
                if std::env::var_os("SS13_TIMES").is_some() {
                    self.early.iter().for_each(|m| eprintln!("before the end: {:#x} {:02x?}", m.type_, &m.payload[..m.payload.len().min(64)]));
                }
                Err(ConnectError::Account("the server did not accept the account".into()))
            }
            None => Ok(()),
        }
    }

    fn proving(&self) -> bool {
        self.proof.as_ref().is_some_and(|p| p.asked.is_some() || p.held.is_some())
    }

    /// The hub's answer, if there is one, goes to the server.
    fn prove(&mut self) {
        let Some(got) = self.proof.as_ref().and_then(|p| p.asked.as_ref()?.try_recv().ok()) else { return };
        let sent = got.map_err(|e| e.to_string()).and_then(|body| self.send(PROOF, &body).map_err(|e| e.to_string()));
        let p = self.proof.as_mut().expect("asked");
        p.asked = None;
        match sent {
            Ok(()) => p.held = Some(vec![]),
            Err(e) => {
                p.failed = Some(e);
                self.closed = true;
            }
        }
    }

    /// Is `m` about our proof, and dealt with?
    fn about_proof(&mut self, m: &Received) -> Result<bool, ConnectError> {
        let Some(p) = &mut self.proof else { return Ok(false) };
        match m.type_ {
            PROOF_WANTED => {
                if p.asked.is_none() && p.held.is_none() {
                    p.asked = Some(p.by.ask(&p.cert));
                }
                Ok(true)
            }
            PROOF => {
                if let Some(held) = p.held.take() {
                    self.key = CipherKey(crate::account::rekey(&p.cert.digits, self.key.0));
                    for (t, b) in held {
                        self.send(t, &b)?;
                    }
                }
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// Connect and run the 516 handshake with the given client nonce.
    pub fn connect(addr: SocketAddr, t: u32) -> Result<ByondSession, ConnectError> {
        ByondSession::connect_pad(addr, t, 0)
    }

    /// Connect with an explicit hello pad (= first expected TX seq).
    pub fn connect_pad(addr: SocketAddr, t: u32, pad: u16) -> Result<ByondSession, ConnectError> {
        ByondSession::connect_with_hello(addr, hello_with_pad(t, pad).to_vec())
    }

    /// Connect with the native 516 client's compact 22-byte hello (same key
    /// agreement + pad semantics as [`connect_pad`]).
    pub fn connect_native(addr: SocketAddr, t: u32, pad: u16) -> Result<ByondSession, ConnectError> {
        ByondSession::connect_with_hello(addr, hello_native(t, pad).to_vec())
    }

    /// Shared connect path: send the given hello payload, read the type-1
    /// response, derive the session key.
    fn connect_with_hello(addr: SocketAddr, hello: Vec<u8>) -> Result<ByondSession, ConnectError> {
        if crate::barred::address(addr.ip()) {
            return Err(ConnectError::Barred);
        }
        let mut stream = TcpStream::connect(addr)?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;

        // Hello: plain pre-seq frame (no seq, no cipher) — type 1.
        let pad = u16::from_le_bytes([hello[12], hello[13]]);
        let t = u32::from_le_bytes(hello[8..12].try_into().unwrap());
        let mut out = Vec::with_capacity(4 + hello.len());
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&(hello.len() as u16).to_be_bytes());
        out.extend_from_slice(&hello);
        stream.write_all(&out)?;
        stream.flush()?;

        // Response: plain pre-seq frame, payload ciphered with key0.
        let mut hdr = [0u8; 4];
        stream.read_exact(&mut hdr).map_err(closed_or_err)?;
        let r_type = u16::from_be_bytes([hdr[0], hdr[1]]);
        let len = u16::from_be_bytes([hdr[2], hdr[3]]) as usize;
        if len == 0 || len > 65536 {
            return Err(ConnectError::Closed);
        }
        let mut wire = vec![0u8; len];
        stream.read_exact(&mut wire).map_err(closed_or_err)?;
        let k0 = key0(t);
        if r_type != 1 {
            // A type-0 reply in place of the type-1 handshake response is a
            // rejection. It may be a version wall (PROTOCOL.md "Version wall"):
            // `[reason 4/5 u16][requiredVersion u32]`, ciphered with key0. Name
            // the required version rather than reporting a generic close.
            // Captured 2026-12-31: DD 516.1694 answered a hello declaring
            // version < 514 with `05 00 02 02 00 00` (reason 5, version 514).
            if r_type == 0 {
                if let Some(plain) = cipher::decrypt(k0, &wire) {
                    if let Some((reason, version)) = version_wall(&plain) {
                        return Err(ConnectError::VersionRequired { reason, version });
                    }
                }
            }
            return Err(ConnectError::Closed);
        }
        let plain = cipher::decrypt(k0, &wire).ok_or(HandshakeError::DecryptFailed)?;
        let (key, server_version, _sa, _sb) = parse_response(&plain, k0)?;

        Ok(ByondSession {
            stream,
            key,
            seq: SeqTracker::with_pad(pad),
            server_version,
            rx: Vec::new(),
            closed: false,
            wide: plain.get(10).is_some_and(|b| b & 2 != 0),
            knows_numbers: plain.get(9).is_some_and(|b| *b != 0),
            proof: None,
            early: Default::default(),
        })
    }

    /// Send one encrypted post-handshake frame. Sets [`closed`](Self::closed)
    /// when the write fails because the peer is gone (broken pipe / reset),
    /// so callers can stop rather than retry forever.
    pub fn send(&mut self, type_: u16, payload: &[u8]) -> Result<(), ConnectError> {
        if let Some(held) = self.proof.as_mut().and_then(|p| p.held.as_mut()) {
            held.push((type_, payload.to_vec()));
            return Ok(());
        }
        let wide = (self.wide && type_ == crate::postlogin::c2s::INPUT).then(|| crate::command::widen(payload));
        let f = frame(self.key, self.seq.next(), type_, wide.as_deref().unwrap_or(payload));
        if let Err(e) = self.stream.write_all(&f).and_then(|()| self.stream.flush()) {
            if matches!(
                e.kind(),
                std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
            ) {
                self.closed = true;
            }
            return Err(ConnectError::Io(e));
        }
        // The server accepted the frame iff it doesn't close; advance seq on
        // the next successful send (observed: server accepts and rotates).
        self.seq.advance(self.server_version <= 0x19c);
        Ok(())
    }

    /// Pull buffered bytes into `rx`. Returns bytes read.
    ///
    /// `Ok(0)` means quiet OR the server closed: check [`closed`](Self::closed)
    /// to tell them apart (EOF sets it; live-proven against a killed DD).
    /// A read error that is not WouldBlock/TimedOut is fatal and also sets
    /// [`closed`](Self::closed).
    pub fn pump(&mut self) -> Result<usize, ConnectError> {
        self.prove();
        let mut buf = [0u8; 65536];
        let mut total = 0;
        // Non-blocking: take only what is already buffered. A blocking read
        // here waits out the 5 s read timeout and never returns while the
        // server keeps talking. Blocking mode is restored for writes.
        self.stream.set_nonblocking(true).map_err(ConnectError::Io)?;
        let result = loop {
            match self.stream.read(&mut buf) {
                Ok(0) => {
                    // The server closed, in order or not. What came before the end is in `rx`, still to be read.
                    self.closed = true;
                    break Ok(());
                }
                Ok(n) => {
                    self.rx.extend_from_slice(&buf[..n]);
                    total += n;
                }
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut => break Ok(()),
                // EINTR: a signal, not a dead peer — retry the read.
                Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    // Reset / broken pipe / anything else: the session is over.
                    self.closed = true;
                    break Err(ConnectError::Io(e));
                }
            }
        };
        self.stream.set_nonblocking(false).map_err(ConnectError::Io)?;
        result.map(|()| total)
    }

    /// Decode the next full encrypted frame from `rx`. Server replies are
    /// framed `[type][len][enc payload]` with no seq field (seq is TX-only).
    /// On checksum failure the stream is desynced or the key is wrong.
    pub fn recv_frame(&mut self) -> Result<Option<Received>, ConnectError> {
        match self.early.pop_front() {
            Some(m) => Ok(Some(m)),
            None => self.next_frame(),
        }
    }

    fn next_frame(&mut self) -> Result<Option<Received>, ConnectError> {
        loop {
            match take_frame(self.key, &self.rx) {
                Ok(Some((msg, rest))) => {
                    let used = self.rx.len() - rest.len();
                    self.rx.drain(..used);
                    if !self.about_proof(&msg)? {
                        return Ok(Some(msg));
                    }
                }
                Ok(None) => return Ok(None),
                Err(ChecksumMismatch) => {
                    // Nothing after this can be read either.
                    self.rx.clear();
                    self.closed = true;
                    return Err(HandshakeError::DecryptFailed.into());
                }
            }
        }
    }
}

fn closed_or_err(e: std::io::Error) -> ConnectError {
    if e.kind() == std::io::ErrorKind::UnexpectedEof {
        ConnectError::Closed
    } else {
        ConnectError::Io(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_shape() {
        let h = hello(0x1122_3344);
        assert_eq!(h.len(), 190);
        assert_eq!(u32::from_le_bytes(h[0..4].try_into().unwrap()), 516);
        assert_eq!(u32::from_le_bytes(h[4..8].try_into().unwrap()), 276);
        assert_eq!(u32::from_le_bytes(h[8..12].try_into().unwrap()), 0x1122_3344);
        assert_eq!(u32::from_le_bytes(h[16..20].try_into().unwrap()), 1694);
        assert_eq!(f32::from_le_bytes(h[186..190].try_into().unwrap()), 1.0);
        // Ground truth from live probes: key0(0x11223344) == 0x12363548.
        assert_eq!(key0(0x1122_3344).0, 0x1236_3548);
    }

    #[test]
    fn version_wall_parses_the_captured_rejection() {
        // Captured 2026-12-31 against DD 516.1694 (tool `byond-protocol --example
        // verwall`). The requiredVersion is the world's minimum BYOND version, not
        // a constant of the binary, so two worlds give two captures:
        // re/walkworld (diff.dmb) rejects a hello < 514 with `05 00 02 02 00 00`
        // (reason 5, required 514; 513 rejected, 514 joins — the payload's own
        // number proves the parse), and testworld (test.dmb) rejects a hello < 490
        // with `05 00 ea 01 00 00` (reason 5, required 490; 489 rejected, 490
        // joins). testworld's bytes are exactly fugue's documented example, so
        // that example is a real capture, not synthetic.
        assert_eq!(version_wall(&[0x05, 0x00, 0x02, 0x02, 0x00, 0x00]), Some((5, 514)), "walkworld capture");
        assert_eq!(version_wall(&[0x05, 0x00, 0xea, 0x01, 0x00, 0x00]), Some((5, 490)), "testworld capture (= fugue's example)");
        // Reason 4 is the same shape (fugue annotates 4/5 together) but is NOT
        // observed live — a synthetic parser case. (The 490 value itself is
        // observed, from testworld, but with reason 5, above.)
        assert_eq!(version_wall(&[0x04, 0x00, 0xea, 0x01, 0x00, 0x00]), Some((4, 490)));
        // Not a version wall: other reasons, or too short for the u32.
        assert_eq!(version_wall(&[0x01, 0x00, 0x00, 0x00, 0x00, 0x00]), None, "reason 1 is a kick");
        assert_eq!(version_wall(&[0x06, 0x00, 0x00, 0x00, 0x00, 0x00]), None, "reason 6 is a reset");
        assert_eq!(version_wall(&[0x05, 0x00]), None, "reason 5 but no version carried");
        assert_eq!(version_wall(&[]), None);
    }

    #[test]
    fn parse_response_extracts_x() {
        // Synthetic plaintext: ver, 490, 3 bytes, spinA stop word, X, spinB stop word.
        let mut p = Vec::new();
        p.extend_from_slice(&516u32.to_le_bytes());
        p.extend_from_slice(&490u32.to_le_bytes());
        p.extend_from_slice(&[1, 1, 1]);
        // A spin value that does NOT terminate: pick v with (v+ADD)&MASK != 0.
        p.extend_from_slice(&SPIN_A_MASK.to_le_bytes()); // (MASK+ADD)&MASK != 0 → keeps spinning
        // Terminator: (v + ADD) & MASK == 0; v = -ADD gives v + ADD == 0.
        p.extend_from_slice(&0u32.wrapping_sub(SPIN_A_ADD).to_le_bytes());
        p.extend_from_slice(&0x419f_8644u32.to_le_bytes()); // observed X
        p.extend_from_slice(&0x1000u32.to_le_bytes()); // (0x1000+ADD)&MASK = 0x400000 != 0
        p.extend_from_slice(&0u32.wrapping_sub(SPIN_B_ADD).to_le_bytes());
        let k0 = key0(0x1122_3344);
        let (kf, sv, sa, sb) = parse_response(&p, k0).unwrap();
        assert_eq!(sv, 516);
        assert_eq!(sa, 2); // one non-terminator + terminator
        assert_eq!(sb, 2); // one non-terminator + terminator
        assert_eq!(kf.0, 0x1236_3548u32.wrapping_add(0x419f_8644));
    }

    #[test]
    fn spin_terminators_actually_terminate() {
        // sanity: our constants really stop the loops, and a non-zero word
        // that fails them keeps the loop going
        assert_eq!(0u32.wrapping_sub(SPIN_A_ADD).wrapping_add(SPIN_A_ADD) & SPIN_A_MASK, 0);
        assert_ne!(SPIN_A_MASK.wrapping_add(SPIN_A_ADD) & SPIN_A_MASK, 0);
        assert_eq!(0u32.wrapping_sub(SPIN_B_ADD).wrapping_add(SPIN_B_ADD) & SPIN_B_MASK, 0);
        assert_ne!(0x1000u32.wrapping_add(SPIN_B_ADD) & SPIN_B_MASK, 0);
    }

    #[test]
    fn seq_rotation_matches_server_formula() {
        let mut s = SeqTracker::default();
        assert_eq!(s.next(), 0);
        s.advance(false); // rotate from 0: (0*0x43d4)%0xFFF1 == 0 → 1
        assert_eq!(s.next(), 1);
        s.advance(false); // (1*0x43d4)%0xFFF1
        assert_eq!(s.next(), 0x43d4u16);
        let mut lin = SeqTracker { next: 7 };
        lin.advance(true);
        assert_eq!(lin.next(), 8);
    }

    #[test]
    fn frame_len_includes_checksum() {
        let k = CipherKey(0x1236_3548);
        let f = frame(k, 0, 0, &[0, 0]);
        // 2 seq + 2 type + 2 len + 3 wire (2 payload + 1 ck)
        assert_eq!(f.len(), 9);
        assert_eq!(u16::from_be_bytes([f[4], f[5]]), 3); // NOT 2
    }

    /// Build a ByondSession around an in-process socket pair (the peer end is
    /// returned separately) — used to test EOF/close handling without a server.
    fn session_with_peer() -> (ByondSession, TcpStream) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        // connect() must not run after a blocking accept() — do it on a thread.
        let connector = std::thread::spawn(move || TcpStream::connect(addr).unwrap());
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
        let peer = connector.join().unwrap();
        (
            ByondSession {
                stream,
                key: CipherKey(0x1236_3548),
                seq: SeqTracker::with_pad(0),
                server_version: 516,
                rx: Vec::new(),
                closed: false,
                wide: false,
                knows_numbers: false,
                proof: None,
                early: Default::default(),
            },
            peer,
        )
    }

    #[test]
    fn pump_reports_eof_and_sets_closed() {
        let (mut s, peer) = session_with_peer();
        // Quiet peer: pump is Ok(0) and closed stays false.
        assert_eq!(s.pump().unwrap(), 0);
        assert!(!s.closed, "a quiet connection is not closed");
        // Peer goes away: pump sees EOF, sets closed, and stays Ok(0).
        drop(peer);
        assert_eq!(s.pump().unwrap(), 0);
        assert!(s.closed, "EOF must set closed");
        // Sticky: further pumps keep it set.
        let _ = s.pump();
        assert!(s.closed);
    }

    #[test]
    fn buffered_frames_decode_after_close() {
        let (mut s, mut peer) = session_with_peer();
        // A real encrypted frame arrives, then the peer closes.
        let f = frame(s.key, 0, 0x27, b"hi\n");
        // strip the TX seq field: s2c frames are [type][len][wire]
        peer.write_all(&f[2..]).unwrap();
        peer.flush().unwrap();
        drop(peer);
        // first pump gets the bytes AND the EOF in one pass
        let _ = s.pump();
        assert!(s.closed);
        // the buffered frame still decodes (close does not lose data)
        let m = s.recv_frame().unwrap().expect("buffered frame");
        assert_eq!(m.type_, 0x27);
        assert_eq!(m.payload, b"hi\n");
        assert!(s.recv_frame().unwrap().is_none());
    }

    #[test]
    fn send_on_dead_peer_errors_and_marks_closed() {
        let (mut s, peer) = session_with_peer();
        drop(peer);
        // give the RST time to land so the write fails locally
        let _ = s.pump();
        let mut errored = false;
        for _ in 0..5 {
            if s.send(0, &[0, 0]).is_err() {
                errored = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
            let _ = s.pump();
        }
        assert!(errored, "send to a dead peer must error");
        assert!(s.closed, "a failed send marks the session closed");
    }

    /// A server on the hub: it asks for proof, changes the cipher when it has it, and only then begins.
    #[test]
    fn account_with_proof() {
        use crate::hub::tests::{fake, key, vouching};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap();
        let who = crate::identity::Identity::from_seed(3);
        let server = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let read = |s: &mut TcpStream, head: usize| {
                let mut h = vec![0; head];
                s.read_exact(&mut h).unwrap();
                let mut b = vec![0; u16::from_be_bytes([h[head - 2], h[head - 1]]) as usize];
                s.read_exact(&mut b).unwrap();
                (u16::from_be_bytes([h[head - 4], h[head - 3]]), b)
            };
            let say = |s: &mut TcpStream, k: CipherKey, t: u16, b: &[u8]| s.write_all(&frame(k, 0, t, b)[2..]).unwrap();
            let (_, hello) = read(&mut s, 4);
            let k0 = key0(u32::from_le_bytes(hello[8..12].try_into().unwrap()));
            let stop = |add: u32| 0u32.wrapping_sub(add).to_le_bytes();
            let hi = [&516u32.to_le_bytes()[..], &490u32.to_le_bytes(), &[1, 1, 1], &stop(SPIN_A_ADD), &0x419f_8644u32.to_le_bytes(), &stop(SPIN_B_ADD)].concat();
            say(&mut s, k0, 1, &hi);
            let k = CipherKey(k0.0.wrapping_add(0x419f_8644));
            let (t, login) = read(&mut s, 6);
            let login = cipher::decrypt(k, &login).unwrap();
            let number = u32::from_le_bytes(login[login.len() - 27..][..4].try_into().unwrap());
            assert_eq!((t, &login[2..18]), (0x1a, &b"Some One and thi"[..]));
            assert_eq!(login, key().login(&who, number));
            assert_ne!(number, 0);
            say(&mut s, k, PROOF_WANTED, &[0]);
            let (t, proof) = read(&mut s, 6);
            assert_eq!((t, cipher::decrypt(k, &proof).unwrap()), (PROOF, vec![0, 0xef, 0xcd, 0xab, 0x89]));
            say(&mut s, k, PROOF, &[]);
            // The digits only the client and the hub know here: the first thing it says tells whether it changed.
            say(&mut s, k, 0x99, b"old key");
            let (_, b) = read(&mut s, 6);
            assert!(cipher::decrypt(k, &b).is_none_or(|b| b != b"hello"));
        });
        let (hub, vouched) = fake(77, 5, vouching(77, "89abcdef"));
        let mut c = ByondSession::connect_native(at, nonce(), 0).unwrap();
        // 0x99 comes under the old key, which is wrong by then.
        let told = c.login_account(crate::hub::Voucher { key: key(), hub }, &who);
        assert!(matches!(told, Err(ConnectError::Handshake(HandshakeError::DecryptFailed))), "{told:?}");
        c.closed = false;
        c.send(5, b"hello").unwrap();
        server.join().unwrap();
        vouched.join().unwrap();
    }
}
