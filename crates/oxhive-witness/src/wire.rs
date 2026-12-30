//! Between a node and a witness: Noise IK over TCP. The node knows the key of the witness from the code that paired
//! them, and the witness knows which stores the key of the node may use. The key of the cluster never gets here.

use crate::shelf::{MOST, Op, decode_done, encode};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use snow::{Builder, HandshakeState, TransportState};
use std::io;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

const PATTERN: &str = "Noise_IK_25519_ChaChaPoly_BLAKE2s";
const PROLOGUE: &[u8] = b"oxhive-witness1";
const MAX_FRAME: usize = 65535;
const MAX_HANDSHAKE: usize = 256;
/// A whole area and what goes with it.
pub const MAX_MESSAGE: usize = MOST + (64 << 10);
/// Before it is known who asks.
const MAX_FIRST: usize = 64 << 10;
pub const HANDSHAKE: Duration = Duration::from_secs(10);

pub type Key = [u8; 32];

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.is_ascii() || !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0; N];
    getrandom::fill(&mut b).expect("the system provides no random numbers");
    b
}

/// Private and public.
pub fn keys() -> (Key, Key) {
    let k = Builder::new(PATTERN.parse().expect("valid pattern")).generate_keypair().expect("the system provides no random numbers");
    (k.private.try_into().expect("32 bytes"), k.public.try_into().expect("32 bytes"))
}

/// What a person copies from the witness to the page. It works once.
#[derive(Clone, PartialEq, Eq)]
pub struct Code {
    pub secret: [u8; 16],
    pub key: Key,
    pub address: String,
}

const PREFIX: &str = "oxhw1-";

pub fn valid_address(s: &str) -> bool {
    s.len() <= 255 && s.bytes().all(|b| b.is_ascii_graphic()) && s.rsplit_once(':').is_some_and(|(h, p)| !h.is_empty() && p.parse::<u16>().is_ok_and(|p| p != 0))
}

impl Code {
    pub fn text(&self) -> String {
        format!("{PREFIX}{}", hex(&[&self.secret[..], &self.key, self.address.as_bytes()].concat()))
    }

    pub fn parse(s: &str) -> Result<Self> {
        let b = s.trim().strip_prefix(PREFIX).and_then(unhex).filter(|b| b.len() > 48).context("the code is not valid: copy all of it")?;
        let c = Self { secret: b[..16].try_into()?, key: b[16..48].try_into()?, address: String::from_utf8(b[48..].to_vec()).ok().context("the code is not valid: copy all of it")? };
        ensure!(valid_address(&c.address), "the code is not valid: copy all of it");
        Ok(c)
    }
}

/// What a node asks. The keys and the names of the stores are in hexadecimal.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Ask {
    /// A new store for those two nodes, with its first blocks. With the secret of a code, or asked for by one that has a store.
    New { secret: Option<String>, store: String, members: [String; 2], first: Vec<(u64, String)> },
    /// It is not used any more.
    Forget { store: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Said {
    Done,
    No(String),
}

pub const CONTROL: u8 = 0;
pub const BATCH: u8 = 1;

pub struct Connection {
    s: TcpStream,
    noise: TransportState,
}

fn invalid(m: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, m)
}

async fn frame(s: &mut TcpStream, max: usize) -> io::Result<Vec<u8>> {
    let n = s.read_u16().await? as usize;
    if n > max {
        return Err(invalid("frame too large"));
    }
    let mut b = vec![0; n];
    s.read_exact(&mut b).await?;
    Ok(b)
}

async fn step(s: &mut TcpStream, h: &mut HandshakeState) -> io::Result<()> {
    let mut b = vec![0; MAX_HANDSHAKE];
    let n = h.write_message(&[], &mut b).map_err(invalid)?;
    s.write_all(&[&(n as u16).to_be_bytes()[..], &b[..n]].concat()).await
}

impl Connection {
    /// It checks that at the other end is the owner of that key and nobody else.
    pub async fn open(address: &str, key: &Key, private: &Key) -> io::Result<Self> {
        let mut s = TcpStream::connect(address).await?;
        s.set_nodelay(true)?;
        let mut h = Builder::new(PATTERN.parse().map_err(invalid)?)
            .prologue(PROLOGUE)
            .and_then(|b| b.local_private_key(private))
            .and_then(|b| b.remote_public_key(key))
            .and_then(|b| b.build_initiator())
            .map_err(invalid)?;
        step(&mut s, &mut h).await?;
        let f = frame(&mut s, MAX_HANDSHAKE).await?;
        h.read_message(&f, &mut [0; MAX_HANDSHAKE]).map_err(|_| invalid("it is not the witness of that code"))?;
        Ok(Self { s, noise: h.into_transport_mode().map_err(invalid)? })
    }

    /// And the key of who is there.
    pub async fn accept(mut s: TcpStream, private: &Key) -> io::Result<(Self, Key)> {
        s.set_nodelay(true)?;
        let mut h = Builder::new(PATTERN.parse().map_err(invalid)?)
            .prologue(PROLOGUE)
            .and_then(|b| b.local_private_key(private))
            .and_then(|b| b.build_responder())
            .map_err(invalid)?;
        let f = frame(&mut s, MAX_HANDSHAKE).await?;
        h.read_message(&f, &mut [0; MAX_HANDSHAKE]).map_err(invalid)?;
        let key = h.get_remote_static().and_then(|k| k.try_into().ok()).ok_or_else(|| invalid("no key"))?;
        step(&mut s, &mut h).await?;
        Ok((Self { s, noise: h.into_transport_mode().map_err(invalid)? }, key))
    }

    pub async fn send(&mut self, data: &[u8]) -> io::Result<()> {
        if data.len() > MAX_MESSAGE {
            return Err(invalid("message too large"));
        }
        let plain = [&(data.len() as u32).to_be_bytes()[..], data].concat();
        let mut out = Vec::with_capacity(plain.len() + 64);
        let mut b = vec![0; MAX_FRAME];
        for chunk in plain.chunks(MAX_FRAME - 16) {
            let n = self.noise.write_message(chunk, &mut b).map_err(invalid)?;
            out.extend((n as u16).to_be_bytes());
            out.extend(&b[..n]);
        }
        self.s.write_all(&out).await
    }

    /// `known`: whether it may send a long one.
    pub async fn receive(&mut self, known: bool) -> io::Result<Vec<u8>> {
        let most = if known { MAX_MESSAGE } else { MAX_FIRST };
        let mut b = vec![0; MAX_FRAME];
        let (mut total, mut data) = (None, vec![]);
        loop {
            let f = frame(&mut self.s, MAX_FRAME).await?;
            let n = self.noise.read_message(&f, &mut b).map_err(invalid)?;
            let mut plain = &b[..n];
            let total = match total {
                Some(t) => t,
                None => {
                    let (l, rest) = plain.split_first_chunk::<4>().ok_or_else(|| invalid("message without a length"))?;
                    plain = rest;
                    let t = u32::from_be_bytes(*l) as usize;
                    if t > most {
                        return Err(invalid("message too large"));
                    }
                    *total.insert(t)
                }
            };
            data.extend(plain);
            if data.len() == total {
                return Ok(data);
            }
            // An empty frame makes no progress: accepting it would let the loop spin for ever.
            if data.len() > total || plain.is_empty() {
                return Err(invalid("inconsistent length"));
            }
        }
    }

    pub async fn ask(&mut self, a: &Ask) -> io::Result<Said> {
        self.send(&[&[CONTROL][..], &serde_json::to_vec(a)?].concat()).await?;
        serde_json::from_slice(&self.receive(true).await?).map_err(|_| invalid("unintelligible answer"))
    }

    pub async fn batch(&mut self, store: &Key, ops: &[Op]) -> io::Result<Vec<Vec<u8>>> {
        self.send(&[&[BATCH][..], store, &encode(ops)].concat()).await?;
        decode_done(&self.receive(true).await?)
    }
}

/// Asks one thing in a connection of its own.
pub async fn once(address: &str, key: &Key, private: &Key, a: &Ask) -> Result<()> {
    let mut c = timeout(HANDSHAKE, Connection::open(address, key, private)).await.context("the witness does not answer")?.context("the witness cannot be reached")?;
    match timeout(HANDSHAKE, c.ask(a)).await.context("the witness does not answer")?? {
        Said::Done => Ok(()),
        Said::No(why) => anyhow::bail!("the witness says: {}", why.chars().filter(|c| !c.is_control()).take(300).collect::<String>()),
    }
}
