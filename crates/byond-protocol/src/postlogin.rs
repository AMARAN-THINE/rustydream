//! Post-login connection flow (BYOND 516.1694) — live-verified against
//! DreamDaemon 516.1694 with a Python replica and cross-checked against a
//! real Windows BYOND 514 client capture (decrypting MITM proxy).
//!
//! # Flow
//!
//! ```text
//! C 0x1a  login (see crate::login)          -> S burst1: 0x3b 0xef 0x0e [0x6a] 0xcd
//! C 0x3c  rsc fetch, EMPTY payload          -> S 0x9f resource announcement(s)
//! C 0x9f  rsc ack (optional)                -> S 0x9f resource data (real client)
//! C 0xb7  READY (empty payload)             -> S burst2: world init (see below)
//! C 0x0b  u32le 1                           -> S 0x6e (or 0x09 ref info)
//! C 0x0d  7f 00                             -> (silent)
//! C 0x19  empty                             -> S 0x18 empty
//! ```
//!
//! Notes:
//! - **0x3c must have an EMPTY payload.** The real client sends `00 00 00 00`
//!   and it works, but against our test world a 4-byte payload triggers a
//!   type-0 `02 00` frame and connection close (rsc handler 0x35a460 close
//!   paths). Empty payload gets the 0x9f announcement and stays connected.
//! - **0xb7 with empty payload is the "ready" trigger** that starts world
//!   streaming.
//! - **Map/atom datum frames only stream if the mob's view is non-empty.**
//!   The client mob spawns at (0,0,0) by default; a world whose map starts
//!   at z>=1 (dmm coords minimum is 1) leaves it in nullspace and burst2
//!   contains no 0x26 turf frames.
//! - Every TX frame consumes one seq from the server's expected chain
//!   (hello pad seeds it; see `crate::handshake::seq_rotate`).
//!
//! # burst2 frame inventory (test world, 10x10 map)
//!
//! | type | payload |
//! |------|---------|
//! | 0x37 | `[u32le fps][u32le fps]` (100,100) |
//! | 0xc8 | `[u16le icon_w][u16le icon_h][u32le ?]` (32,32,0) |
//! | 0x3e | 6x u16le map/view params (scales with map size) |
//! | 0x8d | empty |
//! | 0xaf | `[u32le 0]` |
//! | 0x72 | world info (see `WorldInfo`) |
//! | 0x71 | `[u32le 1]` |
//! | 0x27 | output message: text + `\n\0` (see `OutputMessage`) |
//! | 0x26 | datum frame (see `DatumHeader`) — mob, client, turfs, area, obj |
//! | 0x09 | ref info `[u32le 1][u32le ref][u8]` |
//! | 0x38 | `[u32le ?][u64le 0]` (12-13 bytes) |
//! | 0x61 | 28 bytes, two `[u32le 0][u16le ?][u16le ?][u32le -1][u32le n]`-ish groups |
//! | 0x20 | 19 bytes: `[u32le ref][u32le -1][u32le n][u32le 1][...]` |
//! | 0x08 | packed atom list (118 bytes for 100-turf view) |
//! | 0x07 | packed icon/state list (181 bytes) |
//! | 0x76 | client.screen (see `view`) |
//! | 0x6a | misc trailing config (26 bytes here) |

/// Frame type constants observed server→client in burst1/burst2.
pub mod s2c {
    pub const TOPIC_TREE: u16 = 0x3b;
    pub const EF: u16 = 0xef;
    pub const PRE_CODE_WORLD: u16 = 0x0e;
    /// Empty: a new world has started, log in again.
    pub const REBOOT: u16 = 0x1e;
    pub const SIX_SIX: u16 = 0x6a;
    pub const CD: u16 = 0xcd;
    pub const RSC_ANNOUNCE: u16 = 0x9f;
    pub const FPS: u16 = 0x37;
    pub const ICON_SIZE: u16 = 0xc8;
    pub const MAP_PARAMS: u16 = 0x3e;
    pub const EIGHT_D: u16 = 0x8d;
    pub const AF: u16 = 0xaf;
    pub const WORLD_INFO: u16 = 0x72;
    pub const SEVENTY_ONE: u16 = 0x71;
    pub const OUTPUT: u16 = 0x27;
    /// Verb definition, see [`crate::command::VerbDef`].
    pub const VERB_DEF: u16 = 0x11;
    pub const DATUM: u16 = 0x26;
    pub const REF_INFO: u16 = 0x09;
    pub const THIRTY_EIGHT: u16 = 0x38;
    pub const SIXTY_ONE: u16 = 0x61;
    pub const TWENTY: u16 = 0x20;
    pub const EIGHT: u16 = 0x08;
    pub const SCREEN: u16 = 0x76;
    pub const SEVEN: u16 = 0x07;
    pub const SIX_E: u16 = 0x6e; // reply to 0x0b
    pub const EIGHTEEN: u16 = 0x18; // reply to 0x19
}

/// Frame types sent client→server in the standard flow.
pub mod c2s {
    pub const LOGIN: u16 = 0x1a;
    pub const RSC_FETCH: u16 = 0x3c;
    pub const RSC_ACK: u16 = 0x9f;
    pub const READY: u16 = 0xb7;
    pub const INFO_REQ: u16 = 0x0b;
    pub const PING: u16 = 0x0d;
    pub const FINAL: u16 = 0x19;
    /// Command frame: moves, verbs, clicks. See [`crate::command`].
    pub const INPUT: u16 = 0x02;
}

/// BYOND direction bitmask values (the `dir` var domain).
pub mod dir {
    pub const NORTH: u16 = 1;
    pub const SOUTH: u16 = 2;
    pub const EAST: u16 = 4;
    pub const WEST: u16 = 8;
    pub const NORTHEAST: u16 = 5;
    pub const SOUTHEAST: u16 = 6;
    pub const SOUTHWEST: u16 = 9;
    pub const NORTHWEST: u16 = 10;
}

/// c2s 0x02 movement frame plaintext (grammar solved 2026-12-25 against
/// DreamDaemon with XTEST arrow-key injection into the official wine client):
///
/// `[u16 A=0][u16 B=dir][u8 C=0][u32 D=0xffff][u8 N=0]`
///
/// * A — sub-frame kind selector; 0 = plain control frame (dispatch table in
///   libbyond 0x34b6b0 switches on this).
/// * B — BYOND dir bitmask ([`dir`] constants; N=1 S=2 E=4 W=8). Verified
///   live: B=1 → server called `mob/Move((3,4), 1)` etc. for all four arrows.
/// * C, D — a null reference (type 0). See [`crate::command`] for the full frame.
/// * N — number of trailing submessages (0 for movement).
///
/// One frame per discrete movement intent; holding a key generates repeats
/// client-side (not verified for interval).
pub fn move_input(d: u16) -> Vec<u8> {
    let mut p = Vec::with_capacity(10);
    p.extend_from_slice(&0u16.to_le_bytes()); // A
    p.extend_from_slice(&d.to_le_bytes()); // B = dir
    p.push(0); // C = no key event
    p.extend_from_slice(&0xffffu32.to_le_bytes()); // D = no key
    p.push(0); // N = no submessages
    p
}

/// Payload for the rsc-fetch frame. MUST be empty (see module docs).
pub fn rsc_fetch() -> Vec<u8> {
    Vec::new()
}

/// Payload for the ready frame. MUST be empty.
pub fn ready() -> Vec<u8> {
    Vec::new()
}

/// Payload for 0x0b (info request); the real client sends u32le 1.
pub fn info_request(id: u32) -> Vec<u8> {
    id.to_le_bytes().to_vec()
}

/// 0x0b payload as a list of u32le values. The official client's final
/// pre-input 0x0b was captured as `[1, 2]` (relayE 2026-12-25); earlier
/// captures showed `[1..N]` variants.
pub fn info_request_list(ids: &[u32]) -> Vec<u8> {
    let mut p = Vec::with_capacity(ids.len() * 4);
    for i in ids {
        p.extend_from_slice(&i.to_le_bytes());
    }
    p
}

/// Payload for 0x0d; captured as `7f 00` from the real client.
pub fn ping() -> Vec<u8> {
    vec![0x7f, 0x00]
}

/// Parse a 0x27 output-message frame: text bytes terminated by `\0`
/// (the world appends `\n` before the NUL).
pub fn output_message(payload: &[u8]) -> Option<&str> {
    let end = payload.iter().position(|&b| b == 0)?;
    std::str::from_utf8(&payload[..end]).ok()
}

/// Header of a 0x26 datum frame: `[u32le ref][instance-name NUL][var stream...]`.
///
/// The full var-stream grammar is decoded in [`crate::datum`] (use
/// `datum::parse` on the whole payload); this type only splits the prefix.
#[derive(Debug, Clone)]
pub struct DatumHeader<'a> {
    pub reference: u32,
    pub type_name: &'a str,
    pub var_stream: &'a [u8],
}

impl<'a> DatumHeader<'a> {
    pub fn parse(payload: &'a [u8]) -> Option<DatumHeader<'a>> {
        if payload.len() < 4 {
            return None;
        }
        let reference = u32::from_le_bytes(payload[0..4].try_into().unwrap());
        let rest = &payload[4..];
        let end = rest.iter().position(|&b| b == 0)?;
        let type_name = std::str::from_utf8(&rest[..end]).ok()?;
        Some(DatumHeader {
            reference,
            type_name,
            var_stream: &rest[end + 1..],
        })
    }
}

/// Parse a 0x09 ref-info frame: `[u32le count?][u32le ref][u8 flags]`
/// (observed `01 00 00 00 05 00 00 00 00`).
pub fn ref_info(payload: &[u8]) -> Option<(u32, u32, u8)> {
    if payload.len() < 9 {
        return None;
    }
    Some((
        u32::from_le_bytes(payload[0..4].try_into().unwrap()),
        u32::from_le_bytes(payload[4..8].try_into().unwrap()),
        payload[8],
    ))
}

/// Parsed 0x72 world-info frame (test-world capture):
///
/// ```text
/// [world name NUL][game dir NUL][8 zero bytes][u32le address?][u32le ?]
/// [map name NUL][u16le ver][u32le ?][u32le ?][rsc md5 NUL][u16le ?]
/// ```
#[derive(Debug, Clone)]
pub struct WorldInfo {
    pub name: String,
    pub game_dir: String,
    pub map_name: String,
    pub rsc_md5: String,
}

fn cstr<'a>(p: &'a [u8], off: &mut usize) -> Option<&'a str> {
    let end = p[*off..].iter().position(|&b| b == 0)? + *off;
    let s = std::str::from_utf8(&p[*off..end]).ok()?;
    *off = end + 1;
    Some(s)
}

impl WorldInfo {
    pub fn parse(payload: &[u8]) -> Option<WorldInfo> {
        let mut off = 0usize;
        let name = cstr(payload, &mut off)?.to_string();
        let game_dir = cstr(payload, &mut off)?.to_string();
        // 8 zero bytes + u32le time + u32le ?
        if off + 16 > payload.len() {
            return None;
        }
        off += 16;
        let map_name = cstr(payload, &mut off)?.to_string();
        // 3x u32le (ver 0x204 + two small values)
        if off + 12 > payload.len() {
            return None;
        }
        off += 12;
        let rsc_md5 = cstr(payload, &mut off)?.to_string();
        Some(WorldInfo {
            name,
            game_dir,
            map_name,
            rsc_md5,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_output_message() {
        let p = b"Welcome to the test world\n\0";
        assert_eq!(output_message(p), Some("Welcome to the test world\n"));
    }

    #[test]
    fn parse_output_message_say_reply() {
        // Captured verbatim from DreamDaemon 516.1694 (re/chatworld, port
        // 51832, 2026-12-30): the 0x27 reply to a `say "fixture bytes`
        // command frame.
        let p: &[u8] = b"You say, \"fixture bytes\"\n\0";
        // (raw wire form: 59 6f 75 20 73 61 79 2c 20 22 66 69 78 74 75
        // 72 65 20 62 79 74 65 73 22 0a 00 — identical bytes)
        assert_eq!(output_message(p), Some("You say, \"fixture bytes\"\n"));
    }

    #[test]
    fn parse_datum_header() {
        // captured turf datum frame
        let p: Vec<u8> = {
            let mut v = Vec::new();
            v.extend_from_slice(&2u32.to_le_bytes());
            v.extend_from_slice(b"turf\0");
            v.extend_from_slice(&[0u8; 10]);
            v
        };
        let h = DatumHeader::parse(&p).unwrap();
        assert_eq!(h.reference, 2);
        assert_eq!(h.type_name, "turf");
        assert_eq!(h.var_stream.len(), 10);
    }

    #[test]
    fn parse_world_info() {
        // captured test-world 0x72 frame
        let mut p = Vec::new();
        p.extend_from_slice(b"test\0");
        p.extend_from_slice(b"SR\0");
        p.extend_from_slice(&[0u8; 8]);
        p.extend_from_slice(&0x1a97d7u32.to_le_bytes()); // observed time-ish
        p.extend_from_slice(&0u32.to_le_bytes());
        p.extend_from_slice(b"default\0");
        p.extend_from_slice(&0x204u32.to_le_bytes());
        p.extend_from_slice(&2u32.to_le_bytes());
        p.extend_from_slice(&2u32.to_le_bytes());
        p.extend_from_slice(b"d41d8cd98f00b204e9800998ecf8427e\0");
        p.extend_from_slice(&[2, 2]);
        let w = WorldInfo::parse(&p).unwrap();
        assert_eq!(w.name, "test");
        assert_eq!(w.game_dir, "SR");
        assert_eq!(w.map_name, "default");
        assert_eq!(w.rsc_md5, "d41d8cd98f00b204e9800998ecf8427e");
    }
}
