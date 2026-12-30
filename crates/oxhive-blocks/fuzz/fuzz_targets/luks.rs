// Own
//! A header of LUKS with anything in it, at the beginning of a disk, apart, and inside of another file: no panic, and no more memory than its sizes allow.
//!
//!     cargo +nightly fuzz run luks -- -max_total_time=300 -max_len=4096 -rss_limit_mb=512 -malloc_limit_mb=64

#![no_main]

use libfuzzer_sys::fuzz_target;
use oxhive_blocks::crypto::{Crypt, HEADER, Header, Luks, Stop, Wanted, create, secret};
use oxhive_blocks::memory::Memory;
use oxhive_blocks::bytes::Bytes;
use oxhive_blocks::node::{Node, Preallocation};
use oxhive_blocks::options::objects::{Asked, read};
use std::sync::{Arc, LazyLock};

/// A disk that opens, with 1000 rounds.
static GOOD: LazyLock<Vec<u8>> = LazyLock::new(|| {
    let Ok(Asked::Make(s)) = read("secret,id=s0,data=x") else { panic!("it is right") };
    secret::add(&s).expect("it is the first");
    let option = |name: &str| match name {
        "key-secret" => Some("s0".into()),
        "iter-time" => Some("0".into()),
        "cipher-alg" => Some("aes-128".into()),
        _ => None,
    };
    let m = Memory::new();
    create(&m, &Wanted::read("", &option).and_then(|w| w.make(false, &Stop::default())).expect("it is right"), 1 << 16, Preallocation::Off).expect("it fits");
    m.to_vec()
});

fuzz_target!(|bytes: &[u8]| {
    let mut b = GOOD.clone();
    match bytes.split_first() {
        // A few bytes of a good header are changed: where, and to what.
        Some((0..128, changes)) => {
            for c in changes.chunks_exact(3) {
                b[usize::from(u16::from_be_bytes([c[0], c[1]])) % HEADER] = c[2];
            }
        }
        _ => {
            let n = bytes.len().min(b.len());
            b[..n].copy_from_slice(&bytes[..n]);
            b[..8].copy_from_slice(b"LUKS\xba\xbe\0\x01");
        }
    }
    // As many rounds as a header may ask for would take minutes, so here they are few.
    for at in [164].into_iter().chain((0..8).map(|i| 208 + i * 48 + 4)) {
        if u32::from_be_bytes(b[at..at + 4].try_into().expect("it is as long")) > 1000 {
            b[at..at + 3].fill(0);
        }
    }
    let head: &[u8; HEADER] = b[..HEADER].try_into().expect("it is as long");
    for apart in [false, true] {
        if let Ok(h) = Header::parse(head, apart) {
            _ = h.info();
            assert!(Header::parse(&h.encode(), apart).is_ok(), "what is written of a good header is another");
        }
    }
    let m = Arc::new(Memory::from_vec(&b));
    for apart in [None, Some(m.clone() as Arc<dyn Bytes>)] {
        if let Ok(d) = Luks::open(m.clone(), apart, Some("s0"), true, true, &Stop::default()) {
            _ = d.write(100, &[7; 1000]);
            _ = d.read(0, &mut [0; 5000]);
        }
    }
    _ = Crypt::luks(&*m, 0, 1 << 20, Some("s0"), &Stop::default());
});
