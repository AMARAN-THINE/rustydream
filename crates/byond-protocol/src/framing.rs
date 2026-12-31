//! BYOND game-port message framing.
//!
//! Wire format (confirmed via libbyond.so 516.1694 static RE + live probing,
//! see ~/ss13re/PROTOCOL.md):
//!
//! ```text
//! [u16be type (<= 1023)][u16be payload_len][payload_len bytes]
//! ```
//!
//! Types above 0x3ff cause the server to close the connection; type 0xe4 is a
//! dedicated close command; 0xa0/0xa1 are login-gated handlers.

/// Maximum valid message type (server rejects anything above this).
pub const MAX_TYPE: u16 = 0x3ff;

/// Message close command type.
pub const TYPE_CLOSE: u16 = 0xe4;

/// A decoded game-port message: type + payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub type_: u16,
    pub payload: Vec<u8>,
}

/// Error returned when framing bytes are invalid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    /// Message type exceeded 0x3ff (server closes connection on this).
    TypeOverflow(u16),
    /// Payload length field exceeds what a u16 length can carry (unreachable
    /// with well-formed senders; kept for symmetry).
    LenOverflow,
}

/// Try to read one framed message from `buf`.
///
/// Returns `Ok(Some((msg, rest)))` on a complete message, `Ok(None)` if more
/// bytes are needed, `Err` for protocol violations.
pub fn take_message(buf: &[u8]) -> Result<Option<(Message, &[u8])>, FrameError> {
    if buf.len() < 4 {
        return Ok(None);
    }
    let type_ = u16::from_be_bytes([buf[0], buf[1]]);
    if type_ > MAX_TYPE {
        return Err(FrameError::TypeOverflow(type_));
    }
    let len = u16::from_be_bytes([buf[2], buf[3]]) as usize;
    if buf.len() < 4 + len {
        return Ok(None);
    }
    Ok(Some((
        Message {
            type_,
            payload: buf[4..4 + len].to_vec(),
        },
        &buf[4 + len..],
    )))
}

/// Wrap a payload in the [u16be type][u16be len] header.
pub fn frame(type_: u16, payload: &[u8]) -> Result<Vec<u8>, FrameError> {
    if type_ > MAX_TYPE {
        return Err(FrameError::TypeOverflow(type_));
    }
    if payload.len() > u16::MAX as usize {
        return Err(FrameError::LenOverflow);
    }
    let mut out = Vec::with_capacity(payload.len() + 4);
    out.extend_from_slice(&type_.to_be_bytes());
    out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let f = frame(0, &[0, 0]).unwrap();
        // Observed server ack shape: 00 00 00 02 00 00
        assert_eq!(f, vec![0x00, 0x00, 0x00, 0x02, 0x00, 0x00]);
        let (msg, rest) = take_message(&f).unwrap().unwrap();
        assert_eq!(msg.type_, 0);
        assert_eq!(msg.payload, vec![0, 0]);
        assert!(rest.is_empty());
    }

    #[test]
    fn max_type_ok_overflow_rejected() {
        assert!(frame(0x3ff, &[]).is_ok());
        assert_eq!(
            frame(0x400, &[]),
            Err(FrameError::TypeOverflow(0x400))
        );
        // bytes 01 00 00 00 → type 256, len 0: valid framing (server RSTs it
        // at the handler level, not the framing level).
        let (msg, _) = take_message(&[0x01, 0x00, 0x00, 0x00]).unwrap().unwrap();
        assert_eq!(msg.type_, 0x100);
        assert_eq!(msg.payload, vec![]);
    }

    #[test]
    fn partial() {
        assert!(take_message(&[0, 0, 0]).unwrap().is_none());
        // declares 6 bytes but only 2 present
        assert!(take_message(&[0, 0, 0, 6, 1, 2]).unwrap().is_none());
    }

    #[test]
    fn payload_too_long() {
        assert!(frame(1, &vec![0; u16::MAX as usize + 1]).is_err());
    }
}
