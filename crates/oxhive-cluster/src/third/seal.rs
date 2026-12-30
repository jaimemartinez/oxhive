//! How what is in the file is written: encrypted, and tied to its place, so that whoever keeps it can neither read it, nor
//! change it, nor pass one part off as another. All that is left to them is to give back an old one.

use super::{At, Entry, Head, Log, Snap};
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hmac::{Hmac, KeyInit, Mac};
use oxhive_witness::shelf::{BLOCK, GROUPS, SLOTS};
use oxhive_witness::wire::{hex, random};
use sha2::{Digest, Sha256};

const NONCE: usize = 24;
const TAG: usize = 16;

pub(super) struct Seal {
    cipher: XChaCha20Poly1305,
}

/// What a piece says, before it is encrypted.
pub(super) struct Bytes(Vec<u8>);

fn put_at(b: &mut Vec<u8>, at: At) {
    [at.term, at.node, at.index].iter().for_each(|n| b.extend(n.to_be_bytes()));
}

impl Bytes {
    pub fn snap(s: &Snap) -> Self {
        let mut b = vec![0];
        put_at(&mut b, s.last);
        b.extend(&s.bytes);
        Self(b)
    }

    pub fn entries(all: &[Entry]) -> Self {
        let mut b = vec![1];
        for e in all {
            put_at(&mut b, e.at);
            b.extend((e.bytes.len() as u32).to_be_bytes());
            b.extend(&e.bytes);
        }
        Self(b)
    }

    /// Adds what it says to that log.
    fn read(&self, log: &mut Log) -> Option<()> {
        fn take<'a>(b: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
            let (a, rest) = b.split_at_checked(n)?;
            *b = rest;
            Some(a)
        }
        fn at(b: &mut &[u8]) -> Option<At> {
            let mut n = || Some(u64::from_be_bytes(take(b, 8)?.try_into().ok()?));
            Some(At { term: n()?, node: n()?, index: n()? })
        }
        let mut b = &self.0[..];
        if take(&mut b, 1)? == [0] {
            log.snap = Some(Snap { last: at(&mut b)?, bytes: b.to_vec() });
            return Some(());
        }
        while !b.is_empty() {
            let at = at(&mut b)?;
            let n = u32::from_be_bytes(take(&mut b, 4)?.try_into().ok()?);
            log.entries.push(Entry { at, bytes: take(&mut b, n as usize)?.to_vec() });
        }
        Some(())
    }
}

fn place(what: &str, numbers: &[u64]) -> Vec<u8> {
    let mut b = what.as_bytes().to_vec();
    numbers.iter().for_each(|n| b.extend(n.to_be_bytes()));
    b
}

fn next(chain: &str, sealed: &[u8]) -> String {
    let tag = &sealed[sealed.len() - TAG..];
    hex(Sha256::new().chain_update(chain).chain_update(tag).finalize().as_slice())
}

impl Seal {
    pub fn new(psk: &[u8; 32], nonce: &[u8; 32]) -> Self {
        let mac = Hmac::<Sha256>::new_from_slice(psk).expect("any length").chain_update(b"oxhive third vote 1").chain_update(nonce);
        let key: [u8; 32] = mac.finalize().into_bytes().into();
        Self { cipher: XChaCha20Poly1305::new(&key.into()) }
    }

    fn close(&self, plain: &[u8], place: &[u8]) -> Vec<u8> {
        let nonce = random::<NONCE>();
        let sealed = self.cipher.encrypt(&XNonce::from(nonce), Payload { msg: plain, aad: place }).expect("far below what it can encrypt");
        [&nonce[..], &sealed].concat()
    }

    fn open(&self, b: &[u8], place: &[u8]) -> Option<Vec<u8>> {
        let (nonce, sealed) = b.split_first_chunk::<NONCE>()?;
        self.cipher.decrypt(&XNonce::from(*nonce), Payload { msg: sealed, aad: place }).ok()
    }

    pub fn head(&self, half: usize, group: u64, slot: u64, h: &Head) -> Vec<u8> {
        let plain = serde_json::to_vec(h).expect("text and numbers");
        let sealed = self.close(&plain, &place("head", &[half as u64, group, slot]));
        let mut b = (sealed.len() as u16).to_be_bytes().to_vec();
        b.extend(sealed);
        assert!(b.len() <= BLOCK, "a header is some hundreds of bytes");
        b.resize(BLOCK, 0);
        b
    }

    /// The last header of a half, from all of them. One that was being written when it was read, or when its process
    /// ended, is not there yet: nobody was told that it was. Two in the same group cannot be from that.
    pub fn newest(&self, half: usize, bytes: &[u8]) -> Result<Head, &'static str> {
        const DAMAGED: &str = "what is written there is damaged";
        let mut best: Option<Head> = None;
        for (group, slots) in (0..GROUPS).zip(bytes.chunks(SLOTS as usize * BLOCK)) {
            let mut bad = 0;
            for (slot, b) in (0..SLOTS).zip(slots.chunks(BLOCK)) {
                if b.iter().all(|x| *x == 0) {
                    continue;
                }
                let n = u16::from_be_bytes([b[0], b[1]]) as usize;
                let plain = b.get(2..2 + n).and_then(|s| self.open(s, &place("head", &[half as u64, group, slot])));
                match plain.and_then(|p| serde_json::from_slice::<Head>(&p).ok()) {
                    Some(h) if best.as_ref().is_none_or(|b| b.number() < h.number()) => best = Some(h),
                    Some(_) => {}
                    None => bad += 1,
                }
            }
            if bad == SLOTS {
                return Err(DAMAGED);
            }
        }
        best.ok_or("it is not the vote of this cluster, or it was erased")
    }

    /// What has to be written after what that header has, which then tells of it too.
    pub fn piece(&self, half: usize, h: &mut Head, what: &Bytes) -> Vec<u8> {
        let sealed = self.close(&what.0, &place("piece", &[half as u64, h.turn, h.born, h.end]));
        let mut b = (sealed.len() as u32).to_be_bytes().to_vec();
        b.extend(&sealed);
        b.resize(b.len().next_multiple_of(BLOCK), 0);
        h.chain = next(&h.chain, &sealed);
        h.end += b.len() as u64;
        b
    }

    /// The log that a header tells of. Nothing if that is not what is there.
    pub fn log(&self, half: usize, h: &Head, bytes: &[u8]) -> Option<Log> {
        let (mut log, mut chain, mut at) = (Log::default(), String::new(), 0usize);
        while (at as u64) < h.end {
            let n = u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize;
            let sealed = bytes.get(at + 4..(at + 4).checked_add(n)?).filter(|s| s.len() > NONCE + TAG)?;
            let plain = self.open(sealed, &place("piece", &[half as u64, h.turn, h.born, at as u64]))?;
            Bytes(plain).read(&mut log)?;
            chain = next(&chain, sealed);
            at += (4 + n).next_multiple_of(BLOCK);
        }
        (chain == h.chain && log.last() == h.last).then_some(log)
    }
}
