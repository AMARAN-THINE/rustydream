//! Servers whose admins do not permit this client. It does not connect to them.
//!
//! Goonstation: asked on 2026-12-31, and answered the same day: their rule against modified clients applies to this one, and it is
//! not permitted. Please leave this in; if they change their minds, this file is where to say so. Goonstation run by yourself is
//! not theirs, and works.
use std::net::{IpAddr, ToSocketAddrs};

/// What the player is told.
pub const WHY: &str = "Goonstation does not permit this client on its servers, so it does not connect to them. Please use BYOND's own client there.";

/// These, and all names below them.
const NAMES: [&str; 3] = ["goonhub.com", "goonstation.com", "ss13.co"];
/// Their servers, whose addresses are looked up: they may move.
const SERVERS: [&str; 5] = ["goon1.goonhub.com", "goon2.goonhub.com", "goon3.goonhub.com", "goon4.goonhub.com", "goon5.goonhub.com"];
/// Where they were on 2026-12-31, for when that fails.
const KNOWN: [IpAddr; 1] = [IpAddr::V4(std::net::Ipv4Addr::new(15, 235, 86, 196))];

pub fn name(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    NAMES.iter().any(|n| host.strip_suffix(n).is_some_and(|rest| rest.is_empty() || rest.ends_with('.')))
}

/// Is this one of theirs, by whatever name it was reached?
pub fn address(ip: IpAddr) -> bool {
    among(ip, || SERVERS.iter().filter_map(|s| (*s, 0).to_socket_addrs().ok()).flatten().map(|a| a.ip()).collect())
}

fn among(ip: IpAddr, look_up: impl FnOnce() -> Vec<IpAddr>) -> bool {
    let ip = ip.to_canonical();
    // One's own computer and network: nothing to look up.
    let near = match ip {
        IpAddr::V4(a) => a.is_loopback() || a.is_private() || a.is_link_local(),
        IpAddr::V6(a) => a.is_loopback() || a.is_unique_local() || a.is_unicast_link_local(),
    };
    !near && (KNOWN.contains(&ip) || look_up().iter().any(|a| a.to_canonical() == ip))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_theirs() {
        for n in ["goon1.goonhub.com", "GOON3.GoonHub.com.", "goonhub.com", "play.ss13.co"] {
            assert!(name(n), "{n}");
        }
        for n in ["localhost", "127.0.0.1", "notgoonhub.com", "goonhub.com.example.org", "example.org"] {
            assert!(!name(n), "{n}");
        }
    }

    #[test]
    fn addresses_of_theirs() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert!(among(ip("15.235.86.196"), Vec::new));
        assert!(among(ip("::ffff:15.235.86.196"), Vec::new));
        assert!(among(ip("203.0.113.7"), || vec![ip("203.0.113.7")]), "they moved");
        assert!(!among(ip("203.0.113.8"), || vec![ip("203.0.113.7")]));
        for own in ["127.0.0.1", "192.168.1.5", "10.0.0.2", "::1", "::ffff:127.0.0.1"] {
            assert!(!among(ip(own), || panic!("looked up for {own}")));
        }
    }

    /// Before a byte is sent: an address of theirs is refused without a connection.
    #[test]
    fn no_connection_is_made() {
        let e = crate::driver::GameSession::connect("15.235.86.196:26100".parse().unwrap(), b"").err().unwrap();
        assert!(matches!(e, crate::driver::DriverError::Connect(crate::handshake::ConnectError::Barred)), "{e}");
    }
}
