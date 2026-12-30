// Own
//! A header of LUKS with anything in it, at the beginning of a disk, apart, and inside of another file: no panic, and no more memory than its sizes allow.
//!
//!     cargo +nightly fuzz run luks -- -max_total_time=300 -max_len=4096 -rss_limit_mb=512 -malloc_limit_mb=64

#![no_main]

use libfuzzer_sys::fuzz_target;
use oxhive_blocks::crypto::{Crypt, HEADER, Header, Luks, secret};
use oxhive_blocks::memory::Memory;
use oxhive_blocks::bytes::Bytes;
use oxhive_blocks::node::Node;
use oxhive_blocks::options::objects::{Asked, read};
use std::sync::{Arc, Once};

static SECRET: Once = Once::new();

fuzz_target!(|bytes: &[u8]| {
    SECRET.call_once(|| {
        let Ok(Asked::Make(s)) = read("secret,id=s0,data=x") else { panic!("it is right") };
        secret::add(&s).expect("it is the first");
    });
    let mut b = vec![0; bytes.len().max(HEADER)];
    b[..bytes.len()].copy_from_slice(bytes);
    if bytes.first() != Some(&0) {
        b[..8].copy_from_slice(b"LUKS\xba\xbe\0\x01");
    }
    // As many rounds as a header may ask for would take minutes, so here they are few.
    for at in [164].into_iter().chain((0..8).map(|i| 208 + i * 48 + 4)) {
        b[at..at + 3].fill(0);
    }
    let head: &[u8; HEADER] = b[..HEADER].try_into().expect("it is as long");
    for apart in [false, true] {
        if let Ok(h) = Header::parse(head, apart) {
            _ = h.info();
            assert!(Header::parse(&h.encode(), apart).is_ok(), "what is written of a good header is another");
        }
    }
    let m = Arc::new(Memory::from_vec(&b));
    _ = m.set_len(3 << 20);
    for apart in [None, Some(m.clone() as Arc<dyn Bytes>)] {
        if let Ok(d) = Luks::open(m.clone(), apart, Some("s0"), true, true) {
            _ = d.write(100, &[7; 1000]);
            _ = d.read(0, &mut [0; 5000]);
        }
    }
    _ = Crypt::luks(&*m, 0, 1 << 20, Some("s0"));
});
