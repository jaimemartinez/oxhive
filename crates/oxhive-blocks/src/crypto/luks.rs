// Public: LUKS On-Disk Format Specification 1.2.3
// Spec: docs/engine-specs/LUKS.md
//! The header of LUKS as it is in the file. Nothing here touches a file, and nothing is believed.

use super::cipher::{SECTOR, Spec, Vector};
use super::hash::Hash;
use crate::error::code::{EINVAL, ENOTSUP};
use crate::options::{Object, Value};
use crate::{Error, Result};

/// Bytes of the header without the slots.
pub const HEADER: usize = 592;
/// Where the first slot may begin.
pub(super) const FIRST: u64 = 4096;
pub(super) const SLOTS: usize = 8;
pub(super) const STRIPES: u32 = 4000;
const MAGIC: &[u8; 6] = b"LUKS\xba\xbe";
const ACTIVE: u32 = 0x00ac_71f3;
const FREE: u32 = 0x0000_dead;
/// More rounds than these are not of anybody who wanted to open the disk again: a processor needs minutes for them.
const MOST: u32 = 1 << 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Slot {
    pub active: bool,
    pub rounds: u32,
    pub salt: [u8; 32],
    /// In sectors, from the header.
    pub at: u32,
    pub stripes: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub spec: Spec,
    /// As it is written.
    pub(super) mode: String,
    pub hash: Hash,
    /// Where the data begins, in sectors. 0: in another file.
    pub payload: u32,
    pub digest: [u8; 20],
    pub digest_salt: [u8; 32],
    pub digest_rounds: u32,
    pub uuid: [u8; 40],
    pub slots: [Slot; SLOTS],
}

fn wrong(text: impl Into<String>) -> Error {
    Error::invalid(text)
}

/// Bytes that a slot takes for a key of that length, as they are read.
pub(super) fn material(key: usize) -> usize {
    (key * STRIPES as usize).next_multiple_of(SECTOR)
}

/// And from one slot to the next.
pub(super) fn slot_room(key: usize) -> u64 {
    (material(key) as u64).next_multiple_of(FIRST)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> &'a [u8] {
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        a
    }
    fn array<const N: usize>(&mut self) -> [u8; N] {
        self.take(N).try_into().expect("as many as were asked for")
    }
    fn number(&mut self) -> u32 {
        u32::from_be_bytes(self.array())
    }
    fn text(&mut self, what: &str) -> Result<String> {
        let b = self.take(32);
        let end = b.iter().position(|&c| c == 0).ok_or_else(|| wrong(format!("LUKS header {what} is not NUL terminated")))?;
        Ok(String::from_utf8_lossy(&b[..end]).into_owned())
    }
}

impl Header {
    /// `apart`: the data is in another file.
    pub fn parse(b: &[u8; HEADER], apart: bool) -> Result<Self> {
        let mut r = Reader(b);
        if r.take(6) != MAGIC {
            return Err(wrong("Volume is not in LUKS format"));
        }
        let version = u16::from_be_bytes(r.array());
        if version != 1 {
            return Err(Error::new(ENOTSUP, format!("LUKS version {version} is not supported")));
        }
        let cipher = r.text("cipher name")?;
        let mode = r.text("cipher mode")?;
        let hash = r.text("hash spec")?;
        let payload = r.number();
        let key = r.number();
        let (digest, digest_salt, digest_rounds, uuid) = (r.array(), r.array(), r.number(), r.array());
        let states: [(u32, Slot); SLOTS] = std::array::from_fn(|_| {
            let state = r.number();
            (state, Slot { active: state == ACTIVE, rounds: r.number(), salt: r.array(), at: r.number(), stripes: r.number() })
        });
        let begins = u64::from(payload) * SECTOR as u64;
        if !apart && begins < FIRST {
            return Err(wrong("LUKS payload is overlapping with the header"));
        }
        if digest_rounds == 0 {
            return Err(wrong("LUKS key iteration count is zero"));
        }
        // The longest key that there is makes the longest slot, so this cannot be too much for the sums below.
        let takes = material(key.min(64) as usize) as u64;
        let place = |s: &Slot| (u64::from(s.at) * SECTOR as u64, u64::from(s.at) * SECTOR as u64 + takes);
        for (i, (state, s)) in states.iter().enumerate() {
            if s.stripes != STRIPES {
                return Err(wrong(format!("Keyslot {i} is corrupted (stripes {} != {STRIPES})", s.stripes)));
            }
            if ![ACTIVE, FREE].contains(state) {
                return Err(wrong(format!("Keyslot {i} state (active/disable) is corrupted")));
            }
            if s.active && s.rounds == 0 {
                return Err(wrong(format!("Keyslot {i} iteration count is zero")));
            }
            let (from, to) = place(s);
            if from < FIRST {
                return Err(wrong(format!("Keyslot {i} is overlapping with the LUKS header")));
            }
            if !apart && to > begins {
                return Err(wrong(format!("Keyslot {i} is overlapping with the encrypted payload")));
            }
            for (j, (_, other)) in states.iter().enumerate().skip(i + 1) {
                let (a, b) = place(other);
                if from < b && a < to {
                    return Err(wrong(format!("Keyslots {i} and {j} are overlapping in the header")));
                }
            }
        }
        let spec = Spec::of_header(&cipher, &mode, key as usize)?;
        let hash = Hash::parse(&hash).ok_or_else(|| Error::new(ENOTSUP, format!("Hash algorithm '{hash}' not supported")))?;
        if digest_rounds > MOST || states.iter().any(|(_, s)| s.active && s.rounds > MOST) {
            return Err(Error::new(EINVAL, "LUKS key iteration count is too large"));
        }
        Ok(Self { spec, mode, hash, payload, digest, digest_salt, digest_rounds, uuid, slots: states.map(|(_, s)| s) })
    }

    pub fn encode(&self) -> [u8; HEADER] {
        let mut b = Vec::with_capacity(HEADER);
        let text = |b: &mut Vec<u8>, t: &str| {
            let end = b.len() + 32;
            b.extend(t.as_bytes());
            b.resize(end, 0);
        };
        b.extend(MAGIC);
        b.extend(1u16.to_be_bytes());
        text(&mut b, self.spec.cipher.name());
        text(&mut b, &self.mode);
        text(&mut b, self.hash.name());
        b.extend(self.payload.to_be_bytes());
        b.extend((self.spec.key_size() as u32).to_be_bytes());
        b.extend(self.digest);
        b.extend(self.digest_salt);
        b.extend(self.digest_rounds.to_be_bytes());
        b.extend(self.uuid);
        for s in &self.slots {
            b.extend((if s.active { ACTIVE } else { FREE }).to_be_bytes());
            b.extend(s.rounds.to_be_bytes());
            b.extend(s.salt);
            b.extend(s.at.to_be_bytes());
            b.extend(s.stripes.to_be_bytes());
        }
        b.try_into().expect("its parts are of a fixed size")
    }

    /// Bytes from the header to the data.
    pub fn payload_at(&self) -> u64 {
        u64::from(self.payload) * SECTOR as u64
    }

    /// What `info` says of it. Nothing of it opens the disk.
    pub fn info(&self) -> Object {
        let slot = |s: &Slot| -> Value {
            let mut o = Object::new().with("active", s.active);
            if s.active {
                o = o.with("iters", s.rounds).with("stripes", s.stripes);
            }
            o.with("key-offset", u64::from(s.at) * SECTOR as u64).into()
        };
        let uuid: String = self.uuid.iter().take_while(|&&c| c != 0).map(|&c| if c.is_ascii_graphic() { c as char } else { '?' }).collect();
        let mut o = Object::new()
            .with("cipher-alg", self.spec.to_string())
            .with("cipher-mode", self.spec.mode_name())
            .with("ivgen-alg", self.spec.vector_name());
        if let Vector::Essiv(hash) = self.spec.vector {
            o = o.with("ivgen-hash-alg", hash.name());
        }
        o.with("hash-alg", self.hash.name())
            .with("detached-header", self.payload == 0)
            .with("payload-offset", self.payload_at())
            .with("master-key-iters", self.digest_rounds)
            .with("uuid", uuid)
            .with("slots", Value::List(self.slots.iter().map(slot).collect()))
    }
}
