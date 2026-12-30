// Own
//! Any requests after a good greeting: all that the server answers can be read as the protocol says, up to the end.
//!
//!     cargo +nightly fuzz run nbd_requests -- -max_total_time=300 -max_len=2048

#![no_main]

use libfuzzer_sys::fuzz_target;
use oxhive_blocks::memory::Memory;
use oxhive_blocks::nbd::export::{Export, Setup};
use oxhive_blocks::nbd::proto::{LONG_PART, OPTION, OPTION_REPLY, cmd, opt, part, rep};
use oxhive_blocks::nbd::server::{Limits, Server};
use oxhive_blocks::nbd::stream::Socket;
use oxhive_blocks::raw::Raw;
use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

const SIZE: u64 = 1 << 20;

fn server() -> &'static Arc<Server> {
    static SERVER: OnceLock<Arc<Server>> = OnceLock::new();
    SERVER.get_or_init(|| {
        let s = Server::new(Limits { memory: 64 << 20, ..Limits::default() }, None, |_| ()).unwrap();
        let disk = Memory::new();
        oxhive_blocks::bytes::Bytes::set_len(&disk, SIZE).unwrap();
        s.add(Export::new(Setup { depth: true, ..Setup::new("n", Arc::new(Raw::new(Arc::new(disk), true).unwrap())) }).unwrap()).unwrap();
        s
    })
}

fn option(kind: u32, data: &[u8]) -> Vec<u8> {
    [&OPTION.to_be_bytes()[..], &kind.to_be_bytes(), &(data.len() as u32).to_be_bytes(), data].concat()
}

fn number(b: &[u8], at: usize, len: usize) -> u64 {
    b[at..at + len].iter().fold(0, |n, d| n << 8 | *d as u64)
}

fuzz_target!(|said: &[u8]| {
    let (mut ours, theirs) = UnixStream::pair().unwrap();
    server().attend(Socket::unix(theirs));
    ours.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let contexts: Vec<u8> = [&1u32.to_be_bytes()[..], b"n", &1u32.to_be_bytes(), &15u32.to_be_bytes(), b"base:allocation"].concat();
    let go = [&1u32.to_be_bytes()[..], b"n", &[0, 0]].concat();
    let mut all = 3u32.to_be_bytes().to_vec();
    for o in [option(opt::EXTENDED, &[]), option(opt::SET_CONTEXTS, &contexts), option(opt::GO, &go)] {
        all.extend(o);
    }
    // Seven bytes make a request: what changes little in it is put here, so that more of them say something.
    let mut rest = said;
    let raw = rest.first().is_some_and(|b| b & 1 != 0);
    if raw {
        all.extend(&rest[1..]);
    } else {
        while let [kind, flags, a, b, c, d, e, more @ ..] = rest {
            rest = more;
            let kind = *kind as u16 % 10;
            let (at, len) = (u64::from(u16::from_be_bytes([*a, *b])) << (c % 48), u64::from(u16::from_be_bytes([*d, *e])));
            all.extend(oxhive_blocks::nbd::proto::LONG_REQUEST.to_be_bytes());
            all.extend((*flags as u16).to_be_bytes());
            all.extend(kind.to_be_bytes());
            for n in [rest.len() as u64, at, len] {
                all.extend(n.to_be_bytes());
            }
            if kind == cmd::WRITE {
                all.resize(all.len() + len as usize, 5);
            }
        }
    }
    let mut writer = ours.try_clone().unwrap();
    let sender = std::thread::spawn(move || {
        let _ = writer.write_all(&all);
        let _ = writer.shutdown(Shutdown::Write);
    });
    let mut h = [0; 32];
    ours.read_exact(&mut h[..18]).unwrap();
    for _ in 0..3 {
        loop {
            ours.read_exact(&mut h[..20]).unwrap();
            assert_eq!(number(&h, 0, 8), OPTION_REPLY);
            std::io::copy(&mut (&ours).take(number(&h, 16, 4)), &mut std::io::sink()).unwrap();
            match number(&h, 12, 4) as u32 {
                rep::ACK => break,
                k => assert_eq!(k & rep::ERROR, 0),
            }
        }
    }
    loop {
        match ours.read_exact(&mut h) {
            // Cut after a request that is not one.
            Err(e) => {
                assert!(!matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut), "it neither answers nor leaves");
                break;
            }
            Ok(()) => {
                assert_eq!(number(&h, 0, 4) as u32, LONG_PART);
                let (kind, len) = (number(&h, 6, 2) as u16, number(&h, 24, 8));
                assert!(len <= SIZE + 8 && (kind != part::NONE || len == 0));
                let came = std::io::copy(&mut (&ours).take(len), &mut std::io::sink());
                assert!(came.is_err() || came.is_ok_and(|n| n <= len));
            }
        }
    }
    sender.join().unwrap();
});
