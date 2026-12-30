// Public: NIST SP 800-38A, appendix F; FIPS 81, appendix B; IEEE 1619-2007, annex B
use crate::cipher::{ALL, Algo, Cipher, Wrong};
use crate::keeper::{Broken, HEADS, Keeper, LONGEST, MOST, Reply, status};
use crate::pace::{Most, Pace};
use crate::rsa::{self, Hash, No, Padding, Rsa};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn hex(text: &str) -> Vec<u8> {
    (0..text.len() / 2).map(|n| u8::from_str_radix(&text[2 * n..2 * n + 2], 16).unwrap()).collect()
}
const KEY: &str = "2b7e151628aed2a6abf7158809cf4f3c";
const TRIPLE: &str = "0123456789abcdef0123456789abcdef0123456789abcdef";

#[test]
fn what_the_standards_say() {
    let block = "6bc1bee22e409f96e93d7e117393172a";
    for (algo, key, vector, clear, hidden) in [
        (Algo::AesEcb, KEY, "", block, "3ad77bb40d7a3660a89ecaf32466ef97"),
        (Algo::AesCbc, KEY, "000102030405060708090a0b0c0d0e0f", block, "7649abac8119b246cee98e9b12e9197d"),
        (Algo::AesCtr, KEY, "f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff", block, "874d6191b620e3261bef6864990db6ce"),
        // Three times the same key is DES.
        (Algo::TripleEcb, TRIPLE, "", "4e6f772069732074", "3fa40e8a984d4815"),
        (Algo::AesXts, &"0".repeat(64), &"0".repeat(32), &"0".repeat(64), "917cf69ebd68b2ec9b9fe9a3eadda692cd43d2f59598ed858c02c2652fbf922e"),
    ] {
        let c = Cipher::new(algo, &hex(key)).unwrap_or_else(|_| panic!("{algo:?}"));
        let mut data = hex(clear);
        c.run(true, &hex(vector), &mut data).unwrap();
        assert_eq!(data, hex(hidden), "{algo:?}");
        c.run(false, &hex(vector), &mut data).unwrap();
        assert_eq!(data, hex(clear), "{algo:?}");
    }
}

/// The modes, each done with the first one block by block.
#[test]
fn long_ones_are_as_their_blocks() {
    let clear: Vec<u8> = (0..16 * 200 + 5).map(|n| (n * 7 + n / 251) as u8).collect();
    let mix = |a: &mut [u8], b: &[u8]| a.iter_mut().zip(b).for_each(|(a, b)| *a ^= b);
    for (cbc, ctr, ecb, sizes) in [(Algo::AesCbc, Algo::AesCtr, Algo::AesEcb, &[16, 24, 32][..]), (Algo::TripleCbc, Algo::TripleCtr, Algo::TripleEcb, &[24][..])] {
        for size in sizes {
            let key: Vec<u8> = (0..*size).map(|n| n as u8 * 11 + 1).collect();
            let one = Cipher::new(ecb, &key).ok().unwrap();
            let len = cbc.vector();
            // The counter goes around.
            let mut vector = vec![0xff; len];
            let (mut data, mut own) = (clear.clone(), clear.clone());
            Cipher::new(ctr, &key).ok().unwrap().run(true, &vector, &mut data).unwrap();
            for (n, part) in own.chunks_mut(len).enumerate() {
                let count = (n as u128).wrapping_sub(1).to_be_bytes();
                let mut block = count[16 - len..].to_vec();
                one.run(true, &[], &mut block).unwrap();
                mix(part, &block);
            }
            assert!(data == own, "{ctr:?} {size}");
            vector[0] = 3;
            let mut data = clear[..3200].to_vec();
            let mut own = data.clone();
            let c = Cipher::new(cbc, &key).ok().unwrap();
            c.run(true, &vector, &mut data).unwrap();
            let mut before = vector.clone();
            for part in own.chunks_mut(len) {
                mix(part, &before);
                one.run(true, &[], part).unwrap();
                before = part.to_vec();
            }
            assert!(data == own, "{cbc:?} {size}");
            c.run(false, &vector, &mut data).unwrap();
            assert!(data == clear[..3200], "{cbc:?} {size}");
        }
    }
    // More blocks than are mixed at once.
    let c = Cipher::new(Algo::AesXts, &clear[..64]).ok().unwrap();
    let mut data = clear[..3200].to_vec();
    c.run(true, &[9; 16], &mut data).unwrap();
    let mut short = clear[..1040].to_vec();
    c.run(true, &[9; 16], &mut short).unwrap();
    assert!(short == data[..1040]);
    c.run(false, &[9; 16], &mut data).unwrap();
    assert!(data == clear[..3200]);
}

#[test]
fn a_key_or_a_length_that_cannot_be() {
    for algo in ALL {
        for len in 0..=80 {
            let key = vec![1; len];
            let good = Cipher::new(algo, &key);
            assert_eq!(good.is_ok(), algo.takes_key(len), "{algo:?} {len}");
            let Ok(c) = good else { continue };
            let vector = vec![0; algo.vector()];
            let counts = matches!(algo, Algo::AesCtr | Algo::TripleCtr);
            assert_eq!(c.run(true, &vector, &mut [0; 17]), if counts { Ok(()) } else { Err(Wrong) }, "{algo:?}");
            assert_eq!(c.run(true, &[0; 17], &mut [0; 16]), Err(Wrong), "{algo:?}");
            assert_eq!(c.run(true, &vector, &mut []), Ok(()), "{algo:?}");
        }
    }
}

#[test]
fn rsa_there_and_back() {
    let (private, public) = rsa::made(2048);
    let digest = [7; 32];
    for padding in [Padding::None, Padding::Pkcs1(None), Padding::Pkcs1(Some(Hash::Sha256))] {
        let (own, other) = (Rsa::new(true, &private, padding).ok().unwrap(), Rsa::new(false, &public, padding).ok().unwrap());
        assert_eq!(own.size(), 256);
        let hidden = other.encrypt(b"a secret").unwrap();
        let clear = own.decrypt(&hidden).unwrap();
        if padding == Padding::None {
            assert!(clear.len() == 256 && clear.ends_with(b"\0a secret"));
        } else {
            assert_eq!(clear, b"a secret");
        }
        let mut signature = own.sign(&digest).unwrap();
        assert_eq!((signature.len(), other.verify(&signature, &digest)), (256, Ok(())), "{padding:?}");
        assert_eq!(other.verify(&signature, &[8; 32]), Err(No::Rejected), "{padding:?}");
        signature[100] ^= 1;
        assert_eq!(other.verify(&signature, &digest), Err(No::Rejected), "{padding:?}");
        // The public one cannot do what is of the other, and nothing is longer than the modulus.
        assert_eq!((other.sign(&digest), other.decrypt(&hidden)), (Err(No::Wrong), Err(No::Wrong)));
        assert_eq!((other.encrypt(&[1; 257]), own.decrypt(&[1; 257])), (Err(No::Wrong), Err(No::Wrong)));
    }
    // One that is cut, one with a byte more, and one for the other.
    for key in [&private[..private.len() - 1], &[&private[..], &[0]].concat(), &public, &[]] {
        assert!(Rsa::new(true, key, Padding::None).is_err());
    }
}

fn words(all: &[u32]) -> Vec<u8> {
    all.iter().flat_map(|w| w.to_le_bytes()).collect()
}
fn keeper() -> Keeper {
    Keeper::new(Arc::default())
}
fn create(algo: u32, len: u32, way: u32, kind: u32, key: &[u8]) -> Vec<u8> {
    let mut b = words(&[2, algo, 0, 0, algo, len, way]);
    b.resize(64, 0);
    b.extend(words(&[kind, 0]));
    b.extend(key);
    b
}
fn session(r: &Reply) -> (u64, u32) {
    assert_eq!(r.used, 16);
    (u64::from_le_bytes(r.bytes[..8].try_into().unwrap()), u32::from_le_bytes(r.bytes[8..12].try_into().unwrap()))
}
fn destroy(k: &Keeper, id: u64) -> u8 {
    let mut b = words(&[3, 0, 0, 0, id as u32, (id >> 32) as u32]);
    b.resize(HEADS, 0);
    k.control(&b, 1).unwrap().bytes[0]
}
fn data(order: u32, id: u64, lens: [u32; 3], rest: usize) -> Vec<u8> {
    let mut b = words(&[order, 0, id as u32, (id >> 32) as u32, 1, 0, lens[0], lens[1], lens[2]]);
    b.resize(64, 0);
    b.extend(words(&[1, 0]));
    b.resize(HEADS + rest, 0);
    b
}

#[test]
fn as_many_sessions_as_there_can_be() {
    let k = keeper();
    let one = |k: &Keeper| session(&k.control(&create(3, 16, 1, 1, &[1; 16]), 16).unwrap());
    let all: Vec<u64> = (0..256).map(|_| one(&k)).map(|(id, how)| if how == 0 { id } else { panic!("{how}") }).collect();
    assert_eq!(one(&k).1, u32::from(status::FULL));
    assert_eq!((destroy(&k, all[7]), destroy(&k, all[7])), (status::GOOD, status::ERROR));
    let (new, how) = one(&k);
    // What was of the one that was closed is not of the new one.
    assert!(how == 0 && !all.contains(&new) && destroy(&k, all[7]) == status::ERROR);
    assert_eq!(k.data(&data(0, all[7], [16, 16, 16], 32), 17).unwrap().bytes[16], status::NO_SESSION);
    assert!(all.iter().filter(|id| **id != all[7]).all(|id| destroy(&k, *id) == status::GOOD));
    assert!(k.is_used() && destroy(&k, new) == status::GOOD && !k.is_used());
    assert_eq!(destroy(&k, u64::MAX), status::ERROR);
}

/// Rule 26: whoever is working with a key has it until it ends, and nobody finds it after it was let go.
#[test]
fn a_session_is_closed_with_work_under_way() {
    let k = keeper();
    const LEN: usize = 1 << 16;
    let ask = |id: u64| k.data(&data(0, id, [16, LEN as u32, LEN as u32], 16 + LEN), LEN + 1).unwrap();
    let (good, none) = (std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicU32::new(0));
    for turn in 0..200u64 {
        let new = || session(&k.control(&create(3, 16, 1, 1, &[turn as u8; 16]), 16).unwrap()).0;
        let id = new();
        let right = ask(id);
        assert_eq!(right.bytes[LEN], status::GOOD);
        let begins = std::sync::Barrier::new(5);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    begins.wait();
                    loop {
                        let r = ask(id);
                        if r.bytes[LEN] == status::NO_SESSION {
                            assert!(r.bytes[..LEN].iter().all(|b| *b == 0));
                            none.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            return;
                        }
                        assert!(r == right, "ciphered with something else");
                        good.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                });
            }
            begins.wait();
            std::thread::sleep(Duration::from_micros(turn % 50 * 10));
            assert_eq!(destroy(&k, id), status::GOOD);
            // Its place is of another one at once, with another key.
            let other = session(&k.control(&create(3, 16, 1, 1, &[0xee; 16]), 16).unwrap()).0;
            assert_ne!(other, id);
            assert_eq!(destroy(&k, other), status::GOOD);
        });
        assert!(!k.is_used());
    }
    assert_eq!(none.into_inner(), 800);
    assert!(good.into_inner() > 0, "none was under way");
}

#[test]
fn lengths_that_lie() {
    let k = keeper();
    for (algo, len, way, kind, how) in [
        (3, 0, 1, 1, status::ERROR),
        (3, 17, 1, 1, status::ERROR),
        (3, 65, 1, 1, status::ERROR),
        (3, u32::MAX, 1, 1, status::ERROR),
        (3, 32, 1, 1, status::ERROR),
        (3, 16, 3, 1, status::UNSUPPORTED),
        (3, 16, 1, 2, status::UNSUPPORTED),
        (1, 16, 1, 1, status::UNSUPPORTED),
        (3, 16, 1, 1, status::GOOD),
    ] {
        assert_eq!(session(&k.control(&create(algo, len, way, kind, &[1; 16]), 16).unwrap()).1, how.into(), "{algo} {len} {way} {kind}");
    }
    let id = session(&k.control(&create(3, 16, 1, 1, &[1; 16]), 16).unwrap()).0;
    // The vector, the source, the destination, what there is and the room.
    for (lens, rest, room) in [([16, 16, 32], 48, 33), ([16, 32, 32], 47, 33), ([16, 32, 32], 48, 32), ([17, 16, 16], 33, 17), ([u32::MAX, 16, 16], 32, 17), ([16, u32::MAX, u32::MAX], 32, 17), ([16, 16, 16], 32, 0)] {
        assert_eq!(k.data(&data(0, id, lens, rest), room), Err(Broken), "{lens:?} {rest} {room}");
    }
    assert_eq!(k.data(&data(0, id, [16, 16, 16], 32), 17).unwrap().used, 17);
    assert_eq!(k.data(&data(0, id, [16, LONGEST as u32, LONGEST as u32], 16 + LONGEST), LONGEST + 1).unwrap().bytes[LONGEST], status::GOOD);
    // With a key of the other kind, and an order that nobody knows.
    assert_eq!(k.data(&data(0x400, id, [0, 0, 0], 0), 1).unwrap().bytes, [status::ERROR]);
    assert_eq!(k.data(&data(0x100, id, [0, 0, 0], 0), 1).unwrap().bytes, [status::UNSUPPORTED]);
    // Without room for the number of its session nobody could close it.
    let before = k.is_used();
    assert!(k.control(&create(3, 16, 1, 1, &[1; 16]), 15) == Err(Broken) && before);
}

/// Whatever comes: each has an answer as long as its room, or stops the card, and nothing fails in the middle.
#[test]
fn anything_at_all() {
    let k = keeper();
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut good = 0;
    for _ in 0..20_000 {
        let mut b = vec![0; next() as usize % 300];
        for w in b.chunks_exact_mut(4) {
            let n = [next() as u32 % 20, next() as u32 % 300, next() as u32, 1][next() as usize % 4];
            w.copy_from_slice(&n.to_le_bytes());
        }
        if b.len() >= 4 {
            let order = [0, 1, 2, 3, 0x400, 0x401, 0x402, 0x403, 0x404, 0x405, next() as u32][next() as usize % 11];
            b[..4].copy_from_slice(&order.to_le_bytes());
        }
        let room = next() as usize % 64;
        assert!(Keeper::len(&b) <= LONGEST as u64 && room < MOST);
        for reply in [k.control(&b, room), k.data(&b, room)].into_iter().flatten() {
            assert!(reply.bytes.len() == room && reply.used as usize <= room.max(1));
            good += 1;
        }
    }
    assert!(good > 1000, "{good}");
}

#[test]
fn rsa_of_a_guest() {
    let k = keeper();
    let (private, public) = rsa::made(2048);
    let made = |kind: u32, key: &[u8]| {
        let mut b = words(&[0x404, 1, 0, 0, 1, kind, key.len() as u32, 1, 6]);
        b.resize(HEADS, 0);
        b.extend(key);
        let (id, how) = session(&k.control(&b, 16).unwrap());
        assert_eq!(how, 0);
        id
    };
    let (own, other) = (made(2, &private), made(1, &public));
    let ask = |order: u32, id: u64, from: &[u8], len: usize, room: usize| {
        let mut b = words(&[order, 1, id as u32, (id >> 32) as u32, 1, 0, len as u32, room as u32]);
        b.resize(HEADS, 0);
        b.extend(from);
        k.data(&b, if order == 0x403 { 1 } else { room + 1 }).unwrap()
    };
    let signed = ask(0x402, own, &[7; 32], 32, 256);
    assert_eq!((signed.used, signed.bytes[256]), (257, status::GOOD));
    let mut both = [&signed.bytes[..256], &[7; 32]].concat();
    assert_eq!(ask(0x403, other, &both, 256, 32).bytes, [status::GOOD]);
    both[256] = 8;
    assert_eq!(ask(0x403, other, &both, 256, 32).bytes, [status::REJECTED]);
    // What is deciphered is shorter than its room, and the guest knows by how much.
    let hidden = ask(0x400, other, b"a secret", 8, 256);
    let clear = ask(0x401, own, &hidden.bytes[..256], 256, 256);
    assert_eq!((clear.used, &clear.bytes[..9], clear.bytes[256]), (9, &b"a secret\0"[..], status::GOOD));
    // It does not fit.
    assert_eq!(ask(0x402, own, &[7; 32], 32, 255).bytes[255], status::ERROR);
}

#[test]
fn each_one_waits_for_its_time() {
    let now = Instant::now();
    let mut p = Pace { most: Most { bytes: 0, operations: 10 }, ..Pace::default() };
    let waits: Vec<_> = (0..100).map(|_| p.wait(now, 1000)).collect();
    assert_eq!((waits[0], waits[1], waits[99]), (Duration::ZERO, Duration::from_millis(100), Duration::from_millis(9900)));
    // Later it does not have more for not having asked.
    let later = now + Duration::from_secs(60);
    assert_eq!((p.wait(later, 1), p.wait(later, 1)), (Duration::ZERO, Duration::from_millis(100)));
    let mut p = Pace { most: Most { bytes: 1000, operations: 0 }, ..Pace::default() };
    assert_eq!((p.wait(now, 500), p.wait(now, 1)), (Duration::ZERO, Duration::from_millis(500)));
    // Without a limit nobody waits, not even after there was one.
    p.most = Most::default();
    assert_eq!(p.wait(later, 1 << 20), Duration::ZERO);
    let mut p = Pace { most: Most { bytes: 1, operations: 0 }, ..Pace::default() };
    assert!((0..100).all(|_| p.wait(now, LONGEST as u64) < Duration::MAX));
}
