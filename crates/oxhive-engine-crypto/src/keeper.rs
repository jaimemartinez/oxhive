// Public: Virtual I/O Device (VIRTIO) Version 1.3, OASIS, "Crypto Device"
// Spec: docs/engine-specs/virtio-crypto.md
//! The requests of a guest and its sessions. All that it says is compared with what there is before any memory is asked for: the request came whole, and is no longer than [`LONGEST`] and its heads.
use crate::cipher::{Algo, Cipher, LONGEST_KEY};
use crate::rsa::{Hash, No, Padding, Rsa};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};

/// The most bytes that one request ciphers.
pub const LONGEST: usize = 1 << 20;
/// What there is before what is ciphered: the head, what is of its kind, and the vector.
pub const HEADS: usize = 72;
/// The most that a request may have in each direction. A session has its key, that is shorter.
pub const MOST: usize = HEADS + LONGEST + 16;
const SESSIONS: usize = 256;

pub mod status {
    pub const GOOD: u8 = 0;
    pub const ERROR: u8 = 1;
    pub const UNSUPPORTED: u8 = 3;
    pub const NO_SESSION: u8 = 4;
    pub const FULL: u8 = 5;
    pub const REJECTED: u8 = 6;
}
mod order {
    pub const ENCRYPT: u32 = 0;
    pub const DECRYPT: u32 = 1;
    pub const CREATE: u32 = 2;
    pub const DESTROY: u32 = 3;
    pub const RSA_ENCRYPT: u32 = 0x400;
    pub const RSA_VERIFY: u32 = 0x403;
    pub const RSA_CREATE: u32 = 0x404;
    pub const RSA_DESTROY: u32 = 0x405;
}

/// What was done since it began, which another guest in the same machine does not put back to 0: encrypt, decrypt, sign, verify.
#[derive(Default)]
pub struct Counts {
    /// Operations and bytes.
    pub sym: [(AtomicU64, AtomicU64); 2],
    pub asym: [(AtomicU64, AtomicU64); 4],
}

enum Session {
    Cipher { cipher: Cipher, encrypt: bool },
    Rsa(Rsa),
}
#[derive(Default)]
struct Sessions {
    all: Vec<Option<(u64, Arc<Session>)>>,
    made: u64,
}

/// What a guest has in its card. Another one is made when it begins again.
pub struct Keeper {
    sessions: Mutex<Sessions>,
    counts: Arc<Counts>,
}

/// What is written for the guest, as long as its room; and how much of it counts, with the byte that says how it went.
#[derive(PartialEq, Eq, Debug)]
pub struct Reply {
    pub bytes: Vec<u8>,
    pub used: u32,
}
/// The request cannot be understood, and the card stops.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Broken;

fn word(b: &[u8], at: usize) -> Result<u32, Broken> {
    b.get(at..at + 4).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes).ok_or(Broken)
}
fn long(b: &[u8], at: usize) -> Result<u64, Broken> {
    Ok(u64::from(word(b, at)?) | u64::from(word(b, at + 4)?) << 32)
}

impl Keeper {
    pub fn new(counts: Arc<Counts>) -> Keeper {
        Keeper { sessions: Mutex::default(), counts }
    }
    fn sessions(&self) -> std::sync::MutexGuard<'_, Sessions> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// Whether there is a session of the guest: then it cannot be moved.
    pub fn is_used(&self) -> bool {
        self.sessions().all.iter().any(Option::is_some)
    }

    fn keep(&self, session: Session) -> Result<u64, u8> {
        let mut s = self.sessions();
        let place = match s.all.iter().position(Option::is_none) {
            Some(n) => n,
            None if s.all.len() < SESSIONS => {
                s.all.push(None);
                s.all.len() - 1
            }
            None => return Err(status::FULL),
        };
        // No number comes twice, so what is late for one that was closed does not find another one.
        let id = s.made * SESSIONS as u64 + place as u64;
        s.made += 1;
        s.all[place] = Some((id, Arc::new(session)));
        Ok(id)
    }
    fn place(id: u64) -> usize {
        (id % SESSIONS as u64) as usize
    }
    fn find(&self, id: u64) -> Option<Arc<Session>> {
        self.sessions().all.get(Self::place(id))?.as_ref().filter(|s| s.0 == id).map(|s| s.1.clone())
    }
    /// What is under way with it ends well: its key goes with the last one.
    fn close(&self, id: u64) -> bool {
        let gone = self.sessions().all.get_mut(Self::place(id)).and_then(|s| s.take_if(|s| s.0 == id));
        gone.is_some()
    }

    /// Of the queue of control.
    pub fn control(&self, b: &[u8], room: usize) -> Result<Reply, Broken> {
        let mut answer = vec![0; room];
        let reply = match word(b, 0)? {
            order::DESTROY | order::RSA_DESTROY => {
                *answer.first_mut().ok_or(Broken)? = if self.close(long(b, 16)?) { status::GOOD } else { status::ERROR };
                1
            }
            order => {
                let made = match order {
                    order::CREATE => self.cipher(b)?,
                    order::RSA_CREATE => self.rsa(b)?,
                    _ => Err(status::UNSUPPORTED),
                };
                let (id, how) = made.and_then(|s| self.keep(s)).map_or_else(|how| (u64::MAX, how), |id| (id, status::GOOD));
                if room >= 16 {
                    answer[..8].copy_from_slice(&id.to_le_bytes());
                    answer[8..12].copy_from_slice(&u32::from(how).to_le_bytes());
                    16
                } else {
                    if how == status::GOOD {
                        self.close(id);
                        return Err(Broken);
                    }
                    *answer.first_mut().ok_or(Broken)? = how;
                    1
                }
            }
        };
        Ok(Reply { bytes: answer, used: reply })
    }
    /// The key that comes after the heads, if it has so many bytes and they are not too many.
    fn key(b: &[u8], len: u32, most: usize) -> Result<&[u8], u8> {
        let len = usize::try_from(len).ok().filter(|n| *n > 0 && *n <= most).ok_or(status::ERROR)?;
        b.get(HEADS..HEADS + len).ok_or(status::ERROR)
    }
    fn cipher(&self, b: &[u8]) -> Result<Result<Session, u8>, Broken> {
        let (algo, len, way, kind) = (word(b, 16)?, word(b, 20)?, word(b, 24)?, word(b, 64)?);
        Ok((|| {
            // Those that also hash are not there, and it is not said that they are.
            let algo = Algo::of(algo).filter(|_| kind == 1).ok_or(status::UNSUPPORTED)?;
            let encrypt = match way {
                1 => true,
                2 => false,
                _ => return Err(status::UNSUPPORTED),
            };
            let cipher = Cipher::new(algo, Self::key(b, len, LONGEST_KEY)?).map_err(|_| status::ERROR)?;
            Ok(Session::Cipher { cipher, encrypt })
        })())
    }
    fn rsa(&self, b: &[u8]) -> Result<Result<Session, u8>, Broken> {
        let (algo, kind, len, padding, hash) = (word(b, 16)?, word(b, 20)?, word(b, 24)?, word(b, 28)?, word(b, 32)?);
        Ok((|| {
            let private = match (algo, kind) {
                (1, 1) => false,
                (1, 2) => true,
                _ => return Err(status::UNSUPPORTED),
            };
            let padding = match (padding, hash) {
                (0, _) => Padding::None,
                (1, 0) => Padding::Pkcs1(None),
                (1, 4) => Padding::Pkcs1(Some(Hash::Md5)),
                (1, 5) => Padding::Pkcs1(Some(Hash::Sha1)),
                (1, 6) => Padding::Pkcs1(Some(Hash::Sha256)),
                (1, 7) => Padding::Pkcs1(Some(Hash::Sha384)),
                (1, 8) => Padding::Pkcs1(Some(Hash::Sha512)),
                (1, 9) => Padding::Pkcs1(Some(Hash::Sha224)),
                _ => return Err(status::UNSUPPORTED),
            };
            // A private key has nine numbers, none longer than the modulus.
            let key = Self::key(b, len, 9 * crate::rsa::LONGEST)?;
            Rsa::new(private, key, padding).map(Session::Rsa).map_err(|_| status::ERROR)
        })())
    }

    /// How many bytes of the source a request of a data queue says that it has, for whoever counts them before.
    pub fn len(b: &[u8]) -> u64 {
        let at = if word(b, 0).is_ok_and(|o| o < order::RSA_ENCRYPT) { 28 } else { 24 };
        word(b, at).map_or(0, u64::from).min(LONGEST as u64)
    }
    /// Of a data queue. The last byte of the room says how it went, whatever is before it.
    pub fn data(&self, b: &[u8], room: usize) -> Result<Reply, Broken> {
        let order = word(b, 0)?;
        let last = room.checked_sub(1).ok_or(Broken)?;
        let mut answer = vec![0; room];
        let done = match order {
            order::ENCRYPT | order::DECRYPT => self.run(order == order::ENCRYPT, b, &mut answer[..last])?,
            order::RSA_ENCRYPT..=order::RSA_VERIFY => self.with_rsa(order - order::RSA_ENCRYPT, b, &mut answer[..last])?,
            _ => Err(status::UNSUPPORTED),
        };
        if done.is_err() {
            // Nothing of what was not done well.
            answer.fill(0);
        }
        let (len, how) = done.map_or_else(|how| (0, how), |len| (len, status::GOOD));
        answer[last] = how;
        Ok(Reply { bytes: answer, used: len as u32 + 1 })
    }
    fn run(&self, encrypt: bool, b: &[u8], to: &mut [u8]) -> Result<Result<usize, u8>, Broken> {
        let (session, vector, len, room, kind) = (long(b, 8)?, word(b, 24)? as usize, word(b, 28)? as usize, word(b, 32)? as usize, word(b, 64)?);
        if kind != 1 {
            return Ok(Err(status::UNSUPPORTED));
        }
        if vector > 16 || len > LONGEST || room != len {
            return Err(Broken);
        }
        let from = b.get(HEADS..HEADS + vector + len).ok_or(Broken)?;
        let to = to.get_mut(..len).ok_or(Broken)?;
        let Some(session) = self.find(session) else { return Ok(Err(status::NO_SESSION)) };
        let Session::Cipher { cipher, encrypt: made_for } = &*session else { return Ok(Err(status::ERROR)) };
        if *made_for != encrypt {
            return Ok(Err(status::ERROR));
        }
        to.copy_from_slice(&from[vector..]);
        if cipher.run(encrypt, &from[..vector], to).is_err() {
            return Ok(Err(status::ERROR));
        }
        self.count(&self.counts.sym[usize::from(!encrypt)], len);
        Ok(Ok(len))
    }
    fn with_rsa(&self, which: u32, b: &[u8], to: &mut [u8]) -> Result<Result<usize, u8>, Broken> {
        let (session, len, room) = (long(b, 8)?, word(b, 24)? as usize, word(b, 28)? as usize);
        if len > LONGEST || room > LONGEST {
            return Err(Broken);
        }
        let verifies = which == 3;
        let from = b.get(HEADS..HEADS + len + if verifies { room } else { 0 }).ok_or(Broken)?;
        let to = to.get_mut(..if verifies { 0 } else { room }).ok_or(Broken)?;
        let Some(session) = self.find(session) else { return Ok(Err(status::NO_SESSION)) };
        let Session::Rsa(rsa) = &*session else { return Ok(Err(status::ERROR)) };
        let done = match which {
            0 => rsa.encrypt(from),
            1 => rsa.decrypt(from),
            2 => rsa.sign(from),
            _ => rsa.verify(&from[..len], &from[len..]).map(|()| Vec::new()),
        };
        Ok(match done {
            Ok(bytes) if bytes.len() <= to.len() => {
                to[..bytes.len()].copy_from_slice(&bytes);
                self.count(&self.counts.asym[which as usize], len);
                Ok(bytes.len())
            }
            Err(No::Rejected) => Err(status::REJECTED),
            _ => Err(status::ERROR),
        })
    }
    fn count(&self, of: &(AtomicU64, AtomicU64), len: usize) {
        of.0.fetch_add(1, Relaxed);
        of.1.fetch_add(len as u64, Relaxed);
    }
}
