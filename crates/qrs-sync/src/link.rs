//! Pairing two devices, and the encrypted connection between paired ones.
//!
//! Pairing: one device shows a six-digit code, the other gives it. SPAKE2 turns the code into a strong key on both
//! sides; someone listening learns nothing about the code, and someone guessing gets one guess a try (`service` stops
//! after a few). Over a connection under that key the devices then swap names and a random key of their own, which
//! every later connection uses.
//!
//! Every connection is Noise NNpsk0 (X25519, ChaCha20-Poly1305, BLAKE2s): only a device that has the key can finish
//! the handshake, or read or change what's sent.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use serde_json::{Value, json};
use spake2::{Ed25519Group, Identity, Password, Spake2};

const HELLO: &[u8; 8] = b"qrsync1\n";
const NOISE: &str = "Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s";
/// How long a side waits for the other before giving up on it.
pub const PATIENCE: Duration = Duration::from_secs(30);
/// The most of a message in one sealed frame (Noise's limit less its tag).
const FRAME: usize = 65_535 - 16;
/// The longest message taken (the scores of a big library are a few MB).
const MAX_MESSAGE: usize = 64 << 20;
/// ...and unpacked.
const MAX_UNPACKED: u64 = 512 << 20;

pub type Key = [u8; 32];

#[derive(Clone, Debug, PartialEq)]
pub enum Fault {
    /// The other device didn't take the code (or has none showing).
    WrongCode,
    /// The other device doesn't know this one (any more).
    NotPaired,
    Other(String),
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fault::WrongCode => write!(f, "the code didn't match"),
            Fault::NotPaired => write!(f, "it isn't paired with this device any more"),
            Fault::Other(s) => write!(f, "{s}"),
        }
    }
}

impl From<std::io::Error> for Fault {
    fn from(e: std::io::Error) -> Fault {
        use std::io::ErrorKind::*;
        Fault::Other(match e.kind() {
            WouldBlock | TimedOut => "it stopped answering".into(),
            UnexpectedEof | ConnectionReset | ConnectionAborted | BrokenPipe => {
                "the connection was lost".into()
            }
            _ => e.to_string(),
        })
    }
}

impl From<snow::Error> for Fault {
    fn from(_: snow::Error) -> Fault {
        Fault::Other("the connection couldn't be read".into())
    }
}

fn other(s: &str) -> Fault {
    Fault::Other(s.into())
}

/// An encrypted connection.
pub struct Link {
    tcp: TcpStream,
    noise: snow::TransportState,
    buf: Vec<u8>,
}

/// What a message is.
#[derive(Debug, PartialEq)]
pub enum Message {
    Json(Value),
    Bytes(Vec<u8>),
}

fn write_frame(tcp: &mut TcpStream, data: &[u8]) -> Result<(), Fault> {
    let mut all = Vec::with_capacity(data.len() + 2);
    all.extend_from_slice(&(data.len() as u16).to_be_bytes());
    all.extend_from_slice(data);
    Ok(tcp.write_all(&all)?)
}

fn read_frame(tcp: &mut TcpStream) -> Result<Vec<u8>, Fault> {
    let mut n = [0u8; 2];
    tcp.read_exact(&mut n)?;
    let mut data = vec![0u8; u16::from_be_bytes(n) as usize];
    tcp.read_exact(&mut data)?;
    Ok(data)
}

fn prepare(tcp: &TcpStream) -> Result<(), Fault> {
    tcp.set_read_timeout(Some(PATIENCE))?;
    tcp.set_write_timeout(Some(PATIENCE))?;
    tcp.set_nodelay(true)?;
    Ok(())
}

fn builder<'a>(key: &'a Key, about: &'a [u8]) -> Result<snow::Builder<'a>, Fault> {
    let params: snow::params::NoiseParams = NOISE.parse()?;
    Ok(snow::Builder::new(params).psk(0, key)?.prologue(about)?)
}

impl Link {
    /// The calling side of the handshake; `about` is what both sides saw before it, tied in.
    fn call(mut tcp: TcpStream, key: &Key, about: &[u8]) -> Result<Link, Fault> {
        let mut hs = builder(key, about)?.build_initiator()?;
        let mut buf = vec![0u8; 65_535];
        let n = hs.write_message(&[], &mut buf)?;
        write_frame(&mut tcp, &buf[..n])?;
        let reply = read_frame(&mut tcp)?;
        if reply.is_empty() {
            return Err(other("it refused the connection"));
        }
        hs.read_message(&reply, &mut buf)?;
        Ok(Link {
            tcp,
            noise: hs.into_transport_mode()?,
            buf,
        })
    }

    fn answer(mut tcp: TcpStream, key: &Key, about: &[u8]) -> Result<Link, Fault> {
        let mut hs = builder(key, about)?.build_responder()?;
        let mut buf = vec![0u8; 65_535];
        let msg = read_frame(&mut tcp)?;
        if let Err(e) = hs.read_message(&msg, &mut buf) {
            let _ = write_frame(&mut tcp, &[]); // (no: another key)
            return Err(e.into());
        }
        let n = hs.write_message(&[], &mut buf)?;
        write_frame(&mut tcp, &buf[..n])?;
        Ok(Link {
            tcp,
            noise: hs.into_transport_mode()?,
            buf,
        })
    }

    /// Send a message: its length and kind, then as many frames as it takes.
    fn send_raw(&mut self, kind: u8, data: &[u8]) -> Result<(), Fault> {
        let mut head = Vec::with_capacity(5 + data.len().min(FRAME));
        head.extend_from_slice(&(data.len() as u32).to_be_bytes());
        head.push(kind);
        let first = data.len().min(FRAME - 5);
        head.extend_from_slice(&data[..first]);
        for part in std::iter::once(head.as_slice()).chain(data[first..].chunks(FRAME)) {
            let n = self.noise.write_message(part, &mut self.buf)?;
            write_frame(&mut self.tcp, &self.buf[..n])?;
        }
        Ok(())
    }

    pub fn send(&mut self, v: &Value) -> Result<(), Fault> {
        let text = v.to_string();
        if text.len() < 1024 {
            return self.send_raw(b'j', text.as_bytes());
        }
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        z.write_all(text.as_bytes())?;
        self.send_raw(b'z', &z.finish()?)
    }

    pub fn send_bytes(&mut self, data: &[u8]) -> Result<(), Fault> {
        self.send_raw(b'b', data)
    }

    fn frame(&mut self) -> Result<Vec<u8>, Fault> {
        let f = read_frame(&mut self.tcp)?;
        let n = self.noise.read_message(&f, &mut self.buf)?;
        Ok(self.buf[..n].to_vec())
    }

    pub fn read(&mut self) -> Result<Message, Fault> {
        let first = self.frame()?;
        let (Some(len), Some(kind)) = (first.first_chunk::<4>(), first.get(4)) else {
            return Err(other("it sent something odd"));
        };
        let len = u32::from_be_bytes(*len) as usize;
        if len > MAX_MESSAGE {
            return Err(other("it sent too much at once"));
        }
        let mut data = first[5..].to_vec();
        while data.len() < len {
            data.extend(self.frame()?);
        }
        if data.len() != len {
            return Err(other("it sent something odd"));
        }
        let text = match kind {
            b'b' => return Ok(Message::Bytes(data)),
            b'j' => data,
            b'z' => {
                let mut out = Vec::new();
                flate2::read::DeflateDecoder::new(&data[..])
                    .take(MAX_UNPACKED)
                    .read_to_end(&mut out)?;
                out
            }
            _ => return Err(other("it sent something odd")),
        };
        serde_json::from_slice(&text)
            .map(Message::Json)
            .map_err(|_| other("it sent something odd"))
    }

    /// The next message, which is JSON. A `{"wait": true}` says the other side is still working on it.
    pub fn json(&mut self) -> Result<Value, Fault> {
        loop {
            match self.read()? {
                Message::Json(v) if v.get("wait").is_some() => {}
                Message::Json(v) => {
                    return match v.get("error").and_then(Value::as_str) {
                        Some(e) => Err(Fault::Other(e.chars().take(200).collect())),
                        None => Ok(v),
                    };
                }
                Message::Bytes(_) => return Err(other("it sent something odd")),
            }
        }
    }

    pub fn bytes(&mut self) -> Result<Vec<u8>, Fault> {
        match self.read()? {
            Message::Bytes(b) => Ok(b),
            Message::Json(v) => Err(Fault::Other(
                v.get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("it sent something odd")
                    .chars()
                    .take(200)
                    .collect(),
            )),
        }
    }

    pub fn ask(&mut self, v: &Value) -> Result<Value, Fault> {
        self.send(v)?;
        self.json()
    }
}

/// A paired device's own words about itself, and the key the two now share.
#[derive(Clone, Debug, PartialEq)]
pub struct Partner {
    pub id: String,
    pub name: String,
    pub key: Key,
}

/// A name from another device, for showing.
fn tidy_name(s: &str) -> String {
    let s: String = s.chars().filter(|c| !c.is_control()).take(40).collect();
    if s.trim().is_empty() {
        "Another device".into()
    } else {
        s.trim().into()
    }
}

fn partner(v: &Value, key: Key) -> Result<Partner, Fault> {
    let id = v.get("id").and_then(Value::as_str).unwrap_or("");
    if crate::unhex::<16>(id).is_none() {
        return Err(other("it sent something odd"));
    }
    Ok(Partner {
        id: id.to_string(),
        name: tidy_name(v.get("name").and_then(Value::as_str).unwrap_or("")),
        key,
    })
}

fn code_key(s: Spake2<Ed25519Group>, theirs: &[u8]) -> Result<Key, Fault> {
    let k = s.finish(theirs).map_err(|_| Fault::WrongCode)?;
    k.try_into().map_err(|_| Fault::WrongCode)
}

fn sides() -> (Identity, Identity) {
    (Identity::new(b"quickRS enters"), Identity::new(b"quickRS shows"))
}

/// Pair with the device at the other end, which shows `code`.
pub fn pair(mut tcp: TcpStream, code: &str, id: &str, name: &str) -> Result<Partner, Fault> {
    prepare(&tcp)?;
    let (enters, shows) = sides();
    let (s, mine) = Spake2::<Ed25519Group>::start_a(&Password::new(code), &enters, &shows);
    tcp.write_all(HELLO)?;
    tcp.write_all(b"P")?;
    write_frame(&mut tcp, &mine)?;
    let theirs = read_frame(&mut tcp)?;
    if theirs.is_empty() {
        return Err(Fault::WrongCode); // (no code is showing there)
    }
    let key = code_key(s, &theirs)?;
    let mut link = Link::call(tcp, &key, HELLO).map_err(|_| Fault::WrongCode)?;
    let v = link.ask(&json!({"id": id, "name": name}))?;
    let shared = v
        .get("key")
        .and_then(Value::as_str)
        .and_then(crate::unhex::<32>)
        .ok_or_else(|| other("it sent something odd"))?;
    let p = partner(&v, shared)?;
    link.send(&json!({"ok": true}))?;
    Ok(p)
}

/// How a connection that came in starts.
pub enum Incoming {
    /// A device with a code to try.
    Pairing(TcpStream),
    /// A device that says it's this one, already paired.
    Known(TcpStream, String),
}

/// Read what a connection that came in wants.
pub fn greet(mut tcp: TcpStream) -> Result<Incoming, Fault> {
    prepare(&tcp)?;
    tcp.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut head = [0u8; 9];
    tcp.read_exact(&mut head)?;
    if &head[..8] != HELLO {
        return Err(other("not quickRS"));
    }
    let inc = match head[8] {
        b'P' => Incoming::Pairing(tcp),
        b'S' => {
            let mut id = [0u8; 16];
            tcp.read_exact(&mut id)?;
            Incoming::Known(tcp, crate::hex(&id))
        }
        _ => return Err(other("not quickRS")),
    };
    Ok(inc)
}

/// Refuse a pairing (no code is showing).
pub fn refuse(mut tcp: TcpStream) {
    let _ = write_frame(&mut tcp, &[]);
}

/// The side that shows the code. An error with the connection made is a wrong guess.
pub fn answer_pair(mut tcp: TcpStream, code: &str, id: &str, name: &str) -> Result<Partner, Fault> {
    prepare(&tcp)?;
    let (enters, shows) = sides();
    let theirs = read_frame(&mut tcp)?;
    let (s, mine) = Spake2::<Ed25519Group>::start_b(&Password::new(code), &enters, &shows);
    write_frame(&mut tcp, &mine)?;
    let key = code_key(s, &theirs)?;
    let mut link = Link::answer(tcp, &key, HELLO).map_err(|_| Fault::WrongCode)?;
    let v = link.json()?;
    let shared: Key = crate::random();
    let p = partner(&v, shared)?;
    link.send(&json!({"id": id, "name": name, "key": crate::hex(&shared)}))?;
    link.json()?; // (it has the key)
    Ok(p)
}

/// Connect to a paired device; `me` is this device's id.
pub fn open(mut tcp: TcpStream, me: &str, key: &Key) -> Result<Link, Fault> {
    prepare(&tcp)?;
    let id = crate::unhex::<16>(me).ok_or_else(|| other("this device has no id"))?;
    let about = [HELLO.as_slice(), b"S", &id].concat();
    tcp.write_all(&about)?;
    let mut known = [0u8; 1];
    tcp.read_exact(&mut known)?;
    if known != *b"Y" {
        return Err(Fault::NotPaired);
    }
    Link::call(tcp, key, &about)
}

/// Answer a paired device's connection (`key` None: it isn't one).
pub fn answer(mut tcp: TcpStream, them: &str, key: Option<&Key>) -> Result<Link, Fault> {
    let (Some(key), Some(id)) = (key, crate::unhex::<16>(them)) else {
        let _ = tcp.write_all(b"N");
        return Err(Fault::NotPaired);
    };
    prepare(&tcp)?;
    tcp.write_all(b"Y")?;
    Link::answer(tcp, key, &[HELLO.as_slice(), b"S", &id].concat())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    const A: &str = "000102030405060708090a0b0c0d0e0f";
    const B: &str = "f00102030405060708090a0b0c0d0e0f";

    fn two() -> (TcpStream, TcpStream) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let c = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        (c, l.accept().unwrap().0)
    }

    fn pairing(shown: &'static str, given: &str) -> (Result<Partner, Fault>, Result<Partner, Fault>) {
        let (c, s) = two();
        let t = std::thread::spawn(move || match greet(s).unwrap() {
            Incoming::Pairing(s) => answer_pair(s, shown, B, "tablet"),
            Incoming::Known(..) => panic!("a pairing"),
        });
        let c = pair(c, given, A, "desk\u{7}top");
        (c, t.join().unwrap())
    }

    #[test]
    fn the_right_code_pairs_and_a_wrong_one_does_not() {
        let (a, b) = pairing("123456", "123456");
        let (a, b) = (a.unwrap(), b.unwrap());
        assert_eq!(a.key, b.key);
        assert_eq!((a.name.as_str(), b.name.as_str()), ("tablet", "desktop"));
        assert_eq!((a.id.as_str(), b.id.as_str()), (B, A));
        let (a, b) = pairing("123456", "123457");
        assert_eq!((a, b), (Err(Fault::WrongCode), Err(Fault::WrongCode)));
    }

    #[test]
    fn long_messages_arrive_whole_and_a_stranger_is_refused() {
        let key: Key = crate::random();
        let big = json!({"x": "ab".repeat(400_000)});
        let bytes: Vec<u8> = (0..200_000u32).map(|i| i as u8).collect();
        let (c, s) = two();
        let t = std::thread::spawn(move || {
            let Incoming::Known(s, id) = greet(s).unwrap() else {
                panic!("a known device")
            };
            assert_eq!(id, A);
            let mut l = answer(s, &id, Some(&key)).unwrap();
            let v = l.json().unwrap();
            l.send(&json!({"wait": true})).unwrap();
            l.send(&v).unwrap();
            let b = l.bytes().unwrap();
            l.send_bytes(&b).unwrap();
        });
        let mut l = open(c, A, &key).unwrap();
        assert_eq!(l.ask(&big).unwrap(), big);
        l.send_bytes(&bytes).unwrap();
        assert_eq!(l.bytes().unwrap(), bytes);
        t.join().unwrap();
        // the wrong key, and no key at all
        for known in [Some(crate::random::<32>()), None] {
            let (c, s) = two();
            let t = std::thread::spawn(move || {
                let Incoming::Known(s, id) = greet(s).unwrap() else {
                    panic!("a known device")
                };
                answer(s, &id, known.as_ref()).is_err()
            });
            assert!(open(c, A, &key).is_err());
            assert!(t.join().unwrap());
        }
    }
}
