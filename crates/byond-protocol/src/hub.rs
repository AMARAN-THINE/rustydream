//! BYOND's hub, for the two things a player needs it for: to sign in, and to prove to a server that the sign-in is real.
//! One short connection each time, and only when the player signs in or a server they join asks.
//!
//! The hub's own protocol has no encryption. Whoever can listen on the way sees hashes of the password that can be guessed
//! back; BYOND's own client sends the same. A password used nowhere else is the only remedy.
//!
//! The conversation is from fugue (Unlicense, commit 5a1db95): `pager/signin.cpp`, `pager/hubcert.cpp`, `pager/hublink.cpp`.
use crate::account::{self, Hashes, Key};
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

pub const ADDRESS: &str = "hub.byond.com:6001";
const PATIENCE: Duration = Duration::from_secs(15);

const CHALLENGE: u16 = 0x42;
const REPLY: u16 = 0x43;
const HELLO: u16 = 0xdb;
const KEY: u16 = 0x88;
const CERTIFICATE: u16 = 0x1c;

#[derive(Debug, PartialEq, Eq)]
pub enum HubError {
    Unreachable(String),
    /// It hung up, or said something else.
    NoAnswer(String),
    WrongPassword,
    Refused(String),
    BadKey(&'static str),
    /// Asked too often; that long to wait.
    TooSoon(Duration),
}

impl std::fmt::Display for HubError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            HubError::Unreachable(e) => write!(f, "BYOND cannot be reached ({e})"),
            HubError::NoAnswer(e) => write!(f, "BYOND did not answer ({e})"),
            HubError::WrongPassword => write!(f, "wrong name or password"),
            HubError::Refused(e) => write!(f, "BYOND refused: {e}"),
            HubError::BadKey(e) => write!(f, "BYOND's answer cannot be read: {e}"),
            HubError::TooSoon(t) => write!(f, "asked BYOND too often, again in {} s", t.as_secs() + 1),
        }
    }
}

impl std::error::Error for HubError {}

pub(crate) fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut b = [0; N];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// A number that stands for this installation, for [`sign_in`]: 24 hex digits, to be drawn once and kept.
pub fn installation() -> io::Result<String> {
    Ok(hex(&random::<12>()?))
}

struct Link {
    stream: TcpStream,
    until: Instant,
    /// What it scrambles with this time.
    number: u32,
    challenge: Vec<u8>,
}

impl Link {
    fn open(address: &str) -> Result<Link, HubError> {
        let away = |e: io::Error| HubError::Unreachable(e.to_string());
        let until = Instant::now() + PATIENCE;
        let mut last = HubError::Unreachable("no address".into());
        for a in address.to_socket_addrs().map_err(away)? {
            match TcpStream::connect_timeout(&a, until.saturating_duration_since(Instant::now()).max(Duration::from_millis(1))) {
                Ok(stream) => {
                    let mut l = Link { stream, until, number: 0, challenge: vec![] };
                    let (kind, body) = l.read()?;
                    if kind != CHALLENGE || body.len() < 16 {
                        return Err(HubError::NoAnswer(format!("a greeting of kind {kind:#x}")));
                    }
                    l.number = u32::from_le_bytes(body[12..16].try_into().unwrap());
                    l.challenge = body;
                    return Ok(l);
                }
                Err(e) => last = away(e),
            }
        }
        Err(last)
    }

    fn time(&self) -> Result<Duration, HubError> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() { Err(HubError::NoAnswer("no time left".into())) } else { Ok(left) }
    }

    fn send(&mut self, kind: u16, body: &[u8]) -> Result<(), HubError> {
        let frame = [&kind.to_be_bytes(), &(body.len() as u16).to_be_bytes(), body].concat();
        let left = self.time()?;
        self.stream.set_write_timeout(Some(left)).and_then(|()| self.stream.write_all(&frame)).map_err(|e| HubError::NoAnswer(e.to_string()))
    }

    fn fill(&mut self, mut b: &mut [u8]) -> Result<(), HubError> {
        while !b.is_empty() {
            let left = self.time()?;
            match self.stream.set_read_timeout(Some(left)).and_then(|()| self.stream.read(b)) {
                Ok(0) => return Err(HubError::NoAnswer("it hung up".into())),
                Ok(n) => b = &mut b[n..],
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(HubError::NoAnswer(e.to_string())),
            }
        }
        Ok(())
    }

    fn read(&mut self) -> Result<(u16, Vec<u8>), HubError> {
        let mut h = [0; 4];
        self.fill(&mut h)?;
        let mut body = vec![0; u16::from_be_bytes([h[2], h[3]]) as usize];
        self.fill(&mut body)?;
        Ok((u16::from_be_bytes([h[0], h[1]]), body))
    }

    /// BYOND 516.1684, as the game's own hello says too.
    fn hello(&mut self) -> Result<(), HubError> {
        self.send(HELLO, &[2, 0, 1, 0, 4, 2, 0x94, 6, 0])
    }
}

/// A [`REPLY`]: a number, and a text up to a nought. The sum behind it is not looked at.
fn reply(mut body: Vec<u8>, key: u32) -> (u8, String) {
    body.pop();
    account::unscramble(&mut body, key);
    let text = body.get(1..).unwrap_or(&[]).split(|c| *c == 0).next().unwrap_or(&[]);
    (body.first().copied().unwrap_or(0), String::from_utf8_lossy(text).into_owned())
}

/// Trade a name and password for the account's key.
pub fn sign_in(address: &str, name: &str, password: &str, installation: &str) -> Result<Key, HubError> {
    let hashes = Hashes::new(password);
    let mut hub = Link::open(address)?;
    hub.hello()?;
    let mut ask = format!("{}\0dantom\0{};{}\0", name.trim(), hashes.new, hashes.old).into_bytes();
    ask.extend(2u32.to_le_bytes());
    ask.extend(installation.as_bytes());
    ask.push(0);
    account::seal(&mut ask, hub.number);
    hub.send(KEY, &ask)?;
    loop {
        match hub.read()? {
            (KEY, mut body) => {
                account::unscramble(&mut body, hub.number);
                if body.first() != Some(&1) {
                    return Err(HubError::WrongPassword);
                }
                return Key::from_block(&String::from_utf8_lossy(&body[1..]), &hashes).map_err(HubError::BadKey);
            }
            (REPLY, body) => {
                let (code, text) = reply(body, hub.number);
                return Err(HubError::Refused(format!("{text} ({code})")));
            }
            _ => {}
        }
    }
}

/// How we are known to one server for one connection: a number that the login carries, and digits that the cipher changes by
/// once the hub has vouched for us. BYOND's client keeps both for 30 days; new ones each time work as well and tell less.
#[derive(Clone)]
pub struct Certificate {
    pub number: u32,
    pub digits: String,
}

impl Certificate {
    pub fn new() -> io::Result<Certificate> {
        let b = random::<16>()?;
        let n = |i: usize| (u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) & 0x7fff_ffff).max(1);
        Ok(Certificate { number: n(0), digits: format!("03{:08x}{:08x}{:08x}", n(4), n(8), n(12)) })
    }
}

/// Our side of the hub's challenge, and what it then scrambles with. `pad` is 2 to 11 random numbers.
fn answer(challenge: u32, us: &str, key: &Key, pad: &[u32]) -> (Vec<u8>, u32) {
    let mut b: Vec<u8> = pad.iter().flat_map(|p| p.to_le_bytes()).collect();
    account::seal(&mut b, key.inner);
    b.extend(us.as_bytes());
    b.push(0);
    [us.len() as u32 + 1, 1, key.install, 516].iter().for_each(|n| b.extend(n.to_le_bytes()));
    account::seal(&mut b, challenge);
    (b, pad.iter().fold(challenge, |s, p| s.wrapping_add(*p)))
}

/// Ask the hub to vouch for us: what a server then takes as the answer to its question.
pub fn vouch(address: &str, key: &Key, cert: &Certificate) -> Result<Vec<u8>, HubError> {
    let mut hub = Link::open(address)?;
    let no = |e: io::Error| HubError::Unreachable(e.to_string());
    let pad = random::<44>().map_err(no)?;
    let pad: Vec<u32> = pad.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
    let (ours, scrambled) = answer(hub.number, &hex(&random::<16>().map_err(no)?), key, &pad[..2 + pad[10] as usize % 9]);
    let mut ask = cert.number.to_le_bytes().to_vec();
    ask.extend(cert.digits.as_bytes());
    ask.push(0);
    account::seal(&mut ask, scrambled);
    hub.hello()?;
    hub.send(0xee, &[])?;
    hub.send(CHALLENGE, &ours)?;
    hub.send(CERTIFICATE, &ask)?;
    hub.send(0xa3, &[0])?;
    loop {
        match hub.read()? {
            (REPLY, body) => {
                let (code, text) = reply(body, scrambled);
                let token = u32::from_str_radix(&text, 16).ok().filter(|_| code >= 1 && !text.starts_with('+'));
                let token = token.ok_or_else(|| HubError::Refused(format!("{text} ({code})")))?;
                return Ok([&[0], &token.to_le_bytes()[..]].concat());
            }
            (0x7b | 0xa2, _) => {}
            (kind, _) => return Err(HubError::NoAnswer(format!("kind {kind:#x}"))),
        }
    }
}

/// Not more often than every 5 seconds, and twice as long after each failure, whatever servers ask and whoever tries again.
struct Gate {
    next: Option<Instant>,
    gap: Duration,
}

const GAP: Duration = Duration::from_secs(5);
static GATE: Mutex<Gate> = Mutex::new(Gate { next: None, gap: GAP });

impl Gate {
    fn pass(&mut self, now: Instant) -> Result<(), HubError> {
        match self.next {
            Some(t) if t > now => Err(HubError::TooSoon(t - now)),
            _ => Ok(self.next = Some(now + self.gap)),
        }
    }

    fn went(&mut self, well: bool) {
        self.gap = if well { GAP } else { (self.gap * 2).min(Duration::from_secs(300)) };
    }
}

/// What a session needs to answer when the server asks for proof.
#[derive(Clone)]
pub struct Voucher {
    pub key: Key,
    pub hub: String,
}

impl Voucher {
    /// [`vouch`] on a thread of its own.
    pub(crate) fn ask(&self, cert: &Certificate) -> mpsc::Receiver<Result<Vec<u8>, HubError>> {
        let (give, given) = mpsc::channel();
        let (me, cert) = (self.clone(), cert.clone());
        std::thread::spawn(move || {
            let mut pass = GATE.lock().unwrap().pass(Instant::now());
            // Somebody who comes right back waits a moment.
            if let Err(HubError::TooSoon(t)) = pass {
                if t <= GAP {
                    std::thread::sleep(t);
                    pass = GATE.lock().unwrap().pass(Instant::now());
                }
            }
            let got = pass.and_then(|()| {
                let got = vouch(&me.hub, &me.key, &cert);
                GATE.lock().unwrap().went(got.is_ok());
                got
            });
            let _ = give.send(got);
        });
        given
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::net::TcpListener;

    type Frame = (u16, Vec<u8>);

    /// A hub of our own that greets, lets `serve` answer, and gives back all it was told.
    pub(crate) fn fake(number: u32, frames: usize, serve: impl FnOnce(&[Frame]) -> Vec<Frame> + Send + 'static) -> (String, std::thread::JoinHandle<Vec<Frame>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap().to_string();
        let t = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut greeting = vec![0x30; 12];
            greeting.extend(number.to_le_bytes());
            greeting.extend([0; 4]);
            let send = |s: &mut TcpStream, (k, b): Frame| s.write_all(&[&k.to_be_bytes()[..], &(b.len() as u16).to_be_bytes(), &b].concat()).unwrap();
            send(&mut s, (CHALLENGE, greeting));
            let mut link = Link { stream: s.try_clone().unwrap(), until: Instant::now() + PATIENCE, number: 0, challenge: vec![] };
            let got: Vec<Frame> = (0..frames).map(|_| link.read().unwrap()).collect();
            serve(&got).into_iter().for_each(|f| send(&mut s, f));
            got
        });
        (at, t)
    }

    pub(crate) fn said(mut b: Vec<u8>, key: u32) -> Vec<u8> {
        account::seal(&mut b, key);
        b
    }

    pub(crate) fn key() -> Key {
        let h = Hashes::new("correct horse");
        Key::from_block(&account::tests::block("Some One", b"Some One and thirteen", (0x26_2781, 0x1bad_b002), &h), &h).unwrap()
    }

    #[test]
    fn signing_in() {
        const N: u32 = 0x5a17_c0de;
        let (at, hub) = fake(N, 2, |_| {
            let b = account::tests::block("Some One", b"Some One and thirteen", (0x26_2781, 0x1bad_b002), &Hashes::new("correct horse"));
            vec![(0x7b, vec![1]), (KEY, said([&[1], b.as_bytes(), &[0]].concat(), N))]
        });
        assert_eq!(sign_in(&at, " some one ", "correct horse", "0123456789abcdef01234567").unwrap(), key());
        let mut got = hub.join().unwrap();
        account::unscramble(&mut got[1].1, N);
        let asked = String::from_utf8_lossy(&got[1].1).into_owned();
        assert!(asked.starts_with("some one\0dantom\0") && asked.contains("0123456789abcdef01234567") && !asked.contains("horse"), "{asked:?}");

        let (at, _hub) = fake(N, 2, |_| vec![(KEY, said(vec![0, 0], N))]);
        assert_eq!(sign_in(&at, "x", "y", ""), Err(HubError::WrongPassword));
        let (at, _hub) = fake(N, 2, |_| vec![(REPLY, said(b"\x07try later\0".to_vec(), N))]);
        assert_eq!(sign_in(&at, "x", "y", ""), Err(HubError::Refused("try later (7)".into())));
        let (at, _hub) = fake(N, 2, |_| vec![]);
        assert!(matches!(sign_in(&at, "x", "y", ""), Err(HubError::NoAnswer(_))));
        let nobody = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
        assert!(matches!(sign_in(&nobody, "x", "y", ""), Err(HubError::Unreachable(_))));
    }

    /// Reads our answer as the hub must, and vouches with `token` if all is right.
    pub(crate) fn vouching(number: u32, token: &'static str) -> impl FnOnce(&[Frame]) -> Vec<Frame> {
        move |got| {
            assert_eq!(got.iter().map(|f| f.0).collect::<Vec<_>>(), [HELLO, 0xee, CHALLENGE, CERTIFICATE, 0xa3]);
            let mut b = got[2].1.clone();
            let sum = b.pop().unwrap();
            assert_eq!(account::unscramble(&mut b, number), sum);
            // Pad, its sum, 32 letters and a nought, four numbers.
            let n = b.len() - 16 - 33 - 1;
            let (pad, rest) = b.split_at_mut(n);
            assert_eq!(account::unscramble(pad, key().inner), rest[0]);
            assert_eq!(rest[34..], [33u32, 1, key().install, 516].map(u32::to_le_bytes).concat());
            let scrambled = pad.chunks_exact(4).fold(number, |s, p| s.wrapping_add(u32::from_le_bytes(p.try_into().unwrap())));
            let mut ask = got[3].1.clone();
            let sum = ask.pop().unwrap();
            assert_eq!(account::unscramble(&mut ask, scrambled), sum);
            assert_eq!((ask.len(), &ask[4..6]), (4 + 26 + 1, &b"03"[..]));
            vec![(0x7b, vec![1]), (0xa2, vec![0; 3]), (REPLY, said([&[1], token.as_bytes(), &[0]].concat(), scrambled))]
        }
    }

    #[test]
    fn being_vouched_for() {
        let cert = Certificate::new().unwrap();
        let (at, hub) = fake(0x1234_5678, 5, vouching(0x1234_5678, "89abcdef"));
        assert_eq!(vouch(&at, &key(), &cert).unwrap(), [0, 0xef, 0xcd, 0xab, 0x89]);
        hub.join().unwrap();
        let (at, _hub) = fake(1, 5, vouching(1, "not you"));
        assert_eq!(vouch(&at, &key(), &cert), Err(HubError::Refused("not you (1)".into())));
    }

    #[test]
    fn not_too_often() {
        let (now, mut g) = (Instant::now(), Gate { next: None, gap: GAP });
        assert_eq!((g.pass(now), g.pass(now)), (Ok(()), Err(HubError::TooSoon(GAP))));
        assert_eq!(g.pass(now + GAP), Ok(()));
        (0..20).for_each(|_| g.went(false));
        assert_eq!(g.gap, Duration::from_secs(300));
        g.went(true);
        assert_eq!(g.gap, GAP);
    }
}
