//! Raw TCP session against a DreamDaemon, for protocol experiments.

use std::io::{Read, Write};
use std::net::{TcpStream, SocketAddr};
use std::time::Duration;

pub struct Session {
    pub stream: TcpStream,
    pub rx: Vec<u8>,
}

impl Session {
    pub fn connect(addr: SocketAddr) -> std::io::Result<Session> {
        if crate::barred::address(addr.ip()) {
            return Err(std::io::Error::other(crate::barred::WHY));
        }
        let stream = TcpStream::connect(addr)?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        Ok(Session { stream, rx: Vec::new() })
    }

    pub fn send(&mut self, data: &[u8]) -> std::io::Result<()> {
        self.stream.write_all(data)?;
        self.stream.flush()
    }

    /// Read whatever the server has; returns bytes read.
    pub fn pump(&mut self) -> std::io::Result<usize> {
        let mut buf = [0u8; 65536];
        let mut total = 0;
        loop {
            match self.stream.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    self.rx.extend_from_slice(&buf[..n]);
                    total += n;
                    if total == 0 {
                        break;
                    }
                }
            }
        }
        Ok(total)
    }
}
